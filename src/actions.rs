//! Contextual action model, per-target action builders, and executors.

use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command as Process,
};

use gpui::{App, ClipboardItem, SharedString};
use gpui_component::IconName;

use crate::{
    CREATE_NO_WINDOW, Entry, Target, arke, extensions, extras, integrations, layouts, scratchpad,
    toast::{toast, warn},
    updater,
};

#[derive(Clone)]
pub struct ContextAction {
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub shortcut: Option<&'static str>,
    pub icon: IconName,
    pub section: &'static str,
    pub destructive: bool,
    pub kind: ActionKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ActionKind {
    // Processes (Argus)
    EndProcess(u32, String),
    EndProcessTree(u32, String),
    EndAllProcesses(String),
    EndProcessAdmin(u32, String),
    RestartProcess(u32, String),
    SetProcessPriority(u32, String, u32, &'static str),
    OpenInArgus,
    FocusProcessWindow(u32, String),
    InspectProcess(u32, String),
    RevealProcessInArke(u32),

    // Files & Archives
    OpenDefault(PathBuf),
    RevealInArke(PathBuf, bool),
    OpenArchiveInArke(PathBuf, bool),
    OpenWithApp(PathBuf, extras::AppHandler),
    OpenWithDialog(PathBuf),
    RevealInExplorer(PathBuf),
    CopyFileToClipboard(PathBuf),
    CopyImageToClipboard(PathBuf),
    CopyAndPasteImage(PathBuf),
    CopyFileContents(PathBuf),
    AskLlmAboutFile(PathBuf),
    RunAsAdmin(PathBuf),
    RunInTerminal(PathBuf),
    ExtractArchive(PathBuf, bool),
    CompressToZip(PathBuf),
    PromptRename(PathBuf),
    ShowProperties(PathBuf),
    TrashPath(PathBuf),
    DeletePathPermanently(PathBuf),

    // Folders & Projects
    OpenFolderInArke(PathBuf, bool),
    OpenInTerminal(PathBuf),
    OpenInClaudeTerminal(PathBuf),
    OpenGitRemote(String),
    GitStatus(PathBuf),
    GitPullInTerminal(PathBuf),
    SearchInArke(String),

    // Arke v0.14.0 Location
    OpenArkeLocation(arke::ArkeLocation, bool),

    // Apps
    LaunchApp { id: String, name: String },
    LaunchAppAdmin { id: String, name: String },

    // Windows
    FocusWindow(isize),
    CloseWindow(isize),
    MinimizeWindow(isize),
    ToggleMaximizeWindow(isize),
    ToggleAlwaysOnTop(isize),
    SnapWindow(isize, extras::WindowSnap),
    EndWindowProcess(isize, String),

    // Web / Games
    OpenUrl(String),

    // Clipboard, Snippets, Calculator, Emoji
    CopyText(String),
    PasteText(String),
    SaveClipboardAsSnippet(String),
    AskLlm(String),
    EditSnippets,
    DeleteSnippet(String),

    // Chat
    CopyLastChatAnswer,
    CopyFullChat,
    ClearChat,

    // Updates
    InstallUpdate(updater::UpdateInfo),
    ViewReleaseNotes(updater::UpdateInfo),
    SkipUpdate(String),
    CheckForUpdates,

    // rustTorrent (rtbit)
    ToggleTorrent { id: String, name: String, pause: bool },
    OpenRustTorrent,

    // Tier 3 Extensions
    RunExtension(extensions::ExtEntry),
    ReloadExtensions,

    // Embedded Smooth Shell & Unified Stash
    ToggleShellModule(smooth_shell::ModuleKey),
    OpenShellPanel(smooth_shell::PanelTarget),
    RunShellCmd { cmd: smooth_shell::ShellCmd, toast_msg: Option<String>, keep_open: bool },
    StashPaste(u64),
    StashCopy(u64),
    StashPin(u64),
    StashDelete(u64),
    StashClear,
    EditStashText(u64),
    TransformStashText { text: String, transform: smooth_shell::TextTransform, paste: bool },
    DrawOnImage(PathBuf),

    // General
    RunArkeCommand(String),
    RunSystem(extras::System),
    RunProgram(String, Vec<String>),
    PostUrl(String, String),
    EnterMode(&'static str),
    SetLauncherOpacity(Option<f32>),
    ResetLauncherPosition,
    // Rust Companion Suite
    InstallCompanion(String),
    InstallAllMissingCompanions,
    DismissSuiteTip,
    // Scratchpad (`note`)
    NoteAdd(String),
    NoteToggleOrCopy { index: usize, text: String },
    NoteDelete(usize),
    NoteClearAll,
    // Window Layouts (`layout`)
    SaveLayout(String),
    ApplyLayout(String),
    DeleteLayout(String),
    // Instant Image Tools & Drop Shelf
    CompressImage(PathBuf),
    ResizeImageHalf(PathBuf),
    BeautifyImage(PathBuf),
    OcrImageFile(PathBuf),
    AddFilesToShelf(Vec<String>),
    Quit,
}

/// Outcome returned to `Launcher` after running an action.
pub enum ActionOutcome {
    Close,
    KeepOpen,
    RefreshShell,
    RefreshList,
    ResetQueryTo(&'static str),
    DismissSuiteTip,
    SetLauncherOpacity(Option<f32>),
    ResetLauncherPosition,
    StartChat(String),
    InspectProcess(u32, String),
    PromptRename(PathBuf),
    EnterMode(&'static str),
    CopyLastChatAnswer,
    CopyFullChat,
    ClearChat,
    InstallUpdate(updater::UpdateInfo),
    ShowInspector { title: SharedString, body: String },
    SkipUpdate(String),
    CheckForUpdates,
    ReloadExtensions,
}

fn act(
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    shortcut: Option<&'static str>,
    icon: IconName,
    section: &'static str,
    destructive: bool,
    kind: ActionKind,
) -> ContextAction {
    ContextAction {
        label: label.into(),
        detail,
        shortcut,
        icon,
        section,
        destructive,
        kind,
    }
}

/// Ordered contextual actions for any launcher `Entry`.
/// First item = primary (`Enter`), second item = quick secondary (`Ctrl+Enter`).
pub fn actions_for(entry: &Entry) -> Vec<ContextAction> {
    match &entry.target {
        Target::Process(p) => process_actions(p),
        Target::Open(path) => file_actions(path),
        Target::Folder(path) => folder_actions(path),
        Target::Project(path) => project_actions(path),
        Target::ArkeLocation(loc) => arke_location_actions(loc),
        Target::App(id) => app_actions(&entry.label, id),
        Target::Window(hwnd, exe) => window_actions(*hwnd, exe, &entry.label),
        Target::Game(g) => game_actions(g, &entry.label),
        Target::Snippet { name, text } => snippet_actions(name, text),
        Target::Calc { expr, result } => calc_actions(expr, result),
        Target::Paste(text) => emoji_actions(text),
        Target::WebSearch { query, url } => web_search_actions(query, url),
        Target::OpenUrl(url) => vec![
            act("Open in Browser", None, Some("↵"), IconName::Globe, "Web", false, ActionKind::OpenUrl(url.clone())),
            act("Copy URL", None, Some("Ctrl ↵"), IconName::Copy, "Copy", false, ActionKind::CopyText(url.clone())),
        ],
        Target::Torrent(t) => torrent_actions(t),
        Target::LaunchRustTorrent => vec![
            act("Launch rustTorrent", None, Some("↵"), IconName::Play, "rustTorrent", false, ActionKind::OpenRustTorrent),
            act("Open Web UI", None, Some("Ctrl ↵"), IconName::Globe, "rustTorrent", false, ActionKind::OpenUrl(integrations::rtbit_base_url())),
        ],
        Target::Extension(ext) => extension_actions(ext),
        Target::ReloadExtensions => vec![
            act("Reload Extensions", None, Some("↵"), IconName::RefreshCw, "Extensions", false, ActionKind::ReloadExtensions),
        ],
        Target::ShellModule { key, enabled } => vec![
            act(
                if *enabled { "Turn Off" } else { "Turn On" },
                Some(if *enabled { "Currently ON" } else { "Currently OFF" }.into()),
                Some("↵"),
                if *enabled { IconName::Ban } else { IconName::Check },
                "Shell Module",
                false,
                ActionKind::ToggleShellModule(*key),
            ),
            act("Open Visual Shell Settings", None, Some("Ctrl ↵"), IconName::Settings, "Shell", false, ActionKind::OpenShellPanel(smooth_shell::PanelTarget::SettingsModules)),
        ],
        Target::ShellPanel(panel) => vec![
            act("Open Panel", None, Some("↵"), IconName::PanelLeft, "Shell", false, ActionKind::OpenShellPanel(*panel)),
        ],
        Target::ShellCmd { cmd, toast_msg, keep_open } => vec![
            act(
                entry.label.clone(),
                None,
                Some("↵"),
                IconName::Play,
                "Shell",
                false,
                ActionKind::RunShellCmd { cmd: cmd.clone(), toast_msg: toast_msg.clone(), keep_open: *keep_open },
            ),
        ],
        Target::StashItem(item) => stash_item_actions(item),
        Target::Ask(q) => vec![
            act("Ask Local LLM", None, Some("↵"), IconName::Bot, "LLM", false, ActionKind::AskLlm(q.clone())),
            act("Copy Question", None, Some("Ctrl ↵"), IconName::Copy, "Copy", false, ActionKind::CopyText(q.clone())),
        ],
        Target::ArkeCommand(id) => vec![
            act("Run Arke Command", None, Some("↵"), IconName::Search, "Arke", false, ActionKind::RunArkeCommand(id.clone())),
            act("Copy Command ID", None, Some("Ctrl ↵"), IconName::Copy, "Copy", false, ActionKind::CopyText(id.clone())),
        ],
        Target::System(cmd) => vec![
            act(entry.label.clone(), None, Some("↵"), IconName::Settings, "System", cmd.needs_confirm(), ActionKind::RunSystem(*cmd)),
        ],
        Target::Mode(prefix) => vec![
            act("Open Mode", None, Some("↵"), IconName::ChevronRight, "Mode", false, ActionKind::EnterMode(prefix)),
        ],
        Target::Run(prog, args) => vec![
            act("Run Command", None, Some("↵"), IconName::Play, "Command", false, ActionKind::RunProgram(prog.clone(), args.clone())),
            act("Copy Program Path", None, Some("Ctrl ↵"), IconName::Copy, "Copy", false, ActionKind::CopyText(prog.clone())),
        ],
        Target::Post(url, body) => vec![
            act("Send", None, Some("↵"), IconName::Bell, "PhoneBox", false, ActionKind::PostUrl(url.clone(), body.clone())),
            act("Copy Text", None, Some("Ctrl ↵"), IconName::Copy, "Copy", false, ActionKind::CopyText(body.clone())),
        ],
        Target::Update(info) => vec![
            act("Download & Install Update", Some(format!("v{}", info.version).into()), Some("↵"), IconName::RefreshCw, "Update", false, ActionKind::InstallUpdate(info.clone())),
            act("Open Release on GitHub", None, Some("Ctrl ↵"), IconName::ExternalLink, "Update", false, ActionKind::OpenUrl(info.html_url.clone())),
            act("View Release Notes", None, None, IconName::FileText, "Update", false, ActionKind::ViewReleaseNotes(info.clone())),
            act("Skip This Version", None, None, IconName::Ban, "Update", false, ActionKind::SkipUpdate(info.version.clone())),
        ],
        Target::CheckUpdate => vec![
            act("Check for Updates", None, Some("↵"), IconName::RefreshCw, "Arklight", false, ActionKind::CheckForUpdates),
        ],
        Target::SetLauncherOpacity(op) => vec![
            act("Apply Glass Opacity", None, Some("↵"), IconName::Eye, "Appearance", false, ActionKind::SetLauncherOpacity(*op)),
            act("Open Visual Shell Look Settings", None, Some("Ctrl ↵"), IconName::Settings, "Appearance", false, ActionKind::OpenShellPanel(smooth_shell::PanelTarget::Settings)),
        ],
        Target::ResetLauncherPosition => vec![
            act("Center Window", None, Some("↵"), IconName::Maximize, "Window", false, ActionKind::ResetLauncherPosition),
        ],
        Target::SuiteApp { id, installed, exe } => suite_app_actions(id, *installed, exe.as_deref()),
        Target::SuiteInstallAll => vec![
            act("Install All Missing Companions", None, Some("↵"), IconName::Plus, "Rust Suite", false, ActionKind::InstallAllMissingCompanions),
            act("Open Visual Rust Suite Hub", None, Some("Ctrl ↵"), IconName::Settings, "Rust Suite", false, ActionKind::OpenShellPanel(smooth_shell::PanelTarget::SettingsSuite)),
        ],
        Target::SuitePrompt => vec![
            act("Browse & Install Rust Companions", None, Some("↵"), IconName::Plus, "Rust Suite", false, ActionKind::EnterMode("suite ")),
            act("Open Visual Rust Suite Hub", None, Some("Ctrl ↵"), IconName::Settings, "Rust Suite", false, ActionKind::OpenShellPanel(smooth_shell::PanelTarget::SettingsSuite)),
            act("Dismiss Suggestion", None, None, IconName::Ban, "Rust Suite", false, ActionKind::DismissSuiteTip),
        ],
        Target::NoteAdd(text) => vec![
            act("Add to Scratchpad", None, Some("↵"), IconName::Plus, "Scratchpad", false, ActionKind::NoteAdd(text.clone())),
        ],
        Target::NoteLine { index, text } => note_line_actions(*index, text),
        Target::LayoutSave(name) => vec![
            act("Save Current Windows Layout", Some(name.clone().into()), Some("↵"), IconName::Plus, "Layout", false, ActionKind::SaveLayout(name.clone())),
        ],
        Target::LayoutApply { name, .. } => vec![
            act("Restore Window Layout", Some(name.clone().into()), Some("↵"), IconName::LayoutDashboard, "Layout", false, ActionKind::ApplyLayout(name.clone())),
            act("Update with Current Windows", None, Some("Ctrl ↵"), IconName::RefreshCw, "Layout", false, ActionKind::SaveLayout(name.clone())),
            act("Delete Layout", None, None, IconName::Delete, "Manage", true, ActionKind::DeleteLayout(name.clone())),
        ],
        Target::Quit => vec![
            act("Quit Arklight", None, Some("↵"), IconName::Close, "Arklight", true, ActionKind::Quit),
        ],
    }
}

fn process_actions(p: &integrations::ProcessInfo) -> Vec<ContextAction> {
    let mut out = Vec::new();
    let is_grouped = p.pid == 0;
    if !is_grouped {
        out.push(act("End Process", Some(format!("PID {}", p.pid).into()), Some("↵"), IconName::Ban, "Process", true, ActionKind::EndProcess(p.pid, p.name.clone())));
        out.push(act("Show Executable in Arke", None, Some("Ctrl ↵"), IconName::FolderOpen, "Process", false, ActionKind::RevealProcessInArke(p.pid)));
        out.push(act("Open in Argus", None, None, IconName::Cpu, "Argus", false, ActionKind::OpenInArgus));
        out.push(act("Inspect Details", Some("Argus info".into()), None, IconName::Info, "Argus", false, ActionKind::InspectProcess(p.pid, p.name.clone())));
        out.push(act("Focus Window", None, None, IconName::PanelLeft, "Process", false, ActionKind::FocusProcessWindow(p.pid, p.name.clone())));
        out.push(act("Restart Process", None, None, IconName::RefreshCw, "Process", true, ActionKind::RestartProcess(p.pid, p.name.clone())));
        out.push(act("End Process Tree", Some("Includes children".into()), None, IconName::Delete, "Terminate", true, ActionKind::EndProcessTree(p.pid, p.name.clone())));
        out.push(act(format!("End All {}", p.name), None, None, IconName::Delete, "Terminate", true, ActionKind::EndAllProcesses(p.name.clone())));
        out.push(act("End as Administrator", Some("UAC prompt".into()), None, IconName::TriangleAlert, "Terminate", true, ActionKind::EndProcessAdmin(p.pid, p.name.clone())));
        out.push(act("Set Priority: High", None, None, IconName::Maximize, "Priority", false, ActionKind::SetProcessPriority(p.pid, p.name.clone(), 0x0000_0080, "High")));
        out.push(act("Set Priority: Normal", None, None, IconName::Check, "Priority", false, ActionKind::SetProcessPriority(p.pid, p.name.clone(), 0x0000_0020, "Normal")));
        out.push(act("Set Priority: Low", None, None, IconName::Minimize, "Priority", false, ActionKind::SetProcessPriority(p.pid, p.name.clone(), 0x0000_0040, "Low")));
        out.push(act("Copy PID", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(p.pid.to_string())));
    } else {
        out.push(act(format!("End All {}", p.name), None, Some("↵"), IconName::Delete, "Process", true, ActionKind::EndAllProcesses(p.name.clone())));
        out.push(act("Open in Argus", None, Some("Ctrl ↵"), IconName::Cpu, "Argus", false, ActionKind::OpenInArgus));
    }
    if let Some(exe) = &p.exe_path {
        out.push(act("Copy Executable Path", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(exe.display().to_string())));
    }
    out.push(act("Copy Process Name", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(p.name.clone())));
    out
}

fn file_actions(path: &Path) -> Vec<ContextAction> {
    let mut out = Vec::new();
    out.push(act("Open", None, Some("↵"), IconName::File, "File", false, ActionKind::OpenDefault(path.to_path_buf())));
    out.push(act("Show in Arke", None, Some("Ctrl ↵"), IconName::FolderOpen, "Arke", false, ActionKind::RevealInArke(path.to_path_buf(), false)));
    out.push(act("Show in New Arke Tab", None, None, IconName::Plus, "Arke", false, ActionKind::RevealInArke(path.to_path_buf(), true)));

    // Archive-specific (Arke v0.14.0 opens archives as folders!)
    if arke::is_archive(path) {
        out.push(act("Open Archive as Folder in Arke", Some("Arke 0.14".into()), None, IconName::FolderOpen, "Archive", false, ActionKind::OpenArchiveInArke(path.to_path_buf(), false)));
        out.push(act("Open Archive in New Arke Tab", None, None, IconName::Plus, "Archive", false, ActionKind::OpenArchiveInArke(path.to_path_buf(), true)));
        out.push(act("Extract Here", None, None, IconName::Folder, "Archive", false, ActionKind::ExtractArchive(path.to_path_buf(), false)));
        out.push(act("Extract to Folder", None, None, IconName::Folder, "Archive", false, ActionKind::ExtractArchive(path.to_path_buf(), true)));
    }

    // Type-specific actions
    if extras::is_image(path) {
        out.push(act("Copy Image to Clipboard", None, None, IconName::Copy, "Image", false, ActionKind::CopyImageToClipboard(path.to_path_buf())));
        out.push(act("Copy & Paste Image", None, None, IconName::ExternalLink, "Image", false, ActionKind::CopyAndPasteImage(path.to_path_buf())));
        out.push(act("Beautify / Add Mockup Frame", Some("Liquid Glass gradient + shadow".into()), None, IconName::Star, "Image Tools", false, ActionKind::BeautifyImage(path.to_path_buf())));
        out.push(act("Compress for Discord (< 8 MB)", Some("Auto JPEG".into()), None, IconName::HardDrive, "Image Tools", false, ActionKind::CompressImage(path.to_path_buf())));
        out.push(act("Resize 50%", Some("Lanczos3 PNG".into()), None, IconName::Minimize, "Image Tools", false, ActionKind::ResizeImageHalf(path.to_path_buf())));
        out.push(act("Extract Text (Offline OCR)", None, None, IconName::FileText, "Image Tools", false, ActionKind::OcrImageFile(path.to_path_buf())));
    }
    if extras::is_text_like(path) {
        out.push(act("Copy File Contents", None, None, IconName::FileText, "Text", false, ActionKind::CopyFileContents(path.to_path_buf())));
        out.push(act("Ask Local LLM: Explain / Summarize", None, None, IconName::Bot, "LLM", false, ActionKind::AskLlmAboutFile(path.to_path_buf())));
    }
    if extras::is_executable_or_script(path) {
        out.push(act("Run as Administrator", Some("UAC prompt".into()), None, IconName::TriangleAlert, "Run", false, ActionKind::RunAsAdmin(path.to_path_buf())));
        out.push(act("Run in Terminal", None, None, IconName::SquareTerminal, "Run", false, ActionKind::RunInTerminal(path.to_path_buf())));
    }

    // Open With (dynamic per file type)
    for handler in extras::open_with_apps(path) {
        out.push(act(
            format!("Open with {}", handler.name),
            None,
            None,
            IconName::ExternalLink,
            "Open With",
            false,
            ActionKind::OpenWithApp(path.to_path_buf(), handler),
        ));
    }
    out.push(act("Choose Another App…", None, None, IconName::Ellipsis, "Open With", false, ActionKind::OpenWithDialog(path.to_path_buf())));

    // General file operations
    out.push(act("Add to Floating Drop Shelf", None, None, IconName::Plus, "Drop Shelf", false, ActionKind::AddFilesToShelf(vec![path.display().to_string()])));
    out.push(act("Copy File", Some("CF_HDROP".into()), None, IconName::Copy, "Copy", false, ActionKind::CopyFileToClipboard(path.to_path_buf())));
    out.push(act("Copy Path", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(path.display().to_string())));
    if let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) {
        out.push(act("Copy Filename", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(name)));
    }
    if let Some(parent) = path.parent() {
        out.push(act("Open Parent Folder in Terminal", None, None, IconName::SquareTerminal, "More", false, ActionKind::OpenInTerminal(parent.to_path_buf())));
    }
    out.push(act("Show in Windows Explorer", None, None, IconName::Folder, "More", false, ActionKind::RevealInExplorer(path.to_path_buf())));
    out.push(act("Compress to ZIP", None, None, IconName::HardDrive, "More", false, ActionKind::CompressToZip(path.to_path_buf())));
    out.push(act("Rename…", None, None, IconName::Replace, "Manage", false, ActionKind::PromptRename(path.to_path_buf())));
    out.push(act("Properties", None, None, IconName::Info, "Manage", false, ActionKind::ShowProperties(path.to_path_buf())));
    out.push(act("Move to Recycle Bin", None, None, IconName::Delete, "Manage", true, ActionKind::TrashPath(path.to_path_buf())));
    out.push(act("Delete Permanently", None, None, IconName::TriangleAlert, "Manage", true, ActionKind::DeletePathPermanently(path.to_path_buf())));
    out
}

fn folder_actions(path: &Path) -> Vec<ContextAction> {
    let mut out = vec![
        act("Open in Arke", None, Some("↵"), IconName::FolderOpen, "Arke", false, ActionKind::OpenFolderInArke(path.to_path_buf(), false)),
        act("Open in New Arke Tab", None, Some("Ctrl ↵"), IconName::Plus, "Arke", false, ActionKind::OpenFolderInArke(path.to_path_buf(), true)),
        act("Open in Windows Terminal", None, None, IconName::SquareTerminal, "Open", false, ActionKind::OpenInTerminal(path.to_path_buf())),
    ];
    for editor in extras::detected_editors().into_iter().take(6) {
        out.push(act(
            format!("Open in {}", editor.name),
            None,
            None,
            IconName::ExternalLink,
            "Open With",
            false,
            ActionKind::OpenWithApp(path.to_path_buf(), editor),
        ));
    }
    out.push(act("Open in Windows Explorer", None, None, IconName::Folder, "More", false, ActionKind::RevealInExplorer(path.to_path_buf())));
    out.push(act("Copy Path", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(path.display().to_string())));
    if let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) {
        out.push(act("Copy Folder Name", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(name)));
    }
    out.push(act("Compress to ZIP", None, None, IconName::HardDrive, "Manage", false, ActionKind::CompressToZip(path.to_path_buf())));
    out.push(act("Rename…", None, None, IconName::Replace, "Manage", false, ActionKind::PromptRename(path.to_path_buf())));
    out.push(act("Properties", None, None, IconName::Info, "Manage", false, ActionKind::ShowProperties(path.to_path_buf())));
    out.push(act("Move to Recycle Bin", None, None, IconName::Delete, "Manage", true, ActionKind::TrashPath(path.to_path_buf())));
    out
}

fn project_actions(path: &Path) -> Vec<ContextAction> {
    let mut out = vec![
        act("Open in Arke", None, Some("↵"), IconName::FolderOpen, "Project", false, ActionKind::OpenFolderInArke(path.to_path_buf(), false)),
        act("Open in Windows Terminal", None, Some("Ctrl ↵"), IconName::SquareTerminal, "Project", false, ActionKind::OpenInTerminal(path.to_path_buf())),
    ];
    for editor in extras::detected_editors().into_iter().take(6) {
        out.push(act(
            format!("Open in {}", editor.name),
            None,
            None,
            IconName::ExternalLink,
            "Open With",
            false,
            ActionKind::OpenWithApp(path.to_path_buf(), editor),
        ));
    }
    if extras::claude_cli_available() {
        out.push(act("Open Claude Code in Terminal", None, None, IconName::Bot, "Project", false, ActionKind::OpenInClaudeTerminal(path.to_path_buf())));
    }
    out.push(act("Open in New Arke Tab", None, None, IconName::Plus, "Arke", false, ActionKind::OpenFolderInArke(path.to_path_buf(), true)));
    if let Some(url) = extras::git_remote_url(path) {
        out.push(act("Open Remote in Browser", Some(url.clone().into()), None, IconName::Github, "Git", false, ActionKind::OpenGitRemote(url)));
    }
    out.push(act("Git Status", None, None, IconName::Info, "Git", false, ActionKind::GitStatus(path.to_path_buf())));
    out.push(act("Git Pull in Terminal", None, None, IconName::RefreshCw, "Git", false, ActionKind::GitPullInTerminal(path.to_path_buf())));
    out.push(act("Copy Path", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(path.display().to_string())));
    out.push(act("Open in Windows Explorer", None, None, IconName::Folder, "More", false, ActionKind::RevealInExplorer(path.to_path_buf())));
    out
}

fn arke_location_actions(loc: &arke::ArkeLocation) -> Vec<ContextAction> {
    let mut out = vec![
        act("Open in Arke", None, Some("↵"), IconName::FolderOpen, "Arke", false, ActionKind::OpenArkeLocation(loc.clone(), false)),
        act("Open in New Arke Tab", None, Some("Ctrl ↵"), IconName::Plus, "Arke", false, ActionKind::OpenArkeLocation(loc.clone(), true)),
    ];
    match loc {
        arke::ArkeLocation::Folder(p) => {
            out.push(act("Open in Windows Terminal", None, None, IconName::SquareTerminal, "Open", false, ActionKind::OpenInTerminal(p.clone())));
            for editor in extras::detected_editors().into_iter().take(5) {
                out.push(act(format!("Open in {}", editor.name), None, None, IconName::ExternalLink, "Open With", false, ActionKind::OpenWithApp(p.clone(), editor)));
            }
            out.push(act("Copy Path", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(p.display().to_string())));
        }
        arke::ArkeLocation::Archive { path, .. } => {
            out.push(act("Reveal Archive in Arke", None, None, IconName::Folder, "Archive", false, ActionKind::RevealInArke(path.clone(), false)));
            out.push(act("Copy Archive Path", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(path.display().to_string())));
        }
        arke::ArkeLocation::Remote(url) => {
            out.push(act("Copy URL", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(url.clone())));
        }
    }
    out
}

fn app_actions(label: &SharedString, id: &str) -> Vec<ContextAction> {
    let (id, name) = (id.to_string(), label.to_string());
    vec![
        act("Open", None, Some("↵"), IconName::Play, "Application", false, ActionKind::LaunchApp { id: id.clone(), name: name.clone() }),
        act("Run as Administrator", Some("UAC prompt".into()), Some("Ctrl ↵"), IconName::TriangleAlert, "Application", false, ActionKind::LaunchAppAdmin { id: id.clone(), name: name.clone() }),
        act("Copy App Name", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(name)),
        act("Copy AppID", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(id)),
    ]
}

fn window_actions(hwnd: isize, exe: &str, title: &SharedString) -> Vec<ContextAction> {
    let mut out = vec![
        act("Switch to Window", None, Some("↵"), IconName::PanelLeft, "Window", false, ActionKind::FocusWindow(hwnd)),
        act("Close Window", None, Some("Ctrl ↵"), IconName::WindowClose, "Window", true, ActionKind::CloseWindow(hwnd)),
        act("Toggle Always on Top", None, None, IconName::Star, "Layout", false, ActionKind::ToggleAlwaysOnTop(hwnd)),
        act("Snap Left", None, None, IconName::PanelLeft, "Layout", false, ActionKind::SnapWindow(hwnd, extras::WindowSnap::Left)),
        act("Snap Right", None, None, IconName::PanelRight, "Layout", false, ActionKind::SnapWindow(hwnd, extras::WindowSnap::Right)),
        act("Center Window", None, None, IconName::Maximize, "Layout", false, ActionKind::SnapWindow(hwnd, extras::WindowSnap::Center)),
        act("Minimize", None, None, IconName::WindowMinimize, "Layout", false, ActionKind::MinimizeWindow(hwnd)),
        act("Maximize / Restore", None, None, IconName::WindowMaximize, "Layout", false, ActionKind::ToggleMaximizeWindow(hwnd)),
    ];
    if !exe.is_empty() {
        let p = PathBuf::from(exe);
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| exe.to_string());
        out.push(act("Show Executable in Arke", None, None, IconName::FolderOpen, "Process", false, ActionKind::RevealInArke(p, false)));
        out.push(act("End Process", None, None, IconName::Ban, "Process", true, ActionKind::EndWindowProcess(hwnd, name)));
    }
    out.push(act("Copy Window Title", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(title.to_string())));
    out
}

fn game_actions(g: &integrations::GameInfo, title: &SharedString) -> Vec<ContextAction> {
    let mut out = vec![
        act("Launch Game", Some(g.source.into()), Some("↵"), IconName::Play, "Game", false, ActionKind::OpenUrl(g.launch_url.clone())),
    ];
    if let Some(dir) = &g.install_dir {
        out.push(act("Open Install Folder in Arke", None, Some("Ctrl ↵"), IconName::FolderOpen, "Game", false, ActionKind::OpenFolderInArke(dir.clone(), false)));
        out.push(act("Open Install Folder in New Tab", None, None, IconName::Plus, "Game", false, ActionKind::OpenFolderInArke(dir.clone(), true)));
    }
    if let Some(lib) = &g.library_url {
        out.push(act("Open in Steam Library", None, None, IconName::ExternalLink, "Steam", false, ActionKind::OpenUrl(lib.clone())));
    }
    if let Some(store) = &g.store_url {
        out.push(act("Open Store Page", None, None, IconName::Globe, "Web", false, ActionKind::OpenUrl(store.clone())));
    }
    let wiki = format!("https://www.pcgamingwiki.com/w/index.php?search={}", extras::percent_encode(title.as_ref()));
    out.push(act("Search PCGamingWiki", None, None, IconName::Search, "Web", false, ActionKind::OpenUrl(wiki)));
    out.push(act("Copy Launch URL", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(g.launch_url.clone())));
    out
}

fn snippet_actions(name: &str, text: &str) -> Vec<ContextAction> {
    vec![
        act("Paste into Active App", None, Some("↵"), IconName::ExternalLink, "Snippet", false, ActionKind::PasteText(text.to_string())),
        act("Copy to Clipboard", None, Some("Ctrl ↵"), IconName::Copy, "Snippet", false, ActionKind::CopyText(text.to_string())),
        act("Edit snippets.json", None, None, IconName::FileText, "Manage", false, ActionKind::EditSnippets),
        act("Delete Snippet", None, None, IconName::Delete, "Manage", true, ActionKind::DeleteSnippet(name.to_string())),
    ]
}

fn calc_actions(expr: &str, result: &str) -> Vec<ContextAction> {
    let mut out = vec![
        act("Copy Result", None, Some("↵"), IconName::Copy, "Calculator", false, ActionKind::CopyText(result.to_string())),
        act("Paste Result", None, Some("Ctrl ↵"), IconName::ExternalLink, "Calculator", false, ActionKind::PasteText(result.to_string())),
        act("Copy Expression & Result", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(format!("{expr} = {result}"))),
    ];
    if let Ok(n) = result.parse::<i64>() {
        out.push(act("Copy as Hex", Some(format!("0x{n:X}").into()), None, IconName::Copy, "Formats", false, ActionKind::CopyText(format!("0x{n:X}"))));
        out.push(act("Copy as Binary", Some(format!("0b{n:b}").into()), None, IconName::Copy, "Formats", false, ActionKind::CopyText(format!("0b{n:b}"))));
    }
    out
}

fn emoji_actions(text: &str) -> Vec<ContextAction> {
    let codepoints = text.chars().map(|c| format!("U+{:04X}", c as u32)).collect::<Vec<_>>().join(" ");
    vec![
        act("Paste", None, Some("↵"), IconName::ExternalLink, "Emoji", false, ActionKind::PasteText(text.to_string())),
        act("Copy", None, Some("Ctrl ↵"), IconName::Copy, "Emoji", false, ActionKind::CopyText(text.to_string())),
        act("Copy Unicode Codepoints", Some(codepoints.clone().into()), None, IconName::Copy, "Copy", false, ActionKind::CopyText(codepoints)),
    ]
}

fn web_search_actions(query: &str, google_url: &str) -> Vec<ContextAction> {
    let enc = extras::percent_encode(query);
    vec![
        act("Search Google", None, Some("↵"), IconName::Globe, "Web", false, ActionKind::OpenUrl(google_url.to_string())),
        act("Ask Local LLM", None, Some("Ctrl ↵"), IconName::Bot, "LLM", false, ActionKind::AskLlm(query.to_string())),
        act("Search in Arke", Some("Opens Arke search".into()), None, IconName::Search, "Arke", false, ActionKind::SearchInArke(query.to_string())),
        act("Search GitHub", None, None, IconName::Github, "Web", false, ActionKind::OpenUrl(format!("https://github.com/search?q={enc}"))),
        act("Search YouTube", None, None, IconName::Play, "Web", false, ActionKind::OpenUrl(format!("https://www.youtube.com/results?search_query={enc}"))),
        act("Search Reddit", None, None, IconName::Globe, "Web", false, ActionKind::OpenUrl(format!("https://www.reddit.com/search/?q={enc}"))),
        act("Search Wikipedia", None, None, IconName::BookOpen, "Web", false, ActionKind::OpenUrl(format!("https://en.wikipedia.org/w/index.php?search={enc}"))),
        act("Copy Query", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(query.to_string())),
    ]
}

pub fn actions_for_screenshot(path: &Path) -> Vec<ContextAction> {
    vec![
        act("Copy Image", None, Some("↵"), IconName::Copy, "Screenshot", false, ActionKind::CopyImageToClipboard(path.to_path_buf())),
        act("Copy & Paste Image", None, Some("Ctrl ↵"), IconName::ExternalLink, "Screenshot", false, ActionKind::CopyAndPasteImage(path.to_path_buf())),
        act("Beautify / Add Mockup Frame", Some("Gradient + rounded shadow".into()), None, IconName::Star, "Image Tools", false, ActionKind::BeautifyImage(path.to_path_buf())),
        act("Compress for Discord (< 8 MB)", Some("Auto JPEG".into()), None, IconName::HardDrive, "Image Tools", false, ActionKind::CompressImage(path.to_path_buf())),
        act("Resize 50%", Some("Lanczos3 PNG".into()), None, IconName::Minimize, "Image Tools", false, ActionKind::ResizeImageHalf(path.to_path_buf())),
        act("Extract Text (Offline OCR)", None, None, IconName::FileText, "Image Tools", false, ActionKind::OcrImageFile(path.to_path_buf())),
        act("Add to Floating Drop Shelf", None, None, IconName::Plus, "Drop Shelf", false, ActionKind::AddFilesToShelf(vec![path.display().to_string()])),
        act("Open Image", None, None, IconName::Eye, "File", false, ActionKind::OpenDefault(path.to_path_buf())),
        act("Open With…", None, None, IconName::Ellipsis, "File", false, ActionKind::OpenWithDialog(path.to_path_buf())),
        act("Show in Arke", None, None, IconName::FolderOpen, "Arke", false, ActionKind::RevealInArke(path.to_path_buf(), false)),
        act("Show in New Arke Tab", None, None, IconName::Plus, "Arke", false, ActionKind::RevealInArke(path.to_path_buf(), true)),
        act("Copy File", Some("CF_HDROP".into()), None, IconName::Copy, "Copy", false, ActionKind::CopyFileToClipboard(path.to_path_buf())),
        act("Copy Path", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(path.display().to_string())),
        act("Move to Recycle Bin", None, None, IconName::Delete, "Manage", true, ActionKind::TrashPath(path.to_path_buf())),
    ]
}

fn suite_app_actions(id: &str, installed: bool, exe: Option<&Path>) -> Vec<ContextAction> {
    let comp = smooth_shell::SuiteCompanion::by_id(id);
    let name = comp.map_or(id, |c| c.name);
    let url = comp.map(|c| c.github_url()).unwrap_or_else(|| "https://github.com/Nezar-Mansour/arklight".into());
    let mut out = Vec::new();
    if installed {
        if let Some(p) = exe {
            out.push(act(format!("Launch {name}"), None, Some("↵"), IconName::Play, "Rust Suite", false, ActionKind::OpenDefault(p.to_path_buf())));
        }
        out.push(act(format!("Open {name} on GitHub"), None, Some("Ctrl ↵"), IconName::Github, "Rust Suite", false, ActionKind::OpenUrl(url)));
        out.push(act(format!("Reinstall Latest {name} Release"), None, None, IconName::RefreshCw, "Rust Suite", false, ActionKind::InstallCompanion(id.to_string())));
    } else {
        out.push(act(format!("Download & Install {name}"), Some("Official GitHub Release".into()), Some("↵"), IconName::Plus, "Rust Suite", false, ActionKind::InstallCompanion(id.to_string())));
        out.push(act(format!("Open {name} on GitHub"), None, Some("Ctrl ↵"), IconName::Github, "Rust Suite", false, ActionKind::OpenUrl(url)));
    }
    out
}

fn note_line_actions(index: usize, text: &str) -> Vec<ContextAction> {
    let is_check = text.starts_with("- [ ] ") || text.starts_with("- [x] ") || text.starts_with("- [X] ");
    let mut out = vec![
        act(
            if is_check { "Toggle Checkbox" } else { "Copy Note" },
            None,
            Some("↵"),
            if is_check { IconName::Check } else { IconName::Copy },
            "Scratchpad",
            false,
            ActionKind::NoteToggleOrCopy { index, text: text.to_string() },
        ),
        act("Paste into Active App", None, Some("Ctrl ↵"), IconName::ExternalLink, "Scratchpad", false, ActionKind::PasteText(text.to_string())),
        act("Ask Local LLM About Scratchpad", None, None, IconName::Bot, "LLM", false, ActionKind::AskLlm(format!("Here are my scratchpad notes:\n\n{}\n\nHelp me organize or act on them.", scratchpad::full_text()))),
        act("Copy All Notes", None, None, IconName::Copy, "Scratchpad", false, ActionKind::CopyText(scratchpad::full_text())),
    ];
    if let Some(p) = scratchpad::path() {
        out.push(act("Open scratchpad.md", None, None, IconName::FileText, "Scratchpad", false, ActionKind::OpenDefault(p)));
    }
    out.push(act("Delete Note", None, None, IconName::Delete, "Manage", true, ActionKind::NoteDelete(index)));
    out.push(act("Clear Entire Scratchpad", None, None, IconName::TriangleAlert, "Manage", true, ActionKind::NoteClearAll));
    out
}

pub fn actions_for_chat() -> Vec<ContextAction> {
    vec![
        act("Copy Last Answer", None, Some("↵"), IconName::Copy, "Chat", false, ActionKind::CopyLastChatAnswer),
        act("Copy Full Chat (Markdown)", None, None, IconName::FileText, "Chat", false, ActionKind::CopyFullChat),
        act("New Chat (Clear)", None, None, IconName::Undo2, "Chat", true, ActionKind::ClearChat),
    ]
}

fn torrent_actions(t: &integrations::TorrentInfo) -> Vec<ContextAction> {
    let mut out = vec![
        act(
            if t.paused { "Resume Torrent" } else { "Pause Torrent" },
            Some(t.state.clone().into()),
            Some("↵"),
            if t.paused { IconName::Play } else { IconName::Ban },
            "rustTorrent",
            false,
            ActionKind::ToggleTorrent {
                id: t.id.clone(),
                name: t.name.clone(),
                pause: !t.paused,
            },
        ),
        act("Open in rustTorrent", None, Some("Ctrl ↵"), IconName::ExternalLink, "rustTorrent", false, ActionKind::OpenRustTorrent),
    ];
    if let Some(dir) = &t.output_folder {
        out.push(act("Open Folder in Arke", None, None, IconName::FolderOpen, "Arke", false, ActionKind::OpenFolderInArke(dir.clone(), false)));
        out.push(act("Open Folder in New Arke Tab", None, None, IconName::Plus, "Arke", false, ActionKind::OpenFolderInArke(dir.clone(), true)));
        out.push(act("Copy Output Folder", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(dir.display().to_string())));
    }
    out.push(act("Copy Torrent Name", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(t.name.clone())));
    out
}

fn stash_item_actions(item: &smooth_shell::StashItem) -> Vec<ContextAction> {
    let mut out = vec![
        act("Paste into Active App", None, Some("↵"), IconName::ExternalLink, "Clipboard", false, ActionKind::StashPaste(item.id)),
        act("Copy to Clipboard", None, Some("Ctrl ↵"), IconName::Copy, "Clipboard", false, ActionKind::StashCopy(item.id)),
        act(
            if item.pinned { "Unpin" } else { "Pin to Top" },
            None,
            None,
            if item.pinned { IconName::StarFill } else { IconName::Star },
            "Clipboard",
            false,
            ActionKind::StashPin(item.id),
        ),
    ];
    match &item.kind {
        smooth_shell::StashKind::Text(t) => {
            out.insert(
                2,
                act(
                    "Edit in Floating Text Pad",
                    Some("Edit, Trim, JSON, Dedupe, Redact & Paste Back".into()),
                    Some("Ctrl E"),
                    IconName::FileText,
                    "Clipboard",
                    false,
                    ActionKind::EditStashText(item.id),
                ),
            );
            let trimmed = t.trim();
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                out.push(act("Open URL in Browser", None, None, IconName::Globe, "Actions", false, ActionKind::OpenUrl(trimmed.to_string())));
            }
            out.push(act("Save as Snippet", None, None, IconName::Plus, "Actions", false, ActionKind::SaveClipboardAsSnippet(t.clone())));
            out.push(act("Ask Local LLM", None, None, IconName::Bot, "LLM", false, ActionKind::AskLlm(format!("Help me with this:\n\n{t}"))));
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                out.push(act("Prettify JSON & Copy", None, None, IconName::FileText, "Transform", false, ActionKind::TransformStashText { text: t.clone(), transform: smooth_shell::TextTransform::PrettyJson, paste: false }));
            }
            out.push(act("Redact Secrets, Emails & IPs (Copy)", None, None, IconName::EyeOff, "Transform", false, ActionKind::TransformStashText { text: t.clone(), transform: smooth_shell::TextTransform::Redact, paste: false }));
            out.push(act("Join to Single Line (Copy)", None, None, IconName::ALargeSmall, "Transform", false, ActionKind::TransformStashText { text: t.clone(), transform: smooth_shell::TextTransform::OneLine, paste: false }));
            out.push(act("Deduplicate Lines (Copy)", None, None, IconName::ALargeSmall, "Transform", false, ActionKind::TransformStashText { text: t.clone(), transform: smooth_shell::TextTransform::Dedupe, paste: false }));
            out.push(act("Strip Blank Lines (Copy)", None, None, IconName::ALargeSmall, "Transform", false, ActionKind::TransformStashText { text: t.clone(), transform: smooth_shell::TextTransform::StripEmpty, paste: false }));
            out.push(act("Sort Lines A–Z (Copy)", None, None, IconName::ALargeSmall, "Transform", false, ActionKind::TransformStashText { text: t.clone(), transform: smooth_shell::TextTransform::Sort, paste: false }));
            out.push(act("Paste Uppercase", None, None, IconName::ALargeSmall, "Transform", false, ActionKind::PasteText(t.to_uppercase())));
            out.push(act("Paste Lowercase", None, None, IconName::ALargeSmall, "Transform", false, ActionKind::PasteText(t.to_lowercase())));
            out.push(act("Paste Trimmed", None, None, IconName::ALargeSmall, "Transform", false, ActionKind::PasteText(trimmed.to_string())));
        }
        smooth_shell::StashKind::Code { code, .. } => {
            out.push(act("Copy Code", None, None, IconName::Copy, "2FA Code", false, ActionKind::CopyText(code.clone())));
        }
        smooth_shell::StashKind::Image(path) => {
            let p = PathBuf::from(path);
            out.push(act("Draw / Mark Up Image", None, None, IconName::Replace, "Image", false, ActionKind::DrawOnImage(p.clone())));
            out.push(act("Open Image", None, None, IconName::Eye, "File", false, ActionKind::OpenDefault(p.clone())));
            out.push(act("Show in Arke", None, None, IconName::FolderOpen, "Arke", false, ActionKind::RevealInArke(p.clone(), false)));
            out.push(act("Copy File Path", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(path.clone())));
        }
        smooth_shell::StashKind::Files(files) => {
            if let Some(first) = files.first() {
                let p = PathBuf::from(first);
                out.push(act("Open First File", None, None, IconName::File, "File", false, ActionKind::OpenDefault(p.clone())));
                out.push(act("Show in Arke", None, None, IconName::FolderOpen, "Arke", false, ActionKind::RevealInArke(p.clone(), false)));
                out.push(act("Copy Paths", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(files.join("\n"))));
            }
        }
    }
    out.push(act("Open Visual Stash (Win+V)", None, None, IconName::PanelLeft, "Shell", false, ActionKind::OpenShellPanel(smooth_shell::PanelTarget::Clips)));
    out.push(act("Delete from Stash", None, None, IconName::Delete, "Manage", true, ActionKind::StashDelete(item.id)));
    out.push(act("Clear Unpinned Stash", None, None, IconName::TriangleAlert, "Manage", true, ActionKind::StashClear));
    out
}

