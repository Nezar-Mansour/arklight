//! Tier 2: things on this PC: the local LLM, PhoneBox, games and projects.

use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde_json::{Value, json};

use crate::{Entry, Target};

/// Any OpenAI-compatible server (llama.cpp, LM Studio, Ollama's /v1). Override with ARKLIGHT_LLM_URL / ARKLIGHT_LLM_MODEL.
fn llm_url() -> String {
    std::env::var("ARKLIGHT_LLM_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".into())
}
fn llm_model() -> String {
    std::env::var("ARKLIGHT_LLM_MODEL").unwrap_or_else(|_| "qwen4-35b".into())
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
    for _round in 0..6 {
        let messages = chat.lock().unwrap().history.clone();
        let body = json!({
            "model": llm_model(), "stream": true, "max_tokens": 2000, "messages": messages, "tools": tools(),
            "chat_template_kwargs": {"enable_thinking": false},
        });
        // The router loads the model on demand, which can take ~40 s the first time.
        let response = match ureq::post(&format!("{}/v1/chat/completions", llm_url()))
            .timeout(std::time::Duration::from_secs(240))
            .send_json(body)
        {
            Ok(r) => r,
            Err(ureq::Error::Transport(_)) => return fail(&format!(
                "No local LLM is answering at {}. Start one (llama.cpp, LM Studio or Ollama) or set ARKLIGHT_LLM_URL.",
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
            if let Some(piece) = delta["content"].as_str() {
                text.push_str(piece);
                set(&|t| {
                    t.answer.push_str(piece);
                    t.status = None;
                });
            }
            for c in delta["tool_calls"].as_array().into_iter().flatten() {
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
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86400)
        .unwrap_or(0) as i64;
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

/// Switches for the LLM, using the same scripts as the tray dot and the phone.
pub fn llm_entries() -> Vec<Entry> {
    let script = |file: &str, args: &[&str]| {
        let mut a = vec!["-NoProfile".to_string(), "-ExecutionPolicy".into(), "Bypass".into(), "-File".into()];
        a.push(router_dir().join(file).display().to_string());
        a.extend(args.iter().map(|s| s.to_string()));
        Target::Run("powershell.exe".into(), a)
    };
    if !router_dir().exists() {
        return Vec::new();
    }
    vec![
        entry("LLM on", "Load Qwen4 on the GPU", script("phonebox-llm.ps1", &["-Action", "on"])),
        entry("LLM off", "Free the GPU", script("phonebox-llm.ps1", &["-Action", "off"])),
        entry("Toggle game mode", "Stops or allows local models", script("game-mode.ps1", &[])),
    ]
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

/// Installed Steam games, with the small icon Steam keeps in its library cache.
pub fn steam_games() -> Vec<Entry> {
    let steam = PathBuf::from(r"C:\Program Files (x86)\Steam");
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
            let icon = steam_icon(&steam, &id);
            games.push(entry(title, "Steam", Target::Game(format!("steam://rungameid/{id}"), icon)));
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
        .filter(|p| p.extension().is_some_and(|e| e == "jpg"))
        .filter(|p| p.file_stem().is_some_and(|s| s.len() == 40))
        .next()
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
    let Ok(dir) = std::fs::read_dir(r"C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests") else { return Vec::new() };
    dir.flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "item"))
        .filter_map(|f| {
            let v: Value = serde_json::from_str(&std::fs::read_to_string(f.path()).ok()?).ok()?;
            let url = format!(
                "com.epicgames.launcher://apps/{}%3A{}%3A{}?action=launch&silent=true",
                v["CatalogNamespace"].as_str()?, v["CatalogItemId"].as_str()?, v["AppName"].as_str()?
            );
            let exe = Path::new(v["InstallLocation"].as_str()?).join(v["LaunchExecutable"].as_str()?);
            Some(entry(v["DisplayName"].as_str()?, "Epic Games", Target::Game(url, Some(exe))))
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

    #[test]
    fn maps_phonebox_shortcuts_and_pages() {
        let config = json!({
            "shortcuts": [{"id": "pl-radar", "label": "Release Radar"}, {"id": "terminal", "label": "Terminal"},
                          {"id": "dmute", "label": "Discord mute"}],
            "pages": [{"id": "music", "title": "Music"}]
        });
        let labels: Vec<String> = parse_phonebox(&config).iter().map(|e| e.label.to_string()).collect();
        assert_eq!(labels, ["Spotify: Release Radar", "Discord mute", "Phone: Music page"]);
    }

    #[test]
    fn finds_steam_games_here() {
        assert!(steam_games().iter().any(|g| g.label.as_ref() == "Balatro"));
    }
}

#[cfg(test)]
mod live {
    /// Hits Bing and a real page: run with `cargo test live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn searches_and_reads_the_web() {
        for q in ["rust programming language latest release", "weather cairo today", "poe2 patch notes"] {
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
