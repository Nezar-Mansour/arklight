//! The bar: the islands and the pill at rest.
use crate::state::*;
use crate::ui::*;
use smooth_compose::painter::Shared;
use smooth_compose::Align;
use smooth_core::agents::Phase;
use smooth_core::color::{Color, Palette};
use smooth_core::config::{Ai, Count, Detail, Island};
use smooth_core::date::{countdown, minutes, span, Date};
use smooth_core::feeds::Sky;
use smooth_core::i18n::{plural, tr, weekday_short};
use smooth_core::{rect, Rect};

pub const H: f32 = 40.0;
pub const PILL_H: f32 = 46.0;
pub const SLOT: f32 = 42.0;
const ICON: f32 = 26.0;
/// The sprite of the mark, among those of the apps.
const START: &str = "start:";
/// The picture of a screenshot in the pill.
const SHOT_H: f32 = 34.0;
const SHOT_GAP: f32 = 6.0;
pub const SHOT_ROUND: f32 = 10.0;
pub const CODE_SIZE: (f32, f32) = (400.0, 196.0);

/// Lays things out from left to right. Without a painter it only measures.
struct Flow<'u, 'a, 'p> {
    ui: Option<&'u mut Ui<'a, 'p>>,
    sh: &'u Shared,
    c: Palette,
    x: f32,
    h: f32,
}
impl<'a, 'p> Flow<'_, 'a, 'p> {
    fn add(&mut self, w: f32, f: impl FnOnce(&mut Ui<'a, 'p>, Rect)) {
        let r = rect(self.x, 0.0, w, self.h);
        if let Some(ui) = &mut self.ui {
            f(ui, r);
        }
        self.x += w;
    }
    fn gap(&mut self, w: f32) {
        self.x += w;
    }
    fn text(&mut self, s: &str, size: f32, weight: u16, col: Color) {
        self.sized(s, s, size, weight, col);
    }
    /// Text in the space `like` would take, so that the island does not twitch with every digit.
    fn sized(&mut self, s: &str, like: &str, size: f32, weight: u16, col: Color) {
        let w = self.sh.measure(s, size, weight, None).0.max(self.sh.measure(like, size, weight, None).0).ceil() + 1.0;
        self.add(w, |ui, r| ui.text(s, r, size, weight, col));
    }
    fn icon(&mut self, glyph: char, size: f32, col: Color) {
        self.add(size + 2.0, |ui, r| ui.p.icon(glyph, r, size, col));
    }
}

pub fn size(st: &State, sh: &Shared, ctx: Ctx, i: Island) -> (f32, f32) {
    let h = if i == Island::Pill { pill_height(st) } else { H };
    let mut f = Flow { ui: None, sh, c: st.pal, x: 0.0, h };
    island(&mut f, st, ctx, i);
    (f.x.ceil(), h)
}
fn pill_height(st: &State) -> f32 {
    match st.pill() {
        Pill::Toast => 62.0,
        _ => PILL_H,
    }
}
pub fn draw(ui: &mut Ui, i: Island) {
    let (st, ctx, c, h) = (ui.st, ui.ctx, ui.c, ui.p.area().h);
    let sh = ui.p.shared();
    if let Some(whole) = whole(st, i) {
        let a = ui.p.area();
        let s = ui.spot(a, &whole.0, a.h / 2.0, whole.1);
        s.alt = Act::Open(What::Menu(Menu::Bar));
        s.detail = detail(st, i);
        s.take = st.shot.map(|s| s.id).filter(|_| i == Island::Pill && st.pill() == Pill::Shot);
        // Without words on it, it says them when pointed at.
        s.tip = (i == Island::Ai && st.cfg.ai.detail == Detail::Rings).then(|| s.detail.clone());
    }
    island(&mut Flow { ui: Some(ui), sh, c, x: 0.0, h }, st, ctx, i);
}

/// What an island says, in words.
fn detail(st: &State, i: Island) -> String {
    let s = &st.stats;
    match i {
        Island::Memory if s.mem_total > 0 => format!("{}, {}", percent(s.mem_used as f32 / s.mem_total as f32), bytes(s.mem_used)),
        Island::Cpu => percent(s.cpu),
        Island::Disk => s.disks.first().map_or(String::new(), |d| format!("{}: {} {}", d.letter, bytes(d.free), tr("free"))),
        Island::Network => format!("{} {}, {} {}", tr("Download"), speed(s.down), tr("Upload"), speed(s.up)),
        Island::Ai => {
            let now = utc(st);
            let mut all: Vec<String> = on_bar(st)
                .map(|(p, w)| {
                    let (w5, ww) = plan_dual_windows(p, now);
                    match (w5, ww) {
                        (Some(a), Some(b)) => format!(
                            "{} (5h {} · Wk {})",
                            p.name,
                            percent(st.cfg.ai.shown(a.used / 100.0)),
                            percent(st.cfg.ai.shown(b.used / 100.0))
                        ),
                        _ => format!("{} {}", p.name, percent(st.cfg.ai.shown(w.used / 100.0))),
                    }
                })
                .collect();
            if st.cfg.modules.muse_pill && st.muse.online && !st.muse.game_mode {
                all.insert(0, st.muse.short_label());
            }
            let what = if st.cfg.ai.count == Count::Left && on_bar(st).next().is_some() { format!("{} ", tr("Left:")) } else { String::new() };
            what + &all.join("  ·  ")
        }
        Island::ScreenTime => span(st.screen.total(Date::of(st.now))),
        _ => String::new(),
    }
}

/// Islands that are one big button: what they are called and what they open.
fn whole(st: &State, i: Island) -> Option<(String, Act)> {
    let w = |s: &'static str| Some((tr(s).to_string(), Act::Toggle(What::Widget(i))));
    match i {
        Island::Pill => Some(match st.pill() {
            Pill::Recording => ("Stop recording".into(), Act::RecordStop),
            Pill::Toast => {
                let t = st.toast.as_ref()?;
                (
                    format!("{}: {}. {}", t.note.app, t.note.title, t.note.body),
                    match &t.to {
                        To::Sender => Act::NoteOpen(t.note.id),
                        To::Thread(id) => Act::Agent(id.clone()),
                        To::Update => Act::Open(What::Update),
                    },
                )
            }
            Pill::Agents => match st.busy_agents()[..] {
                [a] => (format!("{}: {}", a.title, doing(a.phase)), Act::Agent(a.id.clone())),
                _ => ("T3 Code".into(), st.t3().map_or(Act::Toggle(What::Home), |a| Act::App(a.id.clone()))),
            },
            Pill::Muse => (st.muse.short_label(), Act::Toggle(What::Widget(Island::Ai))),
            Pill::Shot => {
                let lbl = if st.shot.is_some_and(|s| s.is_download) {
                    "Downloaded".into()
                } else {
                    tr("Screenshot").into()
                };
                (lbl, Act::Open(What::Shot))
            }
            Pill::Code => (format!("{}: {}", tr("Copy"), st.code.as_ref()?.digits), Act::CopyCode),
            Pill::Media => (st.track.as_ref().map(|t| format!("{} – {}", t.title, t.artist))?, Act::Toggle(What::Home)),
            _ => (tr("Home").to_string(), Act::Toggle(What::Home)),
        }),
        Island::Memory => w("Memory"),
        Island::Cpu => w("Processor"),
        Island::Disk => w("Disks"),
        Island::Network => w("Network"),
        Island::Ai => w("AI limits"),
        Island::Github => w("GitHub"),
        Island::ScreenTime => w("Screen time"),
        Island::Wallpaper => w("Wallpaper"),
        Island::Status | Island::Apps | Island::Media | Island::AiChat => None,
    }
}

