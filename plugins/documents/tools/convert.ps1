# Document conversion for agents (pandoc on this PC; Typst goes through Typst's own HTML export first).
# Usage: convert.ps1 <path> [docx|odt|md|html] [link] [-Overwrite]
#          e.g. "2026-2/big-data/3/report.typ" docx school   ->  2026-2/big-data/3/report.docx
#          <path> is inside the linked folder [link] (@school -> school), or the workspace when no link is given.
# The result is saved next to the source. An existing file with that name is only replaced with -Overwrite. Prints JSON.
param(
  [Parameter(Mandatory)][string]$Path,
  [string]$To = 'docx',
  [string]$Link,
  [switch]$Overwrite
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$port = if ($env:RELIE_PORT) { $env:RELIE_PORT } else { 7777 }
# Relie's launch token: agents' tools get RELIE_TOKEN; run by hand (from the workspace), it's in secrets/api.json.
$token = if ($env:RELIE_TOKEN) { $env:RELIE_TOKEN } else { (Get-Content -Raw secrets/api.json | ConvertFrom-Json).token }

try {
  $body = @{ path = $Path; to = $To; overwrite = [bool]$Overwrite }
  if ($Link) { $body.link = $Link.TrimStart('@') }
  # Invoke-WebRequest + explicit UTF-8: Windows PowerShell 5.1 would decode the JSON as Latin-1 and mangle accents.
  $res = Invoke-WebRequest -Uri "http://127.0.0.1:$port/api/convert" -Method Post -UseBasicParsing -TimeoutSec 300 -Headers @{ 'x-relie-token' = $token } `
    -ContentType 'application/json; charset=utf-8' -Body ([Text.Encoding]::UTF8.GetBytes(($body | ConvertTo-Json -Compress)))
  [Text.Encoding]::UTF8.GetString($res.RawContentStream.ToArray())
} catch {
  $msg = $_.ErrorDetails.Message
  if (-not $msg) { $msg = $_.Exception.Message }
  @{ ok = $false; error = $msg } | ConvertTo-Json -Compress
  exit 1
}
