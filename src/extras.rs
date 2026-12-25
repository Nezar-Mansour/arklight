//! The Raycast basics: calculator, open windows, system commands, snippets, web search.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmGetWindowAttribute, DwmSetWindowAttribute,
    },
    System::{Power::SetSuspendState, Shutdown::LockWorkStation, Threading::{AttachThreadInput, GetCurrentThreadId}},
    UI::{
        Shell::SHEmptyRecycleBinW,
        WindowsAndMessaging::{
            BringWindowToTop, EnumWindows, FindWindowW, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow,
            GetWindow, GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
            PostMessageW, SW_RESTORE, SetForegroundWindow, SetWindowLongW, ShowWindow, WM_KEYDOWN, WM_KEYUP,
            WS_EX_TOOLWINDOW, WS_SYSMENU,
        },
    },
};
use windows::core::{BOOL, PCWSTR};

/// `12*7.5` → `90`, `5 km in mi` → `3.1069 mi`, `100 usd to egp`. None unless the query is arithmetic or a conversion.
pub fn calc(query: &str) -> Option<String> {
    let q = query.trim();
    if let Some(conv) = unit_convert(q).or_else(|| currency_convert(q, &*RATES.read().ok()?)) {
        return Some(conv);
    }
    let has_op = q.chars().any(|c| "+-*/^%(".contains(c));
    if !has_op || !q.chars().any(|c| c.is_ascii_digit()) || q.starts_with('-') && q[1..].parse::<f64>().is_ok() {
        return None;
    }
    let v = fasteval::ez_eval(q, &mut fasteval::EmptyNamespace).ok()?;
    if !v.is_finite() {
        return None;
    }
    Some(format_num(v))
}

fn format_num(v: f64) -> String {
    // Round away float noise (0.1+0.2) and drop a trailing ".0".
    let s = if v.abs() >= 1e9 || (v != 0. && v.abs() < 1e-4) {
        format!("{v:.6}")
    } else {
        format!("{v:.4}")
    };
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// `(amount, from, to)` out of `5 km in mi`, `$1,000 to egp` or `usd to egp` (no amount).
fn parse_conversion(q: &str) -> Option<(Option<f64>, &str, &str)> {
    // " to " first and the last " in ", because "in" is also inches: `5 in to cm`, `5 in in cm`.
    let (lhs, to) = q.split_once(" to ").or_else(|| q.rsplit_once(" in "))?;
    let (amount, from) = parse_amount(lhs)?;
    let to = to.trim();
    (!to.is_empty()).then_some((amount, from, to))
}

/// `5 km` → `(5, "km")`, `$100` → `(100, "$")`, `usd` → `(None, "usd")`.
fn parse_amount(s: &str) -> Option<(Option<f64>, &str)> {
    let s = s.trim();
    let number = s.trim_start_matches(['$', '€', '£']);
    let symbol = &s[..s.len() - number.len()];
    let number = number.trim_start();
    let end = number.find(|c: char| !(c.is_ascii_digit() || ".,-".contains(c))).unwrap_or(number.len());
    let (digits, rest) = number.split_at(end);
    let unit = if rest.trim().is_empty() { symbol } else { rest.trim() };
    if unit.is_empty() {
        return None;
    }
    if digits.is_empty() {
        return Some((None, unit));
    }
    // Commas only as thousands separators: reading `1,5` as 15 would be wrong.
    if digits.split(',').skip(1).any(|g| g.split('.').next().unwrap_or("").len() != 3) {
        return None;
    }
    Some((Some(digits.replace(',', "").parse().ok()?), unit))
}

/// Convert `<num> <from> in|to <to>` between units of the same kind.
pub fn unit_convert(query: &str) -> Option<String> {
    let q = query.trim().to_lowercase();
    let (amount, from_unit, to_unit) = parse_conversion(&q)?;
    let val = amount?;

    // Temperature
    let temp = |u: &str| match u {
        "c" | "celsius" | "°c" => Some('c'),
        "f" | "fahrenheit" | "°f" => Some('f'),
        "k" | "kelvin" => Some('k'),
        _ => None,
    };
    if let (Some(f), Some(t)) = (temp(from_unit), temp(to_unit)) {
        let c = match f {
            'c' => val,
            'f' => (val - 32.) * 5. / 9.,
            'k' => val - 273.15,
            _ => unreachable!(),
        };
        let out = match t {
            'c' => c,
            'f' => c * 9. / 5. + 32.,
            'k' => c + 273.15,
            _ => unreachable!(),
        };
        let label = match t {
            'c' => "°C",
            'f' => "°F",
            'k' => "K",
            _ => unreachable!(),
        };
        return Some(format!("{} {label}", format_num(out)));
    }

    let (fc, ff, _) = linear(from_unit)?;
    let (tc, tf, label) = linear(to_unit)?;
    if fc != tc {
        return None;
    }
    let out = val * ff / tf;
    Some(format!("{} {label}", format_num(out)))
}

/// `(kind, factor to the kind's base unit, label)`
fn linear(u: &str) -> Option<(&'static str, f64, &'static str)> {
    match u {
        // Length (base: meter)
        "mm" => Some(("len", 0.001, "mm")),
        "cm" => Some(("len", 0.01, "cm")),
        "m" | "meter" | "meters" => Some(("len", 1., "m")),
        "km" | "kilometer" | "kilometers" => Some(("len", 1000., "km")),
        "in" | "inch" | "inches" => Some(("len", 0.0254, "in")),
        "ft" | "foot" | "feet" => Some(("len", 0.3048, "ft")),
        "yd" | "yard" | "yards" => Some(("len", 0.9144, "yd")),
        "mi" | "mile" | "miles" => Some(("len", 1609.344, "mi")),
        // Mass (base: gram)
        "mg" => Some(("mass", 0.001, "mg")),
        "g" | "gram" | "grams" => Some(("mass", 1., "g")),
        "kg" | "kilogram" | "kilograms" => Some(("mass", 1000., "kg")),
        "oz" | "ounce" | "ounces" => Some(("mass", 28.349_523_125, "oz")),
        "lb" | "lbs" | "pound" | "pounds" => Some(("mass", 453.592_37, "lb")),
        "t" | "ton" | "tons" | "tonne" | "tonnes" => Some(("mass", 1_000_000., "t")),
        "st" | "stone" => Some(("mass", 6350.293_18, "st")),
        // Data (base: byte)
        "b" | "byte" | "bytes" => Some(("data", 1., "B")),
        "kb" => Some(("data", 1_000., "KB")),
        "mb" => Some(("data", 1_000_000., "MB")),
        "gb" => Some(("data", 1_000_000_000., "GB")),
        "tb" => Some(("data", 1_000_000_000_000., "TB")),
        "kib" => Some(("data", 1024., "KiB")),
        "mib" => Some(("data", 1024. * 1024., "MiB")),
        "gib" => Some(("data", 1024. * 1024. * 1024., "GiB")),
        "tib" => Some(("data", 1024. * 1024. * 1024. * 1024., "TiB")),
        // Time (base: second)
        "ms" => Some(("time", 0.001, "ms")),
        "s" | "sec" | "secs" | "second" | "seconds" => Some(("time", 1., "s")),
        "min" | "mins" | "minute" | "minutes" => Some(("time", 60., "min")),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(("time", 3600., "h")),
        "d" | "day" | "days" => Some(("time", 86400., "d")),
        "w" | "wk" | "week" | "weeks" => Some(("time", 604_800., "weeks")),
        "month" | "months" => Some(("time", 31_557_600. / 12., "months")),
        "y" | "yr" | "yrs" | "year" | "years" => Some(("time", 31_557_600., "years")),
        // Data speed (base: byte per second)
        "kbps" => Some(("rate", 125., "Kbps")),
        "mbps" => Some(("rate", 125_000., "Mbps")),
        "gbps" => Some(("rate", 125_000_000., "Gbps")),
        "kb/s" => Some(("rate", 1_000., "KB/s")),
        "mb/s" => Some(("rate", 1_000_000., "MB/s")),
        "gb/s" => Some(("rate", 1_000_000_000., "GB/s")),
        // Volume (base: liter; US measures)
        "ml" | "milliliter" | "milliliters" => Some(("vol", 0.001, "ml")),
        "l" | "liter" | "liters" | "litre" | "litres" => Some(("vol", 1., "L")),
        "m3" | "m³" => Some(("vol", 1000., "m³")),
        "tsp" | "teaspoon" | "teaspoons" => Some(("vol", 0.004_928_921_593_75, "tsp")),
        "tbsp" | "tablespoon" | "tablespoons" => Some(("vol", 0.014_786_764_781_25, "tbsp")),
        "floz" | "fl oz" => Some(("vol", 0.029_573_529_562_5, "fl oz")),
        "cup" | "cups" => Some(("vol", 0.236_588_236_5, "cups")),
        "pt" | "pint" | "pints" => Some(("vol", 0.473_176_473, "pt")),
        "qt" | "quart" | "quarts" => Some(("vol", 0.946_352_946, "qt")),
        "gal" | "gallon" | "gallons" => Some(("vol", 3.785_411_784, "gal")),
        // Area (base: square meter)
        "cm2" | "cm²" | "sq cm" => Some(("area", 0.0001, "cm²")),
        "m2" | "m²" | "sqm" | "sq m" => Some(("area", 1., "m²")),
        "km2" | "km²" | "sq km" => Some(("area", 1e6, "km²")),
        "ft2" | "ft²" | "sqft" | "sq ft" => Some(("area", 0.092_903_04, "ft²")),
        "mi2" | "mi²" | "sq mi" => Some(("area", 2_589_988.110_336, "mi²")),
        "acre" | "acres" => Some(("area", 4046.856_422_4, "acres")),
        "ha" | "hectare" | "hectares" => Some(("area", 10_000., "ha")),
        "feddan" | "feddans" => Some(("area", 4200.833_333, "feddan")),
        // Speed (base: meter per second)
        "m/s" => Some(("speed", 1., "m/s")),
        "kmh" | "km/h" | "kph" => Some(("speed", 1. / 3.6, "km/h")),
        "mph" | "mi/h" => Some(("speed", 0.447_04, "mph")),
        "kn" | "knot" | "knots" => Some(("speed", 1852. / 3600., "knots")),
        // Energy (base: joule)
        "j" | "joule" | "joules" => Some(("energy", 1., "J")),
        "kj" => Some(("energy", 1000., "kJ")),
        "cal" => Some(("energy", 4.184, "cal")),
        "kcal" | "calories" => Some(("energy", 4184., "kcal")),
        "wh" => Some(("energy", 3600., "Wh")),
        "kwh" => Some(("energy", 3_600_000., "kWh")),
        // Power (base: watt)
        "watt" | "watts" => Some(("power", 1., "W")),
        "kw" => Some(("power", 1000., "kW")),
        "hp" | "horsepower" => Some(("power", 745.699_872, "hp")),
        // Pressure (base: pascal)
        "pa" => Some(("press", 1., "Pa")),
        "kpa" => Some(("press", 1000., "kPa")),
        "bar" | "bars" => Some(("press", 100_000., "bar")),
        "psi" => Some(("press", 6894.757_293, "psi")),
        "atm" => Some(("press", 101_325., "atm")),
        // Angle (base: degree)
        "deg" | "degree" | "degrees" => Some(("angle", 1., "°")),
        "rad" | "radian" | "radians" => Some(("angle", 180. / std::f64::consts::PI, "rad")),
        _ => None,
    }
}

// ---------- currency ----------

#[derive(Default)]
pub struct Rates {
    /// Units of each currency per US dollar, by lowercase ISO code.
    per_usd: HashMap<String, f64>,
    /// When the rates are from, e.g. `23 Dec 2026`.
    date: String,
}

static RATES: std::sync::LazyLock<std::sync::RwLock<Rates>> = std::sync::LazyLock::new(|| {
    let cached = rates_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| parse_rates(&t));
    std::sync::RwLock::new(cached.unwrap_or_default())
});

