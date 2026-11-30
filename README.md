# Relie

**Mission control for your AI coding agents.** Run multiple Claude Code and Antigravity sessions at once, keep each one locked onto its goal, review parallel batches automatically before they merge, and stay in charge of every commit, push and permission from one native Windows app (or from your phone).

![Platform: Windows](https://img.shields.io/badge/Platform-Windows%2010%2F11-0078D6.svg)
![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-blue.svg)
![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-B7410E.svg)

![Ops radar: every project, goal and live agent at a glance](docs/screenshots/ops-radar.png)

---

## A quick tour

| | |
| :---: | :---: |
| ![Ops radar with a project sector focused](docs/screenshots/ops-sector.png) | ![Omnibar with project and engine pickers](docs/screenshots/omnibar.png) |
| **Ops radar.** Projects are sectors, goals orbit them, and anything waiting on you lights up. | **Omnibar.** `Ctrl+Alt+K` from anywhere: type a prompt, pick project, engine and model, send. |
| ![Next-steps board with approve and decline](docs/screenshots/next-steps.png) | ![A gate waiting for approval](docs/screenshots/gates.png) |
| **Next steps.** Each turn ends with a short board of proposals. Approve one and a new agent picks it up. | **Gates.** Commits, merges, pushes and promotes always stop here and wait for your tap. |
| ![Console session transcript](docs/screenshots/console-session.png) | ![Island companion with a pending approval](docs/screenshots/island.png) |
| **Console.** Transcripts, goal and batch progress, Decision Packets and every hub, all from the keyboard. | **Island.** The always-on-top companion: voice state, approvals and Point & Ask. |

---

## The problem

CLI agents like `claude` and `agy` are good at the work. Running them day to day is where things fall apart:

- **Terminal sprawl.** Five agents in five windows. You can't tell which one is working, which one is stuck on a permission prompt, and which one finished twenty minutes ago.
- **Agents drift.** You asked for a bug fix and got a refactor plus three "while I was here" changes. Long chains of follow-ups wander away from what you wanted.
- **Every session starts from zero.** You re-explain the project, the repo layout and what was tried yesterday, on every turn, and pay for those tokens each time.
- **Parallel agents collide.** Two sessions edit the same file in the same repo and you sort out the mess by hand.
- **Git happens behind your back.** An agent commits, merges or pushes something you never reviewed.
- **Quota surprises.** You hit the plan limit halfway through a task and the run just dies with a 429.
- **Your context is scattered.** Docs, tickets, deadlines and notes live in a dozen other apps the agent can't see.

## What Relie does about it

Relie doesn't replace your agent or add another API bill. It runs the `claude` and `agy` CLIs you already have, on your own subscription, and adds the layer they're missing: **goals, guardrails, automated review, shared context and one place to watch it all.**

### Goals that keep agents on track
Every piece of work is a **goal** with a clear "done when". Relie enforces scope in code instead of trusting the agent: it caps open proposals per goal, stops a chain of follow-ups after a set depth and asks you to review, and **parks off-goal ideas** so they don't turn into new work. A new prompt that matches an existing goal is offered as *continue* or *reopen*, so you don't end up with duplicates.

### You approve the moments that matter
- **Gates.** Commit, merge, push and promote-to-prod are detected by Relie at the end of each turn and always wait for your tap. They never run on autopilot.
- **Permission prompts and questions** from headless agents show up as Allow / Deny cards, right on the desktop or in Telegram.
- **Next steps** come back as a short board of proposals (`[Immediate]`, `[Next]`, `[Verify]`, `[Optional]`). Approve one and a new agent starts with full context. Decline it and Relie remembers not to suggest it again.

### Autopilot, with brakes
Turn a goal to `autopilot:on` and Relie runs its approved next steps one after another without waiting for you. It stops on anything that's your call: a gate, a "goal met?" check, an agent waiting on you, or **an empty quota window**. Relie tracks what's left of each engine's plan and holds turns until it refills, so runs don't die on a 429.

### Parallel batches, automated review & safety checks
- **Parallel batches.** Break a big feature into non-overlapping, wave-ordered tasks and run them at the same time, each in its own isolated git worktree.
- **File claims.** Relie tracks which uncommitted files each live session has touched in a shared repo, so agents (and you) can see conflicts before they happen.
- **Automated batch code review.** Before a batch merges, Relie runs preflight checks and a multi-perspective code review (`two-stage`, `silent-failure-hunter`, `adversarial`, `test-and-contract`), presenting a native **Decision Packet** card where you can check off findings to fix in a follow-up wave or spin another reviewer.
- **Native blast-radius & security preflight.** Built-in codemap impact analysis (`ImpactDelta` risk tiers) and an embedded security scanner (AST, secret detection and opengrep rules) run automatically during preflight and surface directly in the Decision Packet.

### Context that's already there
- **The brief.** Every session starts with a compact summary of the project built from Relie's database: goals, recent events, gates, claims, lessons from reopened goals and declined steps. No handoff files, and no re-explaining.
- **Code maps.** Each linked repo gets a `CODEMAP.md` (key definitions with line numbers, built with tree-sitter and refreshed before every agent) plus an `ARCHITECTURE.md` and native impact analysis, so agents go straight to the right file instead of grepping around.
- **Library and project wikis.** Your documents, PDFs and notes live in a searchable local library (SQLite FTS5). Each folder keeps a small wiki that agents keep up to date as they work.
- **Linked folders.** Point Relie at existing repos and folders on your PC without moving them.

### One screen for everything
A fast **native desktop app** (Rust + GPUI, no browser engine):
- **Ops radar.** Every project, goal and live session at a glance: working, waiting on you, or done.
- **Omnibar.** Start or continue work from anywhere, with project, engine and model pickers, `@` and `/` completions, image paste and dictation.
- **Brain Console.** Session transcripts, goal and batch progress, Decision Packets, plus hubs for Projects, Jobs, Launchpad, Plugins, MCPs, Library, Links, History, Learn, Routines, Memories, Notes and Settings.
- **Island.** A small always-on-top companion that shows voice state, pending approvals and Point & Ask. It's excluded from screen capture.

### Run it from your phone
Pair your own Telegram bot and you can send prompts, files, photos or voice notes, approve gates and permissions, switch engine or model, and pick up any session. Desktop and phone stay in sync live.

### Voice, built in and local-first
- **Push-to-talk anywhere** (`Ctrl+Alt+S`) with a voice agent that can start sessions, approve steps, run routines and control the work clock.
- **Point & Ask.** Tap the hotkey to ask about whatever is on screen. A privacy denylist skips password managers and private windows.
- **Local GPU speech.** Parakeet STT and Kokoro TTS run on your GPU (DirectML/CUDA, FP16/INT8/FP32) with automatic cloud fallback.
- **Zero-token narration & instant reflexes.** Background events and digests narrate aloud without extra LLM calls, common voice commands match in under 5 ms with no LLM call, and voice routines replay saved actions at zero cost.

### Your day, next to your agents
- **Priorities.** P1 to P3 tasks with due dates and reminders. Agents and the Jira plugin can file them for you.
- **Work clock.** Focus and break timer with reminders on desktop and Telegram.
- **Notes.** Quick plain-text scratchpad (`Ctrl+N`) right inside the Console and Ops radar.
- **Learn.** Drop in study material, let an agent write the flashcards, and review them on an FSRS spaced-repetition schedule.
- **Background jobs.** Run plugin tools or agent prompts on a schedule, for example pulling Jira tickets every hour, and file the results under a project.

### Extend it with plugins
Capabilities live in plugins (Markdown skills plus PowerShell or Python tools), not in the core. Sensitive ones only run when you `@mention` them or approve a one-tap prompt. Install from a folder or a Git URL in the Plugins hub.

| Plugin | What it gives your agents |
| :--- | :--- |
| `batch-plan` | Split a big goal into non-overlapping, wave-ordered parallel tasks |
| `brief` | Read Relie's live project state mid-turn |
| `code-review` | Multi-perspective pre-merge review profiles (`two-stage`, `silent-failure-hunter`, `adversarial`, `test-and-contract`) |
| `codemap` | Build and read repo code maps, architecture docs and impact analysis |
| `documents` | Read, unlock, split and convert PDFs, Markdown, Typst and Office files |
| `google-drive` (`@drive`) | Upload files of any size to your Google Drive |
| `jira-api` (`@jira-api`) | Pull boards and issues, sync deadlines, create and update tickets |
| `jobs` | Schedule recurring tools and agents |
| `learn` | Turn study material into spaced-repetition cards |
| `library` | Maintain per-folder wikis in the library |
| `memory` | Save durable memories and reusable skills across sessions |
| `music` | Control Apple Music on Windows |
| `projects` | File folders, documents and sessions under a project |

---

## Working with it

Relie is keyboard-first. A normal loop looks like this:

1. **`Ctrl+Alt+K`** opens the Omnibar from any app. Type what you want, pick the project (or let Relie match an existing goal), and press `Enter`.
2. The agent runs in the background. The **Ops radar** shows it as *working*, then *waiting on you* when it needs a permission, an answer, a review decision or a gate.
3. When the turn ends you get a **next-steps board**. Approve the step you want and a fresh agent starts with the brief already loaded. Decline the rest and Relie won't suggest them again.
4. For parallel batches, Relie runs preflight impact/security scans and automated code review, then opens a **Decision Packet** before the merge gate.
5. **Commit and push gates** appear once the work looks done. You review the diff and approve, or leave it.
6. Too busy to type? **Hold `Ctrl+Alt+S`** and say it. **Tap** it instead to ask about whatever is on screen.

### Hotkeys

**Anywhere in Windows**

| Keys | What it does |
| :--- | :--- |
| `Ctrl+Alt+K` | Open or close the Omnibar |
| `Ctrl+Alt+S` (hold) | Push-to-talk with the voice agent |
| `Ctrl+Alt+S` (tap) | Point & Ask about what's on screen |

**Omnibar**

| Keys | What it does |
| :--- | :--- |
| `Enter` | Send |
| `Shift+Enter` / `Ctrl+Enter` | New line |
| `↑` / `↓` | Move through suggestions, between lines, or through jump-to-session matches |
| `Tab` | Accept the highlighted suggestion |
| `@` / `/` | Mention a plugin or folder / run a command |
| `Ctrl+D` | Dictate (tap to toggle, hold to talk) |
| `Ctrl+V` | Paste text or an image |
| `Esc` | Clear the selection, dismiss suggestions, then close |

**Ops radar**

| Keys | What it does |
| :--- | :--- |
| `J` / `K` or `↓` / `↑` | Next / previous goal |
| `F` | Focus the selected sector (inside a sector: next goal) |
| `Enter` or `V` | Open the selected goal |
| `N` | Quick chat on the selected goal (sector focused) |
| `E` | Show the full prompt (sector focused) |
| `R` | Rename the selected goal (sector focused) |
| `A` / `W` | Show only running / only waiting work |
| `1` to `4` | Jump to the sector in that dock slot |
| `` ` `` | Jump back to the previous sector |
| `+` / `-` / `0` | Zoom in / out / overview |
| `B` or `Ctrl+B` | Open the drawer (Brain Console) |
| `Ctrl+N` | Open the Notes hub |
| `Esc` | Step back out |

**Brain Console**

| Keys | What it does |
| :--- | :--- |
| `Ctrl+1` … `Ctrl+0` | Jump to a hub (Projects, Jobs, Launchpad, Plugins, MCPs, Library, Links, History, Learn, Routines) |
| `Ctrl+N` | Open Notes hub / focus new note (`Ctrl+Enter` saves) |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next / previous hub |
| `Ctrl+G` | Jump to the current session's goal |
| `Ctrl+R` | Refresh |
| `H` or `Ctrl+H` | Back to the radar |
| `Esc` | Back |
| `Ctrl+D` | Dictate into the reply box |

---

## Private by design

Everything stays on your machine: your workspace, the SQLite database, your documents and your secrets. Agents run with your own CLI login.

- The server listens on **loopback only** (`127.0.0.1`) and checks the `Host` and `Origin` headers on every request, which blocks DNS-rebinding and cross-site attacks.
- **Per-launch 192-bit token** on every API call.
- **Secrets encrypted with Windows DPAPI**, tied to your Windows account. They are written once and never sent back to the UI.
- **Path containment.** File operations reject `..` and resolve symlinks and junctions so nothing escapes the library or linked folders.
- **Granular permissions (`claude` vs `agy`).** `claude` (`claude-agent-acp`) supports sandboxed permission modes (`default`, `acceptEdits`, `plan`, `auto`, `bypassPermissions`). `agy` (`agy acp`) has no `--allowedTools` list or auto-classifier mode, so it runs unrestricted (`--dangerously-skip-permissions`) unless explicitly set to `default` (manual approval).

---

## Getting started

### Requirements
- Windows 10 or 11 (x64)
- At least one agent CLI on your `PATH`, signed in:
  - **Claude Code:** `npm install -g @anthropic-ai/claude-code`, then run `claude` once to log in (supports granular permission/sandbox modes via `claude-agent-acp`)
  - **Antigravity:** `agy` (no `--allowedTools` or auto-classifier mode; runs with `--dangerously-skip-permissions` unless set to `default` manual approval)
- Optional, detected in **Settings → System Checks**: `pandoc`, `typst`, `python` + `pymupdf`, `ffmpeg`

### Install
1. Download the latest `Relie_x.x.x_x64_en-US.msi` (**recommended** Windows Installer, installs per-machine to `C:\Program Files\Relie` via `msiexec.exe`) or `Relie_x.x.x_x64-setup.exe` (NSIS per-machine installer) from [GitHub Releases](https://github.com/jamp-scp28/relie/releases).
2. Run the installer. Free code signing for official releases is provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/) (see [Code signing & verification](#code-signing--verification)).
   > Until signed releases ship, SmartScreen may warn you on first launch. Click **More info → Run anyway**, and optionally verify the download hash against `SHA256SUMS.txt`.
3. On first launch Relie creates your workspace in `Documents\Relie`. You can move it later in **Settings → Workspace**.

### Run from source
Requires **Rust (stable)**.

```powershell
.\start.ps1               # desktop app: server + native windows
.\start.ps1 -ServerOnly   # headless server only (API, agents, Telegram)
```

Tests and installer build:

```powershell
cargo test -q -p relie-server --lib
cargo test -q -p island-gpui
.\scripts\build-release.ps1 -Build   # NSIS & MSI installers -> target\release\bundle\
```

See [`scripts/README.md`](scripts/README.md) for versioning and the release pipeline.

---

## Tech stack

Relie is one Rust workspace that builds one Windows executable. There is no Electron and no web UI. The server runs inside the desktop process, and every window is drawn natively on the GPU.

| Layer | What we use | Why |
| :--- | :--- | :--- |
| Language | **Rust** (stable, 2021 edition) | One fast binary with low RAM use, and the same language from UI to database |
| UI | **[GPUI](https://www.gpui.rs/)** (Zed's GPU UI framework, vendored in `desktop/vendor/gpui`) | Native, GPU-rendered windows that open instantly. No browser engine |
| App shell | **Tauri 2** (tray, single-instance, autostart, global shortcuts, NSIS/MSI installers). It opens no webview windows | Mature Windows plumbing we didn't want to write ourselves |
| Server | **Axum** + **Tokio**, SSE event stream, MCP endpoint | Async HTTP API on loopback, shared by the desktop, Telegram and the agents |
| Storage | **SQLite** (`rusqlite`, bundled) with **FTS5** for library search | A single local file. Nothing to install or run |
| Agents | `claude` via **`claude-agent-acp`** and `agy acp`, over the **Agent Client Protocol** | Runs the CLIs you already pay for, with structured permissions and events |
| Code maps & safety | **tree-sitter** (Rust, Python, JS/TS, C#, Go, Java) + native impact analysis & embedded security scanner | Fast definition maps, blast-radius scoring and pre-merge security checks without a language server |
| Voice | **ONNX Runtime** (`ort`, DirectML/CUDA) running **Parakeet TDT 0.6B** (STT) and **Kokoro** (TTS), `cpal` + `rodio` for audio | Local GPU speech, with cloud fallback |
| Security | Windows **DPAPI** for secrets, `ring` for tokens | Secrets stay tied to your Windows account |
| Remote | **Telegram Bot API** | A phone client without building a mobile app |
| Plugins | Markdown skills + **PowerShell** / **Python** tools | Anyone can add a capability without touching Rust |
| Spaced repetition | **FSRS** | A modern scheduling algorithm for the Learn cards |

## How it's built

```text
relie/
├── desktop/             Windows app: tray, autostart, global hotkeys, NSIS/MSI installers
│   └── island-gpui/     Native GPUI windows (Ops radar, Omnibar, Brain Console, Island, guide overlay)
├── server/              Rust (Axum + SQLite) core, runs in-process in the desktop app
│   └── src/
│       ├── domain/      Pure rules (paths, clock, FSRS, review, settings)
│       ├── infra/       OS and IO adapters (SQLite, CLI/ACP spawning, preflight, DPAPI, Telegram, ONNX voice)
│       ├── app/         Use cases (sessions, goals, gates, autopilot, batches, review, brief, limits, narration, jobs...)
│       └── api/         Loopback HTTP API, SSE event stream, MCP endpoint, Telegram bot
├── plugins/             Built-in skill and tool plugins
└── workspace.example/   Template for a fresh workspace
```

---

## Code signing & verification

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

- **What gets signed:** `relie-desktop.exe` and the NSIS/MSI installers that wrap it, built only by this repository's CI ([`.github/workflows/build.yml`](.github/workflows/build.yml)) from a `v*` release tag. Every signing request is approved by hand in SignPath.
- **Policy:** who can approve a signature, what the signed software does and our privacy terms are in [`CODE_SIGNING_POLICY.md`](CODE_SIGNING_POLICY.md). The setup steps are in [`docs/code-signing.md`](docs/code-signing.md).
- **Status:** the SignPath Foundation application is in progress. Until it's approved, release installers are published unsigned and the release run says so.
- **Check a download yourself:**

  ```powershell
  .\scripts\verify-signature.ps1 -Path .\Relie_x.x.x_x64-setup.exe   # from a clone; exit 0 = signed and valid
  # no clone? Windows has this built in:
  Get-AuthenticodeSignature .\Relie_x.x.x_x64-setup.exe | Format-List Status, SignerCertificate
  ```

  Each release also ships a `SHA256SUMS.txt`; compare it with `Get-FileHash .\Relie_x.x.x_x64-setup.exe`.
- **Security issues:** please report them privately as described in [`SECURITY.md`](SECURITY.md), not as public issues.

## Contributing

Issues and pull requests are welcome. Run `cargo test -q -p relie-server --lib` and `cargo test -q -p island-gpui` before you open a PR.

## License

Relie is free software: you can redistribute it and/or modify it under the terms of the **GNU General Public License v3.0 or later**. See [`LICENSE`](LICENSE).

In short, you can use, study, change and share it. If you distribute a modified version, you have to share its source under the same license.

Third-party code keeps its own license. GPUI (`desktop/vendor/gpui`) is Apache-2.0 © Zed Industries. The voice models are downloaded at first use under their own licenses.

© 2026 Jorge Molano
