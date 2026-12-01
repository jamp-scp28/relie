# Code signing policy

> **Status: not active.** Relie's releases are not code-signed yet. Our SignPath Foundation application was declined on 2026-12-01 because the project is still new; we plan to reapply once it has an established public history. Until then, verify downloads with the release's `SHA256SUMS.txt`. This page describes the policy that will apply once signing is live.

This page describes how Relie's Windows release binaries are signed, who can approve a signature, and what the signed software does on your machine. How we set this up is in [docs/code-signing.md](docs/code-signing.md).

## What gets signed

Only binaries built from this repository's source code by its own CI pipeline ([`.github/workflows/build.yml`](.github/workflows/build.yml)) are signed:

| File | Description |
|---|---|
| `relie-desktop.exe` | The Relie desktop application (Tauri, built from `desktop/` and `server/`) |
| `Relie_<version>_x64-setup.exe` | NSIS per-machine installer (`C:\Program Files\Relie`) that wraps the signed `relie-desktop.exe` |
| `Relie_<version>_x64_en-US.msi` | MSI installer that wraps the signed `relie-desktop.exe` |

Rules:

- **Own binaries only.** We never sign third-party or upstream binaries with the SignPath Foundation certificate. Third-party components that ship already signed by their vendor (for example Microsoft's WebView2 bootstrapper) keep their vendor signature. Components Relie downloads at runtime at the user's request (the ONNX Runtime DLL, speech models) are not part of the signed release and are not re-signed by us.
- **CI builds only.** Every signed file comes from a GitHub Actions run on a `v*` release tag in this public repository. Nothing built on a developer machine is submitted for signing.
- **Verified before publishing.** The pipeline checks the Authenticode signature of every signed file and refuses to publish the release if any check fails.
- **Consistent metadata.** Product name (`Relie`), version and file description in the signed files match the release tag and [`desktop/tauri.conf.json`](desktop/tauri.conf.json).

## Team roles

| Role | Members | Responsibility |
|---|---|---|
| Committers and reviewers | [@jamp-scp28](https://github.com/jamp-scp28) | Write and review every change merged into `main` |
| Approvers | [@jamp-scp28](https://github.com/jamp-scp28) | Approve each signing request in SignPath before the certificate is used |

All members use multi-factor authentication (MFA) on both GitHub and SignPath. MFA on the GitHub account was confirmed on 2026-12-01; MFA on SignPath is required for every account we add there. Contributions from people outside this list are reviewed by a committer before they are merged; outside contributors cannot trigger a signing request.

## Privacy policy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.

Relie has **no telemetry, analytics, crash reporting or automatic update checks**. Its server listens on loopback (`127.0.0.1`) only. The program connects to the network only for features you turn on or actions you take:

- **Agent CLIs** you install and sign in to yourself (Claude Code, Antigravity), which talk to their own providers under your account.
- **Integrations you configure**: Google APIs (Drive, Calendar, Text-to-Speech, Gemini), Anthropic, OpenAI or Groq APIs, and MCP servers you connect (for example Atlassian), each only with credentials you enter.
- **Voice, when you use it**: microphone audio is captured only while you hold push-to-talk or have voice turned on. It is transcribed on your machine by the local model, or sent to the speech-to-text provider you chose (OpenAI or Groq) if you picked a cloud provider.
- **Screen context, when you use it**: when you open Point & Ask from the island, or an agent you started calls the `screen_context` tool, Relie reads the foreground window's title, process name and visible text through Windows UI Automation and sends it to the AI provider you chose as part of that request. It takes no screenshots and doesn't watch the screen in the background. A built-in denylist skips password managers and private/incognito browser windows.
- **Downloads you start**: speech-to-text models (Parakeet) from Hugging Face, text-to-speech models (Kokoro) from the `thewh1teagle/kokoro-onnx` GitHub releases, and the ONNX Runtime package from NuGet (SHA-256 pinned). Relie fetches them only when you turn on local voice features.
- **Bundled plugins you call**: for example the music plugin looks up song metadata on the iTunes Search API (`itunes.apple.com`).
- **Links you open**, such as GitHub release pages.

Your workspace, database, documents and secrets stay on your machine; secrets are encrypted with Windows DPAPI. See the "Private by design" section of the [README](README.md#private-by-design).

## License

Relie is free software licensed under the [GNU General Public License v3.0 or later](LICENSE) (`GPL-3.0-or-later`). The repository contains no proprietary components.

## Reporting a problem

To report a security vulnerability, or a signed binary that you believe was misused or not built from this repository, follow [SECURITY.md](SECURITY.md).