fn rates_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"arklight\rates.json"))
}

fn parse_rates(json: &str) -> Option<Rates> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let per_usd: HashMap<String, f64> = v["rates"]
        .as_object()?
        .iter()
        .filter_map(|(code, rate)| Some((code.to_lowercase(), rate.as_f64().filter(|r| *r > 0.)?)))
        .collect();
    // "Wed, 23 Dec 2026 00:02:31 +0000"
    let date = v["time_last_update_utc"].as_str()?.get(5..16)?.to_string();
    (v["base_code"] == "USD" && !per_usd.is_empty()).then_some(Rates { per_usd, date })
}

/// Downloads today's rates and keeps a copy for when the PC is offline. False if it failed.
pub fn refresh_rates() -> bool {
    let Some(text) = ureq::get("https://open.er-api.com/v6/latest/USD")
        .timeout(std::time::Duration::from_secs(15))
        .call()
        .ok()
        .and_then(|r| r.into_string().ok())
    else {
        return false;
    };
    let Some(rates) = parse_rates(&text) else { return false };
    if let Some(path) = rates_path() {
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        let _ = std::fs::write(path, text);
    }
    if let Ok(mut current) = RATES.write() {
        *current = rates;
    }
    true
}

fn currency_code(name: &str) -> &str {
    match name {
        "$" | "dollar" | "dollars" | "us dollar" | "us dollars" => "usd",
        "€" | "euro" | "euros" => "eur",
        "£" | "pound" | "pounds" | "british pounds" | "sterling" => "gbp",
        "le" | "l.e" | "l.e." | "egyptian pound" | "egyptian pounds" => "egp",
        "riyal" | "riyals" | "saudi riyal" | "saudi riyals" => "sar",
        "dirham" | "dirhams" => "aed",
        "yen" => "jpy",
        code => code,
    }
}

/// `100 usd to egp` → `5382.67 EGP`. Without an amount it converts 1.
fn currency_convert(query: &str, rates: &Rates) -> Option<String> {
    let q = query.trim().to_lowercase();
    let (amount, from, to) = parse_conversion(&q)?;
    let (from, to) = (currency_code(from), currency_code(to));
    let out = amount.unwrap_or(1.) / rates.per_usd.get(from)? * rates.per_usd.get(to)?;
    let number = if out.abs() >= 1. { format!("{out:.2}") } else { format_num(out) };
    Some(format!("{number} {}", to.to_uppercase()))
}

/// The unit people usually want when they type only `5 km`.
fn counterpart(label: &str) -> Option<&'static str> {
    Some(match label {
        "mm" | "cm" => "in",
        "in" => "cm",
        "m" => "ft",
        "ft" | "yd" => "m",
        "km" => "mi",
        "mi" => "km",
        "g" => "oz",
        "oz" => "g",
        "kg" => "lb",
        "lb" | "st" => "kg",
        "ml" => "floz",
        "tsp" | "tbsp" | "fl oz" | "cups" => "ml",
        "L" => "gal",
        "pt" | "qt" | "gal" => "l",
        "m²" => "ft2",
        "ft²" | "acres" | "ha" | "feddan" => "m2",
        "km²" => "mi2",
        "mi²" => "km2",
        "km/h" => "mph",
        "mph" | "m/s" | "knots" => "kmh",
        "Mbps" => "mb/s",
        "MB/s" => "mbps",
        "kJ" => "kcal",
        "kcal" => "kj",
        "kW" => "hp",
        "hp" => "kw",
        "bar" => "psi",
        "psi" => "bar",
        _ => return None,
    })
}

/// `5 km` or `100 usd` with no target: the usual other unit, or the main currencies.
fn guess_conversions(query: &str, rates: &Rates) -> Vec<String> {
    let q = query.trim().to_lowercase();
    let Some((Some(_), unit)) = parse_amount(&q) else { return Vec::new() };
    let target = match unit {
        "c" | "°c" | "celsius" => Some("f"),
        "f" | "°f" | "fahrenheit" => Some("c"),
        _ => linear(unit).and_then(|(_, _, label)| counterpart(label)),
    };
    if let Some(target) = target {
        return unit_convert(&format!("{q} to {target}")).into_iter().collect();
    }
    ["egp", "usd", "eur", "gbp"]
        .into_iter()
        .filter(|to| *to != currency_code(unit))
        .filter_map(|to| currency_convert(&format!("{q} to {to}"), rates))
        .collect()
}

/// Calculator rows for a query: `(result, detail)`.
pub fn calc_rows(query: &str) -> Vec<(String, String)> {
    // Before taking the lock below: calc takes it too, and nested reads can deadlock with a writer.
    let exact = calc(query);
    let Ok(rates) = RATES.read() else { return Vec::new() };
    let results = exact.map_or_else(|| guess_conversions(query, &rates), |r| vec![r]);
    results
        .into_iter()
        .map(|r| {
            let money = r.rsplit(' ').next().is_some_and(|u| u.len() == 3 && rates.per_usd.contains_key(&u.to_lowercase()));
            let detail = if money {
                format!("Enter copies · ExchangeRate-API, {}", rates.date)
            } else {
                "Enter copies the result".into()
            };
            (r, detail)
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum System {
    Lock,
    Sleep,
    Restart,
    ShutDown,
    SignOut,
    EmptyRecycleBin,
    PlayPause,
    NextTrack,
    PrevTrack,
    WinKey,
}

impl System {
    pub const ALL: [(System, &'static str); 10] = [
        (System::Lock, "Lock screen"),
        (System::Sleep, "Sleep"),
        (System::Restart, "Restart"),
        (System::ShutDown, "Shut down"),
        (System::SignOut, "Sign out"),
        (System::EmptyRecycleBin, "Empty Recycle Bin"),
        // Media keys: Spotify answers them even when it is in the background.
        (System::PlayPause, "Spotify: Play/pause"),
        (System::NextTrack, "Spotify: Next track"),
        (System::PrevTrack, "Spotify: Previous track"),
        (System::WinKey, "Windows key opens Arklight (on/off)"),
    ];

    /// Restart, shut down and sign out close everything, so they take a second Enter.
    /// Emptying the bin gets Windows' own confirmation dialog.
    pub fn needs_confirm(self) -> bool {
        matches!(self, System::Restart | System::ShutDown | System::SignOut)
    }

    pub fn run(self) {
        let shutdown = |args: &[&str]| {
            let _ = std::process::Command::new("shutdown.exe").args(args).spawn();
        };
        unsafe {
            match self {
                System::Lock => {
                    let _ = LockWorkStation();
                }
                System::Sleep => {
                    let _ = SetSuspendState(false, false, false);
                }
                System::Restart => shutdown(&["/r", "/t", "0"]),
                System::ShutDown => shutdown(&["/s", "/t", "0"]),
                System::SignOut => shutdown(&["/l"]),
                System::PlayPause => media_key(VK_MEDIA_PLAY_PAUSE),
                System::NextTrack => media_key(VK_MEDIA_NEXT_TRACK),
                System::PrevTrack => media_key(VK_MEDIA_PREV_TRACK),
                System::WinKey => {
                    toggle_win_key();
                }
                System::EmptyRecycleBin => {
                    let _ = SHEmptyRecycleBinW(None, PCWSTR::null(), 0);
                }
            }
        }
    }
}

/// Top-level windows a person would switch to, front to back: visible, titled, not owned, not tool
/// windows, not cloaked (hidden Store apps), and not Arklight's own.
fn media_key(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_KEYUP, KEYBD_EVENT_FLAGS, keybd_event};
    // Arklight's own window is still in front when Enter runs this, and it swallows media keys:
    // press the key once the window has closed and focus is back on the app behind it.
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(250));
        unsafe {
            keybd_event(vk.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
            keybd_event(vk.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        }
    });
}

pub fn open_windows() -> Vec<(isize, String)> {
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = unsafe { &mut *(lparam.0 as *mut Vec<(isize, String)>) };
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || !GetWindow(hwnd, GW_OWNER).unwrap_or_default().is_invalid() {
                return true.into();
            }
            if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
                return true.into();
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if cloaked != 0 || pid == std::process::id() {
                return true.into();
            }
            let mut buf = [0u16; 512];
            let len = GetWindowTextW(hwnd, &mut buf) as usize;
            let title = String::from_utf16_lossy(&buf[..len]);
            if !title.trim().is_empty() && title != "Program Manager" {
                list.push((hwnd.0 as isize, title));
            }
        }
        true.into()
    }
    let mut list = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

/// Windows 11 rounded corners for Arklight's own GPUI windows (skipping Smooth's DirectComposition overlays).
pub fn round_corners() {
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> BOOL {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == std::process::id() {
                let mut cls_buf = [0u16; 128];
                let len = GetClassNameW(hwnd, &mut cls_buf).max(0) as usize;
                let cls = String::from_utf16_lossy(&cls_buf[..len]);
                if cls.starts_with("ArklightShell")
                    || cls.starts_with("SmoothShell")
                    || cls == "Shell_TrayWnd"
                    || cls == "Shell_SecondaryTrayWnd"
                {
                    return true.into();
                }
                let pref = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &pref as *const _ as _, 4);
                // No window menu: Alt+Space on the launcher must never open Move/Size/Minimize/Close.
                let style = GetWindowLongW(hwnd, GWL_STYLE);
                SetWindowLongW(hwnd, GWL_STYLE, style & !(WS_SYSMENU.0 as i32));
            }
        }
        true.into()
    }
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(0));
    }
}