/// The AI accounts on the bar, each with the limit that stands for it.
fn on_bar(st: &State) -> impl Iterator<Item = (&smooth_core::usage::Plan, smooth_core::usage::Window)> {
    let seats = smooth_core::usage::seats(&st.cfg.ai, &st.accounts);
    st.accounts.iter().zip(seats).filter(|x| x.1 == smooth_core::config::Seat::Bar).filter_map(|(p, _)| Some((p, p.main(st.cfg.ai.number, utc(st))?)))
}

pub fn percent(v: f32) -> String {
    format!("{}%", (v.clamp(0.0, 1.0) * 100.0).round() as u32)
}
pub fn load_color(c: &Palette, v: f32) -> Color {
    if v > 0.92 {
        c.bad
    } else if v > 0.8 {
        c.warn
    } else {
        c.accent
    }
}
/// The empty part next to it. That is all there is to see of a limit with nothing left, so it has to say so.
pub fn load_track(c: &Palette, v: f32) -> Color {
    if v > 0.8 {
        load_color(c, v).alpha(0.3)
    } else {
        c.track
    }
}
/// How far a limit is used, in words.
pub fn limit(ai: &Ai, used: f32) -> String {
    let p = percent(ai.shown(used / 100.0));
    match ai.count {
        Count::Left => tr("{} left").replace("{}", &p),
        Count::Used => p,
    }
}
pub fn speed(v: f64) -> String {
    format!("{}/s", bytes(v as u64))
}

fn gauge(f: &mut Flow, v: f32, glyph: char) {
    let c = f.c;
    f.add(24.0, |ui, r| {
        ui.p.ring(r.cx(), r.cy(), 11.0, 2.4, v, load_color(&c, v), c.track);
        ui.p.icon(glyph, r, 10.0, c.dim);
    });
}

pub fn sky_glyph(s: Sky, day: bool) -> &'static str {
    match s {
        Sky::Clear if day => "☀️",
        Sky::Clear => "🌙",
        Sky::Partly if day => "⛅",
        Sky::Partly | Sky::Cloudy => "☁️",
        Sky::Fog => "🌫️",
        Sky::Rain => "🌧️",
        Sky::Snow => "🌨️",
        Sky::Storm => "⛈️",
    }
}
pub fn degrees(st: &State, t: f32) -> String {
    let t = if st.cfg.weather.units == smooth_core::config::Units::Fahrenheit { t * 1.8 + 32.0 } else { t };
    format!("{}°", t.round() as i32)
}
pub fn net_glyph(st: &State) -> char {
    let n = &st.net;
    if n.name.is_empty() {
        g::OFFLINE
    } else if n.wireless {
        g::WIFI[n.bars.min(4) as usize]
    } else {
        g::ETHERNET
    }
}
pub fn volume_glyph(st: &State) -> char {
    let s = &st.sound;
    match (s.volume * 100.0) as u32 {
        _ if s.muted => g::MUTE,
        0 => g::VOLUME[0],
        1..=33 => g::VOLUME[1],
        34..=66 => g::VOLUME[2],
        _ => g::VOLUME[3],
    }
}
pub fn battery_glyph(b: &smooth_platform::power::Battery) -> char {
    let i = (b.percent as usize + 5) / 10;
    if b.plugged {
        g::CHARGING[i.min(10)]
    } else {
        g::BATTERY[i.min(10)]
    }
}

