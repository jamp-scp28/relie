# Relie

A personal AI orchestrator that runs locally on Windows. You type (or say) a task; Relie "hires" a `claude -p`
agent for it and you watch it work at its desk on a canvas UI. Agents only touch what the prompt grants with an
`@mention`. Around that: a Packs hub to install and switch packs, a document library with per-project wikis, a priorities board with reminders, a work clock
with active pauses, spaced-repetition study cards, a Telegram bot, and offline speech-to-text.

```
 UI (Next 16, :3001) ──/api/*──► server (Rust axum, 127.0.0.1:7777) ──spawns──► claude -p / agy (agents)
   canvas + task bar               SQLite, SSE /events, Whisper,              work inside workspace/
   push-to-talk, clock, study      Telegram, Google Drive, pandoc             with the skills + tools of packs/
```

## Run it

- `start.cmd` (or `.\start.ps1 [-NoBrowser] [-UiPort 3001]`) opens two windows, server + UI. Safe to run twice.
  The workspace is `RELIE_WORKSPACE`, else the folder in `%APPDATA%\Relie\config.json` (Settings writes it), else
  `relie/workspace/` for a fresh clone; keep yours outside the repo. If it's missing, the first run creates it from
  `workspace.example/`. Server output is appended to `server.log`.
- The server build needs LLVM (`LIBCLANG_PATH`) and CMake for Whisper (`.cargo/config.toml`); `start.ps1` builds
  with `--features gpu` (CUDA 12), a plain `cargo build` is CPU-only. Whisper model at
  `models/ggml-large-v3-turbo-q5_0.bin` (gitignored; `RELIE_WHISPER_MODEL` overrides).
- **Desktop app** (`desktop/`, Tauri v2): `npm run build` in `ui/`, then `npx @tauri-apps/cli@2 build` in `desktop/`
  → `target/release/bundle/nsis/Relie_<version>_x64-setup.exe` (per-user install, no admin). It runs the same server
  in-process, opens a window on it, and lives in the tray (closing the window keeps agents running; Quit is in the
  tray menu, with "Start with Windows"). Bundled packs, template and UI ship as resources; the workspace defaults
  to `Documents\Relie` until one is chosen in Settings. Add `--features gpu` for the GPU voice build.
  CI (`.github/workflows/build.yml`) tests and builds it on every push; a `v*` tag publishes a GitHub Release.
- Agents need the `claude` CLI (or `agy`). Documents: `pandoc`, `typst`, Python with `pymupdf` for PDFs.
- First run opens a setup wizard (programs Relie uses, optional Telegram/Google Drive). Later: the **Settings** hub —
  work clock and study numbers, default engine, agent timeout, voice language (`workspace/settings.json`), the
  workspace folder (pointer in `%APPDATA%\Relie\config.json`, used from the next start), and connections.
- Env overrides: `RELIE_WORKSPACE`, `RELIE_PORT` (default 7777, else a free port), `RELIE_PACKS`, `RELIE_TEMPLATE`,
  `RELIE_UI` (built UI folder), `RELIE_WHISPER_MODEL`, `RELIE_API` (dev UI→server), `CLAUDE_PATH`, `AGY_PATH`.
- `next build` in `ui/` exports static files to `ui/out`; the server serves them at `/`, next to the API at `/api`,
  so `http://127.0.0.1:7777` is the whole app without the Next dev server. The server is a library
  (`relie_server::start`); `main.rs` is the dev binary, a desktop shell can run the same thing.
- The API only answers local calls that carry its launch token (`x-relie-token`), new on every start and written
  with the port to `workspace/secrets/api.json`. A browser gets it as a cookie by opening `/api/auth?t=<token>`
  once (`start.ps1` opens that link; after a server restart, open it again); agents' tools get it as
  `RELIE_TOKEN`; a tool or script you run yourself reads that file.
- Roadmap to an installable app: `docs/release-plan.md`. License: MIT.

## Core, packs, workspace