/// Move Arklight's active GPUI launcher window back to the center of its current monitor.
pub fn center_active_launcher_window() {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos};
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != std::process::id() {
            return;
        }
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return;
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return;
        }
        let work = mi.rcWork;
        let w = wr.right - wr.left;
        let h = wr.bottom - wr.top;
        let x = work.left + ((work.right - work.left) - w) / 2;
        let y = work.top + ((work.bottom - work.top) - h) / 2;
        let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// If a window menu (Restore/Move/Size/Minimize…) pops up just after Alt+Space, close it.
/// Windows sometimes lets Alt+Space through to the app behind as well as to the hotkey.
pub fn close_stray_window_menu() {
    std::thread::spawn(|| unsafe {
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(40));
            if let Ok(menu) = FindWindowW(windows::core::w!("#32768"), None) {
                if IsWindowVisible(menu).as_bool() {
                    let _ = PostMessageW(Some(menu), WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize), LPARAM(0));
                    let _ = PostMessageW(Some(menu), WM_KEYUP, WPARAM(VK_ESCAPE.0 as usize), LPARAM(0));
                    return;
                }
            }
        }
    });
}

pub fn focus_window(hwnd: isize) {
    let hwnd = HWND(hwnd as _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if SetForegroundWindow(hwnd).as_bool() {
            return;
        }
        // Windows refuses when we aren't the foreground app: borrow the foreground thread's input
        // queue for a moment, which is the usual way switchers get around that lock.
        let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let me = GetCurrentThreadId();
        let _ = AttachThreadInput(me, fg_thread, true);
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = AttachThreadInput(me, fg_thread, false);
    }
}

fn snippets_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"arklight\snippets.json"))
}

/// `name → text` pairs from %APPDATA%\arklight\snippets.json, created with an example on first use.
pub fn snippets() -> Vec<(String, String)> {
    let Some(path) = snippets_file() else { return Vec::new() };
    if !path.exists() {
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        let _ = std::fs::write(&path, "{\n  \"shrug\": \"¯\\\\_(ツ)_/¯\",\n  \"sig\": \"Best,\\nMe\"\n}\n");
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    match serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text) {
        Ok(map) => map.into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_string()))).collect(),
        Err(_) => Vec::new(),
    }
}

// ---------- Windows key (legacy flag kept for fallback if shell is unavailable) ----------

static WIN_KEY_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn win_key_flag() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"arklight\win_key.on"))
}

pub fn win_key_enabled() -> bool {
    WIN_KEY_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// Flips the setting, saves it, and returns the new state.
pub fn toggle_win_key() -> bool {
    let on = !win_key_enabled();
    if let Some(flag) = win_key_flag() {
        if on {
            let _ = std::fs::create_dir_all(flag.parent().unwrap());
            let _ = std::fs::write(&flag, "");
        } else {
            let _ = std::fs::remove_file(&flag);
        }
    }
    WIN_KEY_ON.store(on, std::sync::atomic::Ordering::Relaxed);
    on
}

pub fn snippets_path() -> Option<PathBuf> {
    snippets_file()
}

pub fn save_snippet(name: &str, text: &str) -> Result<(), String> {
    let path = snippets_file().ok_or("No APPDATA folder")?;
    let clean = name.trim().trim_start_matches(';').to_string();
    if clean.is_empty() {
        return Err("Snippet name is empty".into());
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut map = match std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&s).ok())
    {
        Some(m) => m,
        None => serde_json::Map::new(),
    };
    map.insert(clean, serde_json::Value::String(text.to_string()));
    let json = serde_json::to_string_pretty(&map).map_err(|e| e.to_string())?;
    std::fs::write(&path, format!("{json}\n")).map_err(|e| e.to_string())
}

pub fn delete_snippet(name: &str) -> Result<(), String> {
    let path = snippets_file().ok_or("No APPDATA folder")?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut map: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&text).map_err(|e| e.to_string())?;
    map.remove(name.trim().trim_start_matches(';'));
    let json = serde_json::to_string_pretty(&map).map_err(|e| e.to_string())?;
    std::fs::write(&path, format!("{json}\n")).map_err(|e| e.to_string())
}

/// Text faces: (face, words to find it by).
pub const TEXTMOJI: &[(&str, &str)] = &[
    (r"¯\_(ツ)_/¯", "shrug whatever idk"),
    ("(╯°□°)╯︵ ┻━┻", "table flip angry rage"),
    ("┬─┬ノ( º _ ºノ)", "put table back calm"),
    ("( ͡° ͜ʖ ͡°)", "lenny face smirk"),
    ("ಠ_ಠ", "look of disapproval stare"),
    ("(ಥ﹏ಥ)", "crying sad tears"),
    ("(◕‿◕)", "happy smile cute"),
    ("ʕ•ᴥ•ʔ", "bear cute"),
    ("(づ｡◕‿‿◕｡)づ", "hug cuddle"),
    ("(ง'̀-'́)ง", "fight me fists"),
    ("ᕦ(ò_óˇ)ᕤ", "flex strong muscles"),
    ("(☞ﾟヮﾟ)☞", "point finger guns"),
    ("( •_•)>⌐■-■", "sunglasses deal with it cool"),
    ("(⌐■_■)", "cool sunglasses"),
    ("(¬‿¬)", "smug sly"),
    ("(￣ω￣)", "content pleased"),
    ("(ﾉ◕ヮ◕)ﾉ*:･ﾟ✧", "sparkles magic excited yay"),
    ("ヽ(´▽`)/", "yay happy cheer"),
    ("\\(^o^)/", "yay cheer celebrate"),
    ("(•_•)", "neutral blank stare"),
    ("(°ロ°)", "shocked surprised"),
    ("(⊙_⊙)", "shocked stare wide eyes"),
    ("(╥_╥)", "crying sad"),
    ("(；一_一)", "annoyed unimpressed"),
    ("(¬_¬)", "suspicious side eye"),
    ("(=^･ω･^=)", "cat"),
    ("ฅ^•ﻌ•^ฅ", "cat paws"),
    ("(◠‿◠✿)", "flower cute happy"),
    ("♥‿♥", "love heart eyes"),
    ("(っ˘ڡ˘ς)", "yummy food delicious"),
    ("(｡•́︿•̀｡)", "sad pout"),
    ("(´・_・`)", "awkward unsure"),
    ("(>_<)", "frustrated ugh"),
    ("(^_^;)", "nervous sweat"),
    ("(￣▽￣)ノ", "wave hi hello bye"),
    ("(^_^)b", "thumbs up good"),
    ("ᕕ( ᐛ )ᕗ", "happy walk strut"),
    ("(ノ°益°)ノ", "rage angry"),
    ("༼ つ ◕_◕ ༽つ", "give gimme take my energy"),
    ("(☉_☉)", "wide eyes shocked"),
    ("( ˘ ³˘)♥", "kiss love"),
    ("(￢з￢)", "kiss smug"),
    ("(-_-)zzz", "sleep sleepy tired"),
    ("¯\\(°_o)/¯", "confused shrug"),
    ("(ʘ‿ʘ)", "creepy smile"),
    ("ლ(ಠ益ಠლ)", "why angry"),
    ("(ㆆ _ ㆆ)", "annoyed suspicious"),
    ("→_→", "side eye look"),
];

/// Every emoji as (emoji, name, its GitHub shortcodes), in Unicode's order.
pub fn emoji() -> impl Iterator<Item = (&'static str, &'static str, Vec<&'static str>)> {
    emojis::iter().map(|e| (e.as_str(), e.name(), e.shortcodes().collect()))
}

