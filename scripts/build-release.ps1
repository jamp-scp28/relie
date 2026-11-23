<#
.SYNOPSIS
    Build and release automation script for Relie.

.DESCRIPTION
    Supports two main paths:
      Path 1: Commit and Build (Local / Dev)
      Path 2: Version Update, Commit, Build, and GitHub Publish (Full Release)

    Also supports granular flags to run individual steps or custom combinations.

.PARAMETER CommitAndBuild
    Path 1 Shortcut: Stages changes, commits, builds the UI and desktop NSIS installer.

.PARAMETER Release
    Path 2 Shortcut: Bumps version, commits, builds UI and desktop, tags and publishes release via gh.

.PARAMETER Commit
    Stages files and creates a git commit. Alias: -c.

.PARAMETER Build
    Builds the UI (npm run build) and Desktop installer (tauri build). Alias: -b.

.PARAMETER Bump
    Updates the application version across server/Cargo.toml, desktop/Cargo.toml, and desktop/tauri.conf.json.
    Accepted values: 'patch', 'minor', 'major', or an explicit semver string like '0.3.21'. Alias: -v, -Version.

.PARAMETER Publish
    Pushes git tags and creates/uploads the GitHub release via `gh`. Alias: -p.

.PARAMETER Message
    Commit message to use when -Commit, -CommitAndBuild, or -Release is specified. Alias: -m.

.PARAMETER Files
    Specific files or paths to stage for git commit. Defaults to tracked modified files or already-staged changes.

.PARAMETER All
    Stages all working tree changes (git add -A) before committing.

.PARAMETER SkipTests
    Skips running server cargo tests before the Tauri installer build.

.PARAMETER Push
    Pushes commits to origin/main. Automatically enabled for Path 2 (-Release).

.PARAMETER DryRun
    Displays actions that would be executed without making actual changes.

.EXAMPLE
    # Path 1: Commit and Build
    .\scripts\build-release.ps1 -CommitAndBuild -Message "refactor cockpit radar"

.EXAMPLE
    # Path 2: Version bump (patch), Commit, Build, and Publish to GitHub
    .\scripts\build-release.ps1 -Release -Bump patch -Message "cockpit radar UX improvements"

.EXAMPLE
    # Just build the application (UI + desktop installer)
    .\scripts\build-release.ps1 -Build

.EXAMPLE
    # Just bump the version to 0.3.21
    .\scripts\build-release.ps1 -Bump 0.3.21
#>

