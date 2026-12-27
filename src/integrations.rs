//! Tier 2: things on this PC: the local LLM, PhoneBox, games and projects.

use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde_json::{Value, json};

use crate::{Entry, Target};

/// Any OpenAI-compatible server (Pyroclast / llama.cpp, LM Studio, Ollama's /v1).
/// Override with ARKLIGHT_LLM_URL / ARKLIGHT_LLM_MODEL.
fn llm_url() -> String {
    std::env::var("ARKLIGHT_LLM_URL").unwrap_or_else(|_| "http://127.0.0.1:11437".into())
}
/// The model to ask for: ARKLIGHT_LLM_MODEL, or else the first one the server lists.
fn llm_model() -> String {
    std::env::var("ARKLIGHT_LLM_MODEL").ok().or_else(listed_model).unwrap_or_else(|| "default".into())
}
fn listed_model() -> Option<String> {
    let resp = ureq::get(&format!("{}/v1/models", llm_url())).timeout(std::time::Duration::from_secs(3)).call().ok()?;
    first_model(&resp.into_json().ok()?)
}
fn first_model(list: &Value) -> Option<String> {
    list["data"][0]["id"].as_str().map(str::to_string)
}
const PHONEBOX: &str = "http://127.0.0.1:8765/api";
/// Optional on/off and game-mode scripts for the LLM; the commands only show when this folder exists.
fn router_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(r"llama-cpp\router")
}

fn entry(label: impl Into<String>, detail: impl Into<String>, target: Target) -> Entry {
    Entry { label: label.into().into(), detail: detail.into().into(), target }
}

// ---------- local LLM ----------

pub fn game_mode_on() -> bool {
    router_dir().join("game-mode.on").exists()
}

/// One question and its answer in the chat.
#[derive(Default, Clone)]
pub struct Turn {
    pub question: String,
    pub answer: String,
    /// What the model is doing right now, e.g. "Searching the web: rust 1.100".
    pub status: Option<String>,
    pub done: bool,
}

/// The chat with the local LLM: what's shown, and the API messages behind it.
#[derive(Default)]
pub struct Chat {
    pub turns: Vec<Turn>,
    history: Vec<Value>,
}

impl Chat {
    pub fn busy(&self) -> bool {
        self.turns.last().is_some_and(|t| !t.done)
    }
}

fn tools() -> Value {
    json!([
        {"type": "function", "function": {
            "name": "web_search",
            "description": "Search the web (Bing). Use it for anything recent, factual or that you are unsure about.",
            "parameters": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}}},
        {"type": "function", "function": {
            "name": "fetch_page",
            "description": "Read the text of a web page, to check details from a search result.",
            "parameters": {"type": "object", "properties": {"url": {"type": "string"}}, "required": ["url"]}}}
    ])
}

/// Ask `question` as the next turn of `chat`, streaming into it. Blocking: run off the UI thread.
pub fn ask(question: String, chat: Arc<Mutex<Chat>>) {
    let set = |f: &dyn Fn(&mut Turn)| {
        if let Some(t) = chat.lock().unwrap().turns.last_mut() {
            f(t)
        }
    };
    let fail = |msg: &str| {
        set(&|t| {
            t.answer = msg.to_string();
            t.status = None;
            t.done = true;
        })
    };
    {
        let mut c = chat.lock().unwrap();
        c.turns.push(Turn { question: question.clone(), ..Default::default() });
        if c.history.is_empty() {
            c.history.push(json!({"role": "system", "content": format!(
                "You are a helpful assistant inside Arklight, a launcher on the user's Windows PC. Today is {}. \
                 You can search the web and read pages with your tools: use them for anything recent, any fact \
                 you are not sure of, prices, versions, news, or when asked. Cite sources as markdown links. \
                 Answer directly and plainly; use short paragraphs or lists, and markdown.", today())}));
        }
        c.history.push(json!({"role": "user", "content": question}));
    }
    if game_mode_on() {
        return fail("Your local LLM is off because game mode is on. Type `llm on` to start it, then ask again.");
    }
    let model = llm_model();
    for _round in 0..6 {
        let messages = chat.lock().unwrap().history.clone();
        let body = json!({
            "model": model,
            "stream": true,
            "max_tokens": 2000,
            "messages": messages,
            "tools": tools(),
            "reasoning_effort": "low",
            "chat_template_kwargs": {"enable_thinking": false},
        });
        // The router loads the model on demand, which can take ~40 s the first time.
        let response = match ureq::post(&format!("{}/v1/chat/completions", llm_url()))
            .timeout(std::time::Duration::from_secs(240))
            .send_json(body)
        {
            Ok(r) => r,
            Err(ureq::Error::Transport(_)) => return fail(&format!(
                "No local LLM is answering at {}. Start one (Pyroclast, llama.cpp, LM Studio or Ollama) or set ARKLIGHT_LLM_URL.",
                llm_url()
            )),
            Err(e) => return fail(&format!("The local LLM answered with an error: {e}")),
        };
        let mut text = String::new();
        let mut calls: Vec<(String, String, String)> = Vec::new(); // id, name, arguments
        for line in BufReader::new(response.into_reader()).lines() {
            let Ok(line) = line else { break };
            let Some(data) = line.strip_prefix("data: ") else { continue };
            if data.trim() == "[DONE]" {
                break;
            }
            let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
            let delta = &v["choices"][0]["delta"];
            if delta["reasoning_content"].as_str().is_some_and(|s| !s.is_empty())
                && text.is_empty()
                && calls.is_empty()
            {
                set(&|t| {
                    if t.status.as_deref() != Some("Thinking…") {
                        t.status = Some("Thinking…".into());
                    }
                });
            }
            if let Some(piece) = delta["content"].as_str()
                && !piece.is_empty() {
                    text.push_str(piece);
                    set(&|t| {
                        t.answer.push_str(piece);
                        t.status = None;
                    });
                }
            for c in delta["tool_calls"].as_array().into_iter().flatten() {
                set(&|t| {
                    if t.status.as_deref() == Some("Thinking…") {
                        t.status = None;
                    }
                });
                let i = c["index"].as_u64().unwrap_or(0) as usize;
                if calls.len() <= i {
                    calls.resize(i + 1, Default::default());
                }
                if let Some(id) = c["id"].as_str() {
                    calls[i].0 = id.to_string();
                }
                if let Some(n) = c["function"]["name"].as_str() {
                    calls[i].1.push_str(n);
                }
                if let Some(a) = c["function"]["arguments"].as_str() {
                    calls[i].2.push_str(a);
                }
            }
        }
        let mut c = chat.lock().unwrap();
        if calls.is_empty() {
            c.history.push(json!({"role": "assistant", "content": text}));
            drop(c);
            return set(&|t| {
                t.status = None;
                t.done = true;
            });
        }
        let tool_calls: Vec<Value> = calls
            .iter()
            .map(|(id, name, args)| json!({"id": id, "type": "function", "function": {"name": name, "arguments": args}}))
            .collect();
        c.history.push(json!({"role": "assistant", "content": text, "tool_calls": tool_calls}));
        drop(c);
        for (id, name, args) in calls {
            let args: Value = serde_json::from_str(&args).unwrap_or_default();
            let result = match name.as_str() {
                "web_search" => {
                    let q = args["query"].as_str().unwrap_or_default().to_string();
                    set(&|t| t.status = Some(format!("Searching the web: {q}")));
                    web_search(&q)
                }
                "fetch_page" => {
                    let url = args["url"].as_str().unwrap_or_default().to_string();
                    set(&|t| t.status = Some(format!("Reading {url}")));
                    fetch_page(&url)
                }
                other => format!("Unknown tool {other}"),
            };
            chat.lock().unwrap().history.push(json!({"role": "tool", "tool_call_id": id, "content": result}));
        }
        set(&|t| {
            if !t.answer.is_empty() && !t.answer.ends_with("\n\n") {
                t.answer.push_str("\n\n");
            }
        });
    }
    set(&|t| {
        t.status = None;
        t.done = true;
    });
}