/// Paste the clipboard into the app behind Arklight, once Arklight's window has closed.
pub fn paste() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{KEYEVENTF_KEYUP, KEYBD_EVENT_FLAGS, VK_CONTROL, VK_V, keybd_event};
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(250));
        unsafe {
            keybd_event(VK_CONTROL.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
            keybd_event(VK_V.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
            keybd_event(VK_V.0 as u8, 0, KEYEVENTF_KEYUP, 0);
            keybd_event(VK_CONTROL.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        }
    });
}

pub fn google_url(query: &str) -> String {
    format!("https://www.google.com/search?q={}", percent_encode(query))
}

/// Query-string encoding: spaces as +, everything outside the unreserved set as %XX.
pub fn percent_encode(query: &str) -> String {
    let mut q = String::new();
    for b in query.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => q.push(b as char),
            b' ' => q.push('+'),
            _ => q.push_str(&format!("%{b:02X}")),
        }
    }
    q
}

/// Hits nobody searches for: app caches, build output, package stores and Windows itself.
pub fn is_noise(path: &str) -> bool {
    let p = path.to_lowercase();
    const NOISE: [&str; 18] = [
        r"\appdata\", r"\programdata\", r"\node_modules\", r"\target\", r"\.git\", r"\windows\",
        r"\$recycle.bin", r"\.cargo\", r"\.rustup\", r"\.bun\", r"\.cache\", r"\cache\",
        r"\site-packages\", r"\windowsapps\", r"\__pycache__\", r"\.npm\", r"\msys64\", r"\program files",
    ];
    // Dot folders (.cursor, .lmstudio, .install4j…) are tool data, not your files.
    NOISE.iter().any(|n| p.contains(n)) || p.contains(r"\.")
}

#[cfg(test)]
mod tests {
    #[test]
    fn screenshots_come_newest_first_with_thumbnails() {
        let shots = super::screenshots();
        let time = |p: &std::path::PathBuf| p.metadata().unwrap().modified().unwrap();
        assert!(shots.windows(2).all(|w| time(&w[0]) >= time(&w[1])));
        if let Some(first) = shots.first() {
            assert!(crate::icons::thumbnail(&first.display().to_string(), 320).is_some());
        }
    }

    /// Replaces whatever is on the clipboard, so it only runs when asked.
    #[test]
    #[ignore]
    fn copies_a_screenshot_as_bitmap_and_png() {
        use windows::Win32::System::{DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW}, Ole::CF_DIB};
        let first = super::screenshots().into_iter().next().expect("a screenshot");
        assert!(super::copy_image(&first).is_some());
        unsafe {
            assert!(IsClipboardFormatAvailable(CF_DIB.0 as u32).is_ok());
            assert!(IsClipboardFormatAvailable(RegisterClipboardFormatW(windows::core::w!("PNG"))).is_ok());
        }
    }

    use super::*;

    #[test]
    fn calc_handles_math_and_ignores_words() {
        assert_eq!(calc("12*7.5").as_deref(), Some("90"));
        assert_eq!(calc("7/2").as_deref(), Some("3.5"));
        assert_eq!(calc("0.1+0.2").as_deref(), Some("0.3"));
        assert_eq!(calc("2^10").as_deref(), Some("1024"));
        assert_eq!(calc("spotify"), None);
        assert_eq!(calc("42"), None);
        assert_eq!(calc("-5"), None);
        assert_eq!(calc("1/0"), None);
    }

    #[test]
    fn noise_filter_keeps_real_files() {
        assert!(is_noise(r"C:\Users\me\AppData\Local\Packages\Spotify\LocalCache"));
        assert!(is_noise(r"C:\Users\me\arklight\target\debug\arklight.exe"));
        assert!(!is_noise(r"C:\Users\me\arklight"));
        assert!(!is_noise(r"C:\Users\me\Documents\report.pdf"));
        assert!(is_noise(r"C:\Users\me\.cursor\extensions\x.pyi"));
        assert!(is_noise(r"C:\msys64\usr\share\man"));
    }

    #[test]
    fn google_url_encodes() {
        assert_eq!(google_url("c++ & rust"), "https://www.google.com/search?q=c%2B%2B+%26+rust");
    }

    #[test]
    fn unit_conversions_work_and_ignore_non_conversions() {
        assert_eq!(calc("5 km in mi").as_deref(), Some("3.1069 mi"));
        assert_eq!(calc("72 f in c").as_deref(), Some("22.2222 °C"));
        assert_eq!(calc("0 c to k").as_deref(), Some("273.15 K"));
        assert_eq!(calc("2048 mib in gib").as_deref(), Some("2 GiB"));
        assert_eq!(calc("2 h in min").as_deref(), Some("120 min"));
        assert_eq!(calc("5 km in kg"), None);
        assert_eq!(calc("open in arke"), None);
        assert_eq!(calc("5 in to cm").as_deref(), Some("12.7 cm"));
        assert_eq!(calc("5 in in cm").as_deref(), Some("12.7 cm"));
        assert_eq!(calc("1,000 m to km").as_deref(), Some("1 km"));
        assert_eq!(calc("1,5 m to cm"), None);
        assert_eq!(calc("100 km/h in mph").as_deref(), Some("62.1371 mph"));
        assert_eq!(calc("100 mbps to mb/s").as_deref(), Some("12.5 MB/s"));
        assert_eq!(calc("7 days to die"), None);
    }

    #[test]
    fn converts_currencies() {
        let json = r#"{"base_code":"USD","time_last_update_utc":"Wed, 23 Dec 2026 00:02:31 +0000","rates":{"USD":1,"EGP":50,"EUR":0.8,"GBP":0.5,"BAD":0}}"#;
        let rates = parse_rates(json).unwrap();
        assert_eq!(rates.date, "23 Dec 2026");
        let conv = |q: &str| currency_convert(q, &rates);
        assert_eq!(conv("100 usd to egp").as_deref(), Some("5000.00 EGP"));
        assert_eq!(conv("$1,000.50 in EGP").as_deref(), Some("50025.00 EGP"));
        assert_eq!(conv("100€ to usd").as_deref(), Some("125.00 USD"));
        assert_eq!(conv("10 pounds to le").as_deref(), Some("1000.00 EGP"));
        assert_eq!(conv("usd to egp").as_deref(), Some("50.00 EGP"));
        assert_eq!(conv("1 egp to usd").as_deref(), Some("0.02 USD"));
        assert_eq!(conv("5 bad to usd"), None);
        assert_eq!(guess_conversions("$100", &rates), ["5000.00 EGP", "80.00 EUR", "50.00 GBP"]);
        assert_eq!(guess_conversions("5 km", &rates), ["3.1069 mi"]);
        assert_eq!(guess_conversions("72f", &rates), ["22.2222 °C"]);
        assert!(guess_conversions("7 days", &rates).is_empty());
        assert!(guess_conversions("spotify", &rates).is_empty());
    }

    #[test]
    #[ignore = "downloads live rates"]
    fn downloads_live_rates() {
        assert!(refresh_rates());
        println!("{:?}", calc_rows("100 usd"));
        assert_eq!(calc_rows("100 usd to egp").len(), 1);
    }

    #[test]
    fn parses_git_remote_urls() {
        let ssh = parse_git_config_origin("[core]\n\tbare = false\n[remote \"origin\"]\n\turl = git@github.com:Nezar-Mansour/arklight.git\n");
        assert_eq!(ssh.as_deref(), Some("https://github.com/Nezar-Mansour/arklight"));
        let https = parse_git_config_origin("[remote \"origin\"]\n\turl = https://github.com/foo/bar.git\n");
        assert_eq!(https.as_deref(), Some("https://github.com/foo/bar"));
    }

    #[test]
    fn validates_rename_names() {
        let tmp = std::env::temp_dir().join("arklight_rename_test.txt");
        let _ = std::fs::write(&tmp, "hi");
        assert!(rename_path(&tmp, "").is_err());
        assert!(rename_path(&tmp, "a\\b.txt").is_err());
        assert!(rename_path(&tmp, "..").is_err());
        let renamed = rename_path(&tmp, "arklight_rename_test_2.txt").unwrap();
        assert!(renamed.exists());
        let _ = std::fs::remove_file(&renamed);
    }

    #[test]
    fn discovers_open_with_apps_for_txt() {
        let apps = open_with_apps(Path::new(r"C:\tmp\example.txt"));
        assert!(!apps.is_empty());
    }

    #[test]
    fn detects_zed_and_renotepad_editors() {
        let root = std::env::temp_dir().join(format!("arklight_editors_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let local = root.join("local");
        let pf = root.join("pf");
        let pf86 = root.join("pf86");

        let zed_winget = local.join(r"Microsoft\WinGet\Packages\ZedIndustries.Zed_123\Zed.exe");
        let renotepad = local.join(r"Programs\RENotepad\RENotepad.exe");
        std::fs::create_dir_all(zed_winget.parent().unwrap()).unwrap();
        std::fs::create_dir_all(renotepad.parent().unwrap()).unwrap();
        std::fs::write(&zed_winget, b"").unwrap();
        std::fs::write(&renotepad, b"").unwrap();

        let found = detect_editors_in(&local, &pf, &pf86, None, &[]);
        assert!(found.iter().any(|h| h.name == "Zed" && h.exe == zed_winget));
        assert!(found.iter().any(|h| h.name == "RENotepad" && h.exe == renotepad));

        // Direct %LOCALAPPDATA%\Programs\Zed\Zed.exe takes precedence over WinGet package path.
        let zed_direct = local.join(r"Programs\Zed\Zed.exe");
        std::fs::create_dir_all(zed_direct.parent().unwrap()).unwrap();
        std::fs::write(&zed_direct, b"").unwrap();
        let found2 = detect_editors_in(&local, &pf, &pf86, None, &[]);
        assert!(found2.iter().any(|h| h.name == "Zed" && h.exe == zed_direct));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn clip_history_json_round_trip_preserves_pins_order_and_cap() {
        let mut history = ClipHistory::default();
        assert!(history.insert("pin-a".into()));
        assert!(history.toggle_pin("pin-a"));
        assert!(history.insert("pin-b".into()));
        assert!(history.toggle_pin("pin-b"));

        // Oversized (> 64 KB) item is rejected.
        let huge = "x".repeat(CLIP_MAX_ITEM_BYTES + 1);
        assert!(!history.insert(huge));

        // Insert 220 unpinned items; cap keeps 200 newest unpinned plus both pinned items.
        for i in 0..220 {
            assert!(history.insert(format!("item-{i}")));
        }
        // Re-inserting the current top unpinned item is a no-op (prevents redundant saves).
        assert!(!history.insert("item-219".into()));

        assert_eq!(history.0.len(), 2 + CLIP_MAX_UNPINNED);
        assert_eq!(history.0[0], ClipEntry { text: "pin-b".into(), pinned: true });
        assert_eq!(history.0[1], ClipEntry { text: "pin-a".into(), pinned: true });
        assert_eq!(history.0[2], ClipEntry { text: "item-219".into(), pinned: false });
        assert_eq!(history.0.last().unwrap(), &ClipEntry { text: "item-20".into(), pinned: false });

        // Round-trip through JSON & atomic disk persistence.
        let tmp = std::env::temp_dir().join(format!("arklight_clip_test_{}.json", std::process::id()));
        history.save_to(&tmp).unwrap();
        let loaded = ClipHistory::load_from(&tmp);
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(loaded.0, history.0);

        // Also verify from_json enforces pinned-first ordering and 200-item cap on raw unsorted JSON.
        let mut raw = Vec::new();
        for i in 0..210 {
            raw.push(serde_json::json!({"text": format!("u-{i}"), "pinned": false}));
        }
        raw.push(serde_json::json!({"text": "late-pin", "pinned": true}));
        raw.push(serde_json::json!({"text": "y".repeat(CLIP_MAX_ITEM_BYTES + 10), "pinned": false}));
        let parsed = ClipHistory::from_json(&serde_json::to_string(&raw).unwrap());
        assert_eq!(parsed.0.len(), 1 + CLIP_MAX_UNPINNED);
        assert_eq!(parsed.0[0], ClipEntry { text: "late-pin".into(), pinned: true });
        assert_eq!(parsed.0[1], ClipEntry { text: "u-0".into(), pinned: false });
        assert_eq!(parsed.0.last().unwrap(), &ClipEntry { text: "u-199".into(), pinned: false });
    }
}

/// Pictures in the user's Screenshots folder, newest first.
pub fn screenshots() -> Vec<PathBuf> {
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::{FOLDERID_Screenshots, KF_FLAG_DEFAULT, SHGetKnownFolderPath}};
    let dir = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Screenshots, KF_FLAG_DEFAULT, None).ok().map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            PathBuf::from(s)
        })
    };
    let Some(Ok(entries)) = dir.map(std::fs::read_dir) else { return Vec::new() };
    let mut shots: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| {
            let ext = e.path().extension().map(|x| x.to_ascii_lowercase());
            ext.is_some_and(|x| x == "png" || x == "jpg" || x == "jpeg")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    shots.sort_by(|a, b| b.0.cmp(&a.0));
    shots.into_iter().map(|(_, p)| p).collect()
}

