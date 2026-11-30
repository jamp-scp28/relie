# Release plan: from "run it from source" to a public Windows app

Status: steps 0–3 done (2026-10-15); step 4 in progress (server side done, desktop shell next). Audience: public users on Windows. Each step ships on its own and is useful
before the next one starts.

## Where we are

Relie runs from source: `start.ps1` builds the Rust server and starts the Next dev server; the workspace sits next
to the code; setup means dropping files into `workspace/secrets/`, and new capabilities mean copying folders into
`workspace/packs/`. Fine for one developer, unusable for anyone else.

What a public user needs, and doesn't have yet:

| Need | Today |
|---|---|
| Install and update like any app | build from source |
| Add documents and study material, make folders | Explorer, by hand |
| Connect Telegram, Google Drive, check the claude CLI | edit files, read the README |
| Add a capability (a pack) without forking | copy folders by hand, no overview |
| Trust that a local web API can't be abused | no auth on 127.0.0.1:7777 |

## Target architecture

```
 Relie.exe (Tauri shell: window, tray, autostart, single instance, updater)
   └─ runs the Relie server in-process (the same axum app as today)
        127.0.0.1:<port>
          /        the UI (Next static export, embedded in the binary)
          /api/*   the API (today's routes, moved under /api)
          ↑ the window loads this; pack tools and sidecars call /api with the launch token
   └─ agents: claude -p / agy (the user's own CLI and account), cwd = the workspace

 %USERPROFILE%\Documents\Relie   (the workspace; chosen on first run, movable in Settings)
   library/  packs/  downloads/  output/  trash/  secrets/  relie.db  settings.json
```

Decisions:

- **The server serves the UI itself.** A Next static export can't use rewrites (Next 16 docs, "Static Exports →
  Unsupported Features"), so `/api/*` must be same-origin. Serving the exported files from axum makes the UI and API
  one origin: no CORS, no proxy, and the browser still works (`http://127.0.0.1:<port>`) without Tauri. The UI's
  `fetch('/api/...')` calls stay as they are.
- **Tauri is a thin shell.** All logic stays in the server crate; the Tauri crate depends on it and calls
  `relie_server::run(config)` on a background runtime. No Tauri commands for app logic, so the browser and the
  desktop app behave the same.
- **Keep a local port.** Pack tools (PowerShell/Python) and sidecar programs talk to Relie over HTTP; that's the
  pack API and it has to stay. Port: 7777 by default, next free one if taken, written to `workspace/.relie-port`
  for tools.
- **Workspace outside the install folder.** Installs and updates never touch user data. Default
  `Documents\Relie`; `settings.json` in the workspace, plus a tiny pointer file in `%APPDATA%\Relie` that says where
  the workspace is.

## Step 1: files and folders from the app

Goal: a user never needs Explorer to feed Relie.

Server (`app/library.rs`, `app/study.rs`, `api/http/library.rs`):
- `POST /api/library/upload?dir=<rel>`: multipart, many files; names via `domain::paths::safe_name`; rescan + event.
- `POST /api/library/folder {path}`: create a folder (inside library/, checked by `inside`).
- `POST /api/learn/subject {name}`: create `library/Learn/<Subject>/{sources,cards}` with a README stub.
- `POST /api/learn/{subject}/upload`: files land in `sources/`; the Learn hub then offers Ingest.
- `POST /api/open {path}`: open a library path in Explorer (paths checked; folders only, or files via the default
  app), the escape hatch for power users.

UI:
- Drag & drop onto the Library tree (into the folder under the cursor) and onto a Learn subject.
- "New folder", "New subject" buttons; "Open in Explorer" on folders.
- Upload progress + errors in the drawer; the existing rescan event refreshes the views.
- Paste text as a source ("Paste notes" → `sources/NN-<title>.md`), the fastest way to add study material.

Done when: a new user can create a subject, drop a PDF on it, press Ingest and study, without leaving the app.

## Step 2: setup and settings

Goal: first run walks the user through everything; nothing is configured by editing files.

**First-run wizard** (shown while `settings.json` is missing):
1. Workspace location (default `Documents\Relie`); copies `workspace.example` there.
2. Agent engine: detect `claude` (and `agy`); if missing, link to install instructions and a "Check again" button.
   Run a 1-line test prompt to confirm the CLI is logged in.
3. Optional tools, each with status + install link: pandoc, typst, Python + pymupdf (documents pack), ffmpeg
   (Telegram voice notes).
4. Optional connections (skippable, also in Settings later): Telegram, Google Drive.