fn extension_actions(ext: &extensions::ExtEntry) -> Vec<ContextAction> {
    let (primary_label, primary_icon) = match ext.mode {
        extensions::ExtMode::Copy => ("Run & Copy Output", IconName::Copy),
        extensions::ExtMode::OpenUrl => ("Open URL", IconName::Globe),
        extensions::ExtMode::Toast | extensions::ExtMode::Run => ("Run Extension", IconName::Play),
    };
    let mut out = vec![act(
        primary_label,
        None,
        Some("↵"),
        primary_icon,
        "Extension",
        false,
        ActionKind::RunExtension(ext.clone()),
    )];
    if let Some(path) = &ext.source_path {
        out.push(act("Edit Manifest", None, Some("Ctrl ↵"), IconName::FileText, "Extension", false, ActionKind::OpenDefault(path.clone())));
        out.push(act("Show Manifest in Arke", None, None, IconName::FolderOpen, "Arke", false, ActionKind::RevealInArke(path.clone(), false)));
        if let Some(url) = &ext.url {
            out.push(act("Copy URL", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(url.clone())));
        }
    } else if let Some(url) = &ext.url {
        out.push(act("Copy URL", None, Some("Ctrl ↵"), IconName::Copy, "Copy", false, ActionKind::CopyText(url.clone())));
    }
    out.push(act("Reload Extensions", None, None, IconName::RefreshCw, "Extension", false, ActionKind::ReloadExtensions));
    out.push(act("Copy Extension ID", None, None, IconName::Copy, "Copy", false, ActionKind::CopyText(ext.id.clone())));
    out
}