fn island(f: &mut Flow, st: &State, ctx: Ctx, i: Island) {
    let c = f.c;
    let day = Date::of(st.now);
    match i {
        Island::Pill => return pill(f, st),
        Island::Media => return media_pill(f, st),
        Island::AiChat => return ai_chat_pill(f, st),
        Island::Apps => return apps(f, st, ctx),
        Island::Status => {
            f.gap(6.0);
            let chunk = |f: &mut Flow, label: &str, detail: String, act: Act, draw: &mut dyn FnMut(&mut Flow)| {
                let from = f.x;
                // The clickable area goes under what is drawn, so reserve it first.
                f.gap(9.0);
                draw(f);
                f.gap(9.0);
                let r = rect(from, 4.0, f.x - from, f.h - 8.0);
                if let Some(ui) = &mut f.ui {
                    let s = ui.spot(r, label, 16.0, act);
                    s.alt = Act::Open(What::Menu(Menu::Bar));
                    s.detail = detail;
                }
            };
            if let Some(w) = &st.weather {
                chunk(f, tr("Weather"), degrees(st, w.temp), Act::Toggle(What::Weather), &mut |f| {
                    f.text(sky_glyph(w.sky, w.day), 14.0, 400, c.text);
                    f.gap(5.0);
                    f.text(&degrees(st, w.temp), 13.0, 600, c.text);
                });
            }
            let now = format!("{}, {}", if st.net.name.is_empty() { tr("Not connected") } else { &st.net.name }, percent(st.sound.volume));
            chunk(f, tr("Quick settings"), now, Act::Toggle(What::Quick(Quick::Main)), &mut |f| {
                if !st.in_use.microphone.is_empty() {
                    f.icon(g::MIC, 13.0, c.warn);
                    f.gap(7.0);
                }
                if !st.in_use.camera.is_empty() {
                    f.icon(g::CAMERA, 13.0, c.good);
                    f.gap(7.0);
                }
                f.icon(net_glyph(st), 15.0, if st.net.online { c.text } else { c.dim });
                f.gap(8.0);
                f.icon(volume_glyph(st), 15.0, if st.sound.muted { c.dim } else { c.text });
                if let Some(b) = &st.battery {
                    f.gap(8.0);
                    f.icon(battery_glyph(b), 17.0, if b.percent <= 10 && !b.plugged { c.bad } else { c.text });
                    f.gap(3.0);
                    f.sized(&format!("{}%", b.percent), "88%", 12.5, 400, c.dim);
                }
            });
            let now = smooth_core::i18n::long_date(day) + ", " + &st.clock(minutes(st.now));
            chunk(f, tr("Home"), now, Act::Toggle(What::Home), &mut |f| {
                f.text(&format!("{} {}", weekday_short(day.weekday()), day.d), 13.0, 400, c.dim);
                f.gap(7.0);
                f.sized(&st.clock(minutes(st.now)), &st.clock(20 * 60), 13.5, 600, c.text);
            });
            f.gap(6.0);
            return;
        }
        _ => {}
    }
    f.gap(10.0);
    match i {
        Island::Memory => {
            let s = &st.stats;
            let v = if s.mem_total > 0 { s.mem_used as f32 / s.mem_total as f32 } else { 0.0 };
            gauge(f, v, g::MEMORY);
            f.gap(8.0);
            f.sized(&percent(v), "88%", 13.0, 600, c.text);
            f.gap(6.0);
            f.sized(&bytes(s.mem_used), &bytes(s.mem_total), 12.5, 400, c.dim);
        }
        Island::Cpu => {
            let v = st.stats.cpu;
            f.icon(g::CPU, 15.0, c.dim);
            f.gap(7.0);
            f.sized(&percent(v), "88%", 13.0, 600, c.text);
            f.gap(8.0);
            f.add(52.0, |ui, r| {
                let mut h: Vec<f32> = st.cpu.iter().copied().collect();
                while h.len() < 30 {
                    h.insert(0, 0.0);
                }
                ui.p.chart(rect(r.x, 11.0, r.w, r.h - 22.0), &h[h.len() - 30..], 1.6, load_color(&c, v), true);
            });
        }
        Island::Disk => {
            let d = st.stats.disks.first().cloned().unwrap_or_default();
            let v = if d.total > 0 { 1.0 - d.free as f32 / d.total as f32 } else { 0.0 };
            gauge(f, v, g::DISK);
            f.gap(8.0);
            f.text(&bytes(d.free), 13.0, 600, c.text);
            f.gap(5.0);
            f.text(tr("free"), 12.5, 400, c.dim);
        }
        Island::Network => {
            for (glyph, v) in [('↓', st.stats.down), ('↑', st.stats.up)] {
                f.text(&glyph.to_string(), 13.0, 600, c.accent);
                f.gap(4.0);
                f.sized(&speed(v), "88.8 MB/s", 12.5, 400, c.text);
                f.gap(if glyph == '↓' { 8.0 } else { 0.0 });
            }
        }
        Island::Ai => {
            let mut any = false;
            let cfg = &st.cfg.ai;
            let now = utc(st);
            let show_muse = st.cfg.modules.muse_pill && st.muse.online && !st.muse.game_mode;
            let plans: Vec<_> = on_bar(st).collect();
            // Compact padding for circular dual-ring AI icon medallions.
            if !plans.is_empty() && !show_muse && cfg.detail == Detail::Rings {
                f.x = 6.0;
                for (i, (p, main_w)) in plans.iter().take(4).enumerate() {
                    if i > 0 {
                        f.gap(6.0);
                    }
                    let (w5, ww) = plan_dual_windows(p, now);
                    let fallback = main_w.clone();
                    f.add(34.0, |ui, r| draw_ai_medallion(ui, r, p, w5.as_ref(), ww.as_ref(), &fallback));
                }
                f.gap(6.0);
                return;
            }
            if show_muse {
                let m = &st.muse;
                let dot = if m.generating { c.accent } else { c.good };
                f.add(8.0, |ui, r| ui.p.circle(r.cx(), r.cy(), 3.6, dot));
                f.gap(7.0);
                let label = if m.generating && m.tok_per_sec > 0.5 {
                    format!("{:.0} t/s", m.tok_per_sec)
                } else if m.generating {
                    "Muse…".into()
                } else {
                    "Muse".into()
                };
                f.text(&label, 12.5, 600, c.text);
                any = true;
            }
            for (p, w) in plans.iter().take(4) {
                let (w5, ww) = plan_dual_windows(p, now);
                f.gap(if any { 8.0 } else { 0.0 });
                any = true;
                f.add(34.0, |ui, r| draw_ai_medallion(ui, r, p, w5.as_ref(), ww.as_ref(), w));
                if cfg.detail != Detail::Rings {
                    let v = w.used / 100.0;
                    let shown = cfg.shown(v);
                    f.gap(6.0);
                    if cfg.detail == Detail::Names {
                        f.text(&p.name, 12.5, 400, c.dim);
                        f.gap(5.0);
                    }
                    f.sized(&percent(shown), "88%", 13.0, 600, c.text);
                }
            }
            if !any {
                f.icon(g::BOLT, 14.0, c.dim);
                f.gap(7.0);
                f.text(tr("AI limits"), 12.5, 400, c.dim);
            }
        }
        Island::Github => {
            let today = st.github.iter().find(|d| d.0 == day).map_or(0, |d| d.2);
            f.icon(g::CODE, 14.0, c.dim);
            f.gap(8.0);
            f.text(&today.to_string(), 13.0, 600, c.text);
            f.gap(5.0);
            f.text(tr("today"), 12.5, 400, c.dim);
            f.gap(9.0);
            for i in (0..7).rev() {
                let level = st.github.iter().find(|d| d.0 == day.add(-i)).map_or(0, |d| d.1);
                f.add(10.0, |ui, r| ui.p.fill(r.center(10.0, 10.0), 3.0, level_color(&c, level)));
                f.gap(if i > 0 { 3.0 } else { 0.0 });
            }
        }
        Island::ScreenTime => {
            for (id, _) in st.screen.top(day, 3) {
                f.add(20.0, |ui, r| ui.picture(&IconRef::App(id), r.center(20.0, 20.0)));
                f.gap(3.0);
            }
            f.gap(5.0);
            f.text(&span(st.screen.total(day)), 13.0, 600, c.text);
        }
        Island::Wallpaper => {
            f.x = 5.0;
            f.add(74.0, |ui, r| {
                let r = r.inset(0.0, 5.0);
                match &st.wallpaper {
                    Some(b) => ui.p.image(b, r, r.h / 2.0, 1.0),
                    None => ui.p.fill(r, r.h / 2.0, c.track),
                }
            });
            f.gap(5.0);
            return;
        }
        _ => {}
    }
    f.gap(14.0);
}

/// Seconds since 1970 in UTC; the state keeps local time.
pub fn utc(_: &State) -> i64 {
    smooth_platform::util::now()
}

/// Extract the primary 5-hour/session window and Weekly window for a dual-ring AI medallion.
fn plan_dual_windows(p: &smooth_core::usage::Plan, now: i64) -> (Option<smooth_core::usage::Window>, Option<smooth_core::usage::Window>) {
    let whole: Vec<_> = p.windows.iter().filter(|w| w.label.is_empty()).collect();
    let pool: Vec<_> = if whole.is_empty() { p.windows.iter().collect() } else { whole };
    let w5 = pool.iter().find(|w| w.length > 0 && w.length <= 86_400).map(|w| w.current(now));
    let ww = pool.iter().find(|w| w.length > 86_400).map(|w| w.current(now));
    (w5, ww)
}

