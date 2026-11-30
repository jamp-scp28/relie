# Brief: Relie's state for a project (goals, their last events, gates, claims, Loose group, lessons) as key: value lines.
# Usage: brief.ps1 [-Project relie] [-Goal 12] [-Only goals,gates,events,claims,lessons,declined,recent,loose]
#                  [-Since 30d] [-All] [-Tldr]
#   -All adds goals closed in the last 30 days; -Tldr keeps only the goal lines; -Only declined lists declined steps.
# Prints plain text (the same brief Relie injects at session start).
param(
  [string]$Project = '',
  [string]$Goal = '',
  [string]$Only = '',
  [string]$Since = '',
  [switch]$All,
  [switch]$Tldr
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
if (-not $Project -and $env:RELIE_PROJECT) { $Project = $env:RELIE_PROJECT }
$port = if ($env:RELIE_PORT) { $env:RELIE_PORT } else { 7777 }
# Relie's launch token: agents' tools get RELIE_TOKEN; run by hand (from the workspace), it's in secrets/api.json.
$token = if ($env:RELIE_TOKEN) { $env:RELIE_TOKEN } else { (Get-Content -Raw secrets/api.json | ConvertFrom-Json).token }

$q = @()
if ($Project) { $q += 'project=' + [Uri]::EscapeDataString($Project) }
if ($Goal) { $q += 'goal=' + [Uri]::EscapeDataString($Goal.TrimStart('#')) }
if ($Only) { $q += 'only=' + [Uri]::EscapeDataString($Only) }
if ($Since) { $q += 'since=' + [Uri]::EscapeDataString($Since) }
if ($All) { $q += 'all=1' }
if ($Tldr) { $q += 'tldr=1' }
$uri = "http://127.0.0.1:$port/api/brief" + $(if ($q.Count) { '?' + ($q -join '&') } else { '' })

try {
  # Invoke-WebRequest + explicit UTF-8: Windows PowerShell 5.1 would decode the text as Latin-1 and mangle accents.
  $res = Invoke-WebRequest -Uri $uri -UseBasicParsing -TimeoutSec 30 -Headers @{ 'x-relie-token' = $token }
  $text = [Text.Encoding]::UTF8.GetString($res.RawContentStream.ToArray())
  if ($text) { $text } else { 'nothing recorded for that project yet' }
} catch {
  $msg = $_.ErrorDetails.Message
  if (-not $msg) { $msg = $_.Exception.Message }
  "error: $msg"
  exit 1
}