/// Start or open something away from the UI thread, and say so if nothing comes of it.
fn start(name: String, job: impl FnOnce() -> windows::core::Result<()> + Send + 'static, cx: &mut App) {
    // The keyboard is still ours to give, and what is started should get it.
    smooth_platform::wins::let_forward();
    let (failed, reason) = async_channel::bounded(1);
    smooth_platform::util::aside(job, move |why| drop(failed.try_send(why)));
    cx.spawn(async move |cx| {
        if let Ok(why) = reason.recv().await {
            cx.update(|cx| warn(format!("Couldn't start {name}: {why}"), cx));
        }
    })
    .detach();
}

/// Open a file with its program, or run it if it is one.
fn open_file(path: PathBuf, cx: &mut App) {
    use windows::Win32::Foundation::ERROR_NO_ASSOCIATION;
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
    let open = move || match smooth_platform::util::start(&path.to_string_lossy(), "", false) {
        Err(e) if e.code() == ERROR_NO_ASSOCIATION.to_hresult() => {
            extras::open_with_dialog(&path);
            Ok(())
        }
        r => r,
    };
    start(name, open, cx);
}

/// Say so if a program could not be started.
fn check<T>(name: &str, started: std::io::Result<T>, cx: &mut App) {
    if let Err(e) = started {
        warn(format!("Couldn't start {name}: {}", why_not(&e)), cx);
    }
}
fn why_not(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound { "it isn't installed".into() } else { e.to_string() }
}