/// Match an AI plan (`claude`, `antigravity`, `codex`) to its installed desktop app icon id, if present.
fn ai_app_icon_id(st: &State, p: &smooth_core::usage::Plan) -> Option<String> {
    let id = p.id.to_ascii_lowercase();
    let maker = p.maker.to_ascii_lowercase();
    let find = |pred: &dyn Fn(&smooth_platform::apps::App) -> bool| st.apps.iter().find(|a| pred(a)).map(|a| a.id.clone());
    if id.contains("claude") || maker.contains("claude") {
        find(&|a| a.name.eq_ignore_ascii_case("claude") || a.id.to_ascii_lowercase().contains("claude"))
    } else if id.contains("antigravity") || maker.contains("antigravity") {
        find(&|a| a.name.eq_ignore_ascii_case("antigravity") || a.id.to_ascii_lowercase().contains("antigravity"))
    } else if id.contains("codex") || maker.contains("codex") || maker.contains("openai") {
        find(&|a| a.id.to_ascii_lowercase().contains("codex") || a.name.eq_ignore_ascii_case("codex") || a.name.eq_ignore_ascii_case("chatgpt"))
    } else {
        find(&|a| a.name.eq_ignore_ascii_case(&p.name))
    }
}

/// Brand-tinted ring colors for outer (5-hour) and inner (weekly) rings, shifting to warn/bad when running low.
fn ai_ring_color(c: &Palette, id: &str, used_frac: f32, outer: bool) -> Color {
    if used_frac > 0.92 {
        return c.bad;
    }
    if used_frac > 0.80 {
        return c.warn;
    }
    let id = id.to_ascii_lowercase();
    if id.contains("claude") {
        if outer { smooth_core::color::rgb(0xe07b53) } else { smooth_core::color::rgb(0xf5b882) }
    } else if id.contains("antigravity") {
        if outer { smooth_core::color::rgb(0x60a5fa) } else { smooth_core::color::rgb(0xa78bfa) }
    } else if id.contains("codex") {
        if outer { smooth_core::color::rgb(0x34d399) } else { smooth_core::color::rgb(0x94a3b8) }
    } else if outer {
        c.accent
    } else {
        c.dim
    }
}

/// Match an AI Chat provider (`Antigravity`, `Claude`, `Codex`) to its installed Start menu app id.
pub fn provider_app_id(st: &State, provider: smooth_platform::ai_chat::AiProvider) -> Option<String> {
    use smooth_platform::ai_chat::AiProvider;
    let find = |pred: &dyn Fn(&smooth_platform::apps::App) -> bool| st.apps.iter().find(|a| pred(a)).map(|a| a.id.clone());
    match provider {
        AiProvider::Antigravity => find(&|a| a.name.eq_ignore_ascii_case("antigravity") || a.id.to_ascii_lowercase().contains("antigravity")),
        AiProvider::Claude => find(&|a| a.name.eq_ignore_ascii_case("claude") || a.id.to_ascii_lowercase().contains("claude")),
        AiProvider::Codex => find(&|a| a.id.to_ascii_lowercase().contains("codex") || a.name.eq_ignore_ascii_case("codex") || a.name.eq_ignore_ascii_case("chatgpt")),
    }
}

/// Brand accent color for each AI Chat provider.
pub fn provider_color(provider: smooth_platform::ai_chat::AiProvider) -> Color {
    use smooth_platform::ai_chat::AiProvider;
    match provider {
        AiProvider::Antigravity => smooth_core::color::rgb(0x60a5fa),
        AiProvider::Claude => smooth_core::color::rgb(0xe07b53),
        AiProvider::Codex => smooth_core::color::rgb(0x34d399),
    }
}

/// Draw crisp vector fallback brand emblem for an AI Chat provider.
pub fn draw_provider_mark(ui: &mut Ui, cx: f32, cy: f32, provider: smooth_platform::ai_chat::AiProvider) {
    use smooth_platform::ai_chat::AiProvider;
    match provider {
        AiProvider::Claude => {
            let col = smooth_core::color::rgb(0xe07b53);
            let r = 5.4;
            for k in 0..4 {
                let a = (k as f32) * std::f32::consts::FRAC_PI_4;
                let (s, cs) = a.sin_cos();
                ui.p.line((cx - r * cs, cy - r * s), (cx + r * cs, cy + r * s), 1.45, col);
            }
            ui.p.circle(cx, cy, 1.8, col);
        }
        AiProvider::Antigravity => {
            let col = smooth_core::color::rgb(0x60a5fa);
            ui.p.line((cx - 4.4, cy + 4.4), (cx, cy - 4.8), 1.7, col);
            ui.p.line((cx, cy - 4.8), (cx + 4.4, cy + 4.4), 1.7, col);
            ui.p.line((cx - 2.3, cy + 1.2), (cx + 2.3, cy + 1.2), 1.4, smooth_core::color::rgb(0xa78bfa));
        }
        AiProvider::Codex => {
            let col = smooth_core::color::rgb(0x34d399);
            let r = 4.8;
            for k in 0..3 {
                let a = (k as f32) * std::f32::consts::FRAC_PI_3;
                let (s, cs) = a.sin_cos();
                ui.p.line((cx - r * cs, cy - r * s), (cx + r * cs, cy + r * s), 1.45, col);
            }
            ui.p.circle(cx, cy, 2.0, ui.c.solid);
            ui.p.ring(cx, cy, 2.2, 1.2, 1.0, col, col);
        }
    }
}

/// Optional bar pill with 1-click chat buttons for Antigravity (AGY), Claude Code, and Codex.
fn ai_chat_pill(f: &mut Flow, st: &State) {
    f.gap(6.0);
    for (idx, provider) in st.chat_agents().into_iter().enumerate() {
        if idx > 0 {
            f.gap(4.0);
        }
        f.add(30.0, |ui, r| {
            let btn = r.center(28.0, 28.0);
            let col = provider_color(provider);
            ui.p.circle(btn.cx(), btn.cy(), 13.0, col.alpha(0.14));
            ui.p.ring(btn.cx(), btn.cy(), 13.0, 1.3, 1.0, col.alpha(0.45), col.alpha(0.45));
            if let Some(app_id) = provider_app_id(st, provider) {
                if let Some(bmp) = ui.st.icon(&app_id) {
                    ui.p.image(&bmp, btn.center(17.0, 17.0), 8.5, 1.0);
                } else {
                    draw_provider_mark(ui, btn.cx(), btn.cy(), provider);
                }
            } else {
                draw_provider_mark(ui, btn.cx(), btn.cy(), provider);
            }
            let s = ui.spot(btn, &format!("Chat with {}", provider.name()), 14.0, Act::AiChatPick(provider));
            s.alt = Act::Open(What::Menu(Menu::Bar));
            s.tip = Some(format!("Chat with {} · Middle-click instant CLI", provider.name()));
        });
    }
    f.gap(6.0);
}

