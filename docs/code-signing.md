# Code signing for Windows

Goal: Relie's installer and `relie-desktop.exe` carry a trusted Authenticode signature, so Windows SmartScreen and antivirus engines stop flagging them as unknown or suspicious.

Plan: get a **free certificate from SignPath Foundation** (for open-source projects), sign in CI on every `v*` tag, then **seed SmartScreen reputation** through Microsoft's WDSI portal until downloads stop warning.

Related files:

- [`CODE_SIGNING_POLICY.md`](../CODE_SIGNING_POLICY.md): the public policy SignPath Foundation requires (roles, scope, privacy)
- [`it-review.md`](it-review.md): behavior, file and network manifest for IT and EDR reviewers
- [`SECURITY.md`](../SECURITY.md): how to report vulnerabilities and misused signatures
- [`.github/workflows/build.yml`](../.github/workflows/build.yml): builds, signs, verifies and publishes
- [`LICENSE`](../LICENSE): GPL-3.0-or-later, an OSI-approved license (a SignPath Foundation requirement)

## Why a signature alone is not enough

- **Unsigned** files get the "Windows protected your PC" SmartScreen screen and are much more likely to be quarantined by antivirus heuristics.
- **Signed (OV certificate)** files show a verified publisher, but SmartScreen still warns until the certificate and file build **reputation** (download volume over time, plus Microsoft analysis). SignPath Foundation certificates are OV.
- **EV certificates** no longer bypass SmartScreen reputation either (Microsoft changed this in 2024), so they are not worth the cost for us.

So the order is: sign every release, keep the same certificate, submit new releases to WDSI, and the warnings fade.

## 1. Go public (completed)

SignPath Foundation only signs open-source projects whose source and build are publicly verifiable. The repository is public at <https://github.com/jamp-scp28/relie>.

- [x] Audit history for secrets before flipping visibility: `gitleaks detect` (or `trufflehog git file://.`) over the full history. Rotate anything found; rewriting history is not enough once something was pushed.
- [x] Confirm no proprietary or non-GPL-compatible files are in the tree (fonts, icons, sample documents, vendored code). Check `plugins/`, `desktop/icons/` and `docs/screenshots/`.
- [x] Make sure `workspace.example` holds no personal data.
- [x] Make the repository public: **Settings → General → Danger Zone → Change visibility**.
- [x] Enable **Settings → Security → Private vulnerability reporting** so the link in [`SECURITY.md`](../SECURITY.md) works.
- [x] Turn on branch protection for `main` (require PRs, no force-push) and require 2FA for the account/organization.
- [x] Have at least one public release on the Releases page (`v0.3.52`–`v0.3.56`) and keep the project visibly maintained.
- [x] Link [`CODE_SIGNING_POLICY.md`](../CODE_SIGNING_POLICY.md) from the README (remove the "application is in progress / unsigned" note once signing is live).

## 2. SignPath Foundation onboarding

Requirements met (from the SignPath Foundation terms):

- [x] OSI-approved license with no proprietary parts: GPL-3.0-or-later ([`LICENSE`](../LICENSE)).
- [x] Public repository, actively maintained, already released.
- [x] Binaries built from source by a CI system SignPath can verify (GitHub Actions on `windows-latest`).
- [x] Only the project's own binaries are signed: see "What gets signed" in [`CODE_SIGNING_POLICY.md`](../CODE_SIGNING_POLICY.md).
- [x] A code signing policy page published in the repository or on the project website, including the attribution line *"Free code signing provided by SignPath.io, certificate by SignPath Foundation"*, team roles, and a privacy statement: done in [`CODE_SIGNING_POLICY.md`](../CODE_SIGNING_POLICY.md).
- [x] MFA on GitHub and SignPath for everyone listed under team roles (GitHub MFA confirmed 2026-12-01).
- [x] No malware, no potentially unwanted behavior (bundled offers, hidden network calls, unremovable components); the installer uninstalls cleanly.

Steps:

1. [x] Apply at <https://signpath.org/apply> with the public repository URL, the policy page URL and a short project description.
2. [ ] ~~Wait for approval.~~ **Declined 2026-12-01:** SignPath said the project is too new (no forks, stars or public adoption yet). Reapply once the repo has real usage. If approved, SignPath creates an organization and a project for Relie and issues the certificate (subject: SignPath Foundation, with Relie as the product).
3. [ ] In SignPath, connect the GitHub repository as a **trusted build system** (GitHub Actions connector) so only artifacts produced by this repo's workflow can be submitted.
4. [ ] Create two **artifact configurations**:
   - `exe`: a single PE file, `relie-desktop.exe`, Authenticode SHA-256 with RFC 3161 timestamp.
   - `installer`: a ZIP containing the NSIS `.exe` and the `.msi`, both Authenticode-signed.
5. [ ] Create a **signing policy** (for example `release-signing`) that requires manual approval by an Approver for every request.
6. [ ] Create a CI user in SignPath, generate its API token, and add the token to GitHub as the secret `SIGNPATH_API_TOKEN` (**Settings → Secrets and variables → Actions → Secrets**).
7. [ ] Add these repository **variables** (same page, Variables tab):

   | Variable | Value |
   |---|---|
   | `SIGNPATH_ORGANIZATION_ID` | Organization ID from SignPath |
   | `SIGNPATH_PROJECT_SLUG` | Project slug, e.g. `relie` |
   | `SIGNPATH_SIGNING_POLICY_SLUG` | e.g. `release-signing` |
   | `SIGNPATH_ARTIFACT_CONFIG_EXE` | Slug of the `exe` artifact configuration (optional) |
   | `SIGNPATH_ARTIFACT_CONFIG_INSTALLER` | Slug of the `installer` artifact configuration (optional) |