**Settings screen** (`GET/PATCH /api/settings`, stored in `workspace/settings.json`, non-secret only):
- Workspace location (move = copy + switch, never delete the old one).
- Work clock: work/pause minutes, snooze, grace; Learn: new cards per day/session, cards per session.
  (Today these are constants in `domain/clock.rs` and `app/study.rs`; they become settings with the same defaults.)
- Default engine, agent timeout, voice on/off and language.
- Connections: Telegram (token form already exists at `/telegram/setup`; move it into the UI), Google Drive
  (pick the OAuth client JSON, sign in/out), MCP servers seen.

**Secrets** stay in `workspace/secrets/`, DPAPI-encrypted (Windows only, as decided). The UI only ever sends a secret
to the server once and never reads it back; status endpoints say "configured / signed in", not the value.

Google Drive caveat: today each user brings their own Google OAuth client. For a public app that's a hard setup
step. Options: keep "bring your own client" with a guided page (free, painful), or register a Relie OAuth client
and go through Google's verification for the Drive scope (smoother, needs a privacy policy and review). Decide
before marketing Drive as a feature; until then it's an advanced, optional pack.

## Step 3: packs hub

Goal: users add and manage capabilities without forking. Packs are already data (folders), so this is mostly UI and
an installer.

- **Packs hub** on the canvas: every pack with its source (built-in / installed / local), skills, tools, the
  @mention that gates it, enabled on/off.
- **Install** from a folder, a `.zip`, or a git URL (cloned with `git` into `workspace/packs/<name>`).
  Record where it came from in `workspace/packs.json` (`{name: {source, ref, installedAt, enabled}}`) so
  "Update" can pull again. Built-in packs ship inside the app and update with it.
- **Disable** = an entry in `packs.json`; the scanner skips disabled packs (no file moves).
- **Before installing, show what the pack can do**: its tools (exact commands), its gate, any executables. A pack
  runs code on the user's PC with the user's rights; the dialog says so plainly.
- **Packs with programs** ship them prebuilt (`tools/<name>.exe` + the `.ps1` that calls it). `cargo run` in a tool
  (what a local private sidecar does today) is for the author's own machine only.
- **Pack API** for sidecars, documented and versioned: `GET /links`, `POST /tasks` (with `source`),
  `POST /library/upload`, events, at `127.0.0.1:<port>/api/...`.
  Calls carry the launch token (see Security).
- Later: a pack index (a GitHub repo with a JSON list) for discovery. Not needed for the first release.

Optional per-pack metadata, only if needed (still no required manifest): `pack.md` with a description and
version shown in the hub. Packs without it work exactly as today.

Shipped 2026-10-15: the hub (Packs tab + All Skills tab), enable/disable in `packs.json`, install from a git URL or
a folder after a review of the tools it would allow, uninstall, and `config.json` (fields the hub asks for, saved
to `workspace/secrets/packs/`; the `jira` pack is the first user). Not yet: `.zip` install, "Update" (pull again),
listing executables in the review, a pack index. Pack settings are plain JSON on disk, not DPAPI like Relie's own
tokens, because the pack's PowerShell tools have to read them.

## Step 4: the Tauri release

> 2026-11: the Next.js UI (`ui/`) was retired in favor of the native GPUI windows in `desktop/island-gpui/`.
> The server no longer serves a web UI (`RELIE_UI`, `ui/out` and the WebView2 windows are gone); the notes below
> are kept as history.

Repo shape:
```
server/      library crate (relie_server::run) + a tiny bin for dev; unchanged layers inside
desktop/     Tauri v2 app: window, tray, autostart, single-instance, updater; depends on server/
ui/          Next, built with output: 'export' into ui/out, embedded into the server binary
packs/       built-in packs, bundled as resources
```

Work:
- UI: `output: 'export'` and drop the rewrites; check `cacheComponents` / `partialPrefetching` against the static
  export rules; routes move under `/api` in the server.
- Server: become a library (`run(config) -> handle`), serve embedded UI files (e.g. `rust-embed`), keep the dev
  binary for `start.ps1`.
- Voice: build variants. Default installer without CUDA (CPU Whisper or voice off); optional "GPU voice" variant.
  The model (~550 MB) is downloaded on demand from Settings, never bundled.
- Installer: Tauri's NSIS bundle (per-user install, no admin). Code signing: without a certificate, SmartScreen
  warns on every download; budget for an OV/EV certificate or Azure Trusted Signing before going public.
- Updates: Tauri updater plugin + GitHub Releases, signed with an updater key (kept out of the repo).
- CI: GitHub Actions on a Windows runner: `cargo test`, UI checks, `next build`, `tauri build`, upload release.