/// Draw crisp vector fallback brand emblem inside the center of a dual-ring AI medallion.
fn draw_ai_fallback_mark(ui: &mut Ui, cx: f32, cy: f32, p: &smooth_core::usage::Plan) {
    let id = p.id.to_ascii_lowercase();
    if id.contains("claude") {
        let col = smooth_core::color::rgb(0xe07b53);
        let r = 5.4;
        for k in 0..4 {
            let a = (k as f32) * std::f32::consts::FRAC_PI_4;
            let (s, cs) = a.sin_cos();
            ui.p.line((cx - r * cs, cy - r * s), (cx + r * cs, cy + r * s), 1.45, col);
        }
        ui.p.circle(cx, cy, 1.8, col);
    } else if id.contains("antigravity") {
        let col = smooth_core::color::rgb(0x60a5fa);
        ui.p.line((cx - 4.4, cy + 4.4), (cx, cy - 4.8), 1.7, col);
        ui.p.line((cx, cy - 4.8), (cx + 4.4, cy + 4.4), 1.7, col);
        ui.p.line((cx - 2.3, cy + 1.2), (cx + 2.3, cy + 1.2), 1.4, smooth_core::color::rgb(0xa78bfa));
    } else if id.contains("codex") {
        let col = smooth_core::color::rgb(0x34d399);
        let r = 4.8;
        for k in 0..3 {
            let a = (k as f32) * std::f32::consts::FRAC_PI_3;
            let (s, cs) = a.sin_cos();
            ui.p.line((cx - r * cs, cy - r * s), (cx + r * cs, cy + r * s), 1.45, col);
        }
        ui.p.circle(cx, cy, 2.0, ui.c.solid);
        ui.p.ring(cx, cy, 2.2, 1.2, 1.0, col, col);
    } else {
        let ch: String = p.name.chars().next().unwrap_or('A').to_uppercase().collect();
        ui.center(&ch, rect(cx - 7.0, cy - 7.0, 14.0, 14.0), 10.5, 700, ui.c.text);
    }
}

/// Dual-ring AI medallion: outer ring = 5-hour session, inner ring = weekly, AI app logo centered inside.
fn draw_ai_medallion(
    ui: &mut Ui,
    r: Rect,
    p: &smooth_core::usage::Plan,
    w5: Option<&smooth_core::usage::Window>,
    ww: Option<&smooth_core::usage::Window>,
    fallback: &smooth_core::usage::Window,
) {
    let c = ui.c;
    let cfg = &ui.st.cfg.ai;
    let (cx, cy) = (r.cx(), r.cy());
    match (w5, ww) {
        (Some(a), Some(b)) => {
            let u5 = a.used / 100.0;
            let uw = b.used / 100.0;
            ui.p.ring(cx, cy, 15.2, 2.2, cfg.shown(u5), ai_ring_color(&c, &p.id, u5, true), load_track(&c, u5));
            ui.p.ring(cx, cy, 11.7, 2.2, cfg.shown(uw), ai_ring_color(&c, &p.id, uw, false), load_track(&c, uw));
        }
        (Some(one), None) | (None, Some(one)) => {
            let u = one.used / 100.0;
            ui.p.ring(cx, cy, 14.2, 2.5, cfg.shown(u), ai_ring_color(&c, &p.id, u, true), load_track(&c, u));
        }
        (None, None) => {
            let u = fallback.used / 100.0;
            ui.p.ring(cx, cy, 14.2, 2.5, cfg.shown(u), ai_ring_color(&c, &p.id, u, true), load_track(&c, u));
        }
    }
    if let Some(app_id) = ai_app_icon_id(ui.st, p) {
        if let Some(bmp) = ui.st.icon(&app_id) {
            ui.p.image(&bmp, r.center(14.0, 14.0), 7.0, 1.0);
            return;
        }
    }
    draw_ai_fallback_mark(ui, cx, cy, p);
}
pub fn level_color(c: &Palette, level: u8) -> Color {
    match level {
        0 => c.track,
        n => c.accent.alpha([0.35, 0.55, 0.78, 1.0][(n as usize - 1).min(3)]),
    }
}

fn media_pill(f: &mut Flow, st: &State) {
    use smooth_platform::media::Cmd;
    let c = f.c;
    let tint = music_color(st);
    f.gap(6.0);
    if let Some(t) = &st.track {
        let from = f.x;
        f.add(26.0, |ui, r| {
            let r = r.center(26.0, 26.0);
            match &st.cover {
                Some(k) => ui.p.image(&k.1, r, 8.0, 1.0),
                None => ui.picture(&IconRef::App(t.app.clone()), r),
            }
        });
        f.gap(8.0);
        let live_lyric = if st.cfg.modules.live_lyrics && t.playing {
            st.lyrics.as_ref().and_then(|l| l.current(t.now()))
        } else {
            None
        };
        let sub_text = live_lyric.map(|l| format!("♪ {l}"));
        let sub_ref = sub_text.as_deref().unwrap_or(&t.artist);
        let max_w = if live_lyric.is_some() { 184.0 } else { 132.0 };
        let tw = f.sh.measure(&t.title, 12.5, 600, None).0.max(f.sh.measure(sub_ref, 10.5, 400, None).0).ceil() + 2.0;
        let shown = tw.clamp(48.0, max_w);
        f.add(shown, |ui, r| {
            if sub_ref.is_empty() {
                ui.text(&t.title, r, 12.5, 600, c.text);
            } else {
                let sub_col = if live_lyric.is_some() { tint.mix(c.text, 0.35) } else { c.dim };
                ui.text(&t.title, rect(r.x, 4.0, r.w, 17.0), 12.5, 600, c.text);
                ui.text(sub_ref, rect(r.x, 20.0, r.w, 15.0), 10.5, if live_lyric.is_some() { 500 } else { 400 }, sub_col);
            }
        });
        let info_r = rect(from, 3.0, f.x - from, f.h - 6.0);
        if let Some(ui) = &mut f.ui {
            let label = if t.artist.is_empty() { t.title.clone() } else { format!("{} – {}", t.title, t.artist) };
            let s = ui.spot(info_r, &label, 12.0, Act::MediaApp);
            s.alt = Act::Open(What::Menu(Menu::Bar));
            s.tip = Some(label);
        }
        f.gap(6.0);
        f.add(28.0, |ui, r| {
            let btn = r.center(26.0, 26.0);
            let s = ui.icon_button(btn, g::PREV, tr("Previous"), Act::Media(Cmd::Prev));
            s.alt = Act::Open(What::Menu(Menu::Bar));
        });
        f.gap(2.0);
        f.add(30.0, |ui, r| {
            let btn = r.center(28.0, 28.0);
            ui.p.circle(btn.cx(), btn.cy(), 13.5, if t.playing { tint.alpha(0.24) } else { c.track });
            ui.p.icon(if t.playing { g::PAUSE } else { g::PLAY }, btn, 13.0, if t.playing { c.text } else { c.dim });
            let s = ui.spot(btn, if t.playing { tr("Pause") } else { tr("Play") }, 14.0, Act::Media(Cmd::Toggle));
            s.alt = Act::Open(What::Menu(Menu::Bar));
        });
        f.gap(2.0);
        f.add(28.0, |ui, r| {
            let btn = r.center(26.0, 26.0);
            let s = ui.icon_button(btn, g::NEXT, tr("Next"), Act::Media(Cmd::Next));
            s.alt = Act::Open(What::Menu(Menu::Bar));
        });
        if t.sources > 1 {
            f.gap(2.0);
            f.add(26.0, |ui, r| {
                let btn = r.center(24.0, 24.0);
                let s = ui.icon_button(btn, g::CAST, tr("Another player"), Act::Media(Cmd::Other));
                s.alt = Act::Open(What::Menu(Menu::Bar));
            });
        }
        if t.playing {
            f.gap(6.0);
            f.add(22.0, |ui, r| ui.out.wave = Some((r.center(22.0, 16.0), tint)));
        }
    } else {
        f.add(28.0, |ui, r| {
            let s = ui.icon_button(r.center(26.0, 26.0), g::PREV, tr("Previous"), Act::Media(Cmd::Prev));
            s.alt = Act::Open(What::Menu(Menu::Bar));
        });
        f.gap(2.0);
        f.add(30.0, |ui, r| {
            let btn = r.center(28.0, 28.0);
            ui.p.circle(btn.cx(), btn.cy(), 13.5, c.track);
            ui.p.icon(g::PLAY, btn, 13.0, c.dim);
            let s = ui.spot(btn, tr("Play"), 14.0, Act::Media(Cmd::Toggle));
            s.alt = Act::Open(What::Menu(Menu::Bar));
        });
        f.gap(2.0);
        f.add(28.0, |ui, r| {
            let s = ui.icon_button(r.center(26.0, 26.0), g::NEXT, tr("Next"), Act::Media(Cmd::Next));
            s.alt = Act::Open(What::Menu(Menu::Bar));
        });
    }
    f.gap(6.0);
}