/// Put a picture on the clipboard as a bitmap (Paint, Word, games) and as PNG (browsers, Discord).
pub fn copy_image(path: &std::path::Path) -> Option<()> {
    use windows::Win32::{
        Foundation::HANDLE,
        Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_DIB,
        },
    };
    let bytes = std::fs::read(path).ok()?;
    let rgba = image::load_from_memory(&bytes).ok()?.to_rgba8();
    let png = if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")) {
        bytes
    } else {
        let mut out = Vec::new();
        rgba.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
        out
    };
    let (w, h) = rgba.dimensions();
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: h as i32, // bottom-up rows: the layout every app reads
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: w * h * 4,
        ..Default::default()
    };
    let mut dib = Vec::with_capacity(size_of::<BITMAPINFOHEADER>() + (w * h * 4) as usize);
    dib.extend_from_slice(unsafe { std::slice::from_raw_parts(&header as *const _ as *const u8, size_of::<BITMAPINFOHEADER>()) });
    for row in rgba.rows().rev() {
        for p in row {
            dib.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    unsafe {
        let global = |data: &[u8]| -> Option<HANDLE> {
            let mem = GlobalAlloc(GMEM_MOVEABLE, data.len()).ok()?;
            let ptr = GlobalLock(mem);
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
            let _ = GlobalUnlock(mem);
            Some(HANDLE(mem.0))
        };
        OpenClipboard(None).ok()?;
        let _ = EmptyClipboard();
        let png_format = RegisterClipboardFormatW(windows::core::w!("PNG"));
        let ok = global(&dib).is_some_and(|m| SetClipboardData(CF_DIB.0 as u32, Some(m)).is_ok())
            & global(&png).is_some_and(|m| SetClipboardData(png_format, Some(m)).is_ok());
        let _ = CloseClipboard();
        ok.then_some(())
    }
}

/// One Arklight at a time. The first copy gets a "show" signal to watch (Some), and a later launch
/// (the desktop shortcut, say) fires that signal so the running copy opens the launcher, and gets None.
/// When `wait_for_exit` is true (after a self-update relaunch), retries briefly while the old copy exits.
pub fn single_instance(wait_for_exit: bool, background: bool) -> Option<isize> {
    use windows::Win32::{
        Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::{CreateEventW, SetEvent},
    };
    let attempts = if wait_for_exit { 50 } else { 1 };
    for _ in 0..attempts {
        unsafe {
            let event = CreateEventW(None, false, false, windows::core::w!("Local\\ArklightShow")).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                if wait_for_exit {
                    let _ = CloseHandle(event);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    continue;
                }
                if background {
                    let _ = CloseHandle(event);
                    return None;
                }
                // Windows lets only the program you just started take focus: pass that on to the running copy.
                let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
                    windows::Win32::UI::WindowsAndMessaging::ASFW_ANY,
                );
                let _ = SetEvent(event);
                let _ = CloseHandle(event);
                return None;
            }
            return Some(event.0 as isize);
        }
    }
    None
}

/// Whether another launch asked this copy to show itself since the last check.
pub fn show_requested(event: isize) -> bool {
    use windows::Win32::{Foundation::{HANDLE, WAIT_OBJECT_0}, System::Threading::WaitForSingleObject};
    unsafe { WaitForSingleObject(HANDLE(event as _), 0) == WAIT_OBJECT_0 }
}

// ---------- Open With & app discovery ----------

#[derive(Clone, Debug, PartialEq)]
pub struct AppHandler {
    pub name: String,
    pub exe: PathBuf,
    pub extra_args: Vec<String>,
}

fn find_in_paths(dirs: &[PathBuf], exe_name: &str) -> Option<PathBuf> {
    for dir in dirs {
        let candidate = dir.join(exe_name);
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn find_in_path(exe_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let dirs: Vec<PathBuf> = std::env::split_paths(&path_var).collect();
    find_in_paths(&dirs, exe_name)
}

fn first_existing(paths: &[PathBuf]) -> Option<PathBuf> {
    paths.iter().find(|p| p.exists()).cloned()
}

/// Locate an executable installed by WinGet (either in `WinGet\Links` or under `WinGet\Packages\<prefix>*`).
fn find_winget_exe(local: &Path, pkg_prefix_lower: &str, exe_name: &str) -> Option<PathBuf> {
    let link = local.join(r"Microsoft\WinGet\Links").join(exe_name);
    if link.exists() {
        return Some(link);
    }
    let pkgs = local.join(r"Microsoft\WinGet\Packages");
    let entries = std::fs::read_dir(pkgs).ok()?;
    for e in entries.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if !name.starts_with(pkg_prefix_lower) {
            continue;
        }
        let direct = p.join(exe_name);
        if direct.exists() {
            return Some(direct);
        }
        if let Ok(sub) = std::fs::read_dir(&p) {
            for s in sub.flatten() {
                let sp = s.path();
                if sp.is_dir() {
                    let nested = sp.join(exe_name);
                    if nested.exists() {
                        return Some(nested);
                    }
                }
            }
        }
    }
    None
}

fn detect_editors_in(
    local: &Path,
    pf: &Path,
    pf86: &Path,
    windir: Option<&Path>,
    path_dirs: &[PathBuf],
) -> Vec<AppHandler> {
    let mut out = Vec::new();
    let mut add = |name: &str, exe: Option<PathBuf>| {
        if let Some(exe) = exe {
            out.push(AppHandler { name: name.into(), exe, extra_args: Vec::new() });
        }
    };
    add(
        "VS Code",
        find_in_paths(path_dirs, "code.cmd").or_else(|| {
            first_existing(&[
                local.join(r"Programs\Microsoft VS Code\Code.exe"),
                pf.join(r"Microsoft VS Code\Code.exe"),
            ])
        }),
    );
    add(
        "Cursor",
        find_in_paths(path_dirs, "cursor.cmd").or_else(|| {
            first_existing(&[local.join(r"Programs\cursor\Cursor.exe")])
        }),
    );
    add(
        "Zed",
        first_existing(&[
            local.join(r"Programs\Zed\Zed.exe"),
            pf.join(r"Zed\Zed.exe"),
            local.join(r"Programs\Zed\bin\zed.exe"),
        ])
        .or_else(|| find_winget_exe(local, "zedindustries.zed", "Zed.exe"))
        .or_else(|| find_winget_exe(local, "zedindustries.zed", "zed.exe"))
        .or_else(|| find_in_paths(path_dirs, "Zed.exe"))
        .or_else(|| find_in_paths(path_dirs, "zed.exe")),
    );
    add(
        "RENotepad",
        first_existing(&[
            local.join(r"Programs\RENotepad\RENotepad.exe"),
            pf.join(r"RENotepad\RENotepad.exe"),
        ])
        .or_else(|| find_winget_exe(local, "renotepad", "RENotepad.exe"))
        .or_else(|| find_in_paths(path_dirs, "RENotepad.exe"))
        .or_else(|| find_in_paths(path_dirs, "renotepad.exe")),
    );
    add(
        "Notepad++",
        first_existing(&[
            pf.join(r"Notepad++\notepad++.exe"),
            pf86.join(r"Notepad++\notepad++.exe"),
        ]),
    );
    add(
        "Sublime Text",
        first_existing(&[pf.join(r"Sublime Text\sublime_text.exe")]),
    );
    if let Some(windir) = windir {
        let notepad = windir.join("notepad.exe");
        if notepad.exists() {
            out.push(AppHandler { name: "Notepad".into(), exe: notepad, extra_args: Vec::new() });
        }
    }
    out
}

/// Installed code/text editors, cached once per run.
pub fn detected_editors() -> Vec<AppHandler> {
    static EDITORS: OnceLock<Vec<AppHandler>> = OnceLock::new();
    EDITORS
        .get_or_init(|| {
            let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
            let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_default();
            let pf86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from).unwrap_or_default();
            let windir = std::env::var_os("WINDIR").map(PathBuf::from);
            let path_dirs: Vec<PathBuf> = std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default();
            detect_editors_in(&local, &pf, &pf86, windir.as_deref(), &path_dirs)
        })
        .clone()
}