/// Today as YYYY-MM-DD (civil-from-days, Howard Hinnant), to avoid a date crate.
fn today() -> String {
    let days = smooth_platform::util::now() / 86400;
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y}-{m:02}-{d:02}")
}

const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36";

fn web_search(query: &str) -> String {
    let url = format!("https://www.bing.com/search?setlang=en&q={}", crate::extras::percent_encode(query));
    // Without browser-like headers Bing answers some queries with an empty "no results" page.
    let html = match ureq::get(&url)
        .set("User-Agent", BROWSER_UA)
        .set("Accept", "text/html,application/xhtml+xml")
        .set("Accept-Language", "en-US,en;q=0.9")
        .timeout(std::time::Duration::from_secs(10))
        .call()
    {
        Ok(r) => r.into_string().unwrap_or_default(),
        Err(e) => return format!("Search failed: {e}"),
    };
    let results = parse_bing(&html);
    if results.is_empty() {
        return "No results.".into();
    }
    results.iter().map(|(t, u, s)| format!("- {t}\n  {u}\n  {s}")).collect::<Vec<_>>().join("\n")
}

/// (title, url, snippet) for each organic Bing result.
fn parse_bing(html: &str) -> Vec<(String, String, String)> {
    html.split("<li class=\"b_algo\"")
        .skip(1)
        .take(8)
        .filter_map(|block| {
            let between = |a: &str, b: &str| -> Option<&str> {
                let i = block.find(a)? + a.len();
                let j = block[i..].find(b)? + i;
                Some(&block[i..j])
            };
            // "<h2 …>" may carry attributes: drop up to its closing '>'.
            let h2 = between("<h2", "</h2>")?;
            let title = strip_tags(&h2[h2.find('>')? + 1..]);
            let url = strip_tags(between("<cite>", "</cite>").unwrap_or_default()).replace(" › ", "/");
            let snippet = block.find("b_caption").and_then(|i| {
                let rest = &block[i..];
                let p = rest.find("<p")?;
                let gt = rest[p..].find('>')? + p + 1;
                let end = rest[gt..].find("</p>")? + gt;
                Some(strip_tags(&rest[gt..end]))
            });
            Some((title, url, snippet.unwrap_or_default()))
        })
        .filter(|(t, _, _)| !t.is_empty())
        .collect()
}

fn fetch_page(url: &str) -> String {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return "Only http(s) pages can be read.".into();
    }
    let html = match ureq::get(url).set("User-Agent", BROWSER_UA).timeout(std::time::Duration::from_secs(12)).call() {
        Ok(r) => r.into_string().unwrap_or_default(),
        Err(e) => return format!("Could not read the page: {e}"),
    };
    let mut text = strip_tags(&drop_blocks(&html, &["script", "style", "noscript", "svg", "head"]));
    if text.len() > 8000 {
        let cut = (0..=8000).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
        text.truncate(cut);
    }
    text
}

/// Remove `<tag …>…</tag>` blocks whose text is never content.
fn drop_blocks(html: &str, tags: &[&str]) -> String {
    let mut out = html.to_string();
    for tag in tags {
        let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
        loop {
            let lower = out.to_ascii_lowercase();
            let Some(i) = lower.find(&open) else { break };
            let Some(j) = lower[i..].find(&close) else { break };
            out.replace_range(i..i + j + close.len(), " ");
        }
    }
    out
}

fn strip_tags(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                text.push(' ');
            }
            _ if !in_tag => text.push(ch),
            _ => {}
        }
    }
    let text = text
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&#0183;", "·");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Switches and dashboard for the local LLM.
pub fn llm_entries() -> Vec<Entry> {
    let ui_url = format!("{}/ui", llm_url().trim_end_matches('/'));
    let mut out = vec![entry(
        "Open Pyroclast Telemetry UI",
        ui_url.clone(),
        Target::OpenUrl(ui_url),
    )];
    let script = |file: &str, args: &[&str]| {
        let mut a = vec!["-NoProfile".to_string(), "-ExecutionPolicy".into(), "Bypass".into(), "-File".into()];
        a.push(router_dir().join(file).display().to_string());
        a.extend(args.iter().map(|s| s.to_string()));
        Target::Run("powershell.exe".into(), a)
    };
    if router_dir().exists() {
        out.push(entry("LLM on", "Load Muse Glimmer on the GPU", script("phonebox-llm.ps1", &["-Action", "on"])));
        out.push(entry("LLM off", "Free the GPU", script("phonebox-llm.ps1", &["-Action", "off"])));
        out.push(entry("Toggle game mode", "Stops or allows local models", script("game-mode.ps1", &[])));
    }
    out
}

// ---------- PhoneBox ----------

/// PhoneBox shortcuts that just open an app Arklight already lists, or that need a value.
const PHONEBOX_SKIP: [&str; 15] = [
    "terminal", "explorer", "vscode", "browser", "spotify", "calc", "settings", "lock", "discord",
    "league", "steam", "llm", "llm-off", "poe-go", "poe-wh",
];

pub fn phonebox_entries() -> Vec<Entry> {
    let Ok(resp) = ureq::get(&format!("{PHONEBOX}/config")).timeout(std::time::Duration::from_secs(2)).call() else {
        return Vec::new();
    };
    let Ok(v) = resp.into_json::<Value>() else { return Vec::new() };
    parse_phonebox(&v["config"])
}