fn apps(f: &mut Flow, st: &State, ctx: Ctx) {
    let c = f.c;
    // An icon that grows under the pointer needs no light behind it.
    let glow = (!st.cfg.bar.magnify).then_some(11.0);
    f.gap(5.0);
    f.add(SLOT, |ui, r| {
        let a = r.center(36.0, 32.0);
        ui.out.sprites.push(Sprite { key: START.into(), r: a.center(ICON, ICON), draw: Drawn::Mark, magnify: true });
        let s = ui.spot(a, tr("Start"), 11.0, Act::Toggle(What::Start));
        s.alt = Act::Open(What::Menu(Menu::Power));
        s.pic = Some(START.into());
        s.glow = glow;
    });
    let n = st.tasks.len().min(ctx.apps);
    for t in &st.tasks[..n] {
        f.add(SLOT, |ui, r| {
            let name = st.app_name(&t.id);
            let on = t.windows.contains(&st.active);
            let alert = st.alert(t);
            let open = if t.windows.is_empty() { String::new() } else { format!(", {}", plural(t.windows.len() as u64, "window", "windows", ["okno", "okna", "okien"])) };
            let s = ui.spot(r.center(38.0, 34.0), &format!("{name}{open}"), 11.0, Act::App(t.id.clone()));
            s.alt = Act::Open(What::Menu(Menu::App(t.id.clone())));
            s.tip = Some(name.clone());
            s.drag = Some(t.id.clone());
            s.pic = s.drag.clone();
            s.glow = glow;
            let icon = rect(r.cx() - ICON / 2.0, r.cy() - ICON / 2.0 - 1.0, ICON, ICON);
            let key = st.cfg.bar.icons.get(&t.id).unwrap_or(&t.id);
            let draw = match ui.st.icon(key) {
                Some(b) => Drawn::Icon(b, 1.0),
                None => Drawn::Letter(name),
            };
            ui.out.sprites.push(Sprite { key: t.id.clone(), r: icon, draw, magnify: true });
            if !t.windows.is_empty() {
                let w = if on {
                    16.0
                } else if t.windows.len() > 1 {
                    9.0
                } else {
                    4.0
                };
                let col = if alert {
                    c.warn
                } else if on {
                    c.accent
                } else {
                    c.faint
                };
                ui.out.sprites.push(Sprite { key: format!("dot:{}", t.id), r: rect(r.cx() - w / 2.0, r.bottom() - 6.0, w, 3.4), draw: Drawn::Dot(col), magnify: false });
            }
        });
    }
    if n < st.tasks.len() {
        f.add(SLOT, |ui, r| {
            let alert = st.tasks[n..].iter().any(|t| st.alert(t));
            ui.p.icon(g::MORE, r, 16.0, if alert { c.warn } else { c.dim });
            ui.spot(r.center(36.0, 32.0), tr("More apps"), 11.0, Act::Toggle(What::Widget(Island::Apps)));
        });
    }
    f.gap(5.0);
}

/// What an agent is up to.
pub fn doing(p: Phase) -> &'static str {
    match p {
        Phase::Question => tr("Waiting for your answer"),
        Phase::Approval => tr("Waiting for your permission"),
        Phase::Failed => tr("Stopped by an error"),
        Phase::Done => tr("Finished"),
        Phase::Working | Phase::Idle => tr("At work"),
    }
}
pub fn greeting(st: &State) -> String {
    let hello = match minutes(st.now) / 60 {
        5..=11 => tr("Good morning"),
        12..=17 => tr("Good afternoon"),
        18..=22 => tr("Good evening"),
        _ => tr("Good night"),
    };
    let name = if st.cfg.general.name.is_empty() { st.user.split(' ').next().unwrap_or("") } else { &st.cfg.general.name };
    if name.is_empty() {
        hello.into()
    } else {
        format!("{hello}, {name}")
    }
}
/// The colour of the album cover, if that is wanted and there is one.
pub fn music_color(st: &State) -> Color {
    st.cover.as_ref().and_then(|c| c.2).filter(|_| st.cfg.look.album_colour).unwrap_or(st.pal.accent)
}

/// Where the picture or download icon sits in the pill.
pub fn shot_place(st: &State) -> Option<Rect> {
    let item = st.stash.get(st.shot?.id)?;
    let w = match item.picture {
        Some(p) => (SHOT_H * p.w as f32 / p.h.max(1) as f32).clamp(SHOT_H, 64.0).round(),
        None => SHOT_H,
    };
    Some(rect(SHOT_GAP, (PILL_H - SHOT_H) / 2.0, w, SHOT_H))
}