[CmdletBinding(DefaultParameterSetName = 'Custom')]
param(
    # --- Path 1: Commit & Build ---
    [Parameter(ParameterSetName = 'Path1')]
    [switch]$CommitAndBuild,

    # --- Path 2: Version Update, Commit, Build & GH Publish ---
    [Parameter(ParameterSetName = 'Path2')]
    [switch]$Release,

    # --- Granular Action Flags ---
    [Parameter(ParameterSetName = 'Custom')]
    [Alias('c')]
    [switch]$Commit,

    [Parameter(ParameterSetName = 'Custom')]
    [Alias('b')]
    [switch]$Build,

    [Parameter(ParameterSetName = 'Custom')]
    [Parameter(ParameterSetName = 'Path2')]
    [Alias('v', 'Version')]
    [string]$Bump,

    [Parameter(ParameterSetName = 'Custom')]
    [Alias('p')]
    [switch]$Publish,

    # --- Supporting Options ---
    [Alias('m')]
    [string]$Message,

    [string[]]$Files,

    [switch]$All,

    [switch]$SkipTests,

    [switch]$Push,

    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

# Determine repo root (parent of scripts/)
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RepoRoot

# Helper: print styled messages
function Write-Step {
    param([string]$Title)
    Write-Host "`n========================================================" -ForegroundColor Cyan
    Write-Host "  $Title" -ForegroundColor Cyan
    Write-Host "========================================================`n" -ForegroundColor Cyan
}

function Write-Success {
    param([string]$Msg)
    Write-Host "[OK] $Msg" -ForegroundColor Green
}

function Write-Info {
    param([string]$Msg)
    Write-Host "[INFO] $Msg" -ForegroundColor DarkCyan
}

function Write-Warn {
    param([string]$Msg)
    Write-Host "[WARN] $Msg" -ForegroundColor Yellow
}

function Write-Err {
    param([string]$Msg)
    Write-Host "[ERROR] $Msg" -ForegroundColor Red
}

# Run a native probe without letting stderr trigger $ErrorActionPreference = 'Stop'
function Test-NativeCommand {
    param([scriptblock]$Command)
    $prevErrorAction = $ErrorActionPreference
    $ErrorActionPreference = 'SilentlyContinue'
    try {
        & $Command *> $null
        return ($LASTEXITCODE -eq 0)
    }
    finally {
        $ErrorActionPreference = $prevErrorAction
    }
}

# Resolve flags according to Path 1 / Path 2 or Custom
$doBump    = $false
$doCommit  = $false
$doBuild   = $false
$doPublish = $false
$doPush    = $Push.IsPresent

if ($CommitAndBuild) {
    # Path 1
    $doCommit = $true
    $doBuild  = $true
}
elseif ($Release) {
    # Path 2
    $doBump    = $true
    if (-not $Bump) { $Bump = 'patch' }
    $doCommit  = $true
    $doBuild   = $true
    $doPublish = $true
    $doPush    = $true
}
else {
    # Custom granular flags
    $doCommit  = $Commit.IsPresent
    $doBuild   = $Build.IsPresent
    $doBump    = [bool]$Bump
    $doPublish = $Publish.IsPresent
}

# If no action flag specified, display help / interactive menu
if (-not $doBump -and -not $doCommit -and -not $doBuild -and -not $doPublish) {
    Write-Host @"
Relie Build & Release Pipeline
Repository: $RepoRoot

Please specify one of the two main paths or individual flags:

Path 1: Commit and Build (Local / Dev)
  .\scripts\build-release.ps1 -CommitAndBuild -Message "commit message"

Path 2: Version Update, Commit, Build, and GitHub Publish
  .\scripts\build-release.ps1 -Release -Bump patch -Message "release description"

Granular Flags:
  -Build          Build UI and Desktop NSIS installer
  -Commit         Commit changes (-Message, -Files, -All)
  -Bump <type>    Bump version ('patch', 'minor', 'major', or '0.3.x')
  -Publish        Push git tag and publish GitHub release via gh CLI
  -SkipTests      Skip cargo server tests
  -DryRun         Preview actions without executing

Run `Get-Help .\scripts\build-release.ps1 -Detailed` for complete documentation.
"@ -ForegroundColor Yellow
    exit 0
}

# Paths to version-controlled files
$tauriConfigPath = Join-Path $RepoRoot "desktop\tauri.conf.json"
$serverCargoPath = Join-Path $RepoRoot "server\Cargo.toml"
$desktopCargoPath = Join-Path $RepoRoot "desktop\Cargo.toml"
$uiPackagePath   = Join-Path $RepoRoot "ui\package.json"

# Read current version from desktop/tauri.conf.json
$currentVersion = ""
if (Test-Path $tauriConfigPath) {
    $tauriContent = Get-Content $tauriConfigPath -Raw | ConvertFrom-Json
    $currentVersion = $tauriContent.version
}
if (-not $currentVersion) {
    throw "Unable to read current version from $tauriConfigPath"
}

Write-Info "Current application version: $currentVersion"
$targetVersion = $currentVersion

# ==============================================================================
# STEP 1: VERSION UPDATE
# ==============================================================================
if ($doBump) {
    Write-Step "Step 1: Version Update"

    $bumpType = $Bump.Trim()
    $newVersion = ""

    if ($bumpType -match '^\d+\.\d+\.\d+') {
        $newVersion = $bumpType
    }
    else {
        $parts = $currentVersion.Split('.')
        if ($parts.Length -lt 3) {
            throw "Current version '$currentVersion' is not a valid 3-part semver."
        }
        $major = [int]$parts[0]
        $minor = [int]$parts[1]
        $patch = [int]$parts[2]

        switch ($bumpType.ToLower()) {
            'patch' { $patch++; $newVersion = "$major.$minor.$patch" }
            'minor' { $minor++; $patch = 0; $newVersion = "$major.$minor.0" }
            'major' { $major++; $minor = 0; $patch = 0; $newVersion = "$major.0.0" }
            default {
                throw "Invalid bump parameter '$bumpType'. Expected 'patch', 'minor', 'major', or a semver string like '0.3.21'."
            }
        }
    }

    Write-Info "Bumping version from $currentVersion -> $newVersion"
    $targetVersion = $newVersion

    if ($DryRun) {
        Write-Warn "[DryRun] Would update version to $newVersion in:"
        Write-Warn "  - $tauriConfigPath"
        Write-Warn "  - $serverCargoPath"
        Write-Warn "  - $desktopCargoPath"
        Write-Warn "  - $uiPackagePath"
    }
    else {
        # Update desktop/tauri.conf.json
        $tauriRaw = Get-Content $tauriConfigPath -Raw
        $updatedTauri = $tauriRaw -replace '(?<="version":\s*")[^"]+', $newVersion
        Set-Content -Path $tauriConfigPath -Value $updatedTauri -NoNewline
        Write-Success "Updated $tauriConfigPath"

        # Update server/Cargo.toml
        $serverToml = Get-Content $serverCargoPath -Raw
        $updatedServer = $serverToml -replace '(?m)(?<=^version\s*=\s*")[^"]+', $newVersion
        Set-Content -Path $serverCargoPath -Value $updatedServer -NoNewline
        Write-Success "Updated $serverCargoPath"

        # Update desktop/Cargo.toml
        $desktopToml = Get-Content $desktopCargoPath -Raw
        $updatedDesktop = $desktopToml -replace '(?m)(?<=^version\s*=\s*")[^"]+', $newVersion
        Set-Content -Path $desktopCargoPath -Value $updatedDesktop -NoNewline
        Write-Success "Updated $desktopCargoPath"

        # Update ui/package.json
        if (Test-Path $uiPackagePath) {
            $uiJson = Get-Content $uiPackagePath -Raw
            $updatedUi = $uiJson -replace '(?<="version":\s*")[^"]+', $newVersion
            Set-Content -Path $uiPackagePath -Value $updatedUi -NoNewline
            Write-Success "Updated $uiPackagePath"
        }

        # Update Cargo.lock to reflect new crate versions
        Write-Info "Updating Cargo.lock..."
        cargo check --workspace --quiet
        Write-Success "Cargo.lock updated"
    }
}

# ==============================================================================
# STEP 2: COMMIT
# ==============================================================================
if ($doCommit) {
    Write-Step "Step 2: Git Commit"

    # Determine commit message
    $commitMsg = $Message
    if (-not $commitMsg) {
        if ($doBump) {
            $commitMsg = "feat: v$targetVersion - update version"
        }
        else {
            $commitMsg = Read-Host "Enter commit message"
            if (-not $commitMsg) {
                $commitMsg = "chore: update relie build"
            }
        }
    }
    elseif ($doBump -and -not ($commitMsg -match '^(feat|fix|chore|docs|refactor|test|style|perf)(\(.*\))?:\s*v\d+')) {
        $commitMsg = "feat: v$targetVersion - $commitMsg"
    }

    if ($DryRun) {
        Write-Warn "[DryRun] Would stage and commit with message: '$commitMsg'"
    }
    else {
        # Stage files
        if ($Files -and $Files.Count -gt 0) {
            Write-Info "Staging specified files: $($Files -join ', ')"
            git add $Files
        }
        elseif ($All) {
            Write-Info "Staging all changes (git add -A)..."
            git add -A
        }
        else {
            # If version was bumped, stage the version files automatically
            if ($doBump) {
                git add desktop/tauri.conf.json server/Cargo.toml desktop/Cargo.toml Cargo.lock ui/package.json
            }
            # Check if anything is staged
            git diff --cached --quiet
            if ($LASTEXITCODE -ne 0) {
                Write-Info "Staged changes detected."
            }
            else {
                Write-Info "No staged files found; staging modified tracked files (git add -u)..."
                git add -u
            }
        }

        # Check if there are changes to commit
        git diff --cached --quiet
        if ($LASTEXITCODE -ne 0) {
            git commit -m "$commitMsg"
            Write-Success "Committed with message: '$commitMsg'"
        }
        else {
            Write-Warn "No changes staged to commit."
        }

        # Push branch if requested
        if ($doPush) {
            Write-Info "Pushing commits to remote..."
            git push origin HEAD
            Write-Success "Pushed commits to origin"
        }
    }
}

# ==============================================================================
# STEP 3: BUILD
# ==============================================================================
if ($doBuild) {
    Write-Step "Step 3: Build (UI, Tests & Desktop Installer)"

    # 3.1: Build Next.js UI
    Write-Info "Building UI in ui/..."
    if ($DryRun) {
        Write-Warn "[DryRun] Would run: npm run build in ui/"
    }
    else {
        Push-Location (Join-Path $RepoRoot "ui")
        try {
            npm run build
            if ($LASTEXITCODE -ne 0) {
                throw "UI build failed with exit code $LASTEXITCODE"
            }
            Write-Success "UI build complete (static export to ui/out)"
        }
        finally {
            Pop-Location
        }
    }

    # 3.2: Run Server Tests (unless skipped)
    if (-not $SkipTests) {
        Write-Info "Running server tests..."
        if ($DryRun) {
            Write-Warn "[DryRun] Would run: cargo test -p relie-server --lib"
        }
        else {
            Push-Location $RepoRoot
            try {
                cargo test -p relie-server --lib -q
                if ($LASTEXITCODE -ne 0) {
                    throw "Server tests failed with exit code $LASTEXITCODE"
                }
                Write-Success "Server tests passed"
            }
            finally {
                Pop-Location
            }
        }
    }
    else {
        Write-Warn "Skipping server tests (-SkipTests specified)"
    }

    # 3.3: Build Desktop NSIS Installer via Tauri CLI
    $tauriArgs = @('-y', '@tauri-apps/cli@2', 'build')
    Write-Info "Building desktop application and NSIS installer..."
    if ($DryRun) {
        Write-Warn "[DryRun] Would run: npx $($tauriArgs -join ' ') in desktop/"
    }
    else {
        Push-Location (Join-Path $RepoRoot "desktop")
        try {
            & npx @tauriArgs
            if ($LASTEXITCODE -ne 0) {
                throw "Tauri build failed with exit code $LASTEXITCODE"
            }
            Write-Success "Tauri build complete"
        }
        finally {
            Pop-Location
        }
    }

    # Verify generated installer
    $nsisDir = Join-Path $RepoRoot "target\release\bundle\nsis"
    $expectedInstaller = Join-Path $nsisDir "Relie_${targetVersion}_x64-setup.exe"
    if (Test-Path $expectedInstaller) {
        $sizeMb = [math]::Round((Get-Item $expectedInstaller).Length / 1MB, 2)
        Write-Success "Installer ready: $expectedInstaller ($sizeMb MB)"
    }
    elseif (Test-Path $nsisDir) {
        $latestInstaller = Get-ChildItem -Path $nsisDir -Filter "*.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if ($latestInstaller) {
            $sizeMb = [math]::Round($latestInstaller.Length / 1MB, 2)
            Write-Success "Installer generated: $($latestInstaller.FullName) ($sizeMb MB)"
        }
    }
}

