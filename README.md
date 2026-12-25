# Arklight v1.0.0

A Raycast-style launcher **and** modular Windows desktop shell built in Rust — fusing Arklight's [GPUI](https://www.gpui.rs/) command palette with [Smooth](https://github.com/fursonek/smooth)'s native DirectComposition floating glass bar, Dynamic Island center pill, Quick Settings, Rich Clipboard & Stash, Screenshot fly-in, and Live `Alt+Tab` window switcher.

Every shell module can be switched **ON or OFF independently** at runtime — via `shell` in the launcher, the bar's right-click menu, or the **Modules** page in visual settings — including **Auto-Hide Bar (Hover at Edge)** so maximized apps take 100% of the screen and hovering the bottom/top edge glides the bar out. A detached crash-recovery guard (`--watch`) always restores the Windows taskbar if Arklight exits or crashes, and `--try` lets you run side-by-side without hiding anything.

## Highlights (Launcher + Embedded Shell)

### Arklight GPUI Launcher (`Alt+Space` or `Win`)
- **Apps & Games**: Start menu + Store apps + Steam & Epic games with real icons, install-folder jumps, store links, and PCGamingWiki
- **Arke Files, Archives & Tabs** ([Arke](https://github.com/Koimsurai/Arke)): instant file search, archive browsing (`pack.zip\`) & extraction, open tab/remote switcher (`arke`), active selection at top, dynamic Open With (VS Code, Cursor, Zed, RENotepad, etc.), rename, properties, Recycle Bin, and LLM explain/summarize
- **Argus Processes (`ps` / `kill`)** ([Argus](https://github.com/Ray-lea/Argus)): live CPU/RAM/GPU usage, `ps mem`, `ps gpu`, `ps group`, inline inspector, restart, priority, and tree/bulk/admin kill
- **rustTorrent (`tor` / `torrent`)**: live torrent progress, speeds, pause/resume, and folder jumps via rtbit API
- **Tier 3 Script Extensions**: drop JSON manifests into `%APPDATA%\arklight\extensions\*.json` (`copy`, `toast`, `open-url`, `run`)
- **Calculator & Currency/Unit Converter**: `12*7+3`, `100 usd to egp`, `$100`, `5 km in mi`, `72 f in c`, `100 mbps to mb/s` (offline-cached ExchangeRate-API)
- **Local LLM Chat (`? question`)**: streams from local Pyroclast / Muse Glimmer (`http://127.0.0.1:11437`, model `Muse-Glimmer-1.5-30B-Heretic-Q4_K`, override with `ARKLIGHT_LLM_URL` / `ARKLIGHT_LLM_MODEL`) with `Thinking…` status and Bing web-search tool calling
- **Snippets (`;`), Emoji & Textmoji (`:`), Screenshots Grid (`screenshots`), Git Projects (`proj`), Windows (`win`), PhoneBox (`notify `)**

### Embedded Smooth DirectComposition Shell (Individually Toggleable)
- **Floating Glass Bar & Islands** (`modules.bar`): wallpaper-adaptive live blur or solid glass, app dock with magnification & window previews, clock/weather/status island, CPU/RAM/Disk/Network/GitHub/Screen Time/Wallpaper islands
- **Taskbar Replacement & Auto-Hide Hover Mode** (`modules.replace_taskbar`, `bar.hide = "always"`): cleanly replaces the Windows taskbar, hosts system tray icons, and arms an orphaned recovery guard (`--watch`). Turn on **Auto-Hide Bar (Hover Edge, Full-Space Apps)** from `shell`, right-click bar, or Settings → Modules to remove the bar strip completely so apps take 100% full screen space and reveal the bar on hover at the bottom or top edge. Instant **"Restore Windows Taskbar"** & `arklight --restore` anytime.
- **Dynamic Island Center Pill** (`modules.pill`): countdown timers & Focus mode, incoming notifications, 2FA/OTP login code grabber, volume OSD, screenshot fly-in, and live **Muse Glimmer (`:11437`)** generation readout
- **Dedicated Media Bar Pill** (`Island::Media`): always-accessible glass pill right on the bar with album art, track title/artist, direct **Previous / Play-Pause / Next / Switch Player** buttons, and a live 5-band WASAPI audio waveform (draggable along the bar & independently toggleable)
- **Quick Settings (`Win+A` / `quick` / `vol` / `bright`)**: Wi-Fi scan & connect, Bluetooth radios & battery levels, master volume + output device switcher + per-app WASAPI audio mixer, DDC/CI external monitor brightness, Windows power modes, and **Screen Color Picker (`pick`)**
- **Unified Rich Clipboard & File Stash (`Win+V` / `clip`)**: password-manager-safe history capturing text, images, screenshots, `#rrggbb` color swatches, copied files, links, and 2FA codes — synced 1:1 between `Win+V` and Arklight's `clip` mode, with drag-out to any app and Snipping Tool markup
- **Live `Alt+Tab` Window Switcher** (`modules.alt_tab`): live DWM window thumbnails with type-to-filter, number shortcuts, and `Delete` to close
- **AI Limits & Local Muse Telemetry (`usage` / `muse`)**: live loopback telemetry from Pyroclast / Muse Glimmer (`:11437`, respects `game-mode.on`) alongside Claude Code status line (`--claude-statusline`), Codex, T3 Code, and custom JSON/HTTPS quota feeds
- **Timers, Focus, To-Dos & `.ics` Calendars (`timer`, `focus`, `todo`, `otp`, `media`)**: natural-language quick-add (`todo standup 14:30`, `timer 10m`, `focus 25m`), `.ics` calendar feeds, and 2FA code pasting

## Keyboard Modes & Shortcuts

| Trigger | Action |
| --- | --- |
| `Alt+Space` / `Win` | Open Arklight GPUI palette (`Ctrl+Alt+Space` if taken; `Win` routes to Arklight when `start_uses_arklight` is ON) |
| `Win+V` / `clip` | Unified rich clipboard & file stash |
| `Win+A` / `quick` / `bright` | Quick Settings, DDC/CI brightness, Wi-Fi, Bluetooth, Power Mode |
| `Win+1…9` | Focus or launch app on bar (`Win+Shift+1…9` for new window) |
| `Alt+Tab` | Live DWM window switcher with type-to-filter |
| `shell` / `bar` | Live `[ON]`/`[OFF]` toggle control center for all 17 modules (incl. Auto-Hide Bar & Media Pill) |
| `vol` / `audio` | Master volume (`vol 65`), mute, output devices & per-app mixer |
| `pick` / `color` | Magnified live Screen Color Picker (`#rrggbb`) |
| `usage` / `muse` | Live Muse Glimmer `:11437` telemetry & AI account limits |
| `timer` / `focus` | Start/pause/stop countdown timers & Focus mode (`timer 10m`, `focus 25m`) |
| `todo` / `agenda` | Natural-language quick-add To-Dos & calendar events |
| `otp` / `code` | Paste recent 2FA/OTP codes from notifications |
| `media` / `now` | GSMTC Now Playing controls & player switcher |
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
