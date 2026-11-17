# Relie

**A local-first workspace and visual wrapper for managing AI agent sessions (`claude` & `agy`), files, priorities, and daily workflows from one place.**

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Platform: Windows](https://img.shields.io/badge/Platform-Windows%2010%2F11-0078D6.svg)](https://github.com/jamp-scp28/relie/releases)

---

## Why Relie?

Working with CLI coding agents like Claude Code (`claude`) and Antigravity (`agy`) is powerful, but managing multiple active sessions across scattered terminal windows quickly turns into chaos—especially when you also need to keep track of project files, task priorities, deadlines, and notes.

**I wanted a single, clean place to manage my sessions, files, priorities, and daily tools without context-switching across a dozen apps—so we built Relie.**

Instead of reinventing the agent or locking you into separate API billing, Relie wraps the `claude` and `agy` CLIs already installed on your machine and gives them a unified home:
- **One visual canvas for all your sessions:** See which agents are working, waiting, or finished at a glance, organized around interactive desks.
- **Files, priorities, and context in the same room:** Keep your document library, linked code/course folders, project wikis, prioritized tasks, work clock, and spaced-repetition flashcards right next to the agents that read and update them.
- **One source of truth across Desktop & Telegram:** Start or continue a session from your desktop or from your phone via Telegram. Switch engines (`claude` ↔ `agy`) or models from either side, and your settings sync live everywhere.
- **100% local & private:** Your documents, SQLite database, and DPAPI-encrypted secrets live in your local workspace folder—never in the cloud and never in this repository.

---

## Key Features

### 1. Visual Agent Desks (`claude` & `agy`)
- **Multi-session canvas:** Spawn parallel agent sessions, inspect live tool/activity streams, and review full conversation histories from an interactive 2D desk view or side drawer.
- **Two-way Engine & Model Sync:** Pick your engine (**Claude Code** or **Antigravity**) and model (`claude-opus-4-6`, `claude-sonnet-4-6`, `claude-haiku-4-5`, `gemini-3.1-pro-high`, `claude-opus-4-6-thinking`, or any custom model ID) from the Desktop Omnibar, the Settings panel, or Telegram (`/model`, `/engine`). Everything writes to `workspace/settings.json` and syncs in real time over Server-Sent Events (SSE).
- **Project Wikis:** Tag any session with a project (`library/Projects/<Project>/`); the agent automatically reads the project's `README.md` and `log.md` before acting and logs what it accomplished when done.
- **Granular Permissions:** Sessions run in a sandboxed allowlist mode by default (workspace read/write + active plugin tools), or can be toggled to `bypass` mode per session or in Settings when full system access is needed.

### 2. Library, Linked Folders & Full-Text Search
- **Built-in Library (`workspace/library/`):** Drag-and-drop uploads, folder management, and instant full-text search powered by SQLite FTS5 (`.md`, `.txt`, `.pdf`, `.docx`, `.csv`, code files, and more).
- **External Linked Folders:** Mount existing folders on your PC (repositories, university semesters, vaults) into Relie without moving them.
- **Sandboxed File Viewer:** Preview PDFs, Markdown, code, images, audio/video, and Office/EPUB documents (rendered via Pandoc) directly inside the app under strict `Content-Security-Policy: sandbox` headers.

### 3. Priorities, Work Clock & Spaced Repetition (Learn)
- **Priorities:** Manage tasks with priority levels (`P1`–`P3`), due dates, and automated reminders. Agents and plugins (like `@jira-api`) can create and update tasks directly.
- **Work Clock:** Built-in focus timer with configurable work/break intervals, snooze, water reminders, and Telegram notifications.
- **Learn Hub (FSRS):** Organize study subjects, drop in lecture PDFs or notes, ask an agent to generate flashcards, and review them on an FSRS spaced-repetition schedule (`Again / Hard / Good / Easy`).

### 4. Telegram Remote Control
- Pair your own private Telegram bot (created via `@BotFather`) to your local Relie instance with a one-time 6-digit pairing code.
- Send text prompts, documents, photos, or voice notes (transcribed with your configured STT: local Parakeet, Groq, Gemini, OpenAI or the AGY CLI) from your phone.
- Reply to any bot message to continue that specific agent session, or use `/engine`, `/model`, `/new`, `/status`, `/tasks`, `/study`, and `/clock` on the go.

### 5. Plugins Hub (`skills/` + `tools/`)
Capabilities in Relie aren't hardcoded into the server—they live as modular **Plugins**. Each plugin is a folder containing Markdown `skills/` and executable `tools/` (`.ps1` or `.py`), optionally gated behind an `@mention` so sensitive integrations only run when you explicitly invoke them:

| Built-in Plugin | Gate | What it gives the agent |
| :--- | :--- | :--- |
| **`documents`** | *(always available)* | Read, unlock, split, and organize PDFs; convert Markdown/Typst/Office documents to PDF, Word, or HTML |
| **`git`** | *(always available)* | Inspect status/diffs, switch branches, commit (with automatic secret-file blocking), push, and open PRs |
| **`codemap`** | *(always available)* | A repo's `CODEMAP.md` (key definitions + line numbers, ranked like Aider's repo map, built in-process with tree-sitter and refreshed before every agent on that repo) and the rules for writing and keeping `ARCHITECTURE.md` current. **Map** button on each linked folder |
| **`study`** | *(always available)* | Turn sources in `library/Learn/<Subject>/sources/` into FSRS study notes and flashcards |
| **`google-drive`** | `@drive` | Upload files of any size to Google Drive using your own OAuth client (`workspace/secrets/google-oauth.json`) |
| **`jira-api`** | `@jira-api` | Jira REST fallback for what the Rovo MCP lacks: pull Jira boards and issues into local Markdown, sync due dates to Priorities, and create, update, assign, delete, transition and comment on tickets and sub-tasks |

