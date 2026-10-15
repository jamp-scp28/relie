# Starts Relie: the Rust server (agents, data, speech-to-text) + the UI.
# Each runs in its own window so you can watch its logs; close a window (or Ctrl+C in it) to stop that part.
# Anything already running is left alone, so running this twice is harmless.
# Voice: in the UI, hold Right Ctrl (or the mic button) to speak a task; the server transcribes it offline.
#
#   .\start.ps1                 server + UI, opens the browser
#   .\start.ps1 -NoBrowser      don't open the browser
param(
  [switch]$NoBrowser,
  [int]$UiPort = 3001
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

# 1. Rust server: agents, sessions, library, priorities. Release build: faster, and `cargo run` rebuilds if code changed.
if (Listening $server) {
  Write-Host "Relie server: already running on :$server"
} else {
  Write-Host 'Relie server: starting (first build can take a minute)...'
  # Output also goes to relie/server.log, so a crash (panic, error) can be read after the window is gone.
  # cmd merges stderr: Windows PowerShell would wrap cargo's stderr status lines ("Finished", "Running") as fake NativeCommandErrors.
  Launch 'Relie server' "$root\server" "cmd /c 'cargo run --release --features gpu 2>&1' | Tee-Object -FilePath '$root\server.log' -Append"
}

# 2. UI (Next.js), localhost only.
if (Listening $UiPort) {
  Write-Host "Relie UI: already running on :$UiPort"
} else {
  Write-Host "Relie UI: starting on :$UiPort..."
  Launch 'Relie UI' "$root\ui" "npx next dev -H 127.0.0.1 -p $UiPort"
}

# Wait for the server before opening the UI, so the page doesn't load with no data.
Write-Host -NoNewline 'Waiting for the server'
for ($i = 0; $i -lt 180 -and -not (Listening $server); $i++) { Write-Host -NoNewline '.'; Start-Sleep 1 }
Write-Host ''
if (-not (Listening $server)) {
  Write-Host 'The server did not come up; check the "Relie server" window.' -ForegroundColor Red
  exit 1
}
for ($i = 0; $i -lt 60 -and -not (Listening $UiPort); $i++) { Start-Sleep 1 }

# The API wants the launch token: this link hands it to the browser as a cookie, then opens the UI.
# The token changes on every server start, so after restarting the server open the link again (or rerun this).
$token = (Get-Content -Raw (Join-Path $ws 'secrets\api.json') | ConvertFrom-Json).token
$url = "http://127.0.0.1:$UiPort/api/auth?t=$token"
Write-Host "Relie is up: $url" -ForegroundColor Green
if (-not $NoBrowser) { Start-Process $url }