| | What | In this repo |
|---|---|---|
| **Core** | `server/` (Rust) + `ui/` (Next): agents, library, priorities, launchpad, clock, study, voice, Telegram, Drive | yes |
| **Packs** | Folders of skills + tools that agents use. Loaded as found, no manifest | built-in ones in `packs/` |
| **Workspace** | Your data, secrets and **private packs** (`workspace/packs/`) | no (gitignored) |

A **pack** is any folder in `packs/` or `workspace/packs/`:

```
packs/<name>/
  skills/<skill>/SKILL.md     instructions agents read; "**Description:**" shows in the Packs hub
  tools/<tool>.ps1 | .py      the only scripts agents may run; the first comment line describes it
  pack.md                     optional: "**Description:**" / "**Version:**" for the Packs hub
  config.json                 optional: settings the Packs hub asks for (fields), saved to
                              workspace/secrets/packs/<secret> for the pack's tools to read
```

- Relie scans packs on every agent turn: drop a folder in, no restart. Each tool becomes an exact allowed command
  (`powershell -NoProfile -File <path>` / `python <path>`) and is listed in the agent's briefing.
- A `**Mention:** @name` line in a pack's skill gates its tools: they're allowed only when the prompt mentions
  `@name` (e.g. `@drive` for uploads).
- Built-in packs: `documents` (convert, PDF extract/unlock/organize/summary), `git` (linked folders only: commits,
  squash/fixup/rebase, stacked branches, worktrees, force-with-lease never on main),
  `google-drive` (@drive), `jira` (@jira: pull issues to Markdown, deadlines to Priorities, transition/comment),
  `library` (project wikis), `learn` (study cards), `music`, `projects` (@projects: file things under a project).
- **Packs hub** (canvas): every pack with its skills and allowed tools; enable/disable (kept in
  `workspace/packs.json`; a disabled pack's skills and tools leave the briefing); install from a git URL or a local
  folder into `workspace/packs/` after a review of the tools it would allow; uninstall private packs; set up a
  pack's `config.json` settings (Jira's are checked live before saving).
- A private pack can ship its own program: the tool script builds and runs it (e.g. a Rust sidecar under
  `workspace/packs/<name>/sidecar/`) and talks back to Relie through the local API (`POST /api/tasks`, `GET /api/links`...),
  sending `RELIE_TOKEN` as the `x-relie-token` header.
  `workspace.example/packs/hello` is a minimal example.

## Server layout (onion: dependencies point inward)

| Layer | Path | What |
|---|---|---|
| api | `server/src/api/http/` | Router + thin handlers (`agents`, `packs`, `library`, `planning`, `integrations`, `settings`, `telegram_setup`). Only place that knows HTTP status codes |
| | `server/src/api/telegram.rs` | The bot chat: commands, files, voice notes, clock and study buttons |
| app | `server/src/app/` | Use cases: `sessions` (agent turns, projects), `packs` (briefing, hub, install), `library`, `links`, `files`, `tasks` (+ reminders), `launchpad`, `clock`, `study`, `voice`. `mod.rs` = `AppState`, `Error`, `emit` |
| infra | `server/src/infra/` | `db/` (SQLite, one file per area), `cli` (claude/agy), `packs` (scan, packs.json, install, pack settings), `whisper`, `pandoc`, `google_drive`, `telegram_bot`, `dpapi` |
| domain | `server/src/domain/` | Pure rules: `agents` (mentions, `p:` project tags, allowlist, prompt, CLI events), `packs`, `paths`, `cards` (format + SM-2), `clock`, `markdown` (agent answers → Telegram HTML), `shortcuts`, `tasks` |

## UI layout

| Path | What |
|---|---|
| `ui/components/canvas/` | React Flow canvas: Home in the center (project count, New project) and a node per project around it, one character showing its latest session (hover lists the sessions, click one to open it); floating top-right: Priorities (top task, hover for the rest); the brain button at the end of the task bar (hover for Launchpad, Packs, Library, Links, History, Learn, Settings) |
| `ui/components/drawer/` | Side panel shell, shared helpers, document trees; `panels/` = one file per hub |
| `ui/components/bars/` | Task bar (Omnibar: send, `/remind`, push-to-talk) and the work clock bar |
| `ui/components/study/`, `viewer/` | Study card; sandboxed file viewer |
| `ui/lib/` | Small pure logic + `*.check.ts` self-checks |