fn detected_browsers() -> Vec<AppHandler> {
    static BROWSERS: OnceLock<Vec<AppHandler>> = OnceLock::new();
    BROWSERS
        .get_or_init(|| {
            let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_default();
            let pf86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from).unwrap_or_default();
            let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
            let mut out = Vec::new();
            let mut add = |name: &str, exe: Option<PathBuf>| {
                if let Some(exe) = exe {
                    out.push(AppHandler { name: name.into(), exe, extra_args: Vec::new() });
                }
            };
            add("Zen", first_existing(&[pf.join(r"Zen Browser\zen.exe"), local.join(r"Programs\Zen Browser\zen.exe")]));
            add("Chrome", first_existing(&[pf.join(r"Google\Chrome\Application\chrome.exe"), pf86.join(r"Google\Chrome\Application\chrome.exe")]));
            add("Firefox", first_existing(&[pf.join(r"Mozilla Firefox\firefox.exe")]));
            add("Edge", first_existing(&[pf86.join(r"Microsoft\Edge\Application\msedge.exe"), pf.join(r"Microsoft\Edge\Application\msedge.exe")]));
            out
        })
        .clone()
}

pub fn claude_cli_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| find_in_path("claude.exe").is_some() || find_in_path("claude.cmd").is_some())
}

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif"))
}

pub fn is_text_like(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "txt" | "md" | "markdown" | "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "c" | "cpp"
                | "h" | "hpp" | "cs" | "java" | "kt" | "swift" | "json" | "toml" | "yaml" | "yml"
                | "xml" | "html" | "css" | "scss" | "sql" | "sh" | "ps1" | "bat" | "cmd" | "log"
                | "ini" | "cfg" | "conf" | "env" | "csv" | "svg"
        )
    })
}

pub fn is_executable_or_script(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(e.to_ascii_lowercase().as_str(), "exe" | "msi" | "ps1" | "bat" | "cmd")
    })
}

fn is_media(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(e.to_ascii_lowercase().as_str(), "mp4" | "mkv" | "avi" | "mov" | "webm" | "mp3" | "wav" | "flac" | "ogg" | "m4a")
    })
}

fn is_pdf_or_html(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "pdf" | "htm" | "html" | "svg"))
}

fn reg_read_string(root: windows::Win32::System::Registry::HKEY, subkey: &str, value_name: Option<&str>) -> Option<String> {
    use windows::Win32::System::Registry::{HKEY, KEY_READ, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW, RegQueryValueExW};
    use windows::core::HSTRING;
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(root, &HSTRING::from(subkey), None, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let val_h = value_name.map(HSTRING::from);
        let val_ptr = val_h.as_ref().map(|h| PCWSTR(h.as_ptr())).unwrap_or(PCWSTR::null());
        let mut kind = REG_VALUE_TYPE::default();
        let mut buf = vec![0u8; 1024];
        let mut len = buf.len() as u32;
        let ok = RegQueryValueExW(hkey, val_ptr, None, Some(&mut kind), Some(buf.as_mut_ptr()), Some(&mut len)).is_ok()
            && kind == REG_SZ;
        let _ = RegCloseKey(hkey);
        if !ok || len < 2 {
            return None;
        }
        let wide: &[u16] = std::slice::from_raw_parts(buf.as_ptr() as *const u16, (len as usize) / 2);
        let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        Some(String::from_utf16_lossy(&wide[..end]))
    }
}

fn reg_value_names(root: windows::Win32::System::Registry::HKEY, subkey: &str) -> Vec<String> {
    use windows::Win32::System::Registry::{HKEY, KEY_READ, RegCloseKey, RegEnumValueW, RegOpenKeyExW};
    use windows::core::{HSTRING, PWSTR};
    let mut out = Vec::new();
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(root, &HSTRING::from(subkey), None, KEY_READ, &mut hkey).is_err() {
            return out;
        }
        let mut idx = 0u32;
        loop {
            let mut name_buf = [0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let status = RegEnumValueW(hkey, idx, Some(PWSTR(name_buf.as_mut_ptr())), &mut name_len, None, None, None, None);
            if status.is_err() {
                break;
            }
            out.push(String::from_utf16_lossy(&name_buf[..name_len as usize]));
            idx += 1;
        }
        let _ = RegCloseKey(hkey);
    }
    out
}

fn parse_command_exe(cmd: &str) -> Option<PathBuf> {
    let trimmed = cmd.trim();
    let exe_str = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split_once('"')?.0
    } else {
        trimmed.split_whitespace().next()?
    };
    let p = PathBuf::from(exe_str);
    p.exists().then_some(p)
}

fn handler_from_progid(progid: &str) -> Option<AppHandler> {
    use windows::Win32::System::Registry::HKEY_CLASSES_ROOT;
    let cmd = reg_read_string(HKEY_CLASSES_ROOT, &format!(r"{progid}\shell\open\command"), None)?;
    let exe = parse_command_exe(&cmd)?;
    let friendly = reg_read_string(HKEY_CLASSES_ROOT, progid, None)
        .filter(|s| !s.is_empty() && !s.starts_with('@'))
        .or_else(|| exe.file_stem().map(|s| s.to_string_lossy().to_string()))?;
    Some(AppHandler { name: friendly, exe, extra_args: Vec::new() })
}

/// Registered + type-appropriate installed applications for `path`, deduplicated and capped.
pub fn open_with_apps(path: &Path) -> Vec<AppHandler> {
    use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER};
    let mut out: Vec<AppHandler> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut push_unique = |h: AppHandler| {
        let key = h.exe.display().to_string().to_ascii_lowercase();
        if seen.insert(key) {
            out.push(h);
        }
    };

    // 1. Curated type-appropriate installed apps first so labels are crisp.
    if is_text_like(path) || is_executable_or_script(path) {
        for e in detected_editors() {
            push_unique(e);
        }
    }
    if is_image(path) {
        if let Some(windir) = std::env::var_os("WINDIR").map(PathBuf::from) {
            let paint = windir.join(r"System32\mspaint.exe");
            if paint.exists() {
                push_unique(AppHandler { name: "Paint".into(), exe: paint, extra_args: Vec::new() });
            }
        }
        let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_default();
        if let Some(gimp) = first_existing(&[pf.join(r"GIMP 2\bin\gimp-2.10.exe"), pf.join(r"GIMP 3\bin\gimp-3.exe")]) {
            push_unique(AppHandler { name: "GIMP".into(), exe: gimp, extra_args: Vec::new() });
        }
        for b in detected_browsers().into_iter().take(2) {
            push_unique(b);
        }
    }
    if is_media(path) {
        let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_default();
        let pf86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from).unwrap_or_default();
        if let Some(vlc) = first_existing(&[pf.join(r"VideoLAN\VLC\vlc.exe"), pf86.join(r"VideoLAN\VLC\vlc.exe")]) {
            push_unique(AppHandler { name: "VLC".into(), exe: vlc, extra_args: Vec::new() });
        }
        if let Some(mpv) = find_in_path("mpv.exe") {
            push_unique(AppHandler { name: "mpv".into(), exe: mpv, extra_args: Vec::new() });
        }
    }
    if is_pdf_or_html(path) {
        for b in detected_browsers() {
            push_unique(b);
        }
    }
    if crate::arke::is_archive(path) {
        let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_default();
        if let Some(z) = first_existing(&[pf.join(r"7-Zip\7zFM.exe")]) {
            push_unique(AppHandler { name: "7-Zip".into(), exe: z, extra_args: Vec::new() });
        }
        if let Some(r) = first_existing(&[pf.join(r"WinRAR\WinRAR.exe")]) {
            push_unique(AppHandler { name: "WinRAR".into(), exe: r, extra_args: Vec::new() });
        }
    }

    // 2. Windows Registry OpenWithProgids / OpenWithList for the extension.
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let dot_ext = format!(".{}", ext.to_ascii_lowercase());
        for key in [
            format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{dot_ext}\OpenWithProgids"),
        ] {
            for progid in reg_value_names(HKEY_CURRENT_USER, &key) {
                if let Some(h) = handler_from_progid(&progid) {
                    push_unique(h);
                }
            }
        }
        for progid in reg_value_names(HKEY_CLASSES_ROOT, &format!(r"{dot_ext}\OpenWithProgids")) {
            if let Some(h) = handler_from_progid(&progid) {
                push_unique(h);
            }
        }
        let ow_list = format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{dot_ext}\OpenWithList");
        for name in reg_value_names(HKEY_CURRENT_USER, &ow_list) {
            if name.eq_ignore_ascii_case("MRUList") {
                continue;
            }
            if let Some(exe_name) = reg_read_string(HKEY_CURRENT_USER, &ow_list, Some(&name)) {
                if let Some(cmd) = reg_read_string(HKEY_CLASSES_ROOT, &format!(r"Applications\{exe_name}\shell\open\command"), None) {
                    if let Some(exe) = parse_command_exe(&cmd) {
                        let friendly = reg_read_string(HKEY_CLASSES_ROOT, &format!(r"Applications\{exe_name}"), Some("FriendlyAppName"))
                            .or_else(|| exe.file_stem().map(|s| s.to_string_lossy().to_string()))
                            .unwrap_or(exe_name);
                        push_unique(AppHandler { name: friendly, exe, extra_args: Vec::new() });
                    }
                }
            }
        }
    }

    out.truncate(8);
    out
}

