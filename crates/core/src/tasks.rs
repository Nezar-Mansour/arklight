//! Which app buttons the bar shows, and matching windows to apps.

/// The app that is also the desktop.
pub const EXPLORER: &str = "Microsoft.Windows.Explorer";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Task {
    pub id: String,
    pub windows: Vec<isize>,
    pub pinned: bool,
}

/// `order` is the user's arrangement and survives between calls; new apps go to its end.
/// `windows` are `(window, app id)`, front to back.
pub fn arrange(order: &mut Vec<String>, pins: &[String], windows: &[(isize, String)], hidden: &[String]) -> Vec<Task> {
    let mut seen = std::collections::HashSet::new();
    order.retain(|id| (pins.contains(id) || windows.iter().any(|w| w.1 == *id)) && seen.insert(id.clone()));
    for p in pins {
        if !order.contains(p) {
            // After the pin before it, so that pins keep their order when nothing was moved.
            let i = pins.iter().position(|x| x == p).unwrap_or(0);
            let at = pins[..i].iter().rev().find_map(|q| order.iter().position(|o| o == q)).map_or(0, |x| x + 1);
            order.insert(at, p.clone());
        }
    }
    // Older windows are at the back.
    for (_, id) in windows.iter().rev() {
        if !order.contains(id) {
            order.push(id.clone());
        }
    }
    order.iter().filter(|id| !hidden.contains(id)).map(|id| Task { id: id.clone(), windows: windows.iter().filter(|w| w.1 == *id).map(|w| w.0).collect(), pinned: pins.contains(id) }).collect()
}

/// Pins first and in their order, then the rest as it was. For when the pins become known after the open windows.
pub fn pins_first(order: &mut [String], pins: &[String]) {
    order.sort_by_key(|id| pins.iter().position(|p| p == id).unwrap_or(pins.len()));
}

/// An open window, for `by_use` and `on_click`.
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    pub window: isize,
    pub on_top: bool,
    pub minimized: bool,
}
/// The order for Alt+Tab: what was used last comes first. `windows` are front to back, which is nearly that order, but one
/// that always stays on top is in front of the one in use. `recent` are the windows that were used, the last one first.
pub fn by_use(windows: &[Seen], recent: &[isize]) -> Vec<isize> {
    let mut v = windows.to_vec();
    v.sort_by_key(|w| match recent.iter().position(|r| *r == w.window) {
        _ if w.minimized => (3, 0),
        Some(n) => (0, n),
        None if w.on_top => (2, 0),
        None => (1, 0),
    });
    v.into_iter().map(|w| w.window).collect()
}
/// Which of `n` windows the first press of Alt+Tab chooses: the one used before the one `in_use`. From the desktop or from a
/// panel of ours no window is in use, and it is the last one that was.
pub fn first_choice(n: usize, in_use: bool, back: bool) -> usize {
    match (back, in_use) {
        (true, _) => n.saturating_sub(1),
        (false, true) => 1 % n.max(1),
        (false, false) => 0,
    }
}

/// What a click on an app does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Click {
    /// It has no window yet.
    Start,
    PutAway(isize),
    Show(isize),
}
/// A click on an app with these windows, front to back. It brings back the one that was used last. If the app is `in_use`
/// already it goes to its next window, so clicking again goes through all of them, or puts away the only one. What was
/// minimized stays so while another one is open.
pub fn on_click(windows: &[Seen], recent: &[isize], in_use: Option<isize>) -> Click {
    let open: Vec<Seen> = windows.iter().filter(|w| !w.minimized).copied().collect();
    let order = by_use(&open, recent);
    if let Some(h) = in_use.filter(|h| order.contains(h)) {
        // The one that was not used for longest comes next.
        return order.iter().rev().find(|w| **w != h).map_or(Click::PutAway(h), |w| Click::Show(*w));
    }
    let used = |w: &&Seen| recent.iter().position(|r| *r == w.window).unwrap_or(usize::MAX);
    order.first().copied().or_else(|| windows.iter().min_by_key(used).map(|w| w.window)).map_or(Click::Start, Click::Show)
}
/// Does a window that comes up belong to the app that was just started? `owner` is the app it was matched with. What a
/// shortcut starts may go by another name, so a program that runs only `since` then counts as well, but not one that was
/// there all along and happens to open a window now.
pub fn is_started(app: &str, owner: Option<&str>, since: bool) -> bool {
    since || owner.is_some_and(|o| o.eq_ignore_ascii_case(app))
}

