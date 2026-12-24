//! Tier 3 script extensions loaded from `%APPDATA%\arklight\extensions\*.json`.
//!
//! Manifest schema:
//! ```json
//! {
//!   "id": "uuid-gen",
//!   "name": "Generate UUID",
//!   "detail": "Create a UUID v4 and copy it",
//!   "keywords": ["uuid", "guid", "id"],
//!   "program": "powershell.exe",
//!   "args": ["-NoProfile", "-Command", "[guid]::NewGuid().ToString()"],
//!   "mode": "copy"
//! }
//! ```
//! Supported `mode` values:
//! - `"run"` (default): spawn `program` hidden (or in Windows Terminal if `"terminal": true`).
//! - `"copy"`: run `program` hidden, trim stdout, copy to clipboard, and show a toast.
//! - `"toast"`: run `program` hidden and show the first non-empty stdout line in a toast.
//! - `"open_url"`: open `"url"` via the Windows shell.

use std::{
    collections::HashSet,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
};

use serde_json::Value;

use crate::{CREATE_NO_WINDOW, Entry, Target};

#[derive(Clone, Debug, PartialEq)]
pub enum ExtMode {
    Run,
    Copy,
    Toast,
    OpenUrl,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExtEntry {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub keywords: Vec<String>,
    pub program: String,
    pub args: Vec<String>,
    pub mode: ExtMode,
    pub url: Option<String>,
    pub terminal: bool,
    pub source_path: Option<PathBuf>,
}

/// `%APPDATA%\arklight\extensions`.
pub fn extensions_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"arklight\extensions"))
}

/// Returns `%APPDATA%\arklight\extensions`, creating it if missing.
pub fn ensure_extensions_dir() -> Option<PathBuf> {
    let dir = extensions_dir()?;
    let _ = std::fs::create_dir_all(&dir);
    Some(dir)
}

/// Parse and validate one JSON extension manifest.
pub fn parse_manifest(text: &str, source_path: Option<PathBuf>) -> Result<ExtEntry, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    let Some(obj) = v.as_object() else {
        return Err("manifest must be a JSON object".into());
    };

    let req_str = |key: &str| -> Result<String, String> {
        let s = obj
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("missing required string field `{key}`"))?;
        Ok(s.to_string())
    };

    let id = req_str("id")?;
    let name = req_str("name")?;
    let detail = obj
        .get("detail")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_string();

    let keywords = match obj.get("keywords") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item
                    .as_str()
                    .ok_or_else(|| "`keywords` entries must be strings".to_string())?
                    .trim();
                if !s.is_empty() {
                    out.push(s.to_string());
                }
            }
            out
        }
        Some(_) => return Err("`keywords` must be an array of strings".into()),
    };

    let mode_raw = obj
        .get("mode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("run");
    let mode = match mode_raw.to_ascii_lowercase().as_str() {
        "run" => ExtMode::Run,
        "copy" => ExtMode::Copy,
        "toast" => ExtMode::Toast,
        "open_url" => ExtMode::OpenUrl,
        other => return Err(format!("unknown extension mode `{other}`")),
    };

    let terminal = obj.get("terminal").and_then(Value::as_bool).unwrap_or(false);

    let args = match obj.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item
                    .as_str()
                    .ok_or_else(|| "`args` entries must be strings".to_string())?;
                out.push(s.to_string());
            }
            out
        }
        Some(_) => return Err("`args` must be an array of strings".into()),
    };

    let (program, url) = match mode {
        ExtMode::OpenUrl => {
            let raw_url = req_str("url")?;
            if !raw_url.contains(':') || raw_url.chars().any(char::is_whitespace) {
                return Err("`url` must be a valid URL".into());
            }
            (String::new(), Some(raw_url))
        }
        ExtMode::Run | ExtMode::Copy | ExtMode::Toast => {
            let prog = req_str("program")?;
            let opt_url = obj
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            (prog, opt_url)
        }
    };

    Ok(ExtEntry {
        id,
        name,
        detail,
        keywords,
        program,
        args,
        mode,
        url,
        terminal,
        source_path,
    })
}

/// Load all valid `*.json` manifests from `dir` in deterministic filename order.
/// Invalid manifests are silently skipped so one bad file never breaks Arklight.
pub fn load_from_dir(dir: &Path) -> Vec<ExtEntry> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")))
        .collect();
    files.sort();

    let mut seen_ids = HashSet::new();
    let mut out = Vec::new();
    for path in files {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(ext) = parse_manifest(&text, Some(path)) else {
            continue;
        };
        if seen_ids.insert(ext.id.to_ascii_lowercase()) {
            out.push(ext);
        }
    }
    out
}

/// Ensure `%APPDATA%\arklight\extensions` exists and load all valid extension catalog entries.
pub fn load_entries() -> Vec<Entry> {
    let Some(dir) = ensure_extensions_dir() else {
        return Vec::new();
    };
    load_from_dir(&dir)
        .into_iter()
        .map(|ext| {
            let detail = if ext.detail.is_empty() {
                "Extension".to_string()
            } else {
                ext.detail.clone()
            };
            Entry {
                label: ext.name.clone().into(),
                detail: detail.into(),
                target: Target::Extension(ext),
            }
        })
        .collect()
}