pub fn open_with_app(path: &Path, handler: &AppHandler) {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new(&handler.exe);
    cmd.args(&handler.extra_args).arg(path);
    if handler
        .exe
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
    {
        cmd.creation_flags(0x0800_0000);
    }
    let _ = cmd.spawn();
}

pub fn open_with_dialog(path: &Path) {
    let _ = std::process::Command::new("rundll32.exe")
        .arg("shell32.dll,OpenAs_RunDLL")
        .arg(path)
        .spawn();
}

// ---------- File operations ----------

/// Put file paths on the clipboard as `CF_HDROP` so they paste into Arke, Explorer, Discord, etc.
pub fn copy_files_to_clipboard(paths: &[PathBuf]) -> Option<()> {
    use windows::Win32::{
        Foundation::HANDLE,
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_HDROP,
        },
        UI::Shell::DROPFILES,
    };
    if paths.is_empty() {
        return None;
    }
    let mut wide: Vec<u16> = Vec::new();
    for p in paths {
        wide.extend(p.display().to_string().encode_utf16());
        wide.push(0);
    }
    wide.push(0); // double-NUL terminator
    let df = DROPFILES {
        pFiles: size_of::<DROPFILES>() as u32,
        pt: windows::Win32::Foundation::POINT { x: 0, y: 0 },
        fNC: BOOL(0),
        fWide: BOOL(1),
    };
    let mut buf = Vec::with_capacity(size_of::<DROPFILES>() + wide.len() * 2);
    buf.extend_from_slice(unsafe { std::slice::from_raw_parts(&df as *const _ as *const u8, size_of::<DROPFILES>()) });
    buf.extend_from_slice(unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) });

    unsafe {
        let mut opened = false;
        for _ in 0..3 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        if !opened {
            return None;
        }
        let _ = EmptyClipboard();
        let mem = GlobalAlloc(GMEM_MOVEABLE, buf.len()).ok()?;
        let ptr = GlobalLock(mem);
        std::ptr::copy_nonoverlapping(buf.as_ptr(), ptr as *mut u8, buf.len());
        let _ = GlobalUnlock(mem);
        let ok = SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(mem.0))).is_ok();
        let _ = CloseClipboard();
        ok.then_some(())
    }
}

/// Move a file or folder to the Windows Recycle Bin (undoable).
pub fn trash_path(path: &Path) -> Result<(), String> {
    use windows::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW,
    };
    let mut from: Vec<u16> = path.display().to_string().encode_utf16().collect();
    from.push(0);
    from.push(0);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    if code == 0 && !op.fAnyOperationsAborted.as_bool() {
        Ok(())
    } else {
        Err(format!("Couldn't move to Recycle Bin (code {code})"))
    }
}

pub fn delete_permanently(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        std::fs::remove_dir_all(path).map_err(|e| e.to_string())
    } else {
        std::fs::remove_file(path).map_err(|e| e.to_string())
    }
}

pub fn rename_path(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err("Invalid name".into());
    }
    if trimmed.contains('\\') || trimmed.contains('/') || trimmed.contains(':') {
        return Err("Name cannot contain \\ / or :".into());
    }
    let parent = path.parent().ok_or("No parent folder")?;
    let dest = parent.join(trimmed);
    if dest.exists() && dest != path {
        return Err("A file with that name already exists".into());
    }
    std::fs::rename(path, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

pub fn show_properties(path: &Path) {
    use windows::Win32::UI::{
        Shell::{SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_SHOW,
    };
    use windows::core::HSTRING;
    let verb = HSTRING::from("properties");
    let file = HSTRING::from(path.display().to_string());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOW.0,
        ..Default::default()
    };
    unsafe {
        let _ = ShellExecuteExW(&mut info);
    }
}

pub fn run_as_admin(path: &Path, args: Option<&str>) -> Result<(), String> {
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    use windows::core::HSTRING;
    let verb = HSTRING::from("runas");
    let file = HSTRING::from(path.display().to_string());
    let params = args.map(HSTRING::from);
    let params_ptr = params.as_ref().map(|h| PCWSTR(h.as_ptr())).unwrap_or(PCWSTR::null());
    let res = unsafe { ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(file.as_ptr()), params_ptr, PCWSTR::null(), SW_SHOWNORMAL) };
    if res.0 as isize > 32 {
        Ok(())
    } else {
        Err("Windows refused elevation".into())
    }
}

/// Extract an archive using Windows' built-in `tar.exe` (libarchive: zip, 7z, rar, tar).
pub fn extract_archive(path: &Path, to_subfolder: bool) -> Result<PathBuf, String> {
    use std::os::windows::process::CommandExt;
    let parent = path.parent().ok_or("No parent folder")?;
    let dest = if to_subfolder {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("extracted");
        let d = parent.join(stem);
        std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
        d
    } else {
        parent.to_path_buf()
    };
    let out = std::process::Command::new("tar.exe")
        .arg("-xf")
        .arg(path)
        .arg("-C")
        .arg(&dest)
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(dest)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Compress a file or folder to a sibling `.zip` using Windows' built-in `tar.exe`.
pub fn compress_to_zip(path: &Path) -> Result<PathBuf, String> {
    use std::os::windows::process::CommandExt;
    let parent = path.parent().ok_or("No parent folder")?;
    let name = path.file_name().ok_or("Invalid path")?;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("archive");
    let mut dest = parent.join(format!("{stem}.zip"));
    let mut i = 2;
    while dest.exists() {
        dest = parent.join(format!("{stem} ({i}).zip"));
        i += 1;
    }
    let out = std::process::Command::new("tar.exe")
        .args(["-a", "-c", "-f"])
        .arg(&dest)
        .arg("-C")
        .arg(parent)
        .arg(name)
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(dest)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

// ---------- Git helpers ----------

pub fn git_remote_url(repo: &Path) -> Option<String> {
    let config = std::fs::read_to_string(repo.join(r".git\config")).ok()?;
    parse_git_config_origin(&config)
}

fn parse_git_config_origin(config: &str) -> Option<String> {
    let mut in_origin = false;
    for line in config.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_origin = t.eq_ignore_ascii_case("[remote \"origin\"]");
            continue;
        }
        if in_origin {
            if let Some(rest) = t.strip_prefix("url") {
                let raw = rest.trim().strip_prefix('=')?.trim();
                let https = if let Some(ssh) = raw.strip_prefix("git@") {
                    if let Some((host, path)) = ssh.split_once(':') {
                        format!("https://{host}/{path}")
                    } else {
                        return None;
                    }
                } else if raw.starts_with("http://") || raw.starts_with("https://") {
                    raw.to_string()
                } else {
                    return None;
                };
                return Some(https.trim_end_matches(".git").to_string());
            }
        }
    }
    None
}

pub fn git_status_summary(repo: &Path) -> String {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["status", "-sb"])
        .creation_flags(0x0800_0000)
        .output();
    let Ok(out) = out else {
        return "git not available".into();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    let branch = lines
        .next()
        .and_then(|l| l.strip_prefix("## "))
        .unwrap_or("unknown");
    let dirty = lines.filter(|l| !l.trim().is_empty()).count();
    if dirty == 0 {
        format!("{branch} · clean")
    } else {
        format!("{branch} · {dirty} changed")
    }
}

// ---------- Window management ----------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowSnap {
    Left,
    Right,
    Center,
}

pub fn window_pid(hwnd: isize) -> Option<u32> {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(HWND(hwnd as _), Some(&mut pid));
    }
    (pid != 0).then_some(pid)
}