fn pill(f: &mut Flow, st: &State) {
    let c = f.c;
    match st.pill() {
        Pill::Recording => {
            let Some(rec) = &st.recording else { return };
            let paused = rec.is_paused();
            let secs = rec.elapsed_secs();
            let clock = format!("{:02}:{:02}", secs / 60, secs % 60);
            f.gap(12.0);
            f.add(10.0, |ui, r| {
                ui.p.circle(r.cx(), r.cy(), 4.5, if paused { c.warn } else { c.bad });
            });
            f.gap(8.0);
            f.sized(&clock, "88:88", 14.5, 600, c.text);
            f.gap(6.0);
            f.text(if paused { "Paused" } else { rec.format }, 12.0, 600, if paused { c.warn } else { c.dim });
            f.gap(8.0);
            f.add(30.0, |ui, r| {
                let b = r.center(28.0, 28.0);
                ui.icon_button(b, if paused { g::PLAY } else { g::PAUSE }, if paused { "Resume" } else { "Pause" }, Act::RecordPause);
            });
            f.gap(2.0);
            f.add(30.0, |ui, r| {
                let b = r.center(28.0, 28.0);
                ui.p.circle(b.cx(), b.cy(), 13.0, c.bad.alpha(0.22));
                ui.p.icon(g::STOP, b, 12.0, c.bad);
                ui.spot(b, "Stop recording", 13.0, Act::RecordStop);
            });
            f.gap(8.0);
        }
        Pill::Idle => {
            f.gap(18.0);
            f.add(8.0, |ui, r| ui.p.circle(r.cx(), r.cy(), 3.5, c.accent));
            f.gap(9.0);
            f.text(&greeting(st), 13.5, 600, c.text);
            f.gap(20.0);
        }
        Pill::Agents => {
            let list = st.busy_agents();
            let Some(a) = list.first() else { return };
            let waits = a.phase.waits();
            f.gap(11.0);
            f.add(26.0, |ui, r| match st.t3() {
                Some(a) => ui.picture(&IconRef::App(a.id.clone()), r.center(26.0, 26.0)),
                None => ui.p.icon(g::CODE, r, 16.0, c.dim),
            });
            f.gap(10.0);
            let n = list.len() as u64;
            let title = match n {
                1 => a.title.clone(),
                _ if waits => plural(n, "agent waits for you", "agents wait for you", ["agent czeka na Ciebie", "agenci czekają na Ciebie", "agentów czeka na Ciebie"]),
                _ => plural(n, "agent at work", "agents at work", ["agent pracuje", "agenci pracują", "agentów pracuje"]),
            };
            let w = f.sh.measure(&title, 13.0, 600, None).0.ceil() + 2.0;
            f.add(w.clamp(60.0, 230.0), |ui, r| {
                if n > 1 {
                    return ui.text(&title, r, 13.0, 600, if waits { c.warn } else { c.text });
                }
                ui.text(&title, rect(r.x, 6.0, r.w, 18.0), 13.0, 600, c.text);
                ui.text(doing(a.phase), rect(r.x, 23.0, r.w, 16.0), 11.5, 400, if waits { c.warn } else { c.dim });
            });
            f.gap(18.0);
        }
        Pill::Muse => {
            let m = &st.muse;
            f.gap(14.0);
            f.add(10.0, |ui, r| ui.p.circle(r.cx(), r.cy(), 4.2, c.accent));
            f.gap(10.0);
            let title = m.short_label();
            let sub = if !m.backend.is_empty() {
                if !m.mode.is_empty() {
                    format!("{} · {}", m.backend, m.mode)
                } else {
                    m.backend.clone()
                }
            } else {
                "Local LLM :11437".into()
            };
            let w = f.sh.measure(&title, 13.0, 600, None).0.max(f.sh.measure(&sub, 11.5, 400, None).0).ceil() + 2.0;
            f.add(w.clamp(90.0, 210.0), |ui, r| {
                ui.text(&title, rect(r.x, 6.0, r.w, 18.0), 13.0, 600, c.text);
                ui.text(&sub, rect(r.x, 23.0, r.w, 16.0), 11.5, 400, c.dim);
            });
            f.gap(16.0);
        }
        Pill::Media => {
            let Some(t) = &st.track else { return };
            f.gap(8.0);
            f.add(30.0, |ui, r| {
                let r = r.center(30.0, 30.0);
                match &st.cover {
                    Some(k) => ui.p.image(&k.1, r, 9.0, 1.0),
                    None => ui.picture(&IconRef::App(t.app.clone()), r),
                }
            });
            f.gap(10.0);
            let w = f.sh.measure(&t.title, 13.0, 600, None).0.max(f.sh.measure(&t.artist, 11.5, 400, None).0).ceil() + 2.0;
            let shown = w.clamp(60.0, 210.0);
            f.add(shown, |ui, r| {
                let full = ui.p.measure(&t.title, 13.0, 600);
                let (title, artist) = if t.artist.is_empty() { (r, None) } else { (rect(r.x, 6.0, r.w, 18.0), Some(rect(r.x, 23.0, r.w, 16.0))) };
                let style = Ui::style(13.0, 600, c.text, Align::Left);
                if full > r.w && st.cfg.look.marquee && st.look.animations {
                    ui.out.marquee = Some((title, t.title.clone(), style));
                } else {
                    ui.p.text(&t.title, title, style);
                }
                if let Some(a) = artist {
                    ui.text(&t.artist, a, 11.5, 400, c.dim);
                }
            });
            f.gap(14.0);
            f.add(26.0, |ui, r| ui.out.wave = Some((r.center(26.0, 20.0), music_color(st))));
            f.gap(16.0);
        }
        Pill::Timer => {
            let Some(t) = &st.timer else { return };
            let left = t.left().as_secs_f32();
            f.gap(10.0);
            f.add(28.0, |ui, r| {
                ui.p.ring(r.cx(), r.cy(), 12.0, 3.0, left / t.total.max(1) as f32, c.accent, c.track);
                ui.p.icon(if t.focus { g::FOCUS } else { g::TIMER }, r, 11.0, c.dim);
            });
            f.gap(10.0);
            f.sized(&countdown(left.ceil() as i64), &countdown(t.total), 15.0, 600, c.text);
            f.gap(8.0);
            f.text(
                if t.paused.is_some() {
                    tr("Paused")
                } else if t.focus {
                    tr("Focus")
                } else {
                    tr("Timer")
                },
                12.5,
                400,
                c.dim,
            );
            f.gap(10.0);
            f.add(30.0, |ui, r| {
                let r = r.center(30.0, 30.0);
                let (gl, l) = if t.paused.is_some() { (g::PLAY, tr("Resume")) } else { (g::PAUSE, tr("Pause")) };
                ui.icon_button(r, gl, l, Act::TimerPause);
            });
            f.gap(8.0);
        }
        Pill::Toast => {
            let Some(Toast { note: n, .. }) = &st.toast else { return };
            f.gap(16.0);
            f.add(32.0, |ui, r| match smooth_core::color::Color::parse(&n.body) {
                _ if !n.aumid.is_empty() || n.face.is_some() => ui.sender(n, r.center(34.0, 34.0)),
                Some(picked) => ui.p.fill(r.center(30.0, 30.0), 9.0, picked),
                None if n.app == smooth_core::APP => super::welcome::mark(ui, r.center(26.0, 26.0)),
                None => ui.p.icon(g::BELL, r, 20.0, c.dim),
            });
            f.gap(13.0);
            let body = n.body.replace('\n', " · ");
            let w = f.sh.measure(&n.title, 13.5, 600, None).0.max(f.sh.measure(&body, 12.5, 400, None).0).clamp(150.0, 330.0).ceil() + 2.0;
            f.add(w, |ui, r| {
                ui.text(if n.title.is_empty() { &n.app } else { &n.title }, rect(r.x, 11.0, r.w, 20.0), 13.5, 600, c.text);
                ui.text(if body.is_empty() { &n.app } else { &body }, rect(r.x, 31.0, r.w, 18.0), 12.5, 400, c.dim);
            });
            f.gap(8.0);
            f.add(30.0, |ui, r| {
                ui.icon_button(r.center(28.0, 28.0), g::CLOSE, tr("Dismiss"), Act::NoteDismiss(n.id));
            });
            f.gap(12.0);
        }
        Pill::Shot => {
            let Some((shot, item, place)) = st.shot.and_then(|s| Some((s, st.stash.get(s.id)?, shot_place(st)?))) else { return };
            f.gap(SHOT_GAP);
            f.add(place.w, |ui, r| {
                let r = r.center(place.w, place.h);
                if shot.is_download {
                    ui.p.fill(r, SHOT_ROUND, c.track);
                    if let smooth_core::stash::StashKind::Files(files) = &item.kind {
                        if let Some(first) = files.first() {
                            ui.picture(&IconRef::File(first.clone()), r.center(24.0, 24.0));
                        } else {
                            ui.p.icon(g::DOWNLOAD, r, 16.0, c.accent);
                        }
                    } else {
                        ui.p.icon(g::DOWNLOAD, r, 16.0, c.accent);
                    }
                } else {
                    match item.face().and_then(|p| st.icon(&format!("{}{p}", crate::icons::BIG))) {
                        Some(b) if !shot.away => {
                            ui.p.image(&b, r, SHOT_ROUND, 1.0);
                            ui.p.stroke(r, SHOT_ROUND, 1.0, c.line);
                        }
                        // Its place, until it is there.
                        _ => ui.p.fill(r, SHOT_ROUND, c.track),
                    }
                }
            });
            f.gap(11.0);
            let (title, sub): (String, &str) = if shot.is_download {
                (super::clips::title(item), "Downloaded · Drag anywhere")
            } else {
                (tr("Screenshot").into(), tr("Drag it anywhere"))
            };
            let w = f.sh.measure(&title, 13.0, 600, None).0.max(f.sh.measure(sub, 11.5, 400, None).0).clamp(90.0, 210.0).ceil() + 2.0;
            f.add(w, |ui, r| {
                ui.text(&title, rect(r.x, 6.0, r.w, 18.0), 13.0, 600, c.text);
                ui.text(sub, rect(r.x, 23.0, r.w, 16.0), 11.5, 400, c.dim);
            });
            f.gap(20.0);
        }
        Pill::Code => {
            let Some(k) = &st.code else { return };
            f.gap(18.0);
            f.icon(g::KEY, 14.0, c.dim);
            f.gap(9.0);
            f.text(&spaced(&k.digits), 16.0, 600, c.text);
            f.gap(10.0);
            f.icon(if k.copied { g::CHECK } else { g::COPY }, 14.0, if k.copied { c.good } else { c.dim });
            f.gap(18.0);
        }
        Pill::Volume => {
            let v = if st.sound.muted { 0.0 } else { st.sound.volume };
            f.gap(16.0);
            f.icon(volume_glyph(st), 16.0, c.text);
            f.gap(12.0);
            f.add(130.0, |ui, r| {
                let b = rect(r.x, r.cy() - 3.0, r.w, 6.0);
                ui.p.fill(b, 3.0, c.track);
                ui.p.fill(rect(b.x, b.y, (b.w * v).max(if v > 0.0 { 6.0 } else { 0.0 }), b.h), 3.0, c.accent);
            });
            f.gap(12.0);
            f.sized(&percent(v), "100%", 13.0, 600, c.text);
            f.gap(16.0);
        }
        Pill::Next(i) => {
            let e = &st.events[i];
            let min = (e.start - st.now + 59) / 60;
            f.gap(16.0);
            f.icon(g::CALENDAR, 15.0, c.accent);
            f.gap(10.0);
            let w = f.sh.measure(&e.title, 13.0, 600, None).0.min(210.0).ceil() + 1.0;
            f.add(w, |ui, r| ui.text(&e.title, r, 13.0, 600, c.text));
            f.gap(8.0);
            f.text(&if min > 0 { format!("{} {min} min", tr("in")) } else { tr("now").to_string() }, 12.5, 400, c.dim);
            f.gap(18.0);
        }
    }
}

