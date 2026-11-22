# Control the Apple Music Windows app.
# Usage: music.ps1 <open|random|play|pause|stop|toggle|next|previous|status> [station-url|track]
#   random  = open the app and start a radio station (random music by nature). Default: Apple Music Hits,
#             a LIVE broadcast: always fresh, but it can't be skipped. Pass any Apple Music station /
#             playlist / album URL to play that instead (those can use next/previous).
#   play    = resume playback, or launch Apple Music and start playback if no media session is active.
#   stop    = pause (Apple Music has no separate stop).
# Uses the Windows media session API (Windows PowerShell 5.1 WinRT), targeting Apple Music only,
# so it never pauses other players (browser, Spotify...). Prints one line of JSON.
param(
  [Parameter(Mandatory)][ValidateSet('open', 'random', 'play', 'pause', 'stop', 'toggle', 'next', 'previous', 'status')][string]$Command,
  [string]$Url = '',
  [Parameter(ValueFromRemainingArguments)][string[]]$Rest
)

$ErrorActionPreference = 'Stop'
$DefaultStationUrl = 'https://music.apple.com/us/station/apple-music-hits/ra.1498155548'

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

function Ensure-MusicApp([switch]$Focus) {
  $proc = Get-Process AppleMusic -ErrorAction SilentlyContinue | Select-Object -First 1
  if (-not $proc) {
    # Launch via explorer.exe so UWP activation succeeds even from background/agent processes.
    explorer.exe "shell:AppsFolder\$appId"
    for ($i = 0; $i -lt 30; $i++) {
      Start-Sleep -Milliseconds 500
      $proc = Get-Process AppleMusic -ErrorAction SilentlyContinue | Select-Object -First 1
      if ($proc) { break }
    }
    if ($proc) {
      # Allow the WinUI3 app to finish initializing before sending a music:// URI.
      Start-Sleep -Seconds 4
    }
  } elseif ($Focus) {
    explorer.exe "shell:AppsFolder\$appId"
    Start-Sleep -Milliseconds 800
  }
  [bool]$proc
}

function Resolve-TargetUri([string]$target) {
  if (-not $target) { return $DefaultStationUrl }
  if ($target -match '^(https?://music\.apple\.com/|music://)') { return $target }
  $encoded = [uri]::EscapeDataString($target)
  try {
    $res = Invoke-RestMethod -Uri "https://itunes.apple.com/search?term=$encoded&entity=song&limit=1" -TimeoutSec 5
    if ($res.results -and $res.results.Count -gt 0 -and $res.results[0].trackViewUrl) {
      return $res.results[0].trackViewUrl
    }
  } catch { }
  return "https://music.apple.com/us/search?term=$encoded"
}

function Start-MusicUri([string]$uri) {
  $musicUri = $uri -replace '^https?://', 'music://'
  Start-Process $musicUri
  for ($i = 0; $i -lt 24; $i++) {
    Start-Sleep -Milliseconds 500
    $s = Get-MusicSession
    if ($s) {
      $st = "$($s.GetPlaybackInfo().PlaybackStatus)"
      if ($st -eq 'Playing') { return $s }
      if ($i -ge 6) {
        Await ($s.TryPlayAsync()) ([bool]) | Out-Null
        Start-Sleep -Milliseconds 500
        if ("$($s.GetPlaybackInfo().PlaybackStatus)" -eq 'Playing') { return $s }
      }
    }
  }
  Get-MusicSession
}

function Status($s) {
  if (-not $s) {
    return @{ ok = $true; running = [bool](Get-Process AppleMusic -ErrorAction SilentlyContinue); playing = $false; note = 'no media session yet' }
  }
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
  $target = ((@($Url) + @($Rest)) | Where-Object { $_ -and $_.Trim() }) -join ' '
  $s = Get-MusicSession

  switch ($Command) {
    'open' {
      Ensure-MusicApp -Focus | Out-Null
      $s = Get-MusicSession
    }
    'status' { }
    { $_ -in 'pause', 'stop' } {
      if ($s) { Await ($s.TryPauseAsync()) ([bool]) | Out-Null }
    }
    'next' {
      if (-not $s) { throw "Apple Music has no active media session to skip. Run 'play' or 'random' first." }
      Await ($s.TrySkipNextAsync()) ([bool]) | Out-Null
    }
    'previous' {
      if (-not $s) { throw "Apple Music has no active media session to skip. Run 'play' or 'random' first." }
      Await ($s.TrySkipPreviousAsync()) ([bool]) | Out-Null
    }
    'random' {
      if (-not (Ensure-MusicApp)) { throw 'Failed to launch Apple Music.' }
      if ($target -and $target -notmatch '^(https?://music\.apple\.com/|music://)') {
        throw 'Url must be an https://music.apple.com/... link'
      }
      $uri = if ($target) { $target } else { $DefaultStationUrl }
      $s = Start-MusicUri $uri
    }
    'play' {
      if ($target) {
        if (-not (Ensure-MusicApp)) { throw 'Failed to launch Apple Music.' }
        $uri = Resolve-TargetUri $target
        $s = Start-MusicUri $uri
        if (-not $s) {
          # Track/album pages may not auto-start when no prior session exists; start radio fallback.
          $s = Start-MusicUri $DefaultStationUrl
        }
      } elseif ($s) {
        Await ($s.TryPlayAsync()) ([bool]) | Out-Null
      } else {
        if (-not (Ensure-MusicApp)) { throw 'Failed to launch Apple Music.' }
        $s = Get-MusicSession
        if ($s) {
          Await ($s.TryPlayAsync()) ([bool]) | Out-Null
        } else {
          $s = Start-MusicUri $DefaultStationUrl
        }
      }
    }
    'toggle' {
      if ($s) {
        Await ($s.TryTogglePlayPauseAsync()) ([bool]) | Out-Null
      } else {
        if (-not (Ensure-MusicApp)) { throw 'Failed to launch Apple Music.' }
        $s = Get-MusicSession
        if ($s) {
          Await ($s.TryPlayAsync()) ([bool]) | Out-Null
        } else {
          $s = Start-MusicUri $DefaultStationUrl
        }
      }
    }
  }

  (Status $s) + @{ command = $Command } | ConvertTo-Json -Compress
} catch {
  @{ ok = $false; command = $Command; error = $_.Exception.Message } | ConvertTo-Json -Compress
  exit 1
}
