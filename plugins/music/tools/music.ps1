# Control the Apple Music Windows app.
# Usage: music.ps1 <open|random|play|pause|stop|toggle|next|previous|status> [station-url]
#   random  = open the app and start a radio station (random music by nature). Default: Apple Music Hits,
#             a LIVE broadcast: always fresh, but it can't be skipped. Pass any Apple Music station /
#             playlist / album URL to play that instead (those can use next/previous).
#   stop    = pause (Apple Music has no separate stop).
# Uses the Windows media session API (Windows PowerShell 5.1 WinRT), targeting Apple Music only,
# so it never pauses other players (browser, Spotify...). Prints one line of JSON.
param(
  [Parameter(Mandatory)][ValidateSet('open', 'random', 'play', 'pause', 'stop', 'toggle', 'next', 'previous', 'status')][string]$Command,
  [string]$Url = 'https://music.apple.com/us/station/apple-music-hits/ra.1498155548'
)

$ErrorActionPreference = 'Stop'
$pkg = Get-AppxPackage AppleInc.AppleMusicWin
if (-not $pkg) { @{ ok = $false; error = 'Apple Music app is not installed' } | ConvertTo-Json -Compress; exit 1 }
$appId = "$($pkg.PackageFamilyName)!App"

# --- WinRT plumbing: await IAsyncOperation<T> from PowerShell 5.1 ---
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() |
  Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } |
  Select-Object -First 1
function Await($op, [Type]$type) {
  $task = $asTask.MakeGenericMethod($type).Invoke($null, @($op))
  $task.Wait(5000) | Out-Null
  $task.Result
}
$MgrType = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType = WindowsRuntime]
$PropsType = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties, Windows.Media.Control, ContentType = WindowsRuntime]

function Get-MusicSession {
  $mgr = Await ($MgrType::RequestAsync()) $MgrType
  $mgr.GetSessions() | Where-Object { $_.SourceAppUserModelId -like 'AppleInc.AppleMusicWin*' } | Select-Object -First 1
}

function Open-Music {
  if (-not (Get-Process AppleMusic -ErrorAction SilentlyContinue)) {
    Start-Process "shell:AppsFolder\$appId"
  }
  # The app registers its media session once it's up; wait for it (up to ~20s).
  for ($i = 0; $i -lt 40; $i++) {
    $s = Get-MusicSession
    if ($s) { return $s }
    Start-Sleep -Milliseconds 500
  }
  $null
}

function Status($s) {
  if (-not $s) { return @{ ok = $true; running = [bool](Get-Process AppleMusic -ErrorAction SilentlyContinue); playing = $false; note = 'no media session yet' } }
  Start-Sleep -Milliseconds 700 # let the app report the new state
  $info = $s.GetPlaybackInfo()
  $p = Await ($s.TryGetMediaPropertiesAsync()) $PropsType
  @{
    ok = $true; running = $true
    status = "$($info.PlaybackStatus)"; playing = "$($info.PlaybackStatus)" -eq 'Playing'
    title = $p.Title; artist = $p.Artist # Apple Music only reports these while something is loaded
  }
}

try {
  $s = if ($Command -in 'open', 'random') { Open-Music } else { Get-MusicSession }
  if (-not $s -and $Command -notin 'open', 'status') {
    throw 'Apple Music has no active media session. Open it and play anything once, then try again.'
  }
  switch ($Command) {
    'random' {
      # The app can't shuffle through the media API (IsShuffleEnabled=false), so start a station instead:
      # open its music:// link in the app, give it a moment to load, then play.
      if ($Url -notmatch '^https://music\.apple\.com/') { throw 'Url must be an https://music.apple.com/... link' }
      Start-Process ($Url -replace '^https://', 'music://')
      Start-Sleep -Seconds 5
      Await ($s.TryPlayAsync()) ([bool]) | Out-Null
    }
    'play' { Await ($s.TryPlayAsync()) ([bool]) | Out-Null }
    { $_ -in 'pause', 'stop' } { Await ($s.TryPauseAsync()) ([bool]) | Out-Null }
    'toggle' { Await ($s.TryTogglePlayPauseAsync()) ([bool]) | Out-Null }
    'next' { Await ($s.TrySkipNextAsync()) ([bool]) | Out-Null }
    'previous' { Await ($s.TrySkipPreviousAsync()) ([bool]) | Out-Null }
  }
  (Status $s) + @{ command = $Command } | ConvertTo-Json -Compress
} catch {
  @{ ok = $false; command = $Command; error = $_.Exception.Message } | ConvertTo-Json -Compress
  exit 1
}