/// Spawn a `"run"` extension hidden (or in Windows Terminal if `ext.terminal` is true).
pub fn spawn_run(ext: &ExtEntry) -> Result<(), String> {
    if ext.terminal {
        Process::new("wt.exe")
            .arg(&ext.program)
            .args(&ext.args)
            .spawn()
            .or_else(|_| {
                Process::new("cmd.exe")
                    .arg("/k")
                    .arg(&ext.program)
                    .args(&ext.args)
                    .spawn()
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    } else {
        Process::new(&ext.program)
            .args(&ext.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// Run an extension hidden and capture its stdout. Blocking: call off the UI thread.
pub fn run_capture(ext: &ExtEntry) -> Result<String, String> {
    let out = Process::new(&ext.program)
        .args(&ext.args)
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !stderr.is_empty() {
            return Err(stderr);
        }
        return Err(format!("exited with {}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn first_non_empty_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|l| !l.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_manifests_for_all_modes() {
        let copy_json = r#"{
            "id": "uuid-gen",
            "name": "Generate UUID",
            "detail": "Create a UUID v4 and copy it",
            "keywords": ["uuid", "guid", "id"],
            "program": "powershell.exe",
            "args": ["-NoProfile", "-Command", "[guid]::NewGuid().ToString()"],
            "mode": "copy"
        }"#;
        let ext = parse_manifest(copy_json, None).expect("copy manifest");
        assert_eq!(ext.id, "uuid-gen");
        assert_eq!(ext.name, "Generate UUID");
        assert_eq!(ext.keywords, ["uuid", "guid", "id"]);
        assert_eq!(ext.mode, ExtMode::Copy);
        assert_eq!(ext.program, "powershell.exe");
        assert_eq!(ext.args.len(), 3);
        assert!(!ext.terminal);

        let toast_json = r#"{
            "id": "ip",
            "name": "Local IP",
            "program": "powershell.exe",
            "args": ["-NoProfile", "-Command", "echo 127.0.0.1"],
            "mode": "toast"
        }"#;
        assert_eq!(parse_manifest(toast_json, None).unwrap().mode, ExtMode::Toast);

        let run_json = r#"{
            "id": "top",
            "name": "System Monitor",
            "program": "btop.exe",
            "terminal": true
        }"#;
        let run = parse_manifest(run_json, None).unwrap();
        assert_eq!(run.mode, ExtMode::Run);
        assert!(run.terminal);

        let url_json = r#"{
            "id": "pyro",
            "name": "Pyroclast Dashboard",
            "mode": "open_url",
            "url": "http://127.0.0.1:11437/ui"
        }"#;
        let url_ext = parse_manifest(url_json, None).unwrap();
        assert_eq!(url_ext.mode, ExtMode::OpenUrl);
        assert_eq!(url_ext.url.as_deref(), Some("http://127.0.0.1:11437/ui"));
    }

    #[test]
    fn rejects_invalid_manifests() {
        assert!(parse_manifest("not json", None).is_err());
        assert!(parse_manifest("[]", None).is_err());
        assert!(parse_manifest(r#"{"name":"No ID","program":"x"}"#, None).is_err());
        assert!(parse_manifest(r#"{"id":"x","program":"x"}"#, None).is_err());
        assert!(parse_manifest(r#"{"id":"x","name":"No Prog","mode":"copy"}"#, None).is_err());
        assert!(parse_manifest(r#"{"id":"x","name":"No URL","mode":"open_url"}"#, None).is_err());
        assert!(parse_manifest(r#"{"id":"x","name":"Bad URL","mode":"open_url","url":"no scheme"}"#, None).is_err());
        assert!(parse_manifest(r#"{"id":"x","name":"Bad Mode","program":"p","mode":"magic"}"#, None).is_err());
        assert!(parse_manifest(r#"{"id":"x","name":"Bad Args","program":"p","args":"not-an-array"}"#, None).is_err());
        assert!(parse_manifest(r#"{"id":"x","name":"Bad Kw","program":"p","keywords":[123]}"#, None).is_err());
    }

    #[test]
    fn loads_valid_manifests_and_skips_invalid_files_in_dir() {
        let dir = std::env::temp_dir().join(format!("arklight_ext_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(
            dir.join("01_uuid.json"),
            r#"{"id":"uuid","name":"Generate UUID","program":"powershell.exe","mode":"copy"}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("02_dup.json"),
            r#"{"id":"UUID","name":"Duplicate UUID","program":"powershell.exe","mode":"copy"}"#,
        )
        .unwrap();
        std::fs::write(dir.join("03_broken.json"), "{ invalid json").unwrap();
        std::fs::write(
            dir.join("04_url.json"),
            r#"{"id":"docs","name":"Open Docs","mode":"open_url","url":"https://example.com"}"#,
        )
        .unwrap();
        std::fs::write(dir.join("notes.txt"), "not a manifest").unwrap();

        let loaded = load_from_dir(&dir);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, "uuid");
        assert_eq!(loaded[0].name, "Generate UUID");
        assert!(loaded[0].source_path.is_some());
        assert_eq!(loaded[1].id, "docs");
        assert_eq!(loaded[1].mode, ExtMode::OpenUrl);
    }

    #[test]
    fn extracts_first_non_empty_line() {
        assert_eq!(first_non_empty_line("\n  \r\n  hello world  \nsecond"), Some("hello world"));
        assert_eq!(first_non_empty_line("   \n\t\n"), None);
    }
}