/// Execute an action. State-level actions affecting `Launcher` return a matching `ActionOutcome`.
pub fn execute(action: &ActionKind, cx: &mut App) -> ActionOutcome {
    match action.clone() {
        // Launcher-owned outcomes
        ActionKind::AskLlm(q) => return ActionOutcome::StartChat(q),
        ActionKind::InspectProcess(pid, name) => return ActionOutcome::InspectProcess(pid, name),
        ActionKind::PromptRename(path) => return ActionOutcome::PromptRename(path),
        ActionKind::EnterMode(prefix) => return ActionOutcome::EnterMode(prefix),
        ActionKind::CopyLastChatAnswer => return ActionOutcome::CopyLastChatAnswer,
        ActionKind::CopyFullChat => return ActionOutcome::CopyFullChat,
        ActionKind::ClearChat => return ActionOutcome::ClearChat,
        ActionKind::InstallUpdate(info) => return ActionOutcome::InstallUpdate(info),
        ActionKind::ViewReleaseNotes(info) => {
            return ActionOutcome::ShowInspector {
                title: format!("Arklight {} release notes", info.tag).into(),
                body: info.notes,
            };
        }
        ActionKind::SkipUpdate(ver) => return ActionOutcome::SkipUpdate(ver),
        ActionKind::CheckForUpdates => return ActionOutcome::CheckForUpdates,
        ActionKind::ReloadExtensions => return ActionOutcome::ReloadExtensions,

        // Embedded Smooth Shell & Unified Stash
        ActionKind::ToggleShellModule(key) => {
            if let Some(b) = crate::shell_bridge(cx) {
                let was = b.snapshot().module_enabled(key);
                b.send(smooth_shell::ShellCmd::ToggleModule(key));
                toast(format!("{}: {}", key.label(), if was { "OFF" } else { "ON" }), cx);
            }
            return ActionOutcome::RefreshShell;
        }
        ActionKind::OpenShellPanel(panel) => {
            if let Some(b) = crate::shell_bridge(cx) {
                b.send(smooth_shell::ShellCmd::OpenPanel(panel));
            }
        }
        ActionKind::RunShellCmd { cmd, toast_msg, keep_open } => {
            if let Some(b) = crate::shell_bridge(cx) {
                b.send(cmd);
            }
            if let Some(msg) = toast_msg {
                toast(msg, cx);
            }
            if keep_open {
                return ActionOutcome::RefreshShell;
            }
        }
        ActionKind::StashPaste(id) => {
            if let Some(b) = crate::shell_bridge(cx) {
                b.send(smooth_shell::ShellCmd::StashPaste(id));
            }
        }
        ActionKind::StashCopy(id) => {
            if let Some(b) = crate::shell_bridge(cx) {
                b.send(smooth_shell::ShellCmd::StashCopy(id));
            }
            toast("Copied", cx);
        }
        ActionKind::StashPin(id) => {
            if let Some(b) = crate::shell_bridge(cx) {
                b.send(smooth_shell::ShellCmd::StashPin(id));
            }
            toast("Toggled pin", cx);
            return ActionOutcome::RefreshShell;
        }
        ActionKind::StashDelete(id) => {
            if let Some(b) = crate::shell_bridge(cx) {
                b.send(smooth_shell::ShellCmd::StashDelete(id));
            }
            toast("Deleted from stash", cx);
            return ActionOutcome::RefreshShell;
        }
        ActionKind::StashClear => {
            if let Some(b) = crate::shell_bridge(cx) {
                b.send(smooth_shell::ShellCmd::StashClear);
            }
            toast("Cleared unpinned stash", cx);
            return ActionOutcome::RefreshShell;
        }
        ActionKind::EditStashText(id) => {
            if let Some(b) = crate::shell_bridge(cx) {
                b.send(smooth_shell::ShellCmd::EditStashText(id));
            }
        }
        ActionKind::TransformStashText { text, transform, paste } => match smooth_shell::transform_text(&text, transform) {
            Ok(out) => {
                cx.write_to_clipboard(ClipboardItem::new_string(out));
                if paste {
                    std::thread::spawn(extras::paste);
                }
                toast(transform.done_label(), cx);
            }
            Err(e) => warn(e, cx),
        },
        ActionKind::DrawOnImage(path) => {
            std::thread::spawn(move || {
                let _ = smooth_platform::apps::draw_on(&path.to_string_lossy());
            });
        }

        // rustTorrent (rtbit)
        ActionKind::OpenRustTorrent => check("rustTorrent", integrations::open_rust_torrent(), cx),
        ActionKind::ToggleTorrent { id, name, pause } => {
            let verb = if pause { "Paused" } else { "Resumed" };
            cx.spawn(async move |cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { integrations::set_torrent_paused(&id, pause) })
                    .await;
                cx.update(|cx| match res {
                    Ok(()) => toast(format!("{verb} {name}"), cx),
                    Err(e) => warn(format!("rustTorrent error: {e}"), cx),
                });
            })
            .detach();
        }

        // Tier 3 Extensions
        ActionKind::RunExtension(ext) => match ext.mode {
            extensions::ExtMode::OpenUrl => {
                if let Some(url) = ext.url {
                    start(ext.name, move || smooth_platform::util::start(&url, "", false), cx);
                }
            }
            extensions::ExtMode::Run => {
                if let Err(e) = extensions::spawn_run(&ext) {
                    warn(format!("{} failed: {e}", ext.name), cx);
                }
            }
            extensions::ExtMode::Copy => {
                let name = ext.name.clone();
                cx.spawn(async move |cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { extensions::run_capture(&ext) })
                        .await;
                    cx.update(|cx| match res {
                        Ok(stdout) => {
                            let trimmed = stdout.trim().to_string();
                            if trimmed.is_empty() {
                                toast(format!("{name}: no output"), cx);
                            } else {
                                cx.write_to_clipboard(ClipboardItem::new_string(trimmed));
                                toast(format!("Copied: {name}"), cx);
                            }
                        }
                        Err(e) => warn(format!("{name} failed: {e}"), cx),
                    });
                })
                .detach();
            }
            extensions::ExtMode::Toast => {
                let name = ext.name.clone();
                cx.spawn(async move |cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { extensions::run_capture(&ext) })
                        .await;
                    cx.update(|cx| match res {
                        Ok(stdout) => {
                            let msg = extensions::first_non_empty_line(&stdout)
                                .map(ToString::to_string)
                                .unwrap_or_else(|| format!("{name} finished"));
                            toast(msg, cx);
                        }
                        Err(e) => warn(format!("{name} failed: {e}"), cx),
                    });
                })
                .detach();
            }
        },

        // Process actions
        ActionKind::EndProcess(pid, name) => match integrations::kill(pid, &name) {
            Ok(()) => toast(format!("Ended {name}"), cx),
            Err(e) => warn(format!("Couldn't end {name}: {e}"), cx),
        },
        ActionKind::EndProcessTree(pid, name) => match integrations::kill_tree(pid, &name) {
            Ok(n) => toast(format!("Ended {name} ({n} procs)"), cx),
            Err(e) => warn(format!("Couldn't end tree: {e}"), cx),
        },
        ActionKind::EndAllProcesses(name) => match integrations::kill_all_by_name(&name) {
            Ok(n) => toast(format!("Ended {n} × {name}"), cx),
            Err(e) => warn(format!("Couldn't end {name}: {e}"), cx),
        },
        ActionKind::EndProcessAdmin(pid, name) => match integrations::kill_as_admin(pid) {
            Ok(()) => toast(format!("Requested admin end for {name}"), cx),
            Err(e) => warn(format!("Couldn't elevate: {e}"), cx),
        },
        ActionKind::RestartProcess(pid, name) => {
            let label = name.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = integrations::restart_process(pid, &name);
                })
                .detach();
            toast(format!("Restarting {label}"), cx);
        }
        ActionKind::SetProcessPriority(pid, name, class, label) => {
            match integrations::set_process_priority(pid, class) {
                Ok(()) => toast(format!("{name}: {label} priority"), cx),
                Err(e) => warn(format!("Couldn't set priority: {e}"), cx),
            }
        }
        ActionKind::OpenInArgus => check("Argus", integrations::open_argus(), cx),
        ActionKind::FocusProcessWindow(pid, name) => {
            if let Some(hwnd) = integrations::process_window(pid) {
                extras::focus_window(hwnd);
            } else {
                warn(format!("{name} has no open window"), cx);
            }
        }
        ActionKind::RevealProcessInArke(pid) => {
            if let Some(path) = integrations::process_path(pid) {
                cx.background_executor()
                    .spawn(async move {
                        arke::reveal_file(&path, false);
                    })
                    .detach();
            } else {
                warn("Couldn't find executable path", cx);
            }
        }

        // Files & Archives
        ActionKind::OpenDefault(path) => open_file(path, cx),
        ActionKind::RevealInArke(path, new_tab) => {
            cx.background_executor()
                .spawn(async move {
                    arke::reveal_file(&path, new_tab);
                })
                .detach();
        }
        ActionKind::OpenArchiveInArke(path, new_tab) => {
            cx.background_executor()
                .spawn(async move {
                    arke::open_archive_as_folder(&path, new_tab);
                })
                .detach();
        }
        ActionKind::OpenWithApp(path, handler) => check(&handler.name, extras::open_with_app(&path, &handler), cx),
        ActionKind::OpenWithDialog(path) => extras::open_with_dialog(&path),
        ActionKind::RevealInExplorer(path) => {
            let mut cmd = Process::new("explorer.exe");
            if path.is_dir() {
                cmd.arg(&path);
            } else {
                cmd.arg(format!("/select,{}", path.display()));
            }
            check("Explorer", cmd.spawn().map(drop), cx);
        }
        ActionKind::CopyFileToClipboard(path) => {
            if extras::copy_files_to_clipboard(&[path]).is_some() {
                toast("File copied", cx);
            } else {
                warn("Couldn't copy file", cx);
            }
        }
        ActionKind::CopyImageToClipboard(path) => {
            std::thread::spawn(move || extras::copy_image(&path));
            toast("Image copied", cx);
        }
        ActionKind::CopyAndPasteImage(path) => {
            std::thread::spawn(move || {
                if extras::copy_image(&path).is_some() {
                    extras::paste();
                }
            });
            toast("Pasting image", cx);
        }
        ActionKind::CopyFileContents(path) => match std::fs::read_to_string(&path) {
            Ok(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                toast("File contents copied", cx);
            }
            Err(e) => warn(format!("Couldn't read file: {e}"), cx),
        },
        ActionKind::AskLlmAboutFile(path) => {
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let content = std::fs::read_to_string(&path).unwrap_or_default();
            let truncated = if content.len() > 6000 {
                let end = (0..=6000).rev().find(|&i| content.is_char_boundary(i)).unwrap_or(0);
                format!("{}…\n[truncated]", &content[..end])
            } else {
                content
            };
            return ActionOutcome::StartChat(format!("Summarize and explain `{name}`:\n\n```\n{truncated}\n```"));
        }
        ActionKind::RunAsAdmin(path) => match extras::run_as_admin(&path, None) {
            Ok(()) => {}
            Err(e) => warn(format!("Couldn't elevate: {e}"), cx),
        },
        ActionKind::RunInTerminal(path) => {
            let dir = path.parent().unwrap_or(Path::new("."));
            check("Windows Terminal", Process::new("wt.exe").arg("-d").arg(dir).arg("cmd").arg("/k").arg(&path).spawn(), cx);
        }
        ActionKind::ExtractArchive(path, subfolder) => {
            match extras::extract_archive(&path, subfolder) {
                Ok(dest) => {
                    toast("Extracted", cx);
                    cx.background_executor()
                        .spawn(async move {
                            arke::open_folder(&dest, false);
                        })
                        .detach();
                }
                Err(e) => warn(format!("Extract failed: {e}"), cx),
            }
        }
        ActionKind::CompressToZip(path) => match extras::compress_to_zip(&path) {
            Ok(dest) => toast(format!("Created {}", dest.file_name().unwrap_or_default().to_string_lossy()), cx),
            Err(e) => warn(format!("Zip failed: {e}"), cx),
        },
        ActionKind::ShowProperties(path) => extras::show_properties(&path),
        ActionKind::TrashPath(path) => match extras::trash_path(&path) {
            Ok(()) => toast("Moved to Recycle Bin", cx),
            Err(e) => warn(e, cx),
        },
        ActionKind::DeletePathPermanently(path) => match extras::delete_permanently(&path) {
            Ok(()) => toast("Deleted permanently", cx),
            Err(e) => warn(format!("Delete failed: {e}"), cx),
        },

        // Folders & Projects
        ActionKind::OpenFolderInArke(path, new_tab) => {
            cx.background_executor()
                .spawn(async move {
                    arke::open_folder(&path, new_tab);
                })
                .detach();
        }
        ActionKind::OpenInTerminal(path) => {
            check("Windows Terminal", Process::new("wt.exe").arg("-d").arg(path).spawn(), cx);
        }
        ActionKind::OpenInClaudeTerminal(path) => {
            check("Windows Terminal", Process::new("wt.exe").arg("-d").arg(path).arg("claude").spawn(), cx);
        }
        ActionKind::GitStatus(path) => {
            let summary = extras::git_status_summary(&path);
            toast(summary, cx);
            return ActionOutcome::KeepOpen;
        }
        ActionKind::GitPullInTerminal(path) => {
            check("Windows Terminal", Process::new("wt.exe").arg("-d").arg(path).arg("cmd").arg("/k").arg("git pull").spawn(), cx);
        }
        ActionKind::SearchInArke(q) => arke::open_search_window(&q),

        // Arke location
        ActionKind::OpenArkeLocation(loc, new_tab) => {
            cx.background_executor()
                .spawn(async move {
                    arke::open_location(&loc, new_tab);
                })
                .detach();
        }

        // Apps
        ActionKind::LaunchApp { id, name } => start(name, move || smooth_platform::apps::launch(&id, false), cx),
        ActionKind::LaunchAppAdmin { id, name } => {
            let cmd = format!("Start-Process 'shell:AppsFolder\\{}' -Verb RunAs", id.replace('\'', "''"));
            if let Err(e) = extras::run_as_admin(Path::new("powershell.exe"), Some(&format!("-NoProfile -WindowStyle Hidden -Command \"{cmd}\""))) {
                warn(format!("Couldn't start {name} as administrator: {e}"), cx);
            }
        }

        // Windows
        ActionKind::FocusWindow(hwnd) => extras::focus_window(hwnd),
        ActionKind::CloseWindow(hwnd) => {
            extras::close_window(hwnd);
            toast("Window closed", cx);
        }
        ActionKind::MinimizeWindow(hwnd) => extras::minimize_window(hwnd),
        ActionKind::ToggleMaximizeWindow(hwnd) => extras::toggle_maximize_window(hwnd),
        ActionKind::ToggleAlwaysOnTop(hwnd) => {
            let pinned = extras::toggle_always_on_top(hwnd);
            toast(if pinned { "Pinned on top" } else { "Unpinned" }, cx);
        }
        ActionKind::SnapWindow(hwnd, snap) => extras::snap_window(hwnd, snap),
        ActionKind::EndWindowProcess(hwnd, name) => {
            if let Some(pid) = extras::window_pid(hwnd) {
                match integrations::kill(pid, &name) {
                    Ok(()) => toast(format!("Ended {name}"), cx),
                    Err(e) => warn(format!("Couldn't end {name}: {e}"), cx),
                }
            }
        }

        // General
        ActionKind::OpenUrl(url) | ActionKind::OpenGitRemote(url) => start(url.clone(), move || smooth_platform::util::start(&url, "", false), cx),
        ActionKind::CopyText(text) => {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            toast("Copied", cx);
        }
        ActionKind::PasteText(text) => {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            extras::paste();
        }
        ActionKind::SaveClipboardAsSnippet(text) => {
            let key = format!("clip{}", smooth_platform::util::now() % 10000);
            match extras::save_snippet(&key, &text) {
                Ok(()) => toast(format!("Saved snippet ;{key}"), cx),
                Err(e) => warn(format!("Couldn't save snippet: {e}"), cx),
            }
        }
        ActionKind::EditSnippets => {
            if let Some(path) = extras::snippets_path() {
                open_file(path, cx);
            }
        }
        ActionKind::DeleteSnippet(name) => match extras::delete_snippet(&name) {
            Ok(()) => toast(format!("Deleted ;{name}"), cx),
            Err(e) => warn(format!("Couldn't delete snippet: {e}"), cx),
        },
        ActionKind::RunArkeCommand(id) => {
            cx.background_executor()
                .spawn(async move { arke::run_command(&id) })
                .detach();
        }
        ActionKind::RunSystem(extras::System::WinKey) => {
            if let Some(b) = crate::shell_bridge(cx) {
                let was = b.snapshot().module_enabled(smooth_shell::ModuleKey::StartUsesArklight);
                b.send(smooth_shell::ShellCmd::ToggleModule(smooth_shell::ModuleKey::StartUsesArklight));
                toast(
                    if was {
                        "Windows key now opens Smooth Start"
                    } else {
                        "Windows key now opens Arklight"
                    },
                    cx,
                );
            } else {
                warn("The bar isn't running, so the Windows key can't be changed", cx);
            }
        }
        ActionKind::RunSystem(cmd) => check(cmd.title(), cmd.run(), cx),
        ActionKind::RunProgram(program, args) => {
            let name = Path::new(&program).file_stem().unwrap_or_default().to_string_lossy().into_owned();
            check(&name, Process::new(&program).args(args).creation_flags(CREATE_NO_WINDOW).spawn(), cx);
        }
        ActionKind::PostUrl(url, body) => {
            cx.background_executor().spawn(async move { integrations::post(&url, &body) }).detach();
        }
        ActionKind::SetLauncherOpacity(op) => return ActionOutcome::SetLauncherOpacity(op),
        ActionKind::ResetLauncherPosition => return ActionOutcome::ResetLauncherPosition,

        // Rust Companion Suite
        ActionKind::InstallCompanion(id) => {
            let name = smooth_shell::SuiteCompanion::by_id(&id).map_or(id.clone(), |c| c.name.to_string());
            toast(format!("Downloading latest {name} installer…"), cx);
            cx.spawn(async move |cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { smooth_shell::install_companion(&id) })
                    .await;
                cx.update(|cx| match res {
                    Ok(msg) => toast(msg, cx),
                    Err(e) => warn(e, cx),
                });
            })
            .detach();
        }
        ActionKind::InstallAllMissingCompanions => {
            let missing: Vec<String> = smooth_shell::suite_status_all()
                .into_iter()
                .filter(|s| !s.installed)
                .map(|s| s.id.to_string())
                .collect();
            if missing.is_empty() {
                toast("All Rust companions are already installed!", cx);
                return ActionOutcome::KeepOpen;
            }
            toast(format!("Downloading {} official installers…", missing.len()), cx);
            cx.spawn(async move |cx| {
                for id in missing {
                    let res = cx
                        .background_executor()
                        .spawn(async move { smooth_shell::install_companion(&id) })
                        .await;
                    cx.update(|cx| match res {
                        Ok(msg) => toast(msg, cx),
                        Err(e) => warn(e, cx),
                    });
                }
            })
            .detach();
        }
        ActionKind::DismissSuiteTip => return ActionOutcome::DismissSuiteTip,

        // Scratchpad (`note`)
        ActionKind::NoteAdd(text) => match scratchpad::add(&text) {
            Ok(_) => {
                toast("Added to scratchpad", cx);
                return ActionOutcome::ResetQueryTo("note ");
            }
            Err(e) => {
                warn(e, cx);
                return ActionOutcome::KeepOpen;
            }
        },
        ActionKind::NoteToggleOrCopy { index, text } => match scratchpad::toggle_checkbox(index) {
            Ok(Some(checked)) => {
                toast(if checked { "Checked off" } else { "Unchecked" }, cx);
                return ActionOutcome::RefreshList;
            }
            Ok(None) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                toast("Copied note", cx);
            }
            Err(e) => {
                warn(e, cx);
                return ActionOutcome::KeepOpen;
            }
        },
        ActionKind::NoteDelete(index) => match scratchpad::delete(index) {
            Ok(()) => {
                toast("Deleted note", cx);
                return ActionOutcome::RefreshList;
            }
            Err(e) => {
                warn(e, cx);
                return ActionOutcome::KeepOpen;
            }
        },
        ActionKind::NoteClearAll => match scratchpad::clear() {
            Ok(()) => {
                toast("Cleared scratchpad", cx);
                return ActionOutcome::RefreshList;
            }
            Err(e) => {
                warn(e, cx);
                return ActionOutcome::KeepOpen;
            }
        },

        // Named Multi-Monitor Window Layouts
        ActionKind::SaveLayout(name) => match layouts::save_current(&name) {
            Ok(n) => {
                toast(format!("Saved layout '{name}' ({n} windows)"), cx);
                return ActionOutcome::ResetQueryTo("layout ");
            }
            Err(e) => {
                warn(e, cx);
                return ActionOutcome::KeepOpen;
            }
        },
        ActionKind::ApplyLayout(name) => match layouts::apply(&name) {
            Ok((moved, total)) => toast(format!("Applied '{name}' ({moved}/{total} windows)"), cx),
            Err(e) => warn(e, cx),
        },
        ActionKind::DeleteLayout(name) => match layouts::delete(&name) {
            Ok(()) => {
                toast(format!("Deleted layout '{name}'"), cx);
                return ActionOutcome::RefreshList;
            }
            Err(e) => {
                warn(e, cx);
                return ActionOutcome::KeepOpen;
            }
        },

        // Instant Image Tools & Drop Shelf
        ActionKind::CompressImage(path) => {
            cx.spawn(async move |cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        let (dest, bytes) = extras::compress_image_for_discord(&path)?;
                        let _ = extras::copy_files_to_clipboard(std::slice::from_ref(&dest));
                        Ok::<_, String>((dest, bytes))
                    })
                    .await;
                cx.update(|cx| match res {
                    Ok((dest, bytes)) => {
                        let kb = bytes / 1024;
                        let name = dest.file_name().unwrap_or_default().to_string_lossy();
                        toast(format!("Compressed ({kb} KB) & copied: {name}"), cx);
                    }
                    Err(e) => warn(e, cx),
                });
            })
            .detach();
        }
        ActionKind::ResizeImageHalf(path) => {
            cx.spawn(async move |cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        let (dest, w, h) = extras::resize_image_half(&path)?;
                        let _ = extras::copy_image(&dest);
                        Ok::<_, String>((dest, w, h))
                    })
                    .await;
                cx.update(|cx| match res {
                    Ok((dest, w, h)) => {
                        let name = dest.file_name().unwrap_or_default().to_string_lossy();
                        toast(format!("Resized {w}×{h} & copied: {name}"), cx);
                    }
                    Err(e) => warn(e, cx),
                });
            })
            .detach();
        }
        ActionKind::BeautifyImage(path) => {
            let accent = crate::shell_snapshot(cx).palette.accent;
            cx.spawn(async move |cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        let dest = extras::beautify_image_file(&path, accent)?;
                        let _ = extras::copy_image(&dest);
                        Ok::<_, String>(dest)
                    })
                    .await;
                cx.update(|cx| match res {
                    Ok(dest) => {
                        let name = dest.file_name().unwrap_or_default().to_string_lossy();
                        toast(format!("Beautified & copied: {name}"), cx);
                    }
                    Err(e) => warn(e, cx),
                });
            })
            .detach();
        }
        ActionKind::OcrImageFile(path) => {
            toast("Extracting text (OCR)…", cx);
            cx.spawn(async move |cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        let bytes = std::fs::read(&path).map_err(|e| format!("Read failed: {e}"))?;
                        let px = smooth_platform::image::decode(&bytes, 0).map_err(|e| format!("Decode failed: {e}"))?;
                        smooth_platform::ocr::recognize(&px)
                    })
                    .await;
                cx.update(|cx| match res {
                    Ok(text) => {
                        let lines = text.lines().filter(|l| !l.trim().is_empty()).count().max(1);
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        toast(format!("OCR copied ({lines} lines)"), cx);
                    }
                    Err(e) => warn(e, cx),
                });
            })
            .detach();
        }
        ActionKind::AddFilesToShelf(paths) => {
            if let Some(b) = crate::shell_bridge(cx) {
                b.send(smooth_shell::ShellCmd::ShelfAddFiles(paths));
            }
        }
        ActionKind::Quit => {
            if let Some(b) = crate::shell_bridge(cx) {
                b.shutdown();
                std::thread::sleep(std::time::Duration::from_millis(120));
            }
            cx.quit();
        }
    }
    ActionOutcome::Close
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(target: Target, label: &str) -> Entry {
        Entry { label: label.to_string().into(), detail: "".into(), target }
    }

    #[test]
    fn a_missing_program_is_called_that() {
        let e = Process::new("arklight-tests-no-such-program.exe").spawn().unwrap_err();
        assert_eq!(why_not(&e), "it isn't installed");
        assert_eq!(why_not(&std::io::Error::other("no memory")), "no memory");
    }

    #[test]
    fn apps_are_started_by_id_and_talked_about_by_name() {
        let acts = actions_for(&mk(Target::App("Vendor.App_1!Main".into()), "Notes"));
        let (id, name) = ("Vendor.App_1!Main".to_string(), "Notes".to_string());
        assert_eq!(acts[0].kind, ActionKind::LaunchApp { id: id.clone(), name: name.clone() });
        assert_eq!(acts[1].kind, ActionKind::LaunchAppAdmin { id, name });
    }

    #[test]
    fn process_actions_default_to_end_process_with_argus_options() {
        let e = mk(
            Target::Process(integrations::ProcessInfo {
                pid: 42,
                name: "chrome.exe".into(),
                elevated: false,
                exe_path: Some(PathBuf::from(r"C:\chrome.exe")),
            }),
            "chrome.exe",
        );
        let acts = actions_for(&e);
        assert_eq!(acts[0].label.as_ref(), "End Process");
        assert!(acts[0].destructive);
        assert!(acts.iter().any(|a| a.label.as_ref() == "Open in Argus"));
        assert!(acts.iter().any(|a| a.label.as_ref() == "Inspect Details"));
        assert!(acts.iter().any(|a| a.label.as_ref() == "End Process Tree"));
        assert!(acts.iter().any(|a| a.label.as_ref() == "End All chrome.exe"));
        assert!(acts.iter().any(|a| a.label.as_ref() == "Copy Executable Path"));
    }

    #[test]
    fn file_actions_adapt_to_archive_image_text_and_exe() {
        let zip = actions_for(&mk(Target::Open(PathBuf::from(r"C:\a\pack.zip")), "pack.zip"));
        assert!(zip.iter().any(|a| a.label.as_ref() == "Open Archive as Folder in Arke"));
        assert!(zip.iter().any(|a| a.label.as_ref() == "Extract Here"));

        let png = actions_for(&mk(Target::Open(PathBuf::from(r"C:\a\shot.png")), "shot.png"));
        assert!(png.iter().any(|a| a.label.as_ref() == "Copy Image to Clipboard"));

        let rs = actions_for(&mk(Target::Open(PathBuf::from(r"C:\a\main.rs")), "main.rs"));
        assert!(rs.iter().any(|a| a.label.as_ref() == "Copy File Contents"));
        assert!(rs.iter().any(|a| a.label.contains("Ask Local LLM")));

        let exe = actions_for(&mk(Target::Open(PathBuf::from(r"C:\a\tool.exe")), "tool.exe"));
        assert!(exe.iter().any(|a| a.label.as_ref() == "Run as Administrator"));
    }

    #[test]
    fn folder_project_window_game_clip_calc_web_actions() {
        let folder = actions_for(&mk(Target::Folder(PathBuf::from(r"C:\Work")), "Work"));
        assert_eq!(folder[0].label.as_ref(), "Open in Arke");
        assert!(folder.iter().any(|a| a.label.as_ref() == "Open in New Arke Tab"));

        let proj = actions_for(&mk(Target::Project(PathBuf::from(r"C:\Users\me\arklight")), "arklight"));
        assert!(proj.iter().any(|a| a.label.as_ref() == "Open in Windows Terminal"));
        assert!(proj.iter().any(|a| a.label.as_ref() == "Git Status"));

        let win = actions_for(&mk(Target::Window(123, r"C:\Windows\notepad.exe".into()), "Untitled - Notepad"));
        assert_eq!(win[0].label.as_ref(), "Switch to Window");
        assert!(win.iter().any(|a| a.label.as_ref() == "Snap Left"));
        assert!(win.iter().any(|a| a.label.as_ref() == "Toggle Always on Top"));

        let game = actions_for(&mk(
            Target::Game(integrations::GameInfo {
                launch_url: "steam://rungameid/123".into(),
                icon: None,
                install_dir: Some(PathBuf::from(r"C:\Games\Foo")),
                store_url: Some("https://store.steampowered.com/app/123".into()),
                library_url: Some("steam://nav/games/details/123".into()),
                source: "Steam",
            }),
            "Foo",
        ));
        assert!(game.iter().any(|a| a.label.as_ref() == "Open Install Folder in Arke"));
        assert!(game.iter().any(|a| a.label.as_ref() == "Open Store Page"));

        let copied = smooth_shell::StashItem {
            id: 1,
            at: 0,
            pinned: false,
            kind: smooth_shell::StashKind::Text("https://example.com".into()),
            picture: None,
        };
        let clip = actions_for(&mk(Target::StashItem(copied), "https://example.com"));
        assert!(clip.iter().any(|a| a.label.as_ref() == "Edit in Floating Text Pad"));
        assert!(clip.iter().any(|a| a.label.as_ref() == "Redact Secrets, Emails & IPs (Copy)"));
        assert!(clip.iter().any(|a| a.label.as_ref() == "Open URL in Browser"));
        assert!(clip.iter().any(|a| a.label.as_ref() == "Pin to Top"));

        let calc = actions_for(&mk(Target::Calc { expr: "2^10".into(), result: "1024".into() }, "= 1024"));
        assert!(calc.iter().any(|a| a.label.as_ref() == "Copy as Hex"));

        let web = actions_for(&mk(Target::WebSearch { query: "rust".into(), url: "https://www.google.com/search?q=rust".into() }, "Search Google"));
        assert!(web.iter().any(|a| a.label.as_ref() == "Search in Arke"));
        assert!(web.iter().any(|a| a.label.as_ref() == "Search GitHub"));

        let shot = actions_for_screenshot(Path::new(r"C:\Shots\a.png"));
        assert_eq!(shot[0].label.as_ref(), "Copy Image");
        assert_eq!(shot[1].label.as_ref(), "Copy & Paste Image");

        let chat = actions_for_chat();
        assert!(chat.iter().any(|a| a.label.as_ref() == "Copy Full Chat (Markdown)"));

        let upd = actions_for(&mk(
            Target::Update(updater::UpdateInfo {
                version: "0.7.0".into(),
                tag: "v0.7.0".into(),
                html_url: "https://github.com/Nezar-Mansour/arklight/releases/tag/v0.7.0".into(),
                notes: "Bug fixes".into(),
                program: None,
            }),
            "Update Arklight to v0.7.0",
        ));
        assert_eq!(upd[0].label.as_ref(), "Download & Install Update");
        assert!(upd.iter().any(|a| a.label.as_ref() == "Open Release on GitHub"));
        assert!(upd.iter().any(|a| a.label.as_ref() == "View Release Notes"));
        assert!(upd.iter().any(|a| a.label.as_ref() == "Skip This Version"));

        let tor = actions_for(&mk(
            Target::Torrent(integrations::TorrentInfo {
                id: "0".into(),
                name: "Ubuntu.iso".into(),
                state: "Downloading".into(),
                paused: false,
                progress_pct: 42.0,
                down_speed: Some("10.0 MiB/s".into()),
                up_speed: None,
                output_folder: Some(PathBuf::from(r"D:\Downloads")),
            }),
            "Ubuntu.iso",
        ));
        assert_eq!(tor[0].label.as_ref(), "Pause Torrent");
        assert_eq!(tor[1].label.as_ref(), "Open in rustTorrent");
        assert!(tor.iter().any(|a| a.label.as_ref() == "Open Folder in Arke"));

        let ext = actions_for(&mk(
            Target::Extension(extensions::ExtEntry {
                id: "uuid-gen".into(),
                name: "Generate UUID".into(),
                detail: "Create a UUID".into(),
                keywords: vec!["uuid".into()],
                program: "powershell.exe".into(),
                args: vec![],
                mode: extensions::ExtMode::Copy,
                url: None,
                terminal: false,
                source_path: Some(PathBuf::from(r"C:\ext\uuid.json")),
            }),
            "Generate UUID",
        ));
        assert_eq!(ext[0].label.as_ref(), "Run & Copy Output");
        assert_eq!(ext[1].label.as_ref(), "Edit Manifest");
        assert!(ext.iter().any(|a| a.label.as_ref() == "Reload Extensions"));
    }
}