/// `482913` → `482 913`.
pub fn spaced(d: &str) -> String {
    let n = d.chars().count();
    if n < 5 || d.contains(['-', ' ']) {
        return d.into();
    }
    d.chars().take(n / 2).chain([' ']).chain(d.chars().skip(n / 2)).collect()
}

/// A one-time code from a notification.
pub fn code(ui: &mut Ui) {
    let Some(k) = &ui.st.code else { return };
    let c = ui.c;
    let mut a = ui.p.area().inset(22.0, 20.0);
    let mut head = a.cut_top(22.0);
    ui.icon_button(head.cut_right(24.0), g::CLOSE, tr("Close"), Act::Close);
    ui.p.icon(g::KEY, head.cut_left(18.0), 14.0, c.dim);
    head.cut_left(8.0);
    ui.text(&format!("{} {}", tr("Code from"), k.from), head, 13.0, 400, c.dim);
    a.cut_top(16.0);
    let row = a.cut_top(60.0);
    let n = k.digits.chars().count();
    let half = if n >= 5 { n / 2 } else { n };
    let (w, gap, mid) = (((row.w - 16.0) / n as f32 - 6.0).min(48.0), 6.0, 14.0);
    let total = n as f32 * w + (n as f32 - 1.0) * gap + if half < n { mid - gap } else { 0.0 };
    let mut x = row.cx() - total / 2.0;
    for (i, ch) in k.digits.chars().enumerate() {
        let r = rect(x, row.y, w, row.h);
        ui.p.fill(r, 13.0, if k.copied { c.good.alpha(0.22) } else { c.card });
        ui.center(&ch.to_string(), r, 28.0, 600, if k.copied { c.good } else { c.text });
        x += w + if i + 1 == half { mid } else { gap };
    }
    let b = a.cut_bottom(38.0);
    let (gl, l) = if k.copied { (g::CHECK, tr("Copied")) } else { (g::COPY, tr("Copy")) };
    ui.button(b, Some(gl), l, if k.copied { Kind::Normal } else { Kind::Primary }, Act::CopyCode);
}

#[cfg(test)]
mod tests {
    #[test]
    fn codes_are_split_in_half() {
        assert_eq!(super::spaced("482913"), "482 913");
        assert_eq!(super::spaced("1234"), "1234");
        assert_eq!(super::spaced("AB-12-CD"), "AB-12-CD");
    }
}
