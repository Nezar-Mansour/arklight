# Arklight

A Raycast-style launcher for Windows, built in Rust on [GPUI](https://www.gpui.rs/). Press **Alt+Space**, type, press **Enter**.

It uses [Arke](https://github.com/Koimsurai/Arke)'s file index for instant file search, and adds:

- **Apps**: everything in your Start menu, including Store apps, with their real icons
- **Files and folders** from Arke's index. Enter opens them, Ctrl+Enter shows them in Arke
- **Calculator**: type `12*7+3` and Enter copies the result
- **`win`** switches between open windows
- **`clip`** shows your clipboard history (while Arklight runs)
- **`;`** snippets from `%APPDATA%\arklight\snippets.json`
- **`:`** emoji and textmoji: type a word (`:shrug`, `:fire`), Enter pastes it into the app you were in, Ctrl+Enter only copies
- **`screenshots`** shows your Screenshots folder as a grid: arrows or scroll to browse, Enter or a click copies the picture
- **`ps`** (or `kill`) lists running processes from [Argus](https://github.com/Ray-lea/Argus) with live CPU, RAM and GPU: `ps mem`, `ps gpu`, `ps chrome` to sort or search. Enter twice ends a process, Ctrl+Enter shows its program in Arke. Needs Argus running with Settings → AI access → Allow AI client access turned on
- **Games**: your Steam and Epic games, launched directly
- **`proj`** lists your git folders. Enter opens one in Arke, Ctrl+Enter opens a terminal there
- **Spotify**: play/pause, next, previous
- **System**: lock, sleep, restart, shut down, sign out, empty Recycle Bin (restart and shut down ask for a second Enter)
- **`? question`** chats with a local LLM that can search the web. See below
- Anything else falls back to a Google search

## Install

1. Install [Arke](https://github.com/Koimsurai/Arke/releases). Arklight needs it for file search; keep it running.
2. Download `arklight.exe` from [Releases](../../releases) and run it. Windows may warn that it's from an unknown publisher (it isn't code-signed): click **More info → Run anyway**.
3. To start it with Windows: press Win+R, type `shell:startup`, and put a shortcut to `arklight.exe` in that folder.
4. Optional: a desktop shortcut to `arklight.exe` with `--show` after it opens the launcher on double-click. Launching Arklight while it runs just opens the launcher; it never starts a second copy.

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

The exe is in `target\release\arklight.exe`. `tools\install.ps1` copies it to `%LOCALAPPDATA%\Programs\Arklight`, adds it to Startup and the desktop, and starts it.