pub fn close_window(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::WM_CLOSE;
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

pub fn minimize_window(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::SW_MINIMIZE;
    unsafe {
        let _ = ShowWindow(HWND(hwnd as _), SW_MINIMIZE);
    }
}

pub fn toggle_maximize_window(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{IsZoomed, SW_MAXIMIZE};
    let h = HWND(hwnd as _);
    unsafe {
        let cmd = if IsZoomed(h).as_bool() { SW_RESTORE } else { SW_MAXIMIZE };
        let _ = ShowWindow(h, cmd);
    }
}

/// Toggle `HWND_TOPMOST` and return the new pinned state.
pub fn toggle_always_on_top(hwnd: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, WS_EX_TOPMOST,
    };
    let h = HWND(hwnd as _);
    unsafe {
        let is_top = (GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0;
        let insert = if is_top { HWND_NOTOPMOST } else { HWND_TOPMOST };
        let _ = SetWindowPos(h, Some(insert), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        !is_top
    }
}

pub fn snap_window(hwnd: isize, snap: WindowSnap) {
    use windows::Win32::{
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
        UI::WindowsAndMessaging::{IsZoomed, SWP_NOZORDER, SetWindowPos},
    };
    let h = HWND(hwnd as _);
    unsafe {
        let monitor = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        if IsIconic(h).as_bool() || IsZoomed(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let work = info.rcWork;
        let w = work.right - work.left;
        let ht = work.bottom - work.top;
        let (x, y, cw, ch) = match snap {
            WindowSnap::Left => (work.left, work.top, w / 2, ht),
            WindowSnap::Right => (work.left + w / 2, work.top, w / 2, ht),
            WindowSnap::Center => {
                let cw = (w * 72) / 100;
                let ch = (ht * 80) / 100;
                (work.left + (w - cw) / 2, work.top + (ht - ch) / 2, cw, ch)
            }
        };
        let _ = SetWindowPos(h, None, x, y, cw, ch, SWP_NOZORDER);
        focus_window(hwnd);
    }
}

// ---------- Password-safe clipboard check & persistent history ----------

/// True when a password manager marked the current clipboard item as excluded from history.
#[allow(dead_code)]
pub fn clipboard_is_excluded() -> bool {
    use windows::Win32::System::DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW};
    unsafe {
        let exclude = RegisterClipboardFormatW(windows::core::w!("ExcludeClipboardContentFromMonitorProcessing"));
        if exclude != 0 && IsClipboardFormatAvailable(exclude).is_ok() {
            return true;
        }
        let legacy = RegisterClipboardFormatW(windows::core::w!("Clipboard Viewer Ignore"));
        legacy != 0 && IsClipboardFormatAvailable(legacy).is_ok()
    }
}

pub const CLIP_MAX_UNPINNED: usize = 200;
pub const CLIP_MAX_ITEM_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipEntry {
    pub text: String,
    pub pinned: bool,
}

fn clipboard_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"arklight\clipboard.json"))
}

static CLIP_SAVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CLIP_SAVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Persistent, password-safe clipboard history: pinned first, then newest unpinned (capped at 200).
/// Single items larger than 64 KB are never persisted to keep startup instant.
#[derive(Default, Clone, Debug)]
pub struct ClipHistory(pub Vec<ClipEntry>);

impl ClipHistory {
    pub fn load() -> Self {
        let Some(path) = clipboard_file() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::from_json(&text)
    }

    pub fn from_json(text: &str) -> Self {
        let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(text) else {
            return Self::default();
        };
        let mut pinned = Vec::new();
        let mut unpinned = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for item in items {
            let Some(t) = item["text"].as_str() else { continue };
            if t.trim().is_empty() || t.len() > CLIP_MAX_ITEM_BYTES {
                continue;
            }
            let is_pinned = item["pinned"].as_bool().unwrap_or(false);
            if !seen.insert(t.to_string()) {
                continue;
            }
            let entry = ClipEntry { text: t.to_string(), pinned: is_pinned };
            if is_pinned {
                pinned.push(entry);
            } else if unpinned.len() < CLIP_MAX_UNPINNED {
                unpinned.push(entry);
            }
        }
        pinned.extend(unpinned);
        Self(pinned)
    }

    pub fn to_json(&self) -> String {
        let mut unpinned = 0usize;
        let mut arr: Vec<serde_json::Value> = Vec::with_capacity(self.0.len());
        // Always emit pinned first, then unpinned (capped at CLIP_MAX_UNPINNED, skipping > 64 KB).
        for c in self.0.iter().filter(|c| c.pinned) {
            if !c.text.trim().is_empty() && c.text.len() <= CLIP_MAX_ITEM_BYTES {
                arr.push(serde_json::json!({"text": c.text, "pinned": true}));
            }
        }
        for c in self.0.iter().filter(|c| !c.pinned) {
            if c.text.trim().is_empty() || c.text.len() > CLIP_MAX_ITEM_BYTES {
                continue;
            }
            if unpinned >= CLIP_MAX_UNPINNED {
                break;
            }
            unpinned += 1;
            arr.push(serde_json::json!({"text": c.text, "pinned": false}));
        }
        serde_json::to_string(&arr).unwrap_or_else(|_| "[]".into())
    }

    /// Atomically write clipboard history to `path` via a sibling temp file + rename.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = self.to_json();
        let seq = CLIP_SAVE_SEQ.load(std::sync::atomic::Ordering::Relaxed);
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "clipboard.json".into());
        let tmp = path.with_file_name(format!("{file_name}.tmp.{}.{seq}", std::process::id()));
        std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        Ok(())
    }

    pub fn save_async(&self) {
        use std::sync::atomic::Ordering;
        let Some(path) = clipboard_file() else { return };
        let seq = CLIP_SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        let snapshot = self.clone();
        std::thread::spawn(move || {
            let _guard = CLIP_SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            if CLIP_SAVE_SEQ.load(Ordering::SeqCst) != seq {
                return;
            }
            let _ = snapshot.save_to(&path);
        });
    }

    /// Insert or bump `text` to the top of its section. Returns `true` iff the list changed.
    #[allow(dead_code)]
    pub fn insert(&mut self, text: String) -> bool {
        if text.trim().is_empty() || text.len() > CLIP_MAX_ITEM_BYTES {
            return false;
        }
        if let Some(pos) = self.0.iter().position(|c| c.text == text) {
            let pinned_count = self.0.iter().take_while(|c| c.pinned).count();
            let target_pos = if self.0[pos].pinned { 0 } else { pinned_count };
            if pos == target_pos {
                return false;
            }
            let existing = self.0.remove(pos);
            let pinned_count = self.0.iter().take_while(|c| c.pinned).count();
            if existing.pinned {
                self.0.insert(0, existing);
            } else {
                self.0.insert(pinned_count, existing);
            }
            return true;
        }
        let pinned_count = self.0.iter().take_while(|c| c.pinned).count();
        self.0.insert(pinned_count, ClipEntry { text, pinned: false });
        // Keep all pinned items plus at most CLIP_MAX_UNPINNED unpinned items.
        let mut unpinned = 0usize;
        self.0.retain(|c| {
            if c.pinned {
                true
            } else {
                unpinned += 1;
                unpinned <= CLIP_MAX_UNPINNED
            }
        });
        true
    }

    pub fn toggle_pin(&mut self, text: &str) -> bool {
        let Some(pos) = self.0.iter().position(|c| c.text == text) else {
            return false;
        };
        let mut item = self.0.remove(pos);
        item.pinned = !item.pinned;
        let now_pinned = item.pinned;
        let pinned_count = self.0.iter().take_while(|c| c.pinned).count();
        if now_pinned {
            self.0.insert(0, item);
        } else {
            self.0.insert(pinned_count, item);
        }
        now_pinned
    }

    pub fn remove(&mut self, text: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|c| c.text != text);
        self.0.len() != before
    }

    pub fn clear_unpinned(&mut self) -> bool {
        let before = self.0.len();
        self.0.retain(|c| c.pinned);
        self.0.len() != before
    }
}

// ---------- Frecency store ----------

fn frecency_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"arklight\frecency.json"))
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Default, Clone)]
pub struct Frecency {
    entries: HashMap<String, (u32, u64)>,
}

impl Frecency {
    pub fn load() -> Self {
        let Some(path) = frecency_file() else { return Self::default() };
        let Ok(text) = std::fs::read_to_string(path) else { return Self::default() };
        let entries = serde_json::from_str::<HashMap<String, (u32, u64)>>(&text).unwrap_or_default();
        Self { entries }
    }

    pub fn record(&mut self, key: &str) {
        let now = unix_now();
        let entry = self.entries.entry(key.to_lowercase()).or_insert((0, now));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = now;
    }

    /// Small ranking bonus so frequently/recently picked entries rise within the same match tier.
    pub fn bonus(&self, key: &str) -> u32 {
        let Some(&(count, last)) = self.entries.get(&key.to_lowercase()) else {
            return 0;
        };
        let age_days = unix_now().saturating_sub(last) / 86_400;
        let recency = match age_days {
            0 => 40,
            1..=3 => 25,
            4..=14 => 12,
            _ => 4,
        };
        count.min(20) * 6 + recency
    }

    pub fn save_async(&self) {
        let Some(path) = frecency_file() else { return };
        let snapshot = self.entries.clone();
        std::thread::spawn(move || {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string(&snapshot) {
                let _ = std::fs::write(path, json);
            }
        });
    }
}

// ---------- Launcher visual & window preferences ----------

fn prefs_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"arklight\prefs.json"))
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LauncherPrefs {
    /// Custom glass opacity (`0.12..=0.92`). `None` uses the airy Liquid Glass default synced to Smooth's tint.
    #[serde(default)]
    pub opacity: Option<f32>,
    /// Remembered top-left launcher origin in logical pixels (`None` = centered on screen).
    #[serde(default)]
    pub pos: Option<(f32, f32)>,
}

impl LauncherPrefs {
    pub fn load() -> Self {
        let Some(path) = prefs_file() else { return Self::default() };
        let Ok(text) = std::fs::read_to_string(path) else { return Self::default() };
        serde_json::from_str::<Self>(&text).unwrap_or_default()
    }

    pub fn save_async(&self) {
        let Some(path) = prefs_file() else { return };
        let snapshot = self.clone();
        std::thread::spawn(move || {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string_pretty(&snapshot) {
                let _ = std::fs::write(path, format!("{json}\n"));
            }
        });
    }
}