# ==============================================================================
# STEP 4: GITHUB PUBLISH
# ==============================================================================
if ($doPublish) {
    Write-Step "Step 4: GitHub Publish"

    $tagName = "v$targetVersion"
    $nsisDir = Join-Path $RepoRoot "target\release\bundle\nsis"
    $installerPath = Join-Path $nsisDir "Relie_${targetVersion}_x64-setup.exe"

    if (-not (Test-Path $installerPath)) {
        # Fall back to latest exe in nsis dir
        $latest = Get-ChildItem -Path $nsisDir -Filter "*.exe" -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if ($latest) {
            $installerPath = $latest.FullName
        }
        else {
            throw "Installer executable not found in $nsisDir. Please run with -Build first."
        }
    }

    if ($DryRun) {
        Write-Warn "[DryRun] Would create git tag '$tagName' and push to origin"
        Write-Warn "[DryRun] Would create GitHub release with installer: $installerPath"
    }
    else {
        # Verify gh CLI is available
        $ghCmd = Get-Command gh -ErrorAction SilentlyContinue
        if (-not $ghCmd) {
            throw "GitHub CLI ('gh') is not installed or not in PATH."
        }

        # Tag creation
        if (-not (Test-NativeCommand { git rev-parse -q --verify "refs/tags/$tagName" })) {
            Write-Info "Creating git tag '$tagName'..."
            git tag -a "$tagName" -m "Relie $tagName"
            Write-Success "Tag $tagName created"
        }
        else {
            Write-Info "Git tag '$tagName' already exists locally."
        }

        # Push tag
        Write-Info "Pushing tag $tagName to origin..."
        git push origin "$tagName"
        Write-Success "Tag $tagName pushed"

        # Check if GitHub release already exists
        Write-Info "Checking GitHub release '$tagName'..."
        if (Test-NativeCommand { gh release view "$tagName" }) {
            Write-Warn "Release '$tagName' already exists on GitHub. Uploading installer asset..."
            gh release upload "$tagName" "$installerPath" --clobber
            Write-Success "Uploaded $installerPath to existing release $tagName"
        }
        else {
            Write-Info "Creating GitHub release '$tagName' and uploading $installerPath..."
            gh release create "$tagName" "$installerPath" --title "Relie $tagName" --generate-notes
            if ($LASTEXITCODE -ne 0) {
                throw "Failed to create GitHub release with gh CLI"
            }
            Write-Success "GitHub release $tagName created successfully"
        }

        # Output release URL
        $releaseUrl = gh release view "$tagName" --json url -q .url 2>$null
        if ($releaseUrl) {
            Write-Host "`nRelease URL: $releaseUrl" -ForegroundColor Green
        }
    }
}

Write-Host "`nPipeline completed successfully!`n" -ForegroundColor Green
