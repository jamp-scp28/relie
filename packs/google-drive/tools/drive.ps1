# Google Drive uploads for agents. Relie only allows it in tasks where the user mentioned @drive.
# Talks to the local Relie server, which holds the Google sign-in: this script never sees a token.
# Usage: drive.ps1 upload <path> <drive folder> [link]
#          e.g. upload "2026-2/big-data/3/slides.pptx" "Courses/2026-2/Big-Data/3" school
#          <path> is inside the linked folder [link] (@school -> school), or the workspace when no link is given.
#        drive.ps1 status    is Drive set up / signed in?
#        drive.ps1 login     open the Google sign-in page now (the user signs in)
# An upload opens the sign-in page by itself when needed, then carries on. Prints JSON.
param(
  [Parameter(Mandatory)][ValidateSet('upload', 'status', 'login')][string]$Command,
  [string]$Path,
  [string]$Folder = '',
  [string]$Link
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$port = if ($env:RELIE_PORT) { $env:RELIE_PORT } else { 7777 }
# Relie's launch token: agents' tools get RELIE_TOKEN; run by hand (from the workspace), it's in secrets/api.json.
$token = if ($env:RELIE_TOKEN) { $env:RELIE_TOKEN } else { (Get-Content -Raw secrets/api.json | ConvertFrom-Json).token }
$base = "http://127.0.0.1:$port/api/drive"

# Invoke-WebRequest + explicit UTF-8: Windows PowerShell 5.1 would decode the JSON as Latin-1 and mangle accents.
function Call($method, $path, $body, $timeout) {
  $p = @{ Uri = "$base/$path"; Method = $method; UseBasicParsing = $true; TimeoutSec = $timeout; Headers = @{ 'x-relie-token' = $token } }
  if ($body) {
    $p.ContentType = 'application/json; charset=utf-8'
    $p.Body = [Text.Encoding]::UTF8.GetBytes(($body | ConvertTo-Json -Compress))
  }
  $res = Invoke-WebRequest @p
  [Text.Encoding]::UTF8.GetString($res.RawContentStream.ToArray())
}

try {
  switch ($Command) {
    'status' { Call 'Get' 'status' $null 30 }
    'login' { Call 'Post' 'login' $null 330 }
    'upload' {
      if (-not $Path) { throw 'upload needs the file, e.g.: upload "2026-2/big-data/3/x.pptx" "Courses/2026-2/Big-Data/3" school' }
      $body = @{ path = $Path; folder = $Folder }
      if ($Link) { $body.link = $Link.TrimStart('@') }
      # a sign-in wait can take 5 minutes, a big file a few more
      Call 'Post' 'upload' $body 1200
    }
  }
} catch {
  $msg = $_.ErrorDetails.Message
  if (-not $msg) { $msg = $_.Exception.Message }
  @{ ok = $false; error = $msg } | ConvertTo-Json -Compress
  exit 1
}