8. [x] Make sure `scripts/verify-signature.ps1` exists in the repo: the workflow refuses to publish a signed build without it.
9. [ ] Push a test tag (for example `v0.3.56-rc1`), approve both signing requests in SignPath, and confirm the run publishes signed files.
10. [ ] Verify locally on a clean machine:

    ```powershell
    Get-AuthenticodeSignature .\Relie_0.3.56_x64-setup.exe | Format-List Status, SignerCertificate, TimeStamperCertificate
    signtool verify /pa /v .\Relie_0.3.56_x64-setup.exe
    ```

    `Status` must be `Valid` and the timestamp must be present, so the signature stays valid after the certificate expires.

How the pipeline signs (already implemented in [`build.yml`](../.github/workflows/build.yml)):

1. Build `relie-desktop.exe` without bundling, upload it, sign it through SignPath, swap the signed file back in, verify it.
2. Bundle the NSIS and MSI installers around the signed exe, upload them, sign them through SignPath.
3. Verify every signed file, generate `SHA256SUMS.txt`, publish the GitHub Release.

Signing only runs on `v*` tags when `SIGNPATH_API_TOKEN` is set; other builds stay unsigned and are never published as releases.

## 3. SmartScreen reputation seeding (WDSI)

Do this for every release until SmartScreen stops warning on fresh downloads (usually a few releases, depending on download volume).

- [ ] Download the signed installer from the GitHub Release (not the CI artifact), so you submit exactly what users get.
- [ ] Confirm the signature is valid (step 2.10 above).
- [ ] Scan it with Microsoft Defender and on [VirusTotal](https://www.virustotal.com/). Note any engines that flag it.
- [ ] Submit at <https://www.microsoft.com/en-us/wdsi/filesubmission>:
  - sign in with a Microsoft account and choose **Software developer**
  - product: **Microsoft Defender SmartScreen** (submit again under **Microsoft Defender Antivirus** if Defender itself flags it)
  - detection: **Incorrectly detected as malware/malicious** (or "unknown publisher / SmartScreen warning")
  - upload the installer (and `relie-desktop.exe` if flagged separately), give the release URL, and explain it is a GPL-3.0 open-source desktop app signed via SignPath Foundation, with a link to [`CODE_SIGNING_POLICY.md`](../CODE_SIGNING_POLICY.md)
- [ ] Record the submission ID and outcome in the release notes or an issue.
- [ ] For other antivirus engines that flag the file on VirusTotal, use that vendor's false-positive form (Avast/AVG, Bitdefender, Kaspersky, ESET, Norton all have one).
- [ ] After Microsoft responds (typically within a few days), recheck: download on a clean Windows VM with SmartScreen on, run the installer, and note whether the warning still appears.

Habits that help reputation build:

- Keep signing with the **same certificate**. Reputation is tied to it; renewals from SignPath Foundation keep the same identity.
- Always timestamp signatures.
- Keep file names, product name and publisher stable across releases.
- Do not ship unsigned builds through the Releases page.
- Avoid behavior that antivirus heuristics dislike: no self-modifying executables, no packers (UPX), no hidden downloads of executables, and no hidden inline PowerShell reflection scripts. Runtime downloads (speech models, ONNX Runtime) happen only when the user enables those features; keep it that way.

## 4. EDR / Antivirus false-positive hardening

In addition to code signing, Relie applies standard Windows binary & runtime hygiene to minimize Static AI and Behavioral AI false positives (e.g., SentinelOne, Microsoft Defender):

- **Complete PE metadata & manifest:** `relie-desktop.exe` embeds full Windows version resources (`CompanyName`, `ProductName`, `FileDescription`, `LegalCopyright`, `OriginalFilename`, `InternalName`, `FileVersion`, `ProductVersion`) and an explicit application manifest (`desktop/app.manifest`) with `requestedExecutionLevel level="asInvoker"`, Windows 10/11 `<compatibility>`, and `<longPathAware>`.
- **Clean release binaries:** `[profile.release]` strips debug info (`strip = "debuginfo"`) so local developer paths and raw debug sections aren't shipped in release executables.
- **Per-machine install location:** Both the recommended `.msi` installer (`msiexec.exe`) and the NSIS `.exe` installer (`installMode: "perMachine"`) install to admin-protected `C:\Program Files\Relie` rather than user-writable `%LOCALAPPDATA%`.
- **Native Windows APIs instead of inline PowerShell:** Windows TTS (`server/src/infra/voice.rs`) calls WinRT `Windows.Media.SpeechSynthesis.SpeechSynthesizer` directly in-process in Rust (no hidden `powershell.exe` + `Add-Type` / reflection child process, no temp WAV files).
- **Managed endpoints (e.g., SentinelOne):** Before signing is live, allowlist by release **SHA-256 hash** (from `SHA256SUMS.txt`). Once signed, switch to a **Certificate / Signer** exclusion and submit the signed release to Microsoft WDSI and SentinelOne Labs (`report@sentinelone.com`) with the SHA-256, VirusTotal link, and GitHub Release URL.

## Done when

- `Get-AuthenticodeSignature` reports `Valid` with a timestamp for the published installer and `relie-desktop.exe`.
- A fresh download of the latest release installs on a clean Windows 11 machine without a SmartScreen "unknown publisher" warning and without a Defender detection.
- The README Install section no longer tells users to click **More info → Run anyway**.
