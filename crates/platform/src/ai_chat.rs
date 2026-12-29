//! Launch interactive CLI or desktop chat sessions for Antigravity (AGY), Claude Code, and Codex.

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AiProvider {
    #[default]
    Antigravity,
    Claude,
    Codex,
}

impl AiProvider {
    pub const ALL: [AiProvider; 3] = [AiProvider::Antigravity, AiProvider::Claude, AiProvider::Codex];

    pub fn id(self) -> &'static str {
        match self {
            AiProvider::Antigravity => "antigravity",
            AiProvider::Claude => "claude",
            AiProvider::Codex => "codex",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            AiProvider::Antigravity => "Antigravity",
            AiProvider::Claude => "Claude Code",
            AiProvider::Codex => "Codex",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            AiProvider::Antigravity => "AGY",
            AiProvider::Claude => "Claude",
            AiProvider::Codex => "Codex",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "antigravity" | "agy" => Some(AiProvider::Antigravity),
            "claude" | "claude-code" | "claudecode" => Some(AiProvider::Claude),
            "codex" | "openai" => Some(AiProvider::Codex),
            _ => None,
        }
    }

    /// The agents that quick chat offers. Never none: settings that hide them all hide nothing.
    pub fn shown(hidden: &[String]) -> Vec<Self> {
        let v: Vec<_> = Self::ALL.into_iter().filter(|p| !hidden.iter().any(|h| Self::from_id(h) == Some(*p))).collect();
        if v.is_empty() { Self::ALL.to_vec() } else { v }
    }
}

/// Locate the executable or `.cmd` shim for an AI CLI provider, skipping PowerShell `.ps1` shims
/// that can be blocked by Windows' default Restricted execution policy.
pub fn find_cli(provider: AiProvider) -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);

    let known: Vec<PathBuf> = match provider {
        AiProvider::Antigravity => [
            local.as_ref().map(|d| d.join(r"agy\bin\agy.exe")),
            local.as_ref().map(|d| d.join(r"Programs\Antigravity\agy.exe")),
        ]
        .into_iter()
        .flatten()
        .collect(),
        AiProvider::Claude => [
            home.as_ref().map(|d| d.join(r".local\bin\claude.exe")),
            roaming.as_ref().map(|d| d.join(r"npm\claude.cmd")),
            local.as_ref().map(|d| d.join(r"Programs\Claude\claude.exe")),
        ]
        .into_iter()
        .flatten()
        .collect(),
        AiProvider::Codex => [
            roaming.as_ref().map(|d| d.join(r"npm\codex.cmd")),
            home.as_ref().map(|d| d.join(r".local\bin\codex.exe")),
            local.as_ref().map(|d| d.join(r"Programs\Codex\codex.exe")),
        ]
        .into_iter()
        .flatten()
        .collect(),
    };
    if let Some(hit) = known.into_iter().find(|p| p.is_file()) {
        return Some(hit);
    }

    // Fallback: search PATH for `<stem>.exe` then `<stem>.cmd`.
    let stem = match provider {
        AiProvider::Antigravity => "agy",
        AiProvider::Claude => "claude",
        AiProvider::Codex => "codex",
    };
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for ext in ["exe", "cmd", "bat"] {
                let cand = dir.join(format!("{stem}.{ext}"));
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

/// Build the CLI arguments for starting a fresh chat (with optional initial prompt) or resuming the last chat.
pub fn build_cli_args(provider: AiProvider, prompt: Option<&str>, resume_last: bool) -> Vec<String> {
    let prompt = prompt.map(str::trim).filter(|s| !s.is_empty());
    if resume_last {
        return match provider {
            AiProvider::Antigravity => vec!["--continue".into()],
            AiProvider::Claude => vec!["--continue".into()],
            AiProvider::Codex => vec!["resume".into(), "--last".into()],
        };
    }
    match (provider, prompt) {
        (AiProvider::Antigravity, Some(p)) => vec!["-i".into(), p.into()],
        (AiProvider::Claude, Some(p)) => vec![p.into()],
        (AiProvider::Codex, Some(p)) => vec![p.into()],
        (_, None) => Vec::new(),
    }
}

fn find_windows_terminal() -> Option<PathBuf> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let wt = PathBuf::from(local).join(r"Microsoft\WindowsApps\wt.exe");
        if wt.is_file() {
            return Some(wt);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let wt = dir.join("wt.exe");
            if wt.is_file() {
                return Some(wt);
            }
        }
    }
    None
}