/// Where the pointer lies while the list of Alt+Tab is open. The list may well open under it, and Windows then reports a
/// move although there was none, which must not choose a window. So the pointer counts once it has been moved, and after a
/// key not before it is moved again: whoever did something last chooses.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Resting(Option<(i32, i32)>);
impl Resting {
    pub fn at(place: (i32, i32)) -> Resting {
        Resting(Some(place))
    }
    pub fn rests(&self) -> bool {
        self.0.is_some()
    }
    /// The pointer is here now. `true` if that is what ended its rest; a knock against the table is not enough.
    pub fn woken(&mut self, now: (i32, i32)) -> bool {
        const KNOCK: i32 = 4;
        let away = self.0.is_some_and(|(x, y)| (now.0 - x).abs().max((now.1 - y).abs()) >= KNOCK);
        if away {
            self.0 = None;
        }
        away
    }
}

/// Finds the installed app a window belongs to. `apps` are `(id, program behind the shortcut)`, or its folder, ending in `\`.
pub fn match_app(aumid: &str, exe: &str, apps: &[(&str, &str)]) -> Option<usize> {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    if !aumid.is_empty() {
        if let Some(i) = apps.iter().position(|a| same(a.0, aumid)) {
            return Some(i);
        }
    }
    if exe.is_empty() {
        return None;
    }
    // Folder windows do not say whose they are.
    if exe.to_lowercase().ends_with("\\explorer.exe") {
        if let Some(i) = apps.iter().position(|a| same(a.0, EXPLORER)) {
            return Some(i);
        }
    }
    if let Some(i) = apps.iter().position(|a| same(a.1, exe)) {
        return Some(i);
    }
    // Launchers that update themselves: `…\Name\Update.exe` or `…\Name\Name.exe` starts `…\Name\app-1.2\Name.exe`.
    let split = |p: &str| p.rfind('\\').map(|i| (p[..=i].to_lowercase(), p[i + 1..].to_lowercase()));
    let (dir, name) = split(exe)?;
    let same_name = apps.iter().position(|a| split(a.1).is_some_and(|(d, n)| (n == "update.exe" || n == name) && dir.starts_with(&d)));
    // Games are below the folder of Steam, but they are not Steam.
    if same_name.is_some() || dir.contains("\\steamapps\\") {
        return same_name;
    }
    // Programs that leave their windows to a helper further down: `…\Steam.exe` to `…\bin\steamwebhelper.exe`,
    // `…\Name.Launcher.exe` to `…\v1.2\Name.Client.exe`.
    apps.iter().position(|a| {
        split(a.1).is_some_and(|(d, n)| {
            let own = n.trim_end_matches(".exe").trim_end_matches("launcher").trim_end_matches(['.', '-', '_', ' ']);
            own.len() > 2 && name.starts_with(own) && dir.len() > d.len() && dir.starts_with(&d)
        })
    })
    // Games that a shared launcher starts are known by their folder only.
    .or_else(|| apps.iter().position(|a| a.1.ends_with('\\') && dir.starts_with(&a.1.to_lowercase())))
}

/// Something pinned to the Windows taskbar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shortcut {
    pub id: String,
    /// What it starts, if that is all it does. With arguments it can be anything the program does, such as a web
    /// page in a window of its own or one profile of a browser.
    pub program: String,
    /// The file of the shortcut.
    pub file: String,
}