`ui/` uses Next 16: read `ui/AGENTS.md`, its APIs differ from older Next.

## Features

- **Agents.** Many at once, live progress over SSE, follow-up orders resume the CLI session, stop/close, History.
  **Compact** (button, or send `/compact`) has a claude agent summarize its own conversation to free context.
- **Handoff (`next/<name>.md`).** Every session filed under a project (or, without one, given a linked folder) gets
  that file on its first turn and rewrites it when done: last thing done, next steps, notes. A new conversation on
  the same project starts where the last one stopped.
- **Projects.** `p:Name` (or `project:Name`) anywhere in a task files the agent under that project: its own node
  around Home, a tag in History, and, if `library/Name/` exists, a pointer to its README in the briefing. Linked
  folders and library files/folders can be filed under a project too ("+ project" in Links / Library, or ask an agent
  with `@projects`): they show in the project's hover list, Links groups by project, and the project's agents get its linked
  folders (as if @mentioned) and a list of its library items. The folder button in the task bar picks a project.
- **Task bar completions.** `p:` completes projects, `@` linked folders, services and library files (`@link/` then
  files inside that folder), and `/` as the first word: `/remind`, Launchpad prompts and skills. Tab / Enter picks.
- **Access by mention.** `@<link>` grants a linked folder; `@drive`, `@gmail`, `@calendar`... grant a pack's tools or
  an MCP server (`claude mcp list`, re-checked every 10 min). File access stays inside the working folders.
- **Permissions per agent.** The Permissions button on an agent's panel lists what it was granted and lets you add or
  revoke folders (registered links or any existing folder by full path) and services, then resume it. Claude agents
  run in `acceptEdits` (only the allowlist from mentions and packs); `bypassPermissions` lifts every limit, including
  reading `workspace/secrets/`. It's set per agent or as the default in Settings → Agents; desks show a `bypass` tag.
- **Library.** Files under `workspace/library/`: drop files on a folder (or Add files, up to 200 MB each), new
  folders, open in Explorer, full-text search, a viewer, move/trash; each top-level folder is a project with an LLM
  wiki (README index + log + wiki/), updated on ingest.
- **Priorities + Launchpad.** Tasks with dates, times and reminders (`/remind tomorrow 9am ...`); one-click links
  and prompt shortcuts with `{blanks}`.
- **Work clock.** Clock in (UI bar or Telegram `/in [minutes] [note]`); every 50 min an active pause (7 min) with
  Start / +10 / Skip; "I'm back → study" runs a few cards and finishing them ends the pause.
- **Learn.** New subject, then drop files / Add files / Paste notes: each becomes the next unit in
  `library/Learn/<Subject>/sources/`; Ingest → `cards/<same name>.md` (an agent writes them with the study-cards
  skill); spaced repetition, subjects rotate, 3 new cards a session / 5 a day per subject.
- **Voice.** Hold Right Ctrl (or the mic): Whisper transcribes offline on the GPU.
- **Telegram.** Pair a bot (`/telegram/setup`); send files, texts or voice notes; replies continue the same agent.
  Answers arrive formatted (Telegram's HTML subset: bold, code, links, quotes; tables as monospace blocks).
- **Google Drive.** `@drive` uploads files of any size (your own OAuth client in `workspace/secrets/`).

## Rules for working on Relie

- Product code goes in Rust (server) + the UI. Keep diffs minimal.
- New capability for agents = a pack (skill + vetted tool), not a looser permission. Personal or specialized
  ones go in `workspace/packs/`, general ones in `packs/`.
- Respect the layers: rules in `domain/`, use cases in `app/`, I/O in `infra/`, HTTP/Telegram in `api/`.
- Files on disk are the source of truth; indexes (documents, cards) are rebuilt from them.
- Wiki updates happen on ingest (filing, the Index button), never as an automatic reindex every turn.
- Tests: `cargo test` in `server/`; UI checks via `node --experimental-strip-types ui/lib/*.check.ts`.