fn parse_phonebox(config: &Value) -> Vec<Entry> {
    let mut out = Vec::new();
    for s in config["shortcuts"].as_array().into_iter().flatten() {
        let (Some(id), Some(label)) = (s["id"].as_str(), s["label"].as_str()) else { continue };
        // mp-* (play/pause/next/prev) are covered by Arklight's own media-key rows.
        if PHONEBOX_SKIP.contains(&id) || id.starts_with("mp-") {
            continue;
        }
        let label = match id {
            _ if id.starts_with("pl-") || id.starts_with("sp-") => format!("Spotify: {label}"),
            _ => label.to_string(),
        };
        out.push(entry(label, "", Target::Post(format!("{PHONEBOX}/run/{id}"), String::new())));
    }
    for p in config["pages"].as_array().into_iter().flatten() {
        let (Some(id), Some(title)) = (p["id"].as_str(), p["title"].as_str()) else { continue };
        out.push(entry(format!("Phone: {title} page"), "Show it on the desk panel", Target::Post(format!("{PHONEBOX}/goto/{id}"), String::new())));
    }
    out
}

pub fn notify_target(text: &str) -> Target {
    Target::Post(format!("{PHONEBOX}/notify"), text.to_string())
}

/// POST to PhoneBox. Blocking: run off the UI thread.
pub fn post(url: &str, body: &str) {
    let _ = ureq::post(url)
        .timeout(std::time::Duration::from_secs(5))
        .set("Content-Type", "text/plain")
        .send_string(body);
}

// ---------- games ----------

#[derive(Clone, Debug, PartialEq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub elevated: bool,
    pub exe_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GameInfo {
    pub launch_url: String,
    pub icon: Option<PathBuf>,
    pub install_dir: Option<PathBuf>,
    pub store_url: Option<String>,
    pub library_url: Option<String>,
    pub source: &'static str,
}

/// Installed Steam games, with the small icon Steam keeps in its library cache.
pub fn steam_games() -> Vec<Entry> {
    steam_games_in(&steam_dir())
}

/// Where Steam says it is, or else its usual place.
fn steam_dir() -> PathBuf {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;
    smooth_platform::util::reg_text(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath")
        .map(|p| PathBuf::from(p.replace('/', "\\")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)\Steam"))
}

fn steam_games_in(steam: &Path) -> Vec<Entry> {
    let vdf = std::fs::read_to_string(steam.join(r"steamapps\libraryfolders.vdf")).unwrap_or_default();
    let mut libraries = vdf_values(&vdf, "path");
    if libraries.is_empty() {
        libraries.push(steam.display().to_string());
    }
    let mut games = Vec::new();
    for lib in libraries {
        let Ok(dir) = std::fs::read_dir(Path::new(&lib).join("steamapps")) else { continue };
        for f in dir.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            if !(name.starts_with("appmanifest_") && name.ends_with(".acf")) {
                continue;
            }
            let acf = std::fs::read_to_string(f.path()).unwrap_or_default();
            let (Some(id), Some(title)) = (vdf_values(&acf, "appid").pop(), vdf_values(&acf, "name").pop()) else { continue };
            // Tools and runtimes, not games.
            if title.starts_with("Steamworks") || title.contains("Redistributable") || title.starts_with("Proton") {
                continue;
            }
            let install_dir = vdf_values(&acf, "installdir")
                .pop()
                .map(|d| Path::new(&lib).join("steamapps").join("common").join(d))
                .filter(|p| p.exists());
            let icon = steam_icon(steam, &id);
            games.push(entry(
                title,
                "Steam",
                Target::Game(GameInfo {
                    launch_url: format!("steam://rungameid/{id}"),
                    icon,
                    install_dir,
                    store_url: Some(format!("https://store.steampowered.com/app/{id}")),
                    library_url: Some(format!("steam://nav/games/details/{id}")),
                    source: "Steam",
                }),
            ));
        }
    }
    games
}

/// Steam's small square icon: the hash-named .jpg in librarycache\<id>.
fn steam_icon(steam: &Path, id: &str) -> Option<PathBuf> {
    std::fs::read_dir(steam.join(r"appcache\librarycache").join(id))
        .ok()?
        .flatten()
        .map(|f| f.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jpg")).find(|p| p.file_stem().is_some_and(|s| s.len() == 40))
}

/// The quoted values of `key` in a Valve KeyValues (.vdf/.acf) file.
fn vdf_values(text: &str, key: &str) -> Vec<String> {
    let needle = format!("\"{key}\"");
    text.lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix(&needle)?.trim();
            Some(rest.trim_matches('"').replace("\\\\", "\\"))
        })
        .collect()
}

pub fn epic_games() -> Vec<Entry> {
    let data = std::env::var_os("ProgramData").map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from);
    let Ok(dir) = std::fs::read_dir(data.join(r"Epic\EpicGamesLauncher\Data\Manifests")) else { return Vec::new() };
    dir.flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "item"))
        .filter_map(|f| {
            let v: Value = serde_json::from_str(&std::fs::read_to_string(f.path()).ok()?).ok()?;
            let url = format!(
                "com.epicgames.launcher://apps/{}%3A{}%3A{}?action=launch&silent=true",
                v["CatalogNamespace"].as_str()?, v["CatalogItemId"].as_str()?, v["AppName"].as_str()?
            );
            let install_location = PathBuf::from(v["InstallLocation"].as_str()?);
            let exe = install_location.join(v["LaunchExecutable"].as_str()?);
            let install_dir = install_location.exists().then_some(install_location);
            Some(entry(
                v["DisplayName"].as_str()?,
                "Epic Games",
                Target::Game(GameInfo {
                    launch_url: url,
                    icon: Some(exe),
                    install_dir,
                    store_url: None,
                    library_url: None,
                    source: "Epic Games",
                }),
            ))
        })
        .collect()
}

// ---------- projects ----------

