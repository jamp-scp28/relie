# Background jobs: schedule recurring plugin tools or agent prompts filed under projects.
# Usage:
#   jobs.ps1 list
#   jobs.ps1 add -Name <name> -EveryMin <min> [-Project <project>] [-Kind <tool|agent>] [-Tool <tool>] [-Args <a1,a2...>] [-Prompt <text>] [-OutDir <dir>] [-Approved]
#   jobs.ps1 run -Name <name>
#   jobs.ps1 pause -Name <name>
#   jobs.ps1 resume -Name <name>
#   jobs.ps1 approve -Name <name>
#   jobs.ps1 remove -Name <name>
#   jobs.ps1 log -Name <name>
# Prints JSON.
param(
  [Parameter(Mandatory=$true, Position=0)]
  [ValidateSet('list', 'add', 'create', 'run', 'pause', 'resume', 'approve', 'remove', 'delete', 'log')]
  [string]$Command,

  [string]$Name,
  [int]$EveryMin = 60,
  [string]$Project,
  [ValidateSet('tool', 'agent')]
  [string]$Kind,
  [string]$Tool,
  [string[]]$Args = @(),
  [string]$Prompt,
  [string]$OutDir,
  [switch]$Approved
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$port = if ($env:RELIE_PORT) { $env:RELIE_PORT } else { 7777 }
$token = if ($env:RELIE_TOKEN) { $env:RELIE_TOKEN } else { (Get-Content -Raw secrets/api.json | ConvertFrom-Json).token }
$ws = if ($env:RELIE_WORKSPACE) { $env:RELIE_WORKSPACE } else { (Get-Location).Path }

function Call($method, $path, $body) {
  $p = @{ Uri = "http://127.0.0.1:$port/api$path"; Method = $method; UseBasicParsing = $true; TimeoutSec = 30; Headers = @{ 'x-relie-token' = $token } }
  if ($body) {
    $p.ContentType = 'application/json; charset=utf-8'
    $p.Body = [Text.Encoding]::UTF8.GetBytes(($body | ConvertTo-Json -Depth 6 -Compress))
  }
  $res = Invoke-WebRequest @p
  [Text.Encoding]::UTF8.GetString($res.RawContentStream.ToArray()) | ConvertFrom-Json
}

try {
  switch ($Command) {
    'list' {
      Call 'Get' '/jobs' | ConvertTo-Json -Depth 5 -Compress
    }
    { $_ -in 'add', 'create' } {
      if (-not $Name) { throw "Job name required: -Name <name> (e.g. jira-agil-open)" }
      $body = @{
        name = $Name
        everyMin = $EveryMin
      }
      if ($Project) { $body.project = $Project.TrimStart('p:') }
      if ($Kind) { $body.kind = $Kind }
      if ($Tool) { $body.tool = $Tool }
      if ($Args -and $Args.Count -gt 0) { $body.args = @($Args) }
      if ($Prompt) { $body.prompt = $Prompt }
      if ($OutDir) { $body.outDir = $OutDir }
      if ($Approved.IsPresent) { $body.approved = $true }
      if ($env:RELIE_TOKEN) { $body.createdBy = 'agent' } else { $body.createdBy = 'user' }

      Call 'Post' '/jobs' $body | ConvertTo-Json -Depth 5 -Compress
    }
    'run' {
      if (-not $Name) { throw "Specify -Name <name_or_id>" }
      Call 'Post' "/jobs/$Name/run" $null | ConvertTo-Json -Compress
    }
    'pause' {
      if (-not $Name) { throw "Specify -Name <name_or_id>" }
      Call 'Patch' "/jobs/$Name" @{ enabled = $false } | ConvertTo-Json -Compress
    }
    'resume' {
      if (-not $Name) { throw "Specify -Name <name_or_id>" }
      Call 'Patch' "/jobs/$Name" @{ enabled = $true } | ConvertTo-Json -Compress
    }
    'approve' {
      if (-not $Name) { throw "Specify -Name <name_or_id>" }
      Call 'Patch' "/jobs/$Name" @{ approved = $true } | ConvertTo-Json -Compress
    }
    { $_ -in 'remove', 'delete' } {
      if (-not $Name) { throw "Specify -Name <name_or_id>" }
      Call 'Delete' "/jobs/$Name" $null | ConvertTo-Json -Compress
    }
    'log' {
      if (-not $Name) { throw "Specify -Name <name_or_id>" }
      $logFile = Join-Path $ws "jobs/$Name.log"
      if (Test-Path $logFile) {
        Get-Content -Raw $logFile -Encoding UTF8
      } else {
        $j = (Call 'Get' '/jobs').jobs | Where-Object { $_.name -ieq $Name -or $_.id -eq $Name } | Select-Object -First 1
        if ($j -and $j.lastOutput) {
          $j.lastOutput
        } else {
          "No log available for job $Name"
        }
      }
    }
  }
} catch {
  $msg = $_.ErrorDetails.Message
  if (-not $msg) { $msg = $_.Exception.Message }
  @{ ok = $false; error = $msg } | ConvertTo-Json -Compress
  exit 1
}
