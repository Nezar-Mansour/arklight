# Arklight

A Raycast-style launcher for Windows, built in Rust on [GPUI](https://www.gpui.rs/). Press **Alt+Space**, type, press **Enter**.

It uses [Arke](https://github.com/Koimsurai/Arke)'s file index for instant file search, and adds:

- **Apps**: everything in your Start menu, including Store apps, with their real icons
- **Files, folders & archives** from Arke's index (and your current Arke selection at the top on empty query). Enter opens them, Ctrl+Enter shows them in Arke, **Ctrl+K** (or **Alt+Enter** / right-click) opens contextual actions including **Open With** per file type, archive browsing (`pack.zip\`) and extraction in Arke 0.14+, copy file, rename, recycle bin, properties, and LLM explain/summarize
- **`arke`** jumps to your open Arke tabs (folders, archives, FTP/SFTP/WebDAV remotes) and selected items
- **Calculator**: type `12*7+3`, Enter copies the result
- **Converter**: currencies (`100 usd to egp`, `$100`) and units (`5 km in mi`, `72 f in c`, `100 mbps to mb/s`): length, weight, temperature, volume, area, speed, time, data, energy, power, pressure and angle. Leave out the target to get the usual one. Daily [rates by Exchange Rate API](https://www.exchangerate-api.com), kept for offline use
- **`win`** switches between open windows (Ctrl+K adds close, snap left/right/center, always-on-top, minimize/maximize, end process)
- **`clip`** shows your clipboard history while Arklight runs (skips password-manager excluded items; supports pinning, transforms, save as snippet, delete)
- **`;`** snippets from `%APPDATA%\arklight\snippets.json`
- **`:`** emoji and textmoji: type a word (`:shrug`, `:fire`), Enter pastes it into the app you were in, Ctrl+Enter only copies
- **`screenshots`** shows your Screenshots folder as a grid: arrows or scroll to browse, Enter or a click copies, Ctrl+Enter copies & pastes, Ctrl+K / right-click for more
- **`ps`** (or `kill`) lists running processes from [Argus](https://github.com/Ray-lea/Argus) with live CPU, RAM, GPU and real app icons: `ps mem`, `ps gpu`, `ps group`, `ps chrome` to sort, group or search. Enter twice ends a process, Ctrl+Enter shows its program in Arke, **Ctrl+K** opens Argus, inspects details inline, focuses its window, restarts, changes priority, or ends the tree / all matching / as admin. Needs Argus running with Settings → AI access → Allow AI client access turned on
- **Windows key**: run "Windows key opens Arklight (on/off)" and a lone Win tap opens Arklight instead of Start. Win shortcuts still work, Ctrl+Esc still opens Start. Off by default
- **Games**: your Steam and Epic games, launched directly (Ctrl+K opens install folder in Arke, Steam library, store page, or PCGamingWiki)
- **`proj`** lists your git folders. Enter opens one in Arke, Ctrl+Enter opens a terminal there (Ctrl+K adds editors, Claude Code, git status/pull, remote repo)
- **Spotify**: play/pause, next, previous
- **System**: lock, sleep, restart, shut down, sign out, empty Recycle Bin (restart and shut down ask for a second Enter)
- **`? question`** chats with a local LLM that can search the web. See below
- Anything else falls back to a Google search (Ctrl+K offers Ask LLM, Search in Arke, GitHub, YouTube, Reddit, Wikipedia)

## Shortcuts

- **Automatic updates**: Arklight checks GitHub Releases on startup and every 24 hours. When a new version is out, a row and footer badge (`vX.Y.Z available`) appear — press **Enter** to download, verify, swap in place, and relaunch automatically, or **Ctrl+K** to view release notes, open on GitHub, or skip that version. You can also run **`Check for updates`** anytime.
- **Enter**: primary action for the selected row
- **Ctrl+Enter**: quick secondary action (shown in the footer)
- **Ctrl+K** / **Alt+Enter** / **Right-click** / footer **Actions** pill: open the contextual Action Panel with live filtering
- **Esc**: layered back — closes Action Panel / Inspector / Rename prompt, disarms confirmation, exits chat, or closes Arklight

## Install

1. Install [Arke](https://github.com/Koimsurai/Arke/releases). Arklight needs it for file search; keep it running.
2. Download `arklight.exe` from [Releases](../../releases) and run it. Windows may warn that it's from an unknown publisher (it isn't code-signed): click **More info → Run anyway**.
3. To start it with Windows: press Win+R, type `shell:startup`, and put a shortcut to `arklight.exe` in that folder. Add ` --background` to the end of the shortcut's Target so it starts without opening.
4. Optional: a desktop shortcut to `arklight.exe` opens the launcher on double-click. Launching Arklight while it runs just opens the launcher; it never starts a second copy.

If something else already uses Alt+Space (PowerToys Run, for example), Arklight uses **Ctrl+Alt+Space** instead.

## The `?` chat

`? what's new in Rust` asks a local, OpenAI-compatible LLM server. It can search the web (Bing) and read pages, and follow-up questions continue the chat. Nothing is sent anywhere except your own server and the web searches it makes.

By default it talks to `http://127.0.0.1:8080` with model `qwen4-35b`. To use something else, set these environment variables:

| Server | `ARKLIGHT_LLM_URL` | `ARKLIGHT_LLM_MODEL` |
| --- | --- | --- |
| llama.cpp | `http://127.0.0.1:8080` | your model's name |
| LM Studio | `http://127.0.0.1:1234` | the loaded model's id |
| Ollama | `http://127.0.0.1:11434` | e.g. `qwen3:14b` |

The model needs tool calling for web search to work.

## Build from source

Needs Rust 1.100 or newer.

```powershell
cargo build --release
```

The exe is in `target\release\arklight.exe`. `tools\install.ps1` copies it to `%LOCALAPPDATA%\Programs\Arklight`, makes it start with Windows (a logon task, faster than the Startup folder), adds it to the desktop, and starts it.