/// Git folders up to two levels under the home folder (and under Documents and Projects).
pub fn projects() -> Vec<Entry> {
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else { return Vec::new() };
    let mut found = Vec::new();
    let mut scan = |root: &Path, depth: usize| {
        let mut stack = vec![(root.to_path_buf(), 0)];
        while let Some((dir, d)) = stack.pop() {
            let Ok(read) = std::fs::read_dir(&dir) else { continue };
            for e in read.flatten().filter(|e| e.path().is_dir()) {
                let p = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || name == "AppData" || name == "node_modules" {
                    continue;
                }
                if p.join(".git").exists() {
                    found.push(p);
                } else if d + 1 < depth {
                    stack.push((p, d + 1));
                }
            }
        }
    };
    scan(&home, 2);
    scan(&home.join("Documents"), 2);
    scan(&home.join("Projects"), 2);
    found.sort();
    found.dedup();
    found
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
            entry(name, p.display().to_string(), Target::Project(p))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_vdf_values() {
        let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"1005300\"\n\t\"name\"\t\t\"The Jackbox Party Pack 6\"\n}";
        assert_eq!(vdf_values(acf, "appid"), ["1005300"]);
        assert_eq!(vdf_values(acf, "name"), ["The Jackbox Party Pack 6"]);
        assert_eq!(vdf_values("\t\"path\"\t\t\"D:\\\\Games\\\\Steam\"", "path"), [r"D:\Games\Steam"]);
    }

    #[test]
    fn parses_bing_results_and_strips_html() {
        let html = r#"<ol><li class="b_algo" data-id><h2><a href="x"><strong>Rust</strong> Programming</a></h2>
            <cite>https://www.rust-lang.org › learn</cite><div class="b_caption"><p class="c">Fast &amp; safe.</p></div></li></ol>"#;
        let r = parse_bing(html);
        assert_eq!(r, [("Rust Programming".to_string(), "https://www.rust-lang.org/learn".to_string(), "Fast & safe.".to_string())]);
        assert_eq!(strip_tags(&drop_blocks("<p>a<script>x()</script> b</p>", &["script"])), "a b");
        assert_eq!(today().len(), 10);
    }

    /// Needs Argus running with AI access on.
    #[test]
    #[ignore]
    fn lists_processes_from_running_argus() {
        let rows = process_entries("mem");
        assert!(rows[0].label.starts_with("CPU "), "{:?}", rows[0]);
        assert!(rows.len() > 5 && matches!(rows[1].target, Target::Process(..)));
        eprintln!("{}\n{} | {}", rows[0].label, rows[1].label, rows[1].detail);
        let Target::Process(ref info) = rows[1].target else { unreachable!() };
        assert!(process_path(info.pid).is_some());
    }

    #[test]
    fn parses_argus_processes() {
        let list = json!({"processes": [
            {"pid": 42, "name": "chrome.exe", "cpuPercent": 12.34, "memoryMiB": 2048.0, "gpuPercent": 5.0},
            {"pid": 7, "name": "idle.exe", "cpuPercent": 0.0, "memoryMiB": 3.0, "gpuPercent": 0.2, "flags": ["elevated"]},
            {"name": "no pid"}
        ]});
        let rows = parse_processes(&list, false);
        assert_eq!(rows.len(), 2);
        let Target::Process(ref p0) = rows[0].target else { panic!("expected Process") };
        assert_eq!((p0.pid, p0.name.as_str(), p0.elevated), (42, "chrome.exe", false));
        assert_eq!(rows[0].detail.as_ref(), "12.3% CPU · 2.0 GB · 5% GPU · PID 42");
        let Target::Process(ref p1) = rows[1].target else { panic!("expected Process") };
        assert_eq!((p1.pid, p1.name.as_str(), p1.elevated), (7, "idle.exe", true));
        assert_eq!(rows[1].detail.as_ref(), "0.0% CPU · 3 MB · PID 7 · admin");
    }

    #[test]
    fn formats_process_details() {
        let detail = json!({
            "pid": 1234,
            "name": "chrome.exe",
            "path": r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            "publisher": "Google LLC",
            "version": "130.0",
            "cpuPercent": 4.2,
            "memoryMiB": 512.0,
            "gpuPercent": 1.5,
            "threads": 28,
            "handles": 900,
            "parentPid": 100,
            "children": [{"pid": 2}, {"pid": 3}],
            "windows": ["Example - Google Chrome"],
            "flags": ["elevated"]
        });
        let text = format_process_details(&detail, "chrome.exe", 1234);
        assert!(text.contains("chrome.exe"));
        assert!(text.contains("1234"));
        assert!(text.contains("Google LLC"));
        assert!(text.contains("Example - Google Chrome"));
    }

    #[test]
    fn ends_a_process_only_if_the_name_still_matches() {
        let mut child = std::process::Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        assert!(kill(child.id(), "notepad.exe").is_err());
        assert_eq!(kill(child.id(), "PING.EXE"), Ok(()));
        assert!(!child.wait().unwrap().success());
    }

    #[test]
    fn maps_phonebox_shortcuts_and_pages() {
        let config = json!({
            "shortcuts": [{"id": "pl-morning", "label": "Morning mix"}, {"id": "terminal", "label": "Terminal"},
                          {"id": "lamp", "label": "Desk lamp"}],
            "pages": [{"id": "music", "title": "Music"}]
        });
        let labels: Vec<String> = parse_phonebox(&config).iter().map(|e| e.label.to_string()).collect();
        assert_eq!(labels, ["Spotify: Morning mix", "Desk lamp", "Phone: Music page"]);
    }

    #[test]
    fn finds_steam_games_but_not_tools() {
        let root = std::env::temp_dir().join(format!("arklight_steam_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let apps = root.join("steamapps");
        std::fs::create_dir_all(apps.join(r"common\Example Game")).unwrap();
        for (id, name) in [("10", "Example Game"), ("20", "Steamworks Common Redistributables")] {
            let acf = format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{id}\"\n\t\"name\"\t\t\"{name}\"\n\t\"installdir\"\t\t\"{name}\"\n}}\n");
            std::fs::write(apps.join(format!("appmanifest_{id}.acf")), acf).unwrap();
        }
        let games = steam_games_in(&root);
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(games.iter().map(|g| g.label.as_ref()).collect::<Vec<_>>(), ["Example Game"]);
        let Target::Game(ref game) = games[0].target else { panic!("expected a game") };
        assert_eq!(game.launch_url, "steam://rungameid/10");
        assert_eq!(game.install_dir.as_deref(), Some(apps.join(r"common\Example Game").as_path()));
    }

    #[test]
    fn takes_the_first_model_the_server_lists() {
        assert_eq!(first_model(&json!({"data": [{"id": "small"}, {"id": "large"}]})).as_deref(), Some("small"));
        assert_eq!(first_model(&json!({"data": []})), None);
    }

    #[test]
    fn includes_pyroclast_telemetry_ui_in_llm_entries() {
        let entries = llm_entries();
        let ui = entries
            .iter()
            .find(|e| e.label.as_ref() == "Open Pyroclast Telemetry UI")
            .expect("Pyroclast UI entry");
        let Target::OpenUrl(ref url) = ui.target else {
            panic!("expected Target::OpenUrl");
        };
        assert!(url.ends_with("/ui"), "got {url}");
    }

    #[test]
    fn parses_rtbit_torrents_response() {
        let resp = json!({
            "torrents": [
                {
                    "id": 0,
                    "info_hash": "aaaa",
                    "name": "Ubuntu 24.04.iso",
                    "output_folder": r"D:\Downloads\Ubuntu",
                    "stats": {
                        "state": "live",
                        "progress_bytes": 524_288_000,
                        "total_bytes": 1_048_576_000,
                        "finished": false,
                        "live": {
                            "download_speed": { "mbps": 12.5, "human_readable": "12.50 MiB/s" },
                            "upload_speed": { "mbps": 0.42, "human_readable": "0.42 MiB/s" }
                        }
                    }
                },
                {
                    "id": 1,
                    "info_hash": "bbbb",
                    "name": "ArchLinux.iso",
                    "output_folder": r"D:\Downloads\Arch",
                    "stats": {
                        "state": "paused",
                        "progress_bytes": 250,
                        "total_bytes": 1000,
                        "finished": false,
                        "live": null
                    }
                },
                {
                    "id": 2,
                    "info_hash": "cccc",
                    "name": "Blender-4.3.zip",
                    "output_folder": "",
                    "stats": {
                        "state": "live",
                        "progress_bytes": 1000,
                        "total_bytes": 1000,
                        "finished": true,
                        "live": {
                            "download_speed": { "mbps": 0.0, "human_readable": "0.00 MiB/s" },
                            "upload_speed": { "mbps": 1.25, "human_readable": "1.25 MiB/s" }
                        }
                    }
                }
            ],
            "total": 3
        });

        let all = parse_torrents(&resp, "");
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].label.as_ref(), "Ubuntu 24.04.iso");
        assert_eq!(all[0].detail.as_ref(), "50.0% · ↓ 12.50 MiB/s · ↑ 0.42 MiB/s · Downloading");
        let Target::Torrent(ref t0) = all[0].target else { panic!("expected Torrent") };
        assert_eq!(t0.id, "0");
        assert!(!t0.paused);
        assert_eq!(t0.output_folder, Some(PathBuf::from(r"D:\Downloads\Ubuntu")));

        assert_eq!(all[1].label.as_ref(), "ArchLinux.iso");
        assert_eq!(all[1].detail.as_ref(), "25.0% · Paused");
        let Target::Torrent(ref t1) = all[1].target else { panic!("expected Torrent") };
        assert!(t1.paused);

        assert_eq!(all[2].label.as_ref(), "Blender-4.3.zip");
        assert_eq!(all[2].detail.as_ref(), "100.0% · ↑ 1.25 MiB/s · Seeding");
        let Target::Torrent(ref t2) = all[2].target else { panic!("expected Torrent") };
        assert_eq!(t2.output_folder, None);

        let filtered = parse_torrents(&resp, "arch");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].label.as_ref(), "ArchLinux.iso");
    }
}

