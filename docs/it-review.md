# Relie for IT and security review

This page is for IT, security and compliance teams who are deciding whether to allow Relie on managed Windows machines. It lists what Relie installs, which processes it starts, what it reads and writes, and every network destination. Related documents:

- [`CODE_SIGNING_POLICY.md`](../CODE_SIGNING_POLICY.md): what gets signed, who approves signatures, and the privacy policy
- [`SECURITY.md`](../SECURITY.md): how to report vulnerabilities, and which versions get fixes
- [`LICENSE`](../LICENSE): GPL-3.0-or-later. The full source is public and every release is built by [GitHub Actions](../.github/workflows/build.yml)

## What Relie is

Relie is a desktop app for Windows 10 and 11 (x64) that runs AI coding agents (Claude Code, Antigravity) on the user's own computer, with the user's own accounts. It's one native Rust executable, `relie-desktop.exe`. It has no Electron and no web UI, and it runs no background service.

## Installation

| Item | Detail |
|---|---|
| Installers | `Relie_<version>_x64_en-US.msi` (recommended for Intune or SCCM) and `Relie_<version>_x64-setup.exe` (NSIS). Both install per-machine |
| Install location | `C:\Program Files\Relie` (the exe, `plugins\` and `workspace.example\`) |
| Elevation | Installing needs admin rights. The app itself runs as the signed-in user (`asInvoker`) and never asks for elevation |
| Registry written by installer | `HKLM\...\Uninstall\Relie` (uninstall entry) and `HKLM`/`HKCU\SOFTWARE\Jorge Molano\Relie` (install path) |
| Uninstall | Both installers register a standard uninstaller in **Settings → Apps** |
| Prerequisite | Microsoft Edge WebView2 Runtime (the Microsoft-signed bootstrapper installs it if it's missing) |
| Signing | Releases are signed through SignPath Foundation once the project's application is approved. Until then, check each download against the release's `SHA256SUMS.txt` |

## What it changes on the machine

- **Autostart: off by default.** If the user ticks **Start with Windows** in the tray menu, Relie adds a value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. Unticking it removes the value.
- **No** services, scheduled tasks, drivers, firewall rules, Defender exclusions or policy changes.
- **Two global hotkeys**, registered through the standard Windows hotkey API: `Ctrl+Alt+S` (push-to-talk) and `Ctrl+Alt+K` (command bar).

## Files and folders

| Path | Contents |
|---|---|
| `%USERPROFILE%\Relie` (default, the user can move it) | The workspace: SQLite database `relie.db`, the user's documents and library, and downloaded speech models (`models\`) |
| `<workspace>\secrets\api.json` | The local API key and the integration credentials the user enters. Encrypted with Windows DPAPI and restricted by ACL to the current user |
| `%APPDATA%\Relie\config.json` | Points to the workspace folder |
| `%LOCALAPPDATA%\Relie\` | Log files |

Workspaces made by older versions in `Documents\Relie` keep working. New ones avoid `Documents` because Controlled Folder Access and OneDrive often cover it on managed machines.

## Processes it starts

Every child process runs as the signed-in user, with no elevation, and is killed when its parent task ends.

| Process | When | Why |
|---|---|---|
| `claude` / `claude-agent-acp`, `agy` | The user starts an agent session | The agent CLIs the user installed and signed in to. Agents run shell commands (Git Bash or PowerShell) as part of their work. See "Agent guardrails" below |
| `git` | Status, diff, worktree and commit actions | Version control on folders the user linked |
| `powershell -NoProfile -File <plugin>.ps1` | An agent or the user calls a plugin tool | Plugins are PowerShell or Python scripts in `C:\Program Files\Relie\plugins`. They run without a console window (`CREATE_NO_WINDOW`). Relie never passes `-ExecutionPolicy Bypass`, `-EncodedCommand` or `-WindowStyle Hidden` |
| `python` | Plugin tools written in Python (for example PDF tools) | Only if the user has Python installed |
| `cmd /C`, `sh` | Health checks the user defines in **Settings → System Checks** | Runs only the command the user typed |
| `opengrep` | Optional security scan before a merge | Only if installed |
| `pandoc`, `typst`, `ffmpeg` | Document and media conversion | Only if installed |
| `explorer.exe` | "Open folder" actions | |

Relie itself never installs software, never runs `winget`, `choco`, `msiexec` or `npm -g`, and never downloads a script and pipes it into a shell.

### Agent guardrails

Agents can run commands, which is the point of the product. Relie keeps them in check this way:

- Agents run in accept-edits mode, so every shell command goes through Relie first, even when the user picks the most permissive mode.
- These commands are always **held for the user's approval**: software installs or uninstalls, changes to security, firewall, Defender or execution-policy settings, persistence (scheduled tasks, services, Run keys), download-and-run commands, hidden or encoded PowerShell, and elevation.
- Agents are told not to create git worktrees, clones or build outputs inside the workspace, or in `Documents`, `Desktop` or OneDrive.
- File tools reject `..` and resolve symlinks and junctions, so agents can't reach files outside the library and the folders the user linked.

## Network

Relie has **no telemetry, analytics, crash reporting or update checks**. Its HTTP server listens on `127.0.0.1` only (port 7777, or a free port if 7777 is taken) and needs a token that changes on every start.

Outbound connections happen only for features the user turns on:

| Destination | Used for | When |
|---|---|---|
| Agent CLI providers (for example `api.anthropic.com`) | AI agents | The CLIs connect under the user's own account. Relie doesn't proxy them |
| `api.anthropic.com`, `generativelanguage.googleapis.com`, `api.openai.com`, `api.groq.com` | Voice assistant, speech-to-text, summaries | Only with an API key the user enters |
| `texttospeech.googleapis.com`, `www.googleapis.com`, `oauth2.googleapis.com`, `accounts.google.com` | Google Text-to-Speech, Drive, Calendar | Only after the user signs in to Google |
| `mcp.atlassian.com` and other MCP servers | Jira, Confluence and other integrations | Only servers the user adds |
| `huggingface.co` | Local speech-to-text model (Parakeet) | Download the user starts |
| `github.com` (`thewh1teagle/kokoro-onnx` releases) | Local text-to-speech model (Kokoro) | Download the user starts |
| `www.nuget.org` | ONNX Runtime (`Microsoft.ML.OnnxRuntime.DirectML`). The DLL is Microsoft-signed and pinned by SHA-256 | Download the user starts |
| `itunes.apple.com` | Song metadata for the music plugin | When the music plugin is used |

## Features that look sensitive

These features can look like spyware to an EDR. Here is what each one does and doesn't do:

- **Screen context.** Point & Ask, or an agent's `screen_context` tool, reads the foreground window's title, process name and visible text through Windows UI Automation, once per request. It takes **no screenshots** and doesn't watch the screen in the background. It skips password managers (1Password, Bitwarden, KeePass, LastPass, Dashlane, Proton Pass) and private or incognito browser windows.
- **Microphone.** It records only while push-to-talk is held or voice mode is on. Audio is transcribed on the machine, or sent to the speech-to-text provider the user chose.
- **Keyboard and mouse state.** While the on-screen guide overlay is visible, Relie checks two keys, **Esc** and the **left mouse button**, so it can close or advance the guide. It doesn't record keystrokes. Apart from that, it uses only the two global hotkeys listed above.
- **Audio ducking.** While Relie speaks, it lowers other apps' volume through the Windows audio session API, then puts it back.
- **Runtime DLL.** `onnxruntime.dll` is downloaded into `<workspace>\models\` only when the user turns on local voice. The DLL is Microsoft-signed and its hash is pinned.

## Suggested EDR policy (SentinelOne, Defender for Endpoint)

- **Allowlist by signer, not by path.** Once releases are signed, trust the Relie publisher certificate (issued through SignPath Foundation). Until then, allowlist by the SHA-256 hashes in each release's `SHA256SUMS.txt`.
- **Don't add a blanket path or folder exclusion.** Agents run real shell commands, and those should stay visible to the EDR.
- For a pilot, put the `relie-desktop.exe` process tree in monitor-only or detect-only mode, review the alerts, then tighten the policy.
- PowerShell plugins need an execution policy that allows local scripts (`RemoteSigned`, the Windows default for clients). Under `AllSigned` or Constrained Language Mode, plugin tools fail, but the rest of the app keeps working.

## Reporting

Report security issues privately as described in [`SECURITY.md`](../SECURITY.md). If a file signed with Relie's certificate didn't come from the [Releases page](https://github.com/jamp-scp28/relie/releases), report that as a vulnerability too.