Done (2026-10-15):
- Server is a library: `relie_server::start() -> (port, server future)`; `main.rs` is the dev binary. Port: RELIE_PORT
  (must be free), else 7777, else any free port; written to `secrets/api.json` (pack tools get `RELIE_PORT`).
- API under `/api`; the Google callback and the Telegram setup page stay at the root (registered OAuth redirect).
- The server serves the static UI (`ui/out`, or `RELIE_UI`) at `/` with tower-http's ServeDir, not embedded: the
  installer ships the folder as a resource, and `cargo build` doesn't depend on a UI build.
- UI: `output: 'export'` for builds, `/api` rewrite only in `next dev`; `cacheComponents` / `partialPrefetching`
  dropped (server rendering features, "PPR cannot be enabled in export mode"); `ui/proxy.ts` removed.
- Token for browsers: `GET /api/auth?t=<token>` sets an HttpOnly, SameSite=Strict cookie named per port and
  redirects to `/`. The desktop window and `start.ps1` open that link.
- Source-tree paths stay as dev defaults; the shell sets `RELIE_PACKS`, `RELIE_TEMPLATE`, `RELIE_UI`,
  `RELIE_WHISPER_MODEL` to its resource / app-data folders.

- Whisper: `gpu` Cargo feature (CUDA); default build is CPU. `start.ps1` uses `--features gpu`.
- Cargo workspace at the repo root (`server`, `desktop`): one lockfile, one `target/`, `.cargo/config.toml` at root.
- `desktop/`: Tauri v2 shell, window on the auth link (own-origin popups stay in the app, other links go to the
  default browser), tray (Open / Start with Windows / Quit), single instance, close = hide. Resources: packs,
  workspace.example, ui/out. NSIS per-user installer, ~5 MB.
- CI: `.github/workflows/build.yml` (UI checks + export, server tests, installer artifact; release on `v*` tags).

Left:
- Updater: generate the key (`npx @tauri-apps/cli@2 signer generate`), pubkey + GitHub Releases endpoint in
  `tauri.conf.json`, private key as a CI secret, `createUpdaterArtifacts`, plugin + a check on start.
- Code signing certificate (or Azure Trusted Signing) before going public.
- Whisper model download from Settings (the app expects it in `%APPDATA%\dev.relie.desktop\models`).
- Quit doesn't stop running agents' CLI processes yet.

## Security (needed before anything is public)

The API listens on 127.0.0.1 with no authentication. Any local program can call it, and a web page could try
through DNS rebinding. It can start agents and move files, so:

- **Launch token**: random per start; the UI gets it from the page the server serves, tools read it from
  `workspace/.relie-port`; every `/api` call needs it (header). Telegram and the OAuth callback are exempt by design
  (the callback already checks `state`).
- **Host/Origin check**: refuse requests whose `Host` isn't `127.0.0.1:<port>` / `localhost:<port>`.
- Keep what's there: path checks (`domain::paths`), agents' allowlists, DPAPI secrets, sandboxed file viewer.

## Order and milestones

| # | Milestone | Ships | Done when |
|---|---|---|---|
| 0 | Security baseline ✅ | launch token + Host/Origin check (`api/http/guard.rs`) | API refuses calls without the token; tools still work |
| 1 | Files in the app ✅ | upload, folders, subjects, paste notes, open in Explorer | study flow works without Explorer |
| 2 | Setup & settings ✅ | wizard, settings.json, connections in the UI | fresh machine → working Relie with no file editing |
| 3 | Packs hub ✅ | list, install (folder/git), enable/disable, trust dialog, pack settings | a third-party pack installs from a git URL |
| 4 | Desktop app | Tauri shell, embedded UI, installer, updater, CI | a signed installer from GitHub Releases updates itself |

0 comes first because steps 1–3 add endpoints that write files; they should be born behind the token.

## Decisions (2026-10-15)

- **Agents: the user's own `claude` CLI only** (no direct API key support for now). Setup checks it's installed and
  logged in.
- **Google Drive and Telegram are optional packs**, set up by the user (own Google OAuth client, own Telegram bot).
  Nothing in the core depends on them.
- **License:** GPL-3.0-or-later ([`LICENSE`](../LICENSE)); public repository. This replaces the earlier
  "none for now; private repository, all rights reserved" note (MIT dropped 2026-11-25). An OSI-approved license and a
  public repo are SignPath Foundation requirements for free code signing; see [`code-signing.md`](code-signing.md)
  and [`CODE_SIGNING_POLICY.md`](../CODE_SIGNING_POLICY.md).
- Still open: telemetry/crash reports (if ever, opt-in only).
