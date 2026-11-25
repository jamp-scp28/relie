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
| **`brief`** | *(always available)* | Read Relie's live project state from SQLite mid-turn (goals, events, gates, claims, lessons, declined steps) |
| **`codemap`** | *(always available)* | A repo's `CODEMAP.md` (key definitions + line numbers, built in-process with tree-sitter and refreshed before every agent) and rules for `ARCHITECTURE.md` (**Map** button on each linked folder) |
| **`documents`** | *(always available)* | Read, unlock, split, and organize PDFs; convert Markdown/Typst/Office documents to PDF, Word, or HTML |
| **`google-drive`** | `@drive` | Upload files of any size to Google Drive using your own OAuth client (`workspace/secrets/google-oauth.json`) |
| **`jira-api`** | `@jira-api` | Jira REST fallback for what the Rovo MCP lacks: pull Jira boards and issues into local Markdown, sync due dates to Priorities, and create, update, assign, delete, transition and comment on tickets and sub-tasks |
| **`jobs`** | *(always available)* | Schedule recurring background jobs (plugin tools or autonomous agents) and file their outputs under projects |
| **`learn`** | *(always available)* | Turn sources in `library/Learn/<Subject>/sources/` into FSRS study notes and spaced-repetition flashcards |
| **`library`** | *(always available)* | Maintain per-folder LLM wikis (`README.md` index, `log.md` history, `wiki/` pages) inside `workspace/library/` |
| **`music`** | *(always available)* | Control Apple Music on Windows (play, pause, skip, radio) |
| **`projects`** | *(always available)* | File linked folders, library files/folders, and agent sessions under a Relie project |

You can enable/disable plugins, configure plugin credentials, or install new plugins from a local folder or Git repository URL directly from the **Plugins** hub in the UI.

### 6. Talking Agent, Voice Routines & Desktop Overlay
- **Unified Global Hotkey (`Ctrl+Alt+S`) & Dictation (`Ctrl+D`):**
  - **Hold `Ctrl+Alt+S` (`>= 240 ms`)** anywhere in Windows for zero-focus-steal Push-to-Talk with the voice agent (also supports `Right Ctrl` in-page).
  - **Quick-tap `Ctrl+Alt+S` (`< 240 ms`)** cancels mic capture and opens **Point & Ask** with live Windows screen context (`server/src/app/screen.rs`: foreground window, process name, cursor position/text, and visible child controls, with a privacy denylist for password managers and incognito/private windows).
  - **Hold or tap `Ctrl+D`** inside text inputs (Omnibar, Goal chat, Point & Ask) to dictate directly.
- **Floating Island & Walkthrough Overlay (`ui/app/island/page.tsx`, `ui/app/overlay/page.tsx`):**
  - An always-on-top **Robot Face** floating island (bottom-right, excluded from screen capture via `WDA_EXCLUDEFROMCAPTURE`) shows voice state, pending tool approvals, and Point & Ask.
  - A full-screen click-through **Walkthrough Overlay** (`server/src/app/guide.rs`) renders 3-stage fading guidance (`full lasso → ring hint → solo`) driven by `guide_show` / `guide_clear` MCP tools and `Keep` / `Skip` feedback.
- **Low-Latency Voice Pipeline:**
  - **Tier 0 Fast Reflex Router (`server/src/app/reflex.rs`):** `< 5 ms` zero-cost Rust fuzzy matcher (English & Spanish) for unambiguous commands (work clock, audio ducking, Apple Music, approvals, DND, guide feedback, routines, project focus) before falling back to the Talking Agent LLM.
  - **Voice Routines (`server/src/app/routines.rs`):** Record recent voice/tool actions (`"save that as a routine: <name>"`) as deterministic macros in SQLite and replay them at `$0` LLM cost.
  - **Bounded Conversation Memory (`server/src/app/talking_memory.rs`):** Rolling 8-turn window, auto-compacting summary, focus stack, and spoken aliases (`#1`, `#2`…) keep prompt size flat for fast follow-ups.
  - **Warmup & Sentence Splitting (`ui/lib/voice.ts`):** `warmTalking()` pre-warms the voice pipeline and sentence-level TTS splitting (`splitSentences`) reduces time-to-first-audio.
- **Server-Side Audio Pipeline & Fallback Chain:** Speech-to-Text (STT) and Text-to-Speech (TTS) execute in the Rust server (`server/`) rather than the WebView to keep desktop RAM usage low. Configure an ordered list of TTS providers in **Settings → Voice & Talking Agent** (e.g. `["kokoro", "gemini", "windows"]`); rate limits or failures automatically fall back to the next provider.
- **Local Kokoro-82M GPU / INT8 TTS (`server/src/infra/kokoro.rs`, `kokoro_dml.rs`):**
  - Click **Download Kokoro** in **Settings → Voice & Talking Agent** (or place files in `<workspace>/models/kokoro/`, default `Documents\Relie\models\kokoro/`): `kokoro-v1.0.fp16.onnx` (~169 MB, recommended on dedicated GPU), `kokoro-v1.0.onnx` (FP32 ~310 MB), or `kokoro-v1.0.int8.onnx` (~88 MB for CPU), plus `voices-v1.0.bin` and `onnxruntime.dll` (DirectML `1.20.1`).
  - **DirectML Graph Rewrite (`kokoro_dml.rs`):** Automatically rewrites Kokoro's depthwise 1-D `ConvTranspose` nodes into equivalent 2-D ops (`*.dml-v1.onnx`) so DirectML runs cleanly on dedicated GPUs without CPU fallback.
  - **Weighted Voice Blending:** Use any single voice ID or a weighted blend (e.g., `af_heart:0.65,af_bella:0.35`, or `ef_dora:0.7,af_heart:0.3` for ES/EN bilingual).
- **Local Parakeet TDT 0.6B v3 GPU / INT8 STT (`server/src/infra/parakeet.rs`):**
  - Pick **Parakeet TDT 0.6B (Local GPU)** in **Settings → Voice & Talking Agent** and download **FP16** (~1.2 GB, recommended on dedicated GPU: DirectML FP16 encoder + CPU FP32 decoder), **FP32** (~2.5 GB, DirectML encoder + CPU decoder), or **INT8** (`encoder-model.int8.onnx` 622 MB + `decoder_joint-model.int8.onnx` 17 MB for CPU).
  - Auto-detects 25 European languages with punctuation (~0.1–0.25 s per clip on an RTX 4050) using a fixed 20 s encoder window (longer clips split at quiet points). **Auto** STT tries Parakeet first when installed, then Groq → Gemini → OpenAI → AGY.
- **One Tool List (`server/src/app/relie_tools.rs`):** every Relie tool is defined once. Agent sessions get built-ins (sessions, focus, clock, audio ducking, screen context, walkthrough guide) over `relie-backend` MCP and run plugin scripts through their shell. The Talking Agent also gets session, goal, approval, and routine actions plus one `plugin_<name>` tool per plugin tool, read fresh from `plugins/`. On `claude`/`agy` it reaches them over MCP (`/api/mcp/relie?audience=talk`); on Gemini, Groq, OpenAI, and Anthropic APIs, Relie runs native function calling itself (`server/src/infra/voice_llm.rs`, up to 4 tool rounds per turn).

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
The compiled installer will be written to `target\release\bundle\nsis\Relie_<version>_x64-setup.exe`.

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
├── plugins/             Built-in skill & tool plugins (brief, codemap, documents, google-drive, jira-api, jobs, learn, library, music, projects)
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
