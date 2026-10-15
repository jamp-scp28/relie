# Projects: see what exists (projects, linked folders, library folders, open agents) and file them under a project.
# Usage: projects.ps1 list
#        projects.ps1 tag <link|library|session> <ref> <Project>    ref = link name, library path, or session id
#        projects.ps1 tag <kind> <ref> ""                            takes it out of its project
# Prints JSON.
param(
  [Parameter(Mandatory)][ValidateSet('list', 'tag')][string]$Command,
  [string]$Kind,
  [string]$Ref,
  [string]$Project = ''
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$port = if ($env:RELIE_PORT) { $env:RELIE_PORT } else { 7777 }
# Relie's launch token: agents' tools get RELIE_TOKEN; run by hand (from the workspace), it's in secrets/api.json.
$token = if ($env:RELIE_TOKEN) { $env:RELIE_TOKEN } else { (Get-Content -Raw secrets/api.json | ConvertFrom-Json).token }

# Invoke-WebRequest + explicit UTF-8: Windows PowerShell 5.1 would decode the JSON as Latin-1 and mangle accents.
function Call($method, $path, $body) {
  $p = @{ Uri = "http://127.0.0.1:$port/api$path"; Method = $method; UseBasicParsing = $true; TimeoutSec = 30; Headers = @{ 'x-relie-token' = $token } }
  if ($body) {
    $p.ContentType = 'application/json; charset=utf-8'
    $p.Body = [Text.Encoding]::UTF8.GetBytes(($body | ConvertTo-Json -Compress))
  }
  $res = Invoke-WebRequest @p
  [Text.Encoding]::UTF8.GetString($res.RawContentStream.ToArray()) | ConvertFrom-Json
}

try {
  switch ($Command) {
    'list' {
      $p = Call 'Get' '/projects'
      [ordered]@{
        projects = $p.projects
        filed    = $p.items
        links    = @((Call 'Get' '/links').links | ForEach-Object { [ordered]@{ name = $_.name; path = $_.path } })
        library  = @((Call 'Get' '/library').folders)
        sessions = @((Call 'Get' '/sessions').sessions | ForEach-Object { [ordered]@{ id = $_.id; title = $_.title; project = $_.project } })
      } | ConvertTo-Json -Depth 4 -Compress
    }
    'tag' {
      if (-not $Kind -or -not $Ref) { throw 'tag needs <link|library|session> <ref> <Project>, e.g.: tag library "taxes/2025" Taxes' }
      Call 'Post' '/projects/tag' @{ kind = $Kind; ref = $Ref.TrimStart('@'); project = $Project } | ConvertTo-Json -Compress
    }
  }
} catch {
  $msg = $_.ErrorDetails.Message
  if (-not $msg) { $msg = $_.Exception.Message }
  @{ ok = $false; error = $msg } | ConvertTo-Json -Compress
  exit 1
}