/// Open an interactive chat window for `provider` in Windows Terminal (or `cmd.exe` fallback).
pub fn launch_cli(provider: AiProvider, prompt: Option<&str>, resume_last: bool, cwd: Option<&Path>) -> Result<(), String> {
    let bin = find_cli(provider).ok_or_else(|| format!("{} CLI is not installed or not found on PATH", provider.name()))?;
    let work_dir = cwd
        .filter(|d| d.is_dir())
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(r"C:\"));
    let args = build_cli_args(provider, prompt, resume_last);
    let is_cmd_shim = bin
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));

    if let Some(wt) = find_windows_terminal() {
        let mut cmd = Command::new(wt);
        cmd.arg("-d").arg(&work_dir).arg("--title").arg(provider.name());
        if is_cmd_shim {
            cmd.arg("cmd.exe").arg("/c").arg(&bin).args(&args);
        } else {
            cmd.arg(&bin).args(&args);
        }
        cmd.spawn()
            .map_err(|e| format!("Could not open {} in Windows Terminal: {e}", provider.name()))?;
        return Ok(());
    }

    let mut cmd = Command::new("cmd.exe");
    cmd.current_dir(&work_dir);
    if is_cmd_shim {
        cmd.arg("/k").arg(&bin).args(&args);
    } else {
        cmd.arg("/c").arg("start").arg(provider.name()).arg(&bin).args(&args);
    }
    cmd.spawn()
        .map_err(|e| format!("Could not start {}: {e}", provider.name()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_agents_are_left_out_but_never_all_of_them() {
        let shown = |v: &[&str]| AiProvider::shown(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(shown(&[]), AiProvider::ALL);
        assert_eq!(shown(&["codex", "unknown"]), [AiProvider::Antigravity, AiProvider::Claude]);
        assert_eq!(shown(&["antigravity", "codex"]), [AiProvider::Claude]);
        assert_eq!(shown(&["antigravity", "claude", "codex"]), AiProvider::ALL);
    }
    #[test]
    fn builds_exact_cli_args_for_all_three_providers() {
        assert_eq!(build_cli_args(AiProvider::Antigravity, None, false), Vec::<String>::new());
        assert_eq!(build_cli_args(AiProvider::Antigravity, Some("fix tests"), false), vec!["-i", "fix tests"]);
        assert_eq!(build_cli_args(AiProvider::Antigravity, None, true), vec!["--continue"]);

        assert_eq!(build_cli_args(AiProvider::Claude, None, false), Vec::<String>::new());
        assert_eq!(build_cli_args(AiProvider::Claude, Some("explain diff"), false), vec!["explain diff"]);
        assert_eq!(build_cli_args(AiProvider::Claude, None, true), vec!["--continue"]);

        assert_eq!(build_cli_args(AiProvider::Codex, None, false), Vec::<String>::new());
        assert_eq!(build_cli_args(AiProvider::Codex, Some("audit sql"), false), vec!["audit sql"]);
        assert_eq!(build_cli_args(AiProvider::Codex, None, true), vec!["resume", "--last"]);
    }

    #[test]
    fn parses_provider_ids_and_aliases() {
        assert_eq!(AiProvider::from_id("agy"), Some(AiProvider::Antigravity));
        assert_eq!(AiProvider::from_id("antigravity"), Some(AiProvider::Antigravity));
        assert_eq!(AiProvider::from_id("claude"), Some(AiProvider::Claude));
        assert_eq!(AiProvider::from_id("codex"), Some(AiProvider::Codex));
        assert_eq!(AiProvider::from_id("unknown"), None);
    }
}