/// The pins, with those that cannot be started exchanged for the app they stand for. That is a helper pinned
/// from its window, or a name that only the shortcut on the taskbar uses. If the program is in no list of apps, it
/// goes by its path, and if there is more to it than the program, by the shortcut. A pin that nobody recognises
/// stays as it is.
pub fn mend(pins: &[String], shortcuts: &[Shortcut], apps: &[(&str, &str)]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for p in pins {
        let known = apps.iter().any(|a| a.0 == p);
        let shortcut = shortcuts.iter().find(|s| s.id == *p);
        let exe = if p.contains(":\\") { p } else { shortcut.map_or("", |s| &s.program) };
        let app = if known { None } else { match_app("", exe, apps) };
        let id = match app {
            Some(i) => apps[i].0,
            None if known || apps.is_empty() => p,
            None if exe.is_empty() => shortcut.map_or(p, |s| &s.file),
            None => exe,
        };
        let id = id.to_string();
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// A window that names itself like a shortcut on the taskbar belongs to that one: it is how the profiles of a browser
/// stay apart. Apps in the list keep their own names.
pub fn own_shortcut<'a>(aumid: &str, shortcuts: &'a [Shortcut], apps: &[(&str, &str)]) -> Option<&'a str> {
    let s = shortcuts.iter().find(|s| !aumid.is_empty() && s.id.eq_ignore_ascii_case(aumid))?;
    (s.program.is_empty() && !s.file.is_empty() && !apps.iter().any(|a| a.0.eq_ignore_ascii_case(aumid))).then_some(&s.file)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }
    fn ids(t: &[Task]) -> String {
        t.iter().map(|t| t.id.as_str()).collect()
    }
    #[test]
    fn pins_first_then_open_ones() {
        let mut o = vec![];
        let w = [(1, "x".to_string()), (2, "b".into()), (3, "y".into()), (4, "x".into())];
        let t = arrange(&mut o, &s(&["a", "b"]), &w, &[]);
        assert_eq!(ids(&t), "abxy");
        assert_eq!((t[2].windows.as_slice(), t[2].pinned, t[0].windows.len()), (&[1, 4][..], false, 0));
        // Moved by the user: the arrangement holds, a closed app leaves, a new pin finds its place.
        o = s(&["x", "a", "b", "y"]);
        let t = arrange(&mut o, &s(&["a", "c", "b"]), &w[..2], &[]);
        assert_eq!(ids(&t), "xacb");
        assert_eq!(ids(&arrange(&mut o, &s(&["a"]), &w, &s(&["x"]))), "aby");
    }
    #[test]
    fn a_helper_belongs_to_its_app() {
        let apps = [("Steam", r"C:\Steam\steam.exe"), ("Vpn", r"C:\P\Vpn\Vpn.Launcher.exe"), ("Go", r"C:\P\go.exe")];
        assert_eq!(match_app("", r"C:\Steam\bin\cef\steamwebhelper.exe", &apps), Some(0));
        assert_eq!(match_app("", r"C:\P\Vpn\v5.1\Vpn.Client.exe", &apps), Some(1));
        assert_eq!(match_app("", r"C:\Steam\steamapps\common\World\steamworld.exe", &apps), None, "a game is not Steam");
        assert_eq!(match_app("", r"C:\Steam\steamreport.exe", &apps), None, "next to the app, not below it");
        assert_eq!(match_app("", r"C:\P\Other\gopher.exe", &apps), None, "too short a name to go by");
    }
    #[test]
    fn pins_that_cannot_be_started_are_exchanged() {
        let apps = [("Edge", r"C:\Edge\msedge.exe"), ("Steam", r"C:\Steam\steam.exe"), ("Vpn", r"C:\P\Vpn\Vpn.Launcher.exe")];
        let shortcuts = [("Vpn.Taskbar", r"C:\P\Vpn\Vpn.Launcher.exe"), ("Only.Pinned", r"D:\only.exe"), ("Edge", r"C:\old.exe")];
        let shortcuts = shortcuts.map(|(id, exe)| Shortcut { id: id.into(), program: exe.into(), file: format!(r"C:\Pins\{id}.lnk") });
        let pins = s(&["Edge", r"C:\Steam\bin\cef\steamwebhelper.exe", "Vpn.Taskbar", "Gone", r"C:\other.exe", "Steam", "Only.Pinned"]);
        let good = mend(&pins, &shortcuts, &apps);
        assert_eq!(good, s(&["Edge", "Steam", "Vpn", "Gone", r"C:\other.exe", r"D:\only.exe"]));
        assert_eq!(mend(&good, &shortcuts, &apps), good);
        assert_eq!(mend(&pins, &shortcuts, &[]), pins, "before the apps are known");
    }
    #[test]
    fn a_game_started_by_a_launcher_goes_by_its_folder() {
        let apps = [("Riot", r"C:\Riot\Client\Services.exe"), ("League", r"c:\riot\league\")];
        let ux = r"C:\Riot\League\LeagueClientUx.exe";
        assert_eq!(match_app(r"c:\riot\league\leagueclient.exe", ux, &apps), Some(1));
        assert_eq!(match_app("", r"C:\Riot\League\Game\League.exe", &apps), Some(1));
        assert_eq!(match_app("", r"C:\Riot\League2\other.exe", &apps), None);
        assert_eq!(mend(&s(&[ux]), &[], &apps), s(&["League"]), "a pinned window helper cannot be started");
    }
    #[test]
    fn profiles_of_a_browser_stay_apart() {
        let apps = [("Browser", r"C:\B\browser.exe")];
        let own = |n: u8| Shortcut { id: format!("Browser.UserData.Profile{n}"), program: String::new(), file: format!(r"C:\Pins\{n}\Browser.lnk") };
        let shortcuts = [own(1), own(2), Shortcut { id: "Browser".into(), program: String::new(), file: r"C:\Pins\Browser.lnk".into() }];
        let pins = s(&["Browser.UserData.Profile1", "Browser", "Browser.UserData.Profile2"]);
        assert_eq!(mend(&pins, &shortcuts, &apps), s(&[r"C:\Pins\1\Browser.lnk", "Browser", r"C:\Pins\2\Browser.lnk"]));
        assert_eq!(own_shortcut("Browser.UserData.Profile2", &shortcuts, &apps), Some(r"C:\Pins\2\Browser.lnk"));
        assert_eq!(own_shortcut("Browser", &shortcuts, &apps), None, "an app of its own");
        assert_eq!(own_shortcut("", &shortcuts, &apps), None);
        assert_eq!(own_shortcut("Browser.UserData.Profile3", &shortcuts, &apps), None);
    }
    #[test]
    fn pins_that_come_late_still_lead() {
        let w = [(1, "c".to_string()), (2, "x".into()), (3, "a".into())];
        let mut o = vec![];
        arrange(&mut o, &[], &w, &[]);
        let pins = s(&["a", "b", "c"]);
        pins_first(&mut o, &pins);
        assert_eq!(ids(&arrange(&mut o, &pins, &w, &[])), "abcx");
    }
    fn seen(window: isize) -> Seen {
        Seen { window, on_top: false, minimized: false }
    }
    #[test]
    fn a_window_that_stays_on_top_is_not_in_the_way() {
        // 9 is a small player on top of everything, never clicked; 1 is in use, 2 was before.
        let w = [Seen { on_top: true, ..seen(9) }, seen(1), seen(2), seen(3)];
        let order = by_use(&w, &[1, 2]);
        assert_eq!(order, [1, 2, 3, 9]);
        assert_eq!(order[first_choice(order.len(), true, false)], 2, "not the one in use again");
        // Before anything else was used.
        assert_eq!(by_use(&w, &[1]), [1, 2, 3, 9]);
    }
    #[test]
    fn back_and_forth_with_a_game_that_stays_on_top() {
        // The game stays in front of everything, also while the browser is in use.
        let w = [Seen { on_top: true, ..seen(7) }, seen(1), seen(2)];
        assert_eq!(by_use(&w, &[1, 7]), [1, 7, 2], "from the browser back to the game");
        assert_eq!(by_use(&w, &[7, 1]), [7, 1, 2], "and from the game to the browser");
    }
    #[test]
    fn minimized_windows_come_last() {
        let w = [seen(1), seen(2), Seen { minimized: true, ..seen(3) }, Seen { minimized: true, ..seen(4) }];
        assert_eq!(by_use(&w, &[1, 4, 3]), [1, 2, 3, 4]);
        assert_eq!(by_use(&w, &[]), [1, 2, 3, 4], "nothing known: as they lie");
        assert_eq!(by_use(&[], &[1]), [0isize; 0]);
    }
    #[test]
    fn a_click_brings_back_the_window_used_last() {
        let away = |window| Seen { minimized: true, ..seen(window) };
        let w = [seen(1), seen(2), away(3)];
        assert_eq!(on_click(&w, &[8, 2, 1], None), Click::Show(2), "used last, although another one lies in front");
        assert_eq!(on_click(&w, &[3, 2, 1], None), Click::Show(2), "what was put away stays away");
        assert_eq!(on_click(&[away(3), away(4)], &[4, 3], None), Click::Show(4), "unless there is nothing else");
        assert_eq!(on_click(&[away(3), away(4)], &[], None), Click::Show(3));
        // A small player that stays on top of the rest of its app.
        assert_eq!(on_click(&[Seen { on_top: true, ..seen(9) }, seen(1)], &[8, 1], None), Click::Show(1));
        assert_eq!(on_click(&[], &[1], Some(1)), Click::Start);
    }
    #[test]
    fn a_click_puts_away_only_what_is_in_use() {
        let away = |window| Seen { minimized: true, ..seen(window) };
        assert_eq!(on_click(&[seen(1)], &[1], Some(1)), Click::PutAway(1));
        assert_eq!(on_click(&[seen(1)], &[1], None), Click::Show(1), "a panel of ours has the keyboard");
        assert_eq!(on_click(&[seen(1), away(2)], &[1, 2], Some(1)), Click::PutAway(1), "not the one that was put away before");
        assert_eq!(on_click(&[away(1)], &[1], Some(1)), Click::Show(1));
    }
    #[test]
    fn clicking_again_goes_through_all_windows() {
        let w = [seen(1), seen(2), seen(3)];
        let mut recent = vec![1, 2, 3];
        let mut been = vec![];
        for _ in 0..6 {
            let Click::Show(next) = on_click(&w, &recent, Some(recent[0])) else { panic!("there is always another one") };
            recent.retain(|r| *r != next);
            recent.insert(0, next);
            been.push(next);
        }
        assert_eq!(been, [3, 2, 1, 3, 2, 1]);
    }
    #[test]
    fn only_the_app_that_was_started_is_waited_for() {
        assert!(is_started("Chat", Some("chat"), false), "handed to the copy that is running");
        assert!(!is_started("Game", Some("Chat"), false), "a message that comes in meanwhile");
        assert!(!is_started("Game", None, false));
        assert!(is_started("steam://rungameid/400", Some(r"C:\Steam\steamapps\common\Portal\hl2.exe"), true));
    }
    #[test]
    fn a_pointer_that_only_lies_there_does_not_choose() {
        let mut p = Resting::at((1320, 956));
        // The list opens under it, and is drawn again.
        assert!(!p.woken((1320, 956)) && !p.woken((1320, 956)));
        assert!(!p.woken((1322, 954)), "a knock against the table");
        assert!(p.rests());
        // Outside of Alt+Tab there is nothing to wait for.
        let mut never = Resting::default();
        assert!(!never.rests() && !never.woken((5, 5)));
    }
    #[test]
    fn a_pointer_that_is_moved_chooses_until_the_next_key() {
        let mut p = Resting::at((100, 100));
        assert!(p.woken((100, 104)), "moved, even if it stays over the same window");
        assert!(!p.rests() && !p.woken((100, 100)), "and it goes on counting, also back where it was");
        // Tab again: what the keys chose stays, although the pointer still is over another window.
        p = Resting::at((400, 300));
        assert!(!p.woken((400, 300)) && p.rests());
        assert!(p.woken((380, 300)));
    }
    #[test]
    fn where_alt_tab_begins() {
        assert_eq!([first_choice(3, true, false), first_choice(3, true, true)], [1, 2]);
        assert_eq!([first_choice(3, false, false), first_choice(3, false, true)], [0, 2], "from the desktop");
        assert_eq!([first_choice(1, true, false), first_choice(0, true, false), first_choice(0, false, true)], [0; 3]);
    }
    #[test]
    fn whose_window() {
        let apps = [
            ("Brave", r"C:\Brave\brave.exe"),
            ("Discord.Discord", r"C:\L\Discord\Update.exe"),
            ("Edge", r"C:\Edge\msedge.exe"),
            ("Kit", r"C:\Windows\explorer.exe"),
            ("Microsoft.Windows.Explorer", ""),
        ];
        assert_eq!(match_app("", r"C:\Windows\Explorer.EXE", &apps), Some(4));
        assert_eq!(match_app("brave", r"C:\other.exe", &apps), Some(0));
        assert_eq!(match_app("", r"c:\edge\MSEDGE.exe", &apps), Some(2));
        assert_eq!(match_app("", r"C:\L\Discord\app-1.0\Discord.exe", &apps), Some(1));
        let apps = [("Discord.Discord", r"C:\L\Discord\Discord.exe")];
        assert_eq!(match_app("", r"C:\L\discord\app-1.0\Discord.exe", &apps), Some(0));
        assert_eq!(match_app("", r"C:\L\Discord\app-1.0\Tool.exe", &apps), None);
        assert_eq!(match_app("Unknown", r"C:\L\tool.exe", &apps), None);
        assert_eq!(match_app("", "", &[("a", "")]), None);
    }
}