#[cfg(test)]
mod live {
    /// Hits Bing and a real page: run with `cargo test live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn searches_and_reads_the_web() {
        for q in ["rust programming language latest release", "weather london today", "windows 11 release notes"] {
            let r = super::web_search(q);
            assert!(r.lines().count() >= 6, "{q}: {r}");
        }
        let r = super::web_search("rust programming language latest release");
        println!("{r}");
        assert!(r.lines().count() >= 6, "{r}");
        let page = super::fetch_page("https://www.rust-lang.org/");
        println!("{}", &page[..page.len().min(300)]);
        assert!(page.contains("Rust"));
    }
}

// ---------- Argus task manager ----------

/// argus.exe from the installer (per machine or per user), if Argus is installed.
pub fn argus_exe() -> Option<PathBuf> {
    ["ProgramFiles", "LOCALAPPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .flat_map(|base| [PathBuf::from(&base).join(r"Argus\argus.exe"), PathBuf::from(&base).join(r"Programs\Argus\argus.exe")])
        .find(|p| p.exists())
}

/// Launch the Argus GUI window.
pub fn open_argus() -> std::io::Result<()> {
    std::process::Command::new(argus_exe().ok_or(std::io::ErrorKind::NotFound)?).spawn().map(drop)
}

/// Send one or more read-only tool calls to Argus over a single MCP process, with a 4-second deadline.
/// Blocking: call off the UI thread.
pub fn argus_batch(calls: &[(&str, Value)]) -> Result<Vec<Result<Value, String>>, String> {
    use std::{
        collections::HashMap,
        io::Write,
        os::windows::process::CommandExt,
        process::Stdio,
        sync::mpsc,
        time::{Duration, Instant},
    };
    if calls.is_empty() {
        return Ok(Vec::new());
    }
    let exe = argus_exe().ok_or("Argus isn't installed")?;
    let mut child = std::process::Command::new(exe)
        .arg("--mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;

    let mut requests = vec![
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "arklight", "version": env!("CARGO_PKG_VERSION")}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    ];
    for (i, (tool, arguments)) in calls.iter().enumerate() {
        requests.push(json!({
            "jsonrpc": "2.0",
            "id": (i + 2) as u64,
            "method": "tools/call",
            "params": {"name": tool, "arguments": arguments}
        }));
    }
    for r in requests {
        writeln!(stdin, "{r}").map_err(|e| e.to_string())?;
    }
    stdin.flush().map_err(|e| e.to_string())?;

    let (tx, rx) = mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line)
                && tx.send(v).is_err() {
                    break;
                }
        }
    });

    let deadline = Instant::now() + Duration::from_secs(4);
    let mut replies: HashMap<u64, Value> = HashMap::new();
    let expected = calls.len();
    while replies.len() < expected {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        match rx.recv_timeout(remaining) {
            Ok(v) => {
                if let Some(id) = v["id"].as_u64()
                    && id >= 2 && id < 2 + expected as u64 {
                        replies.insert(id, v);
                    }
            }
            Err(_) => break,
        }
    }

    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();

    let mut out = Vec::with_capacity(expected);
    for i in 0..expected {
        let id = (i + 2) as u64;
        let Some(reply) = replies.remove(&id) else {
            out.push(Err("Argus didn't answer in time".to_string()));
            continue;
        };
        if let Some(message) = reply["error"]["message"].as_str() {
            out.push(Err(message.to_string()));
            continue;
        }
        let text = reply["result"]["content"][0]["text"].as_str().unwrap_or_default();
        if reply["result"]["isError"] == true {
            out.push(Err(text.to_string()));
            continue;
        }
        out.push(serde_json::from_str(text).map_err(|_| format!("Unexpected answer from Argus: {text}")));
    }
    Ok(out)
}

/// One read-only query to the running Argus through its MCP bridge (`argus.exe --mcp`, JSON lines on stdio).
/// Blocking: call off the UI thread.
pub fn argus(tool: &str, arguments: Value) -> Result<Value, String> {
    let mut results = argus_batch(&[(tool, arguments)])?;
    results.pop().unwrap_or_else(|| Err("Argus didn't answer".to_string()))
}

fn mib(v: &Value) -> String {
    let m = v.as_f64().unwrap_or(0.);
    if m >= 1024. { format!("{:.1} GB", m / 1024.) } else { format!("{m:.0} MB") }
}

