# Arklight

A Raycast-style launcher **and** modular Windows desktop shell built in Rust — fusing Arklight's [GPUI](https://www.gpui.rs/) command palette with [Smooth](https://github.com/fursonek/smooth)'s native DirectComposition floating glass bar, Dynamic Island center pill, Quick Settings, Rich Clipboard & Stash, Screenshot fly-in, and Live `Alt+Tab` window switcher.

Every shell module can be switched **ON or OFF independently** at runtime — via `shell` in the launcher, the bar's right-click menu, or the **Modules** page in visual settings — including **Auto-Hide Bar (Hover at Edge)** so maximized apps take 100% of the screen and hovering the bottom/top edge glides the bar out. A detached crash-recovery guard (`--watch`) always restores the Windows taskbar if Arklight exits or crashes, and `--try` lets you run side-by-side without hiding anything.

## Highlights (Launcher + Embedded Shell)

### One-Line Rust Companion Suite Installer
Arklight pairs natively with the **Core Rust Desktop Trio** — **[Arke](https://github.com/Koimsurai/Arke)** (File Manager), **[Argus](https://github.com/Ray-lea/Argus)** (Task Manager), and **[FrameRust](https://github.com/aliumutidiz/frame-rust)** (Live Wallpapers). Install everything from their official GitHub Releases in one command, or type `suite` inside Arklight (or open **Settings → Rust Suite**) at any time:

```powershell
irm https://raw.githubusercontent.com/Nezar-Mansour/arklight/main/scripts/install-suite.ps1 | iex
```

### Arklight GPUI Launcher (`Alt+Space` or `Win`)
- **Apps & Games**: Start menu + Store apps + Steam & Epic games with real icons, install-folder jumps, store links, and PCGamingWiki
- **Arke Files, Archives & Tabs** ([Arke](https://github.com/Koimsurai/Arke)): instant file search, archive browsing (`pack.zip\`) & extraction, open tab/remote switcher (`arke`), active selection at top, dynamic Open With (VS Code, Cursor, Zed, RENotepad, etc.), rename, properties, Recycle Bin, and LLM explain/summarize
- **Argus Processes (`ps` / `kill`)** ([Argus](https://github.com/Ray-lea/Argus)): live CPU/RAM/GPU usage, `ps mem`, `ps gpu`, `ps group`, inline inspector, restart, priority, and tree/bulk/admin kill
- **Rust Companion Suite Hub (`suite`)**: live installed detection + 1-click official GitHub Release installers for Arke, Argus, and FrameRust, with contextual install cards if a tool isn't installed yet
- **Persistent Scratchpad (`note` / `Win+Shift+N`)**: instant markdown notes & toggleable checklists (`- [ ]`) saved to `%APPDATA%\arklight\scratchpad.md`
- **Multi-Monitor Window Layouts (`layout`)**: snapshot & restore open windows across every monitor (`layout save Coding`), plus instant **Stay-On-Top (`Win+Ctrl+T`)**
- **Floating Clipboard Text Pad (`pad` / `Ctrl+E` in `Win+V` & `clip`)**: pop any clipboard text out into an always-on-top Liquid Glass floating editor to tweak, delete, or add text — complete with 1-click **Trim**, **1-Line**, **Prettify JSON**, **Dedupe**, **Sort**, **Strip Blank**, **Redact Secrets/Emails/IPs**, **Cycle Case**, **Undo**, monospace toggle, live char/word/line counts, **Save `.txt`**, **+ Scratchpad**, **Copy**, and **Paste Back (`Ctrl+Enter`)**
- **Screenshots Grid (`ss` / `screenshots`) & Instant Image Tools**: multi-select (`Ctrl+Click` / `Shift+Click`), Explorer-grade multi-file drag-out, Pin Open (`Ctrl+P`), 60s Mode Memory, plus 1-click **Beautify Mockup Frame**, **Compress for Discord (< 8 MB)**, **Resize 50%**, and **Offline OCR**
- **rustTorrent (`tor` / `torrent`)**: live torrent progress, speeds, pause/resume, and folder jumps via rtbit API
- **Tier 3 Script Extensions**: drop JSON manifests into `%APPDATA%\arklight\extensions\*.json` (`copy`, `toast`, `open-url`, `run`)
- **Calculator & Currency/Unit Converter**: `12*7+3`, `100 usd to eur`, `$100`, `5 km in mi`, `72 f in c`, `100 mbps to mb/s` (offline-cached ExchangeRate-API)
- **Local LLM Chat (`? question`)**: streams from local Pyroclast / Muse Glimmer (`http://127.0.0.1:11437`, the first model it lists, override with `ARKLIGHT_LLM_URL` / `ARKLIGHT_LLM_MODEL`) with `Thinking…` status and Bing web-search tool calling
- **Snippets (`;`), Emoji & Textmoji (`:`), Git Projects (`proj`), Windows (`win`), PhoneBox (`notify `)**

### Embedded Smooth DirectComposition Shell (Individually Toggleable)
- **Native Liquid Glass Snipper (`PrintScreen`), Offline OCR (`Win+Shift+T`) & Region Screen Recorder (`Win+Shift+R`)**: window-hover snapping, custom region + 8 resize handles, Arrow / Box / Pen / Highlight / Blur tools, Arke-powered zero-Explorer Save popover, **1-Click Studio Beautifier Frame (`M`)**, **Pin Floating Screenshot On-Screen (`Ctrl+P`)** with aspect-locked resize & scroll opacity, **Offline Windows OCR (`T` / `Win+Shift+T`)**, and **Region MP4 / Animated GIF Screen Recorder (`Win+Shift+R` / `rec`)** with a capture-excluded border, live `● 00:08 · MP4/GIF` Dynamic Island Pill controls, and auto-fly-in to clipboard & Pill
- **Surface Material Presets & Day/Night Schedule (`glass` / `material` / Settings → Appearance)**: instant switching between **Liquid Glass**, **Matte Frost**, **OLED Pure Black (`#000000`)**, and **Crisp Pixel** sharp-cornered glass, plus automatic local-time **Day / Night Theme Schedule**
- **Draggable Liquid Glass Desktop Widgets (`widgets` / Settings → Widgets)**: optional native desktop cards for **Clock & Weather**, **Now Playing + Synced Lyrics**, **System Vitals (CPU/RAM/Net)**, and **AI Quotas & Muse** — drag anywhere (positions saved automatically), hover `×` to hide, right-click to toggle Pin-on-Top vs Desktop layer
- **Bluetooth & Controller Battery Connect Pill**: lightweight paired-device & battery polling that pops a Dynamic Island Pill toast whenever Bluetooth headphones or controllers connect or drop to ≤15% battery
- **Floating Drop Shelf (`Win+Shift+D` / `shelf`)**: Dropover-style staging glass shelf — drag files onto the Dynamic Island Pill from anywhere, stack across folders, then drag all out in one motion, copy, or bundle into a pure-Rust ZIP archive
- **Live Downloads Fly-In**: zero-CPU `ReadDirectoryChangesW` watcher on `%USERPROFILE%\Downloads` that flies newly finished downloads straight into the Dynamic Island Pill for instant drag-out, staging, or reveal in Arke
- **Dedicated Media Bar Pill (`Island::Media`) & Live Synced Lyrics**: album art, direct Prev / Play-Pause / Next controls, live 5-band WASAPI waveform, and time-synced **LRCLIB** song lyrics in both the Media Pill and Home Media card
- **Floating Glass Bar & Islands** (`modules.bar`): wallpaper-adaptive live blur or solid glass, app dock with magnification & window previews, clock/weather/status island, CPU/RAM/Disk/Network/GitHub/Screen Time/Wallpaper islands; click CPU or RAM to see every program and end one, Network to see which apps use it and how much
- **Taskbar Replacement & Auto-Hide Hover Mode** (`modules.replace_taskbar`, `bar.hide = "always"`): cleanly replaces the Windows taskbar, hosts system tray icons, and arms an orphaned recovery guard (`--watch`). Instant **"Restore Windows Taskbar"** & `arklight --restore` anytime.
- **Dynamic Island Center Pill** (`modules.pill`): countdown timers & Focus mode, incoming notifications, 2FA/OTP login code grabber, volume OSD, screenshot & downloads fly-in, and live **Muse Glimmer (`:11437`)** generation readout
- **Quick Settings (`Win+A` / `quick` / `vol` / `bright`)**: Wi-Fi scan & connect, Bluetooth radios & battery levels, master volume + output device switcher + per-app WASAPI audio mixer, DDC/CI external monitor brightness, Windows power modes, and **Screen Color Picker (`pick`)**
- **Unified Rich Clipboard & File Stash (`Win+V` / `clip`)**: password-manager-safe history capturing text, images, screenshots, `#rrggbb` color swatches, copied files, links, and 2FA codes — synced 1:1 between `Win+V` and Arklight's `clip` mode, with multi-select & drag-out to any app
- **Glass Desktop Icons** (`modules.desktop_icons`, off by default): desktop icons as glass tiles in the places Explorer gives them, with Explorer's own right-click menu. Turn on **Collect Desktop Icons** (`modules.desktop_panel`) to keep them in one tile that opens under the pointer. Files are never touched, and the crash guard brings the normal icons back
- **Live `Alt+Tab` Window Switcher** (`modules.alt_tab`): live DWM window thumbnails with type-to-filter, number shortcuts, and `Delete` to close
- **AI Limits, AI Quick Chat Pill & Local Muse Telemetry (`usage` / `chat` / `Island::AiChat`)**: dual-ring AI icons (5-hour + weekly), optional **AI Quick Chat Pill** on the bar to start or continue interactive chats with **Antigravity (AGY)**, **Claude Code**, or **Codex** (in Windows Terminal inside your active Arke folder, or desktop app; hide the ones you do not use in Settings → AI limits), alongside live loopback telemetry from Pyroclast / Muse Glimmer (`:11437`)
- **Timers, Focus, To-Dos & `.ics` Calendars (`timer`, `focus`, `todo`, `otp`, `media`)**: natural-language quick-add (`todo standup 14:30`, `timer 10m`, `focus 25m`), `.ics` calendar feeds, and 2FA code pasting

## Keyboard Modes & Shortcuts

| Trigger | Action |
| --- | --- |
| `Alt+Space` / `Win` | Open Arklight GPUI palette (`Ctrl+Alt+Space` if taken; `Win` routes to Arklight when `start_uses_arklight` is ON) |
| `PrintScreen` | Liquid Glass Snipper (`T` OCR, `M` Beautify Frame, `Ctrl+P` Pin Floating Shot, Record button, `Ctrl+S` Arke Save) |
| `Win+Shift+R` / `rec` | Region MP4 / Animated GIF Screen Recorder (press again or click Pill Stop to finish) |
| `Win+Shift+T` / `ocr` | Instant offline Windows OCR text capture from screen |
| `Win+Shift+D` / `shelf` | Toggle Floating Drop Shelf (batch drag-out & ZIP bundle) |
| `Win+Shift+N` / `note` | Open Instant Persistent Scratchpad (`scratchpad.md`) |
| `Win+Ctrl+T` | Pin / unpin active window always-on-top |
| `Win+V` / `clip` / `pad` | Unified rich clipboard & file stash (`Ctrl+E` or `pad` opens the Floating Clipboard Text Pad) |
| `Win+A` / `quick` / `bright` | Quick Settings, DDC/CI brightness, Wi-Fi, Bluetooth, Power Mode |
| `Win+1…9` | Focus or launch app on bar (`Win+Shift+1…9` for new window) |
| `Alt+Tab` | Live DWM window switcher with type-to-filter |
| `suite` / `bundle` | Rust Companion Suite Hub (1-click install/launch Arke, Argus, FrameRust) |
| `layout` | Named multi-monitor window layouts (`layout save Coding`) |
| `ss` / `screenshots` | Visual screenshots grid with multi-select, drag-out & image tools |
| `shell` / `bar` | Live `[ON]`/`[OFF]` toggle control center for all shell modules |
| `widgets` | Toggle draggable Liquid Glass desktop widgets (Clock, Media, Vitals, AI) & Pin-on-Top |
| `glass` / `material` | Live transparency slider, Material presets (Liquid Glass, Matte, OLED, Crisp Pixel) & Day/Night schedule |
| `vol` / `audio` | Master volume (`vol 65`), mute, output devices & per-app mixer |
| `pick` / `color` | Magnified live Screen Color Picker (`#rrggbb`) |
| `chat` | Start or continue an interactive chat with Antigravity (AGY), Claude Code, or Codex |
| `usage` / `muse` | Live Muse Glimmer `:11437` telemetry & AI account limits |
| `timer` / `focus` | Start/pause/stop countdown timers & Focus mode (`timer 10m`, `focus 25m`) |
| `todo` / `agenda` | Natural-language quick-add To-Dos & calendar events |
| `otp` / `code` | Paste recent 2FA/OTP codes from notifications |
| `media` / `now` | GSMTC Now Playing controls, live synced lyrics & player switcher |
| `Ctrl+P` | Pin launcher open across clicks & copy actions |
| `Ctrl+K` / `Alt+Enter` / Right-click | Contextual Action Panel with live filtering |
| `Esc` | Layered back / close |

## CLI Options

- `arklight.exe` — launch (or focus running instance)
- `arklight.exe --background` — start silently at logon
- `arklight.exe --try` — side-by-side trial mode (no keys intercepted, taskbar untouched)
- `arklight.exe --restore` — immediately restore the standard Windows taskbar
- `arklight.exe --claude-statusline` — Claude Code status-line bridge for live quota tracking

## Build & Install

Needs Rust 1.90+ (tested on Rust 1.100.1).

```powershell
cargo test --workspace
cargo build --release
powershell -ExecutionPolicy Bypass -File .\tools\install.ps1
```

Shell config and data live in `%LOCALAPPDATA%\Arklight\shell` (override with `ARKLIGHT_SHELL_HOME`). Launcher config, snippets, frecency, and extensions live in `%APPDATA%\arklight`.

## License & Attribution

Licensed under the **GNU General Public License v3.0 (`GPL-3.0-only`)** — see [LICENSE](LICENSE).

The embedded native DirectComposition desktop shell (`crates/shapes`, `crates/motion`, `crates/compose`, `crates/core`, `crates/platform`, `crates/shell`) is derived from **[fursonek/smooth](https://github.com/fursonek/smooth)** (GPL-3.0, with `smooth-shapes`, `smooth-motion`, and `smooth-compose` dual-licensed MIT/Apache-2.0). Full credit and gratitude to the Smooth authors and contributors.
