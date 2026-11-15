# Relie Automation Scripts

Scripts for building, testing, committing, versioning, and releasing Relie.

## `build-release.ps1` (or `release.ps1`)

Automates both everyday development workflows and full release distributions.

### Path 1: Commit & Build (Local / Dev)
Stages modified changes, commits with your message, and builds the UI and desktop NSIS installer:
```powershell
.\scripts\build-release.ps1 -CommitAndBuild -Message "feat: enhance cockpit radar animations"
```

### Path 2: Full Release Pipeline
Bumps the semantic version across all crates and Tauri configs, commits the bump, compiles UI + desktop installer, pushes git tags, and creates a GitHub release with the installer attached:
```powershell
# Bump patch version (e.g. 0.3.20 -> 0.3.21)
.\scripts\build-release.ps1 -Release -Bump patch -Message "cockpit radar UX improvements"

# Bump minor version (e.g. 0.3.20 -> 0.4.0)
.\scripts\build-release.ps1 -Release -Bump minor -Message "major radar overhaul"

# Explicit version
.\scripts\build-release.ps1 -Release -Bump 0.3.21 -Message "critical bugfixes"
```

---

### Granular Flags & Custom Workflows

You can also run any combination of individual flags:

| Flag | Alias | Description |
|---|---|---|
| `-Build` | `-b` | Builds UI (`ui/npm run build`) and NSIS installer (`desktop/tauri build`). |
| `-Commit` | `-c` | Creates git commit. Use with `-Message "..."`. |
| `-Bump <val>` | `-v`, `-Version` | Bumps version (`patch`, `minor`, `major`, or `x.y.z`). Updates `desktop/tauri.conf.json`, `server/Cargo.toml`, `desktop/Cargo.toml`, `Cargo.lock`, and `ui/package.json`. |
| `-Publish` | `-p` | Tags git commit, pushes tag, and publishes GitHub Release with installer via `gh`. |
| `-Message <msg>` | `-m` | Commit message. |
| `-Files <list>` | | Specific files to stage instead of default tracked modifications. |
| `-All` | | Stage all files (`git add -A`). |
| `-SkipTests` | | Skip `cargo test -p relie-server --lib` during build. |
| `-Push` | | Push git commits to origin. |
| `-DryRun` | | Simulates the steps and prints actions without making changes. |

### Examples

```powershell
# Dry run release preview:
.\scripts\build-release.ps1 -Release -Bump patch -Message "test run" -DryRun

# Build only without committing or bumping:
.\scripts\build-release.ps1 -Build

# Commit specific files:
.\scripts\build-release.ps1 -Commit -Files "server/src/app/dedup.rs" -Message "fix: dedup bug"

# Publish existing build to GitHub:
.\scripts\build-release.ps1 -Publish
```