/// The `ps` mode: a system line, then processes from Argus, heaviest first.
/// `query` is what follows `ps`: optional `group` and sort word (cpu, mem, gpu, disk, net), then a name filter.
pub fn process_entries(query: &str) -> Vec<Entry> {
    let mut by_name = false;
    let mut sort: Option<&str> = None;
    let mut name_parts: Vec<&str> = Vec::new();
    for word in query.split_whitespace() {
        if name_parts.is_empty() {
            match word {
                "group" | "grouped" => {
                    by_name = true;
                    continue;
                }
                "cpu" if sort.is_none() => {
                    sort = Some("cpu");
                    continue;
                }
                "mem" | "memory" | "ram" if sort.is_none() => {
                    sort = Some("memory");
                    continue;
                }
                "gpu" if sort.is_none() => {
                    sort = Some("gpu");
                    continue;
                }
                "disk" if sort.is_none() => {
                    sort = Some("disk");
                    continue;
                }
                "net" | "network" if sort.is_none() => {
                    sort = Some("network");
                    continue;
                }
                _ => {}
            }
        }
        name_parts.push(word);
    }
    let name = name_parts.join(" ");
    let open_argus = || argus_exe().map(|exe| Target::Run(exe.display().to_string(), Vec::new())).unwrap_or(Target::Quit);
    let mut args = json!({"sortBy": sort.unwrap_or("cpu"), "limit": 40});
    if by_name {
        args["byName"] = json!(true);
    }
    if !name.is_empty() {
        args["nameContains"] = json!(name);
    }
    let batch = match argus_batch(&[("list_processes", args), ("get_overview", json!({}))]) {
        Ok(b) => b,
        Err(e) => return vec![entry(format!("Argus: {e}"), "Enter opens Argus", open_argus())],
    };
    let mut iter = batch.into_iter();
    let list_res = iter.next().unwrap_or_else(|| Err("Argus didn't answer".into()));
    let overview_res = iter.next().unwrap_or_else(|| Err("no overview".into()));

    let list = match list_res {
        Ok(list) => list,
        Err(e) => {
            let hint = if e.contains("turned off") {
                "In Argus: Settings → AI access → turn on Allow AI client access"
            } else {
                "Enter opens Argus"
            };
            return vec![entry(format!("Argus: {e}"), hint, open_argus())];
        }
    };
    let mut out = Vec::new();
    if let Ok(o) = overview_res {
        let gpu = o["gpus"][0]["usagePercent"].as_f64().map(|g| format!(" · GPU {g:.0}%")).unwrap_or_default();
        out.push(entry(
            format!(
                "CPU {:.0}% · RAM {} of {} ({:.0}%){gpu}",
                o["cpu"]["usagePercent"].as_f64().unwrap_or(0.),
                mib(&o["memory"]["usedMiB"]),
                mib(&o["memory"]["totalMiB"]),
                o["memory"]["usedPercent"].as_f64().unwrap_or(0.),
            ),
            "Enter opens Argus",
            open_argus(),
        ));
    }
    out.extend(parse_processes(&list, by_name));
    out
}

fn parse_processes(list: &Value, by_name: bool) -> Vec<Entry> {
    let rows = list["processes"].as_array().or_else(|| list.as_array()).cloned().unwrap_or_default();
    rows.iter()
        .filter_map(|p| {
            let name = p["name"].as_str()?.to_string();
            let pid = p["pid"]
                .as_u64()
                .or_else(|| p["pids"].as_array().and_then(|a| a.first()).and_then(Value::as_u64))
                .or(if by_name { Some(0) } else { None })? as u32;
            let elevated = p["flags"].as_array().is_some_and(|f| f.iter().any(|x| x == "elevated"));
            let mut detail = format!("{:.1}% CPU · {}", p["cpuPercent"].as_f64().unwrap_or(0.), mib(&p["memoryMiB"]));
            if let Some(g) = p["gpuPercent"].as_f64().filter(|g| *g >= 1.) {
                detail += &format!(" · {g:.0}% GPU");
            }
            if let Some(count) = p["count"].as_u64().filter(|c| *c > 1) {
                detail += &format!(" · {count} procs");
            } else if pid != 0 {
                detail += &format!(" · PID {pid}");
            }
            // Elevated processes refuse to end unless Arklight itself runs as admin.
            if elevated {
                detail += " · admin";
            }
            let exe_path = if pid != 0 { process_exe_fast(pid) } else { None };
            Some(Entry {
                label: name.clone().into(),
                detail: detail.into(),
                target: Target::Process(ProcessInfo { pid, name, elevated, exe_path }),
            })
        })
        .collect()
}

/// Fast in-process executable path lookup via Win32.
pub fn process_exe_fast(pid: u32) -> Option<PathBuf> {
    smooth_platform::util::process_path(pid).filter(|_| pid != 0).map(PathBuf::from)
}

/// Where a process's program lives, for "Show in Arke".
pub fn process_path(pid: u32) -> Option<PathBuf> {
    if let Some(p) = process_exe_fast(pid) {
        return Some(p);
    }
    let detail = argus("get_process", json!({"pid": pid})).ok()?;
    let path = detail["path"].as_str().or_else(|| detail["process"]["path"].as_str())?;
    Some(PathBuf::from(path))
}

/// Formatted Argus `get_process` details for the inline Inspector panel.
pub fn process_details_text(pid: u32, name: &str) -> String {
    match argus("get_process", json!({"pid": pid})) {
        Ok(detail) => format_process_details(&detail, name, pid),
        Err(e) => {
            let mut s = format!("Process: {name} (PID {pid})\n");
            if let Some(path) = process_exe_fast(pid) {
                s.push_str(&format!("Path: {}\n", path.display()));
            }
            s.push_str(&format!("\nArgus details unavailable: {e}"));
            s
        }
    }
}

fn format_process_details(detail: &Value, fallback_name: &str, fallback_pid: u32) -> String {
    let p = if detail["process"].is_object() { &detail["process"] } else { detail };
    let name = p["name"].as_str().unwrap_or(fallback_name);
    let pid = p["pid"].as_u64().unwrap_or(fallback_pid as u64);
    let mut lines = vec![format!("{name}  (PID {pid})")];

    if let Some(path) = p["path"].as_str().filter(|s| !s.is_empty()) {
        lines.push(format!("Path:      {path}"));
    }
    if let Some(pub_name) = p["publisher"].as_str().filter(|s| !s.is_empty()) {
        let ver = p["version"].as_str().filter(|s| !s.is_empty()).map(|v| format!("  (v{v})")).unwrap_or_default();
        lines.push(format!("Publisher: {pub_name}{ver}"));
    } else if let Some(ver) = p["version"].as_str().filter(|s| !s.is_empty()) {
        lines.push(format!("Version:   {ver}"));
    }

    lines.push(String::new());
    lines.push(format!("CPU:       {:.1}%", p["cpuPercent"].as_f64().unwrap_or(0.)));
    lines.push(format!("Memory:    {}", mib(&p["memoryMiB"])));
    if let Some(gpu) = p["gpuPercent"].as_f64() {
        lines.push(format!("GPU:       {gpu:.1}%"));
    }
    if let Some(disk) = p["diskBytesPerSec"].as_f64().or_else(|| p["diskMiBPerSec"].as_f64()) {
        lines.push(format!("Disk:      {disk:.1}"));
    }
    if let Some(net) = p["networkBytesPerSec"].as_f64().or_else(|| p["networkKbps"].as_f64()) {
        lines.push(format!("Network:   {net:.1}"));
    }
    if let Some(threads) = p["threads"].as_u64() {
        let handles = p["handles"].as_u64().map(|h| format!("   Handles: {h}")).unwrap_or_default();
        lines.push(format!("Threads:   {threads}{handles}"));
    } else if let Some(handles) = p["handles"].as_u64() {
        lines.push(format!("Handles:   {handles}"));
    }

    if let Some(flags) = p["flags"].as_array().filter(|a| !a.is_empty()) {
        let f: Vec<&str> = flags.iter().filter_map(Value::as_str).collect();
        if !f.is_empty() {
            lines.push(format!("Flags:     {}", f.join(", ")));
        }
    }

    if let Some(ppid) = p["parentPid"].as_u64() {
        let children = p["children"].as_array().map(|a| a.len()).unwrap_or(0);
        lines.push(format!("Parent PID: {ppid}   Children: {children}"));
    }

    if let Some(wins) = p["windows"].as_array().filter(|a| !a.is_empty()) {
        lines.push(String::new());
        lines.push("Windows:".into());
        for w in wins {
            if let Some(title) = w.as_str().or_else(|| w["title"].as_str()) {
                lines.push(format!("  • {title}"));
            }
        }
    }
    lines.join("\n")
}