You can enable/disable plugins, configure plugin credentials, or install new plugins from a local folder or Git repository URL directly from the **Plugins** hub in the UI.

### 6. Talking Agent & Voice (Server-Side STT/TTS + Kokoro-82M GPU)
- **Server-Side Audio Pipeline:** Speech-to-Text (STT) and Text-to-Speech (TTS) execute in the Rust server (`server/`) rather than the WebView to keep desktop RAM usage low.
- **Ordered TTS Fallback Chain:** Configure an ordered list of TTS providers in **Settings → Voice & Talking Agent** (for example `["kokoro", "gemini", "windows"]`). If a provider fails or hits a rate limit (e.g. HTTP 429), Relie automatically falls back to the next provider in the chain.
- **Local Kokoro-82M GPU TTS (On-Demand):** To keep `relie.exe` lightweight, Kokoro-82M is not bundled in the installer. Click **Download Kokoro** in **Settings → Voice & Talking Agent** (or place the files manually) in `<workspace>/models/kokoro/` (default `Documents\Relie\models\kokoro\`):
  - `kokoro-v1.0.onnx` (from [`thewh1teagle/kokoro-onnx` `model-files-v1.0`](https://github.com/thewh1teagle/kokoro-onnx/releases/tag/model-files-v1.0))
  - `voices-v1.0.bin` (from the same release)
  - `onnxruntime.dll` (from `Microsoft.ML.OnnxRuntime.DirectML` `1.20.1` NuGet package, `runtimes/win-x64/native/onnxruntime.dll`)
  - Kokoro selects the dedicated hardware GPU via DXGI and runs on ONNX Runtime (`CUDA` / `DirectML`) without falling back to CPU.
- **Local Parakeet TDT 0.6B v3 GPU STT (On-Demand):** pick **STT provider → Parakeet TDT 0.6B (Local GPU)** and click **Download** in **Settings → Voice & Talking Agent** (~2.5 GB into `<workspace>/models/parakeet/`, resumable; it shares Kokoro's `onnxruntime.dll`). Files come from [`istupakov/parakeet-tdt-0.6b-v3-onnx`](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx): `encoder-model.onnx`, `encoder-model.onnx.data`, `decoder_joint-model.onnx`, `vocab.txt`.
  - 25 European languages (English, Spanish…) are auto-detected, with punctuation. About 0.1–0.25 s per clip on an RTX 4050 and ~2.7 GB of VRAM. The encoder runs on DirectML and the small decoder runs on the CPU (`server/src/infra/parakeet.rs`).
  - The encoder always gets a fixed 20 s window, because DirectML is only fast for the first input shape a session sees. Longer recordings are split at quiet points.
  - **Auto** STT tries Parakeet first when it is downloaded, then Groq → Gemini → OpenAI → AGY. With **Parakeet** selected, a local failure falls back to the first configured API key, and the reply includes a `fallback` reason.
- **One Tool List (`server/src/app/relie_tools.rs`):** every Relie tool is defined once. Agent sessions get the built-ins (sessions, focus, clock, audio ducking) over the `relie-backend` MCP and run plugin scripts through their shell, within their own links. The Talking Agent also gets the session, goal and approval actions plus one `plugin_<name>` tool per plugin tool (music, Jira, documents…), read fresh from the plugin folders, so a new plugin needs no code change. On `claude`/`agy` it reaches them over MCP (`/api/mcp/relie?audience=talk`); on the Gemini, Groq, OpenAI and Anthropic APIs, Relie runs native function calling itself (`server/src/infra/voice_llm.rs`, up to 4 tool rounds per turn).

---

## Installation & Quick Start

### Prerequisites
- **Windows 10 / 11 (x64)**
- At least one supported agent CLI installed and signed in on your `PATH`:
  - **Claude Code:** `npm install -g @anthropic-ai/claude-code` (then run `claude` once to log in)
  - **Antigravity CLI:** `agy` on your `PATH`
- *(Optional tools, detected in Settings → System Checks)*: `pandoc`, `typst`, `python` + `pymupdf` (for PDF tools), `ffmpeg` (for Telegram voice notes).

### Option 1: Download the Windows Installer (Recommended)
1. Download the latest **`Relie_x.x.x_x64-setup.exe`** installer from [**GitHub Releases**](https://github.com/jamp-scp28/relie/releases).
2. Run the installer (per-user install, no administrator rights required).
   > **Note:** Because the binary is not signed with a commercial Authenticode certificate yet, Windows SmartScreen may show a *"Windows protected your PC"* prompt on first launch. Click **More info → Run anyway**.
3. On first launch, Relie creates your local workspace in `Documents\Relie` (configurable in **Settings → Workspace**) and opens the desktop app.

### Option 2: Run from Source (Development)
Requires **Rust (stable)** and **Node.js 22+**.

```powershell
# Clone the repository
git clone https://github.com/jamp-scp28/relie.git
cd relie

# Install UI dependencies
cd ui
npm install
cd ..

# Start the Rust server (:7777) + Next.js dev UI (:3001) and open the browser
.\start.ps1
```

To run the server on its own or run the test suite:

```powershell
# Run server unit tests
cargo test -p relie-server --lib

# Build the static UI export and the Tauri Windows installer (.exe)
cd ui
npm run build
cd ..\desktop
npx @tauri-apps/cli@2.12.3 build
```
The compiled installer will be written to `target\release\bundle\nsis\Relie_0.1.0_x64-setup.exe`.

---

## Architecture & Security

Relie is split into a clean 4-layer Rust backend (`server/`), a Next.js static UI (`ui/`), and a thin Tauri v2 desktop shell (`desktop/`):

```text
relie/
├── desktop/             Tauri v2 shell (window, system tray, autostart, single-instance)
├── server/              Rust (Axum + SQLite) backend library & dev binary
│   └── src/
│       ├── domain/      Pure business rules (paths, clock, study FSRS, markdown, settings)
│       ├── infra/       OS/IO adapters (SQLite, CLI spawning, DPAPI, Drive, Telegram)
│       ├── app/         Use cases orchestrating domain + infra + SSE events
│       └── api/         HTTP handlers (127.0.0.1) and Telegram long-polling bot
├── ui/                  Next.js + Tailwind CSS visual canvas & drawer panels
├── plugins/               Built-in skill & tool plugins (documents, git, google-drive, jira-api, study)
└── workspace.example/   Template copied to create a fresh user workspace on first run
```

### Security Model
Because Relie runs locally and can spawn agent CLIs and manage files, it enforces several layers of defense-in-depth:
- **Loopback-only & DNS Rebinding Protection:** The HTTP server binds strictly to `127.0.0.1` and verifies both the `Host` header (`127.0.0.1:<port>` / `localhost:<port>`) and the `Origin` header on every request, blocking cross-origin browser attacks and DNS rebinding.
- **Per-Start CSPRNG Launch Token:** Every server start generates a fresh 192-bit random token (`ring::rand::SystemRandom`) saved to `workspace/secrets/api.json`. Every `/api/*` call requires this token via the `x-relie-token` header (used by plugin scripts) or an `HttpOnly; SameSite=Strict` port-scoped cookie (used by the desktop window and browser).
- **DPAPI Credential Encryption:** Your Telegram bot token (`telegram.token.dpapi`) and Google OAuth tokens (`google-token.dpapi`) are encrypted at rest using Windows DPAPI tied to your Windows user account. Plaintext token files are immediately deleted after encryption, and secret values are never returned to the UI.
- **Path Traversal & Symlink Containment:** File operations in `domain::paths` reject `..` and root/prefix components and canonicalize the deepest existing ancestor on disk so symlinks or Windows junctions cannot escape `library/` or linked directories.
- **Viewer Sandboxing:** Uploaded or library files served to the browser carry `X-Content-Type-Options: nosniff` and `Content-Security-Policy: sandbox`, and active text formats (`.html`, `.svg`) are served strictly as `text/plain`.

---

## License

MIT — see [LICENSE](LICENSE).
