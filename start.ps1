# Starts Relie from source. By default it runs the desktop app (relie-desktop): the Rust server in-process plus the
# native GPUI windows (island, omnibar, Ops radar, Console). -ServerOnly runs the headless server alone (API, agents,
# Telegram) instead. It runs in its own window so you can watch its logs; close it (or Ctrl+C in it) to stop.
# Anything already running is left alone, so running this twice is harmless.
#
#   .\start.ps1                 desktop app (server + native UI)
#   .\start.ps1 -ServerOnly     headless server only
param(
  [switch]$ServerOnly
)

$root = $PSScriptRoot
$server = 7777

# The workspace, found the way the server finds it: RELIE_WORKSPACE, else the pointer in %APPDATA%\Relie\config.json
# (Settings writes it), else relie\workspace (a fresh clone). First run: it starts as a copy of the template.
$pointer = Join-Path $env:APPDATA 'Relie\config.json'
$ws = if ($env:RELIE_WORKSPACE) { $env:RELIE_WORKSPACE }
      elseif (Test-Path $pointer) { (Get-Content -Raw $pointer | ConvertFrom-Json).workspace }
      else { "$root\workspace" }
if (-not (Test-Path $ws)) {
  Copy-Item -Recurse "$root\workspace.example" $ws
  Write-Host "Created the workspace at $ws from workspace.example/"
}
Write-Host "Workspace: $ws"

function Listening([int]$port) {
  [bool](Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue)
}

# Open a titled window that runs $cmd in $dir and stays open if it crashes, so the error is readable.
function Launch([string]$title, [string]$dir, [string]$cmd) {
  $script = "`$Host.UI.RawUI.WindowTitle = '$title'; Set-Location '$dir'; $cmd; Write-Host ''; Write-Host '$title stopped. Press Enter to close.'; Read-Host"
  Start-Process powershell -ArgumentList '-NoProfile', '-NoExit', '-Command', $script | Out-Null
}

# Release build: faster, and `cargo run` rebuilds if code changed.
if (Listening $server) {
  Write-Host "Relie: already running on :$server"
  exit 0
}
$pkg = if ($ServerOnly) { 'relie-server' } else { 'relie-desktop' }
$title = if ($ServerOnly) { 'Relie server' } else { 'Relie' }
Write-Host "${title}: starting (first build can take a few minutes)..."
# Output also goes to relie/server.log, so a crash (panic, error) can be read after the window is gone.
# cmd merges stderr: Windows PowerShell would wrap cargo's stderr status lines ("Finished", "Running") as fake NativeCommandErrors.
Launch $title $root "cmd /c 'cargo run --release -p $pkg 2>&1' | Tee-Object -FilePath '$root\server.log' -Append"