/// Find the first visible top-level window owned by `pid`.
pub fn process_window(pid: u32) -> Option<isize> {
    if pid == 0 {
        return None;
    }
    crate::extras::open_windows()
        .into_iter()
        .find(|(hwnd, _)| crate::extras::window_pid(*hwnd) == Some(pid))
        .map(|(hwnd, _)| hwnd)
}

/// Snapshot all running processes as `(pid, parent_pid, exe_name)`.
fn snapshot_processes() -> Result<Vec<(u32, u32, String)>, String> {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map_err(|e| e.to_string())?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut out = Vec::new();
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let end = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                out.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        Ok(out)
    }
}

/// End a process, checking first that `pid` still belongs to `name` (PIDs get reused).
pub fn kill(pid: u32, name: &str) -> Result<(), String> {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess},
    };
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .map_err(|_| "Windows says no: it may need admin rights".to_string())?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let same = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len).is_ok()
            && String::from_utf16_lossy(&buf[..len as usize]).rsplit('\\').next().is_some_and(|exe| exe.eq_ignore_ascii_case(name));
        let result = if !same {
            Err("it already ended".to_string())
        } else {
            TerminateProcess(handle, 1).map_err(|_| "Windows says no: it may need admin rights".to_string())
        };
        let _ = CloseHandle(handle);
        result
    }
}

/// End `pid` and all its descendant processes (children bottom-up, then root).
pub fn kill_tree(pid: u32, name: &str) -> Result<usize, String> {
    use std::collections::{HashMap, HashSet};
    let procs = snapshot_processes()?;
    if !procs.iter().any(|(p, _, n)| *p == pid && n.eq_ignore_ascii_case(name)) {
        return Err("it already ended".to_string());
    }
    let mut children_map: HashMap<u32, Vec<(u32, String)>> = HashMap::new();
    for (p, ppid, n) in &procs {
        children_map.entry(*ppid).or_default().push((*p, n.clone()));
    }
    let mut order: Vec<(u32, String)> = Vec::new();
    let mut seen: HashSet<u32> = HashSet::new();
    fn visit(
        cur: u32,
        cur_name: &str,
        map: &HashMap<u32, Vec<(u32, String)>>,
        seen: &mut HashSet<u32>,
        out: &mut Vec<(u32, String)>,
    ) {
        if !seen.insert(cur) {
            return;
        }
        if let Some(kids) = map.get(&cur) {
            for (kp, kn) in kids {
                visit(*kp, kn, map, seen, out);
            }
        }
        out.push((cur, cur_name.to_string()));
    }
    visit(pid, name, &children_map, &mut seen, &mut order);
    let mut killed = 0usize;
    let mut last_err = None;
    for (p, n) in order {
        match kill(p, &n) {
            Ok(()) => killed += 1,
            Err(e) => last_err = Some(e),
        }
    }
    if killed == 0 {
        Err(last_err.unwrap_or_else(|| "Couldn't end process tree".into()))
    } else {
        Ok(killed)
    }
}

/// End every running instance whose executable filename matches `name` (case-insensitive).
pub fn kill_all_by_name(name: &str) -> Result<usize, String> {
    let procs = snapshot_processes()?;
    let matches: Vec<(u32, String)> = procs
        .into_iter()
        .filter(|(_, _, n)| n.eq_ignore_ascii_case(name))
        .map(|(p, _, n)| (p, n))
        .collect();
    if matches.is_empty() {
        return Err("no matching processes found".into());
    }
    let mut killed = 0usize;
    let mut last_err = None;
    for (p, n) in matches {
        match kill(p, &n) {
            Ok(()) => killed += 1,
            Err(e) => last_err = Some(e),
        }
    }
    if killed == 0 {
        Err(last_err.unwrap_or_else(|| "Windows refused to end them".into()))
    } else {
        Ok(killed)
    }
}

/// End a process with UAC elevation using `taskkill /F /PID <pid>`.
pub fn kill_as_admin(pid: u32) -> Result<(), String> {
    crate::extras::run_as_admin(Path::new("taskkill.exe"), Some(&format!("/F /PID {pid}")))
}

/// Terminate `pid` and relaunch its executable.
pub fn restart_process(pid: u32, name: &str) -> Result<(), String> {
    let exe = process_path(pid).ok_or_else(|| "Couldn't find executable path".to_string())?;
    kill(pid, name)?;
    std::thread::sleep(std::time::Duration::from_millis(250));
    std::process::Command::new(&exe).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// Set a process's Windows priority class (`HIGH_PRIORITY_CLASS`, `NORMAL_PRIORITY_CLASS`, `IDLE_PRIORITY_CLASS`, etc.).
pub fn set_process_priority(pid: u32, priority_class: u32) -> Result<(), String> {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenProcess, PROCESS_CREATION_FLAGS, PROCESS_SET_INFORMATION, SetPriorityClass},
    };
    unsafe {
        let handle = OpenProcess(PROCESS_SET_INFORMATION, false, pid)
            .map_err(|_| "Windows says no: it may need admin rights".to_string())?;
        let res = SetPriorityClass(handle, PROCESS_CREATION_FLAGS(priority_class))
            .map_err(|_| "Couldn't change priority".to_string());
        let _ = CloseHandle(handle);
        res
    }
}

// ---------- rustTorrent (rtbit) ----------

#[derive(Clone, Debug, PartialEq)]
pub struct TorrentInfo {
    pub id: String,
    pub name: String,
    pub state: String,
    pub paused: bool,
    pub progress_pct: f64,
    pub down_speed: Option<String>,
    pub up_speed: Option<String>,
    pub output_folder: Option<PathBuf>,
}

