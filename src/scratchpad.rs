//! Instant persistent Scratchpad (`note` / `scratch` mode + `Win+Shift+N`), saved to
//! `%APPDATA%\arklight\scratchpad.md`.

use std::path::PathBuf;

use crate::{Entry, Target, extras};

pub fn query(lower: &str) -> Option<&str> {
    ["scratchpad", "scratch", "notes", "note"].iter().find_map(|p| {
        lower
            .strip_prefix(p)
            .filter(|r| r.is_empty() || r.starts_with(' '))
            .map(str::trim)
    })
}

pub fn path() -> Option<PathBuf> {
    extras::data_file("scratchpad.md")
}

/// The notes, or why they can't be read. Whoever writes them back must stop then, or they would be gone.
fn read_from(path: &std::path::Path) -> Result<Vec<String>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("Could not read scratchpad: {e}")),
    };
    Ok(text
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .map(ToString::to_string)
        .collect())
}

pub fn load_from(path: &std::path::Path) -> Vec<String> {
    read_from(path).unwrap_or_default()
}

pub fn load() -> Vec<String> {
    path().map(|p| load_from(&p)).unwrap_or_default()
}

fn save_to(path: &std::path::Path, lines: &[String]) -> Result<(), String> {
    let body = if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    };
    extras::write_data(path, &body).map_err(|e| format!("Could not save scratchpad: {e}"))
}

pub fn add_in(path: &std::path::Path, raw: &str) -> Result<String, String> {
    let mut line = raw.trim().to_string();
    if line.is_empty() {
        return Err("Note is empty".into());
    }
    if let Some(rest) = line.strip_prefix("[] ").or_else(|| line.strip_prefix("[ ] ")) {
        line = format!("- [ ] {}", rest.trim());
    }
    let mut lines = read_from(path)?;
    lines.insert(0, line.clone());
    save_to(path, &lines)?;
    Ok(line)
}

pub fn add(raw: &str) -> Result<String, String> {
    let p = path().ok_or_else(|| "APPDATA is not set".to_string())?;
    add_in(&p, raw)
}

/// If the line at `index` is a markdown checkbox (`- [ ] ` / `- [x] `), toggle it and return `Ok(Some(checked))`.
/// Otherwise return `Ok(None)` so the caller copies the note text instead.
pub fn toggle_checkbox_in(path: &std::path::Path, index: usize) -> Result<Option<bool>, String> {
    let mut lines = read_from(path)?;
    let Some(line) = lines.get_mut(index) else {
        return Ok(None);
    };
    let toggled = if let Some(rest) = line.strip_prefix("- [ ] ") {
        *line = format!("- [x] {rest}");
        Some(true)
    } else if let Some(rest) = line.strip_prefix("- [x] ").or_else(|| line.strip_prefix("- [X] ")) {
        *line = format!("- [ ] {rest}");
        Some(false)
    } else {
        None
    };
    if toggled.is_some() {
        save_to(path, &lines)?;
    }
    Ok(toggled)
}

pub fn toggle_checkbox(index: usize) -> Result<Option<bool>, String> {
    let p = path().ok_or_else(|| "APPDATA is not set".to_string())?;
    toggle_checkbox_in(&p, index)
}

pub fn delete_in(path: &std::path::Path, index: usize) -> Result<(), String> {
    let mut lines = read_from(path)?;
    if index < lines.len() {
        lines.remove(index);
        save_to(path, &lines)?;
    }
    Ok(())
}

pub fn delete(index: usize) -> Result<(), String> {
    let p = path().ok_or_else(|| "APPDATA is not set".to_string())?;
    delete_in(&p, index)
}

pub fn clear() -> Result<(), String> {
    let p = path().ok_or_else(|| "APPDATA is not set".to_string())?;
    save_to(&p, &[])
}

pub fn full_text() -> String {
    load().join("\n")
}

pub fn entries(q: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    let trimmed = q.trim();
    if !trimmed.is_empty() {
        out.push(Entry {
            label: format!("Add note: {trimmed}").into(),
            detail: "Saves to scratchpad.md · Enter adds".into(),
            target: Target::NoteAdd(trimmed.to_string()),
        });
        if !trimmed.starts_with("- [") && !trimmed.starts_with("[] ") && !trimmed.starts_with("[ ] ") {
            out.push(Entry {
                label: format!("Add checklist: [ ] {trimmed}").into(),
                detail: "Saves as a toggleable markdown task in scratchpad.md".into(),
                target: Target::NoteAdd(format!("- [ ] {trimmed}")),
            });
        }
    }
    let ql = trimmed.to_lowercase();
    let lines = load();
    for (idx, line) in lines.iter().enumerate() {
        if !ql.is_empty() && !line.to_lowercase().contains(&ql) {
            continue;
        }
        let is_check = line.starts_with("- [ ] ") || line.starts_with("- [x] ") || line.starts_with("- [X] ");
        let detail = if is_check {
            "Enter toggles checkbox · Ctrl+Enter copies · Ctrl+K more"
        } else {
            "Enter copies note · Ctrl+Enter pastes · Ctrl+K delete or ask Muse"
        };
        out.push(Entry {
            label: line.clone().into(),
            detail: detail.into(),
            target: Target::NoteLine { index: idx, text: line.clone() },
        });
    }
    if lines.is_empty() && trimmed.is_empty() {
        out.push(Entry {
            label: "Type after 'note ' to capture a quick thought or checklist".into(),
            detail: "Saved persistently to %APPDATA%\\arklight\\scratchpad.md (Win+Shift+N)".into(),
            target: Target::Mode("note "),
        });
    } else if trimmed.is_empty()
        && let Some(p) = path()
    {
        out.push(Entry {
            label: "Open scratchpad.md".into(),
            detail: p.display().to_string().into(),
            target: Target::Open(p),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratchpad_adds_toggles_and_deletes_lines() {
        let dir = std::env::temp_dir().join(format!("arklight-notes-{}", std::process::id()));
        let file = dir.join("scratchpad.md");
        let _ = std::fs::remove_dir_all(&dir);

        add_in(&file, "buy coffee").unwrap();
        add_in(&file, "[] ship v1.1.0").unwrap();
        let lines = load_from(&file);
        assert_eq!(lines, vec!["- [ ] ship v1.1.0", "buy coffee"]);

        assert_eq!(toggle_checkbox_in(&file, 0).unwrap(), Some(true));
        assert_eq!(load_from(&file)[0], "- [x] ship v1.1.0");
        assert_eq!(toggle_checkbox_in(&file, 1).unwrap(), None);

        delete_in(&file, 0).unwrap();
        assert_eq!(load_from(&file), vec!["buy coffee"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_note_is_dropped() {
        let dir = std::env::temp_dir().join(format!("arklight-notes-kept-{}", std::process::id()));
        let file = dir.join("scratchpad.md");
        let _ = std::fs::remove_dir_all(&dir);
        for n in 0..250 {
            add_in(&file, &format!("Note {n}")).unwrap();
        }
        assert_eq!(load_from(&file).len(), 250);

        // Not UTF-8: it can't be read, so it must not be written over either.
        let odd = b"caf\xe9\n";
        std::fs::write(&file, odd).unwrap();
        assert!(add_in(&file, "one more").is_err());
        assert!(delete_in(&file, 0).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), odd);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn query_parses_prefixes() {
        assert_eq!(query("note"), Some(""));
        assert_eq!(query("note fix bug"), Some("fix bug"));
        assert_eq!(query("scratch hello"), Some("hello"));
        assert_eq!(query("notepad"), None);
    }
}
