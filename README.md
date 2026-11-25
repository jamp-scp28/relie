# Relie

**Mission control for your AI coding agents.** Run several Claude Code and Antigravity sessions at once, keep each one on its goal, and stay in charge of every commit, push and permission from one native Windows app (or from your phone).

![Platform: Windows](https://img.shields.io/badge/Platform-Windows%2010%2F11-0078D6.svg)
![Status: Private](https://img.shields.io/badge/Status-Private-555.svg)

---

## The problem

CLI agents like `claude` and `agy` are good at the work. Running them day to day is where things fall apart:

- **Terminal sprawl.** Five agents in five windows. You can't tell which one is working, which one is stuck on a permission prompt, and which one finished twenty minutes ago.
- **Agents drift.** You asked for a bug fix and got a refactor plus three "while I was here" changes. Long chains of follow-ups wander away from what you wanted.
- **Every session starts from zero.** You re-explain the project, the repo layout and what was tried yesterday, on every turn, and pay for those tokens each time.
- **Parallel agents collide.** Two sessions edit the same file in the same repo and you sort out the mess by hand.
- **Git happens behind your back.** An agent commits or pushes something you never reviewed.
- **Quota surprises.** You hit the plan limit halfway through a task and the run just dies with a 429.
- **Your context is scattered.** Docs, tickets, deadlines and notes live in a dozen other apps the agent can't see.

## What Relie does about it

Relie doesn't replace your agent or add another API bill. It runs the `claude` and `agy` CLIs you already have, on your own subscription, and adds the layer they're missing: **goals, guardrails, shared context and one place to watch it all.**

### Goals that keep agents on track
Every piece of work is a **goal** with a clear "done when". Relie enforces scope in code instead of trusting the agent: it caps open proposals per goal, stops a chain of follow-ups after a set depth and asks you to review, and **parks off-goal ideas** so they don't turn into new work. A new prompt that matches an existing goal is offered as *continue* or *reopen*, so you don't end up with duplicates.

### You approve the moments that matter
- **Gates.** Commit, push and promote-to-prod are detected by Relie at the end of each turn and always wait for your tap. They never run on autopilot.
- **Permission prompts and questions** from headless agents show up as Allow / Deny cards, right on the desktop or in Telegram.
- **Next steps** come back as a short board of proposals (`[Immediate]`, `[Next]`, `[Verify]`, `[Optional]`). Approve one and a new agent starts with full context. Decline it and Relie remembers not to suggest it again.

### Autopilot, with brakes
Turn a goal to `autopilot:on` and Relie runs its approved next steps one after another without waiting for you. It stops on anything that's your call: a gate, a "goal met?" check, an agent waiting on you, or **an empty quota window**. Relie tracks what's left of each engine's plan and holds turns until it refills, so runs don't die on a 429.

### Parallel agents that don't collide
- **Parallel batches.** Break a big feature into tasks and run them at the same time, each in its own git worktree, then merge them back.
- **File claims.** Relie tracks which uncommitted files each live session has touched in a shared repo, so agents (and you) can see conflicts before they happen.

### Context that's already there
- **The brief.** Every session starts with a compact summary of the project built from Relie's database: goals, recent events, gates, claims, lessons from reopened goals and declined steps. No handoff files, and no re-explaining.
- **Code maps.** Each linked repo gets a `CODEMAP.md` (key definitions with line numbers, built with tree-sitter and refreshed before every agent) plus an `ARCHITECTURE.md`, so agents go straight to the right file instead of grepping around.
- **Library and project wikis.** Your documents, PDFs and notes live in a searchable local library (SQLite FTS5). Each folder keeps a small wiki that agents keep up to date as they work.
- **Linked folders.** Point Relie at existing repos and folders on your PC without moving them.

### One screen for everything
A fast **native desktop app** (Rust + GPUI, no browser engine):
- **Ops radar.** Every project, goal and live session at a glance: working, waiting on you, or done.
- **Omnibar.** Start or continue work from anywhere, with project, engine and model pickers, `@` and `/` completions, image paste and dictation.
- **Console.** Session transcripts, goal and batch progress, plus hubs for Projects, Library, Jobs, Launchpad, Plugins, MCPs, Learn, Routines and Settings.
- **Island.** A small always-on-top companion that shows voice state, pending approvals and Point & Ask. It's excluded from screen capture.

### Run it from your phone
Pair your own Telegram bot and you can send prompts, files, photos or voice notes, approve gates and permissions, switch engine or model, and pick up any session. Desktop and phone stay in sync live.

### Voice, built in and local-first
- **Push-to-talk anywhere** (`Ctrl+Alt+S`) with a voice agent that can start sessions, approve steps, run routines and control the work clock.
- **Point & Ask.** Tap the hotkey to ask about whatever is on screen. A privacy denylist skips password managers and private windows.
- **Local GPU speech.** Parakeet STT and Kokoro TTS run on your GPU (DirectML, FP16/INT8/FP32) with automatic cloud fallback.
- **Instant reflexes and routines.** Common commands are matched in under 5 ms with no LLM call, and voice routines replay saved actions at zero cost.

### Your day, next to your agents
- **Priorities.** P1 to P3 tasks with due dates and reminders. Agents and the Jira plugin can file them for you.
- **Work clock.** Focus and break timer with reminders on desktop and Telegram.
- **Learn.** Drop in study material, let an agent write the flashcards, and review them on an FSRS spaced-repetition schedule.
- **Background jobs.** Run plugin tools or agent prompts on a schedule, for example pulling Jira tickets every hour, and file the results under a project.

### Extend it with plugins
Capabilities live in plugins (Markdown skills plus PowerShell or Python tools), not in the core. Sensitive ones only run when you `@mention` them. Install from a folder or a Git URL in the Plugins hub.

| Plugin | What it gives your agents |
| :--- | :--- |
| `brief` | Read Relie's live project state mid-turn |
| `batch-plan` | Split a big goal into non-overlapping, wave-ordered parallel tasks |
| `codemap` | Build and read repo code maps and architecture docs |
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
1. Get the latest `Relie_x.x.x_x64-setup.exe` from the project's releases.
2. Run it. It's a per-user install and needs no admin rights.
   > The installer isn't code-signed yet, so SmartScreen may warn you on first launch. Click **More info → Run anyway**.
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
.\scripts\build-release.ps1 -Build   # NSIS installer -> target\release\bundle\nsis\
```

See [`scripts/README.md`](scripts/README.md) for versioning and the release pipeline.

---

## How it's built

```text
relie/
├── desktop/             Windows app: tray, autostart, global hotkeys, installer
│   └── island-gpui/     Native GPUI windows (Ops radar, Omnibar, Console, Island, guide overlay)
├── server/              Rust (Axum + SQLite) core, runs in-process in the desktop app
│   └── src/
│       ├── domain/      Pure rules (paths, clock, FSRS, settings)
│       ├── infra/       OS and IO adapters (SQLite, CLI/ACP spawning, DPAPI, Telegram, ONNX voice)
│       ├── app/         Use cases (sessions, goals, gates, autopilot, batches, brief, limits, jobs...)
│       └── api/         Loopback HTTP API, SSE event stream, MCP endpoint, Telegram bot
├── plugins/             Built-in skill and tool plugins
└── workspace.example/   Template for a fresh workspace
```

---

© 2026 Relie. All rights reserved. Private repository, not licensed for redistribution.