/// `rtbit-fluent.exe` (rustTorrent GUI), if installed.
pub fn rust_torrent_exe() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        candidates.push(PathBuf::from(pf).join(r"rustTorrent\rtbit-fluent.exe"));
    }
    candidates.push(PathBuf::from(r"C:\Program Files\rustTorrent\rtbit-fluent.exe"));
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join(r"Programs\rustTorrent\rtbit-fluent.exe"));
    }
    candidates.into_iter().find(|p| p.exists())
}

/// Launch the rustTorrent GUI window.
pub fn open_rust_torrent() -> std::io::Result<()> {
    std::process::Command::new(rust_torrent_exe().ok_or(std::io::ErrorKind::NotFound)?).spawn().map(drop)
}

/// rustTorrent / rtbit HTTP API base URL (default `http://127.0.0.1:3030`).
/// Override with `ARKLIGHT_RTBIT_URL` (accepts either the base URL or `.../torrents`).
pub fn rtbit_base_url() -> String {
    let raw = std::env::var("ARKLIGHT_RTBIT_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:3030".into());
    let trimmed = raw.trim().trim_end_matches('/');
    trimmed
        .strip_suffix("/torrents")
        .unwrap_or(trimmed)
        .to_string()
}

fn format_rate_bps(bps: f64) -> String {
    const MIB: f64 = 1024. * 1024.;
    const KIB: f64 = 1024.;
    if bps >= MIB {
        format!("{:.2} MiB/s", bps / MIB)
    } else if bps >= KIB {
        format!("{:.0} KiB/s", bps / KIB)
    } else {
        format!("{bps:.0} B/s")
    }
}

fn parse_rtbit_speed(node: &Value) -> Option<String> {
    if let Some(hr) = node["human_readable"].as_str().filter(|s| !s.is_empty()) {
        if node["mbps"].as_f64().is_some_and(|m| m <= 0.0001) {
            return None;
        }
        return Some(hr.to_string());
    }
    if let Some(mbps) = node["mbps"].as_f64().filter(|m| *m > 0.0001) {
        return Some(format!("{mbps:.2} MiB/s"));
    }
    if let Some(bps) = node.as_f64().filter(|b| *b > 0.0) {
        return Some(format_rate_bps(bps));
    }
    None
}

/// Parse an `rtbit` `/torrents` JSON payload into launcher rows, filtered by `filter`.
pub fn parse_torrents(v: &Value, filter: &str) -> Vec<Entry> {
    let filter_lower = filter.trim().to_lowercase();
    let rows = v["torrents"]
        .as_array()
        .or_else(|| v.as_array())
        .cloned()
        .unwrap_or_default();
    rows.iter()
        .filter_map(|t| {
            let id = t["id"]
                .as_u64()
                .map(|n| n.to_string())
                .or_else(|| t["id"].as_str().map(ToString::to_string))
                .or_else(|| t["info_hash"].as_str().map(ToString::to_string))?;
            let name = t["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| t["info_hash"].as_str())
                .unwrap_or("Torrent")
                .to_string();
            if !filter_lower.is_empty() && !name.to_lowercase().contains(&filter_lower) {
                return None;
            }
            let output_folder = t["output_folder"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let stats = &t["stats"];
            let raw_state = stats["state"]
                .as_str()
                .or_else(|| t["state"].as_str())
                .or_else(|| t["state"]["status"].as_str())
                .unwrap_or("unknown");
            let finished = stats["finished"].as_bool().unwrap_or(false);
            let progress_bytes = stats["progress_bytes"]
                .as_u64()
                .or_else(|| t["progress_bytes"].as_u64())
                .unwrap_or(0);
            let total_bytes = stats["total_bytes"]
                .as_u64()
                .or_else(|| t["total_bytes"].as_u64())
                .unwrap_or(0);
            let progress_pct = if total_bytes > 0 {
                (progress_bytes as f64 / total_bytes as f64 * 100.0).clamp(0.0, 100.0)
            } else if finished {
                100.0
            } else {
                0.0
            };
            let paused = raw_state.eq_ignore_ascii_case("paused");
            let display_state = if paused {
                "Paused"
            } else if raw_state.eq_ignore_ascii_case("error") {
                "Error"
            } else if raw_state.eq_ignore_ascii_case("initializing") {
                "Checking"
            } else if finished {
                "Seeding"
            } else if raw_state.eq_ignore_ascii_case("live") {
                "Downloading"
            } else {
                raw_state
            };
            let down_speed = parse_rtbit_speed(&stats["live"]["download_speed"]);
            let up_speed = parse_rtbit_speed(&stats["live"]["upload_speed"]);

            let mut parts = vec![format!("{progress_pct:.1}%")];
            if let Some(ref d) = down_speed {
                parts.push(format!("↓ {d}"));
            }
            if let Some(ref u) = up_speed {
                parts.push(format!("↑ {u}"));
            }
            parts.push(display_state.to_string());

            Some(Entry {
                label: name.clone().into(),
                detail: parts.join(" · ").into(),
                target: Target::Torrent(TorrentInfo {
                    id,
                    name,
                    state: display_state.to_string(),
                    paused,
                    progress_pct,
                    down_speed,
                    up_speed,
                    output_folder,
                }),
            })
        })
        .collect()
}

/// Query the `rtbit` HTTP API (400 ms timeout) for the `tor` / `torrent` mode.
/// Blocking: call off the UI thread.
pub fn torrent_entries(query: &str) -> Vec<Entry> {
    let url = format!("{}/torrents?with_stats=true", rtbit_base_url());
    let resp = match ureq::get(&url)
        .timeout(std::time::Duration::from_millis(400))
        .call()
    {
        Ok(r) => r,
        Err(_) => {
            return vec![entry(
                "Launch rustTorrent",
                "rtbit API not reachable — Enter launches rustTorrent",
                Target::LaunchRustTorrent,
            )];
        }
    };
    let Ok(v) = resp.into_json::<Value>() else {
        return vec![entry(
            "Launch rustTorrent",
            "Couldn't read rtbit response — Enter launches rustTorrent",
            Target::LaunchRustTorrent,
        )];
    };
    let rows = parse_torrents(&v, query);
    if rows.is_empty() && query.trim().is_empty() {
        return vec![entry(
            "Launch rustTorrent",
            "No active torrents — Enter opens rustTorrent",
            Target::LaunchRustTorrent,
        )];
    }
    rows
}

/// Pause or start (resume) a torrent by id/info_hash via `rtbit` HTTP API.
/// Blocking: call off the UI thread.
pub fn set_torrent_paused(id: &str, pause: bool) -> Result<(), String> {
    let action = if pause { "pause" } else { "start" };
    let url = format!("{}/torrents/{id}/{action}", rtbit_base_url());
    ureq::post(&url)
        .timeout(std::time::Duration::from_secs(2))
        .call()
        .map_err(|e| e.to_string())?;
    Ok(())
}
