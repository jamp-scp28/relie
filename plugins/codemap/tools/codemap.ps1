# Code maps of linked repos: build or refresh a repo's CODEMAP.md (workspace/maps/<link>/), read it, or list which repos have one.
# Usage: codemap.ps1 build <link> [-Force] [-Tokens 4096]   builds/refreshes (only changed files are parsed; -Force parses all)
#        codemap.ps1 show <link>                             prints the map
#        codemap.ps1 list                                    linked repos, whether each has a map and an ARCHITECTURE.md
# Prints JSON (show prints the map's markdown).
param(
  [Parameter(Mandatory)][ValidateSet('build', 'show', 'list')][string]$Command,
  [string]$Link,
  [switch]$Force,
  [int]$Tokens = 0
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$port = if ($env:RELIE_PORT) { $env:RELIE_PORT } else { 7777 }
# Relie's launch token: agents' tools get RELIE_TOKEN; run by hand (from the workspace), it's in secrets/api.json.
$token = if ($env:RELIE_TOKEN) { $env:RELIE_TOKEN } else { (Get-Content -Raw secrets/api.json | ConvertFrom-Json).token }

# Invoke-WebRequest + explicit UTF-8: Windows PowerShell 5.1 would decode the JSON as Latin-1 and mangle accents.
function Call($method, $path, $body) {
  $p = @{ Uri = "http://127.0.0.1:$port/api$path"; Method = $method; UseBasicParsing = $true; TimeoutSec = 120; Headers = @{ 'x-relie-token' = $token } }
  if ($body) {
    $p.ContentType = 'application/json; charset=utf-8'
    $p.Body = [Text.Encoding]::UTF8.GetBytes(($body | ConvertTo-Json -Compress))
  }
  $res = Invoke-WebRequest @p
  [Text.Encoding]::UTF8.GetString($res.RawContentStream.ToArray()) | ConvertFrom-Json
}

try {
  $name = $Link.TrimStart('@')
  if ($Command -ne 'list' -and -not $name) { throw "$Command needs the link name, e.g.: $Command relie" }
  $at = [uri]::EscapeDataString($name)
  switch ($Command) {
    'build' {
      $body = @{ force = [bool]$Force }
      if ($Tokens -gt 0) { $body.tokens = $Tokens }
      Call 'Post' "/links/$at/map" $body | ConvertTo-Json -Depth 4 -Compress
    }
    'show' { (Call 'Get' "/links/$at/map").text }
    'list' {
      # -InputObject: piping a one-item array would print the item, not a list
      ConvertTo-Json -Depth 3 -Compress -InputObject @((Call 'Get' '/links').links | ForEach-Object {
          [ordered]@{ name = $_.name; path = $_.path; mapped = [bool]$_.mapped; architecture = [bool]$_.architecture }
        })
    }
  }
} catch {
  $msg = $_.ErrorDetails.Message
  if (-not $msg) { $msg = $_.Exception.Message }
  @{ ok = $false; error = $msg } | ConvertTo-Json -Compress
  exit 1
}
