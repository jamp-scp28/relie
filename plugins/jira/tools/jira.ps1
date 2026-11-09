# Jira integration: pull boards and issues, organize tasks locally in Markdown, push deadlines to Priorities, and update tickets.
# Usage:
#   jira.ps1 auth -Domain <domain> -Email <email> -Token <api_token>
#   jira.ps1 status
#   jira.ps1 projects
#   jira.ps1 boards [-Project <key>]
#   jira.ps1 issues [-Jql <query>] [-Max <n>]
#   jira.ps1 issue -Key <issueKey>
#   jira.ps1 pull [-Project <key>] [-Board <id>] [-Jql <query>] [-Link <link>] [-OutDir <dir>]
#   jira.ps1 transition -Key <issueKey> -To <statusName>
#   jira.ps1 comment -Key <issueKey> -Text <commentText>
#   jira.ps1 create -Project <key> -Summary <summary> [-Type <Task|Bug|Story>] [-Description <text>]
param(
  [Parameter(Mandatory=$true, Position=0)]
  [ValidateSet('status', 'auth', 'logout', 'projects', 'boards', 'issues', 'issue', 'pull', 'transition', 'comment', 'create')]
  [string]$Command,

  [string]$Domain,
  [string]$Email,
  [string]$Token,
  [string]$Key,
  [string]$Project,
  [string]$Board,
  [string]$Jql,
  [string]$To,
  [string]$Text,
  [string]$Summary,
  [string]$Type = "Task",
  [string]$Description,
  [string]$OutDir,
  [string]$Link,
  [int]$Max = 50
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8

# Workspace & Secrets resolution
$ws = if ($env:RELIE_WORKSPACE) { $env:RELIE_WORKSPACE } else { (Get-Location).Path }
$secretsDir = Join-Path $ws "secrets"
# Plugin credentials live apart from Relie's own secrets (the Plugins hub saves them here too).
$configFile = Join-Path $secretsDir "plugins/jira.json"

function Fail($msg) {
  @{ ok = $false; error = $msg } | ConvertTo-Json -Compress
  exit 1
}

function Get-JiraConfig {
  if (-not (Test-Path $configFile)) {
    throw "Jira is not configured. Ask the user for their Jira domain (e.g. company.atlassian.net), email, and Atlassian API token, then run: jira.ps1 auth -Domain <domain> -Email <email> -Token <token>"
  }
  Get-Content -Raw $configFile -Encoding UTF8 | ConvertFrom-Json
}

function Invoke-JiraApi {
  param(
    [string]$Method,
    [string]$Endpoint,
    [object]$Body = $null,
    $Config = $null
  )
  if (-not $Config) { $Config = Get-JiraConfig }
  $baseDomain = $Config.domain.Trim().TrimEnd('/')
  if ($baseDomain -notmatch '^https?://') { $baseDomain = "https://$baseDomain" }

  $rawAuth = "$($Config.email):$($Config.token)"
  $b64Auth = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($rawAuth))

  $headers = @{
    "Authorization" = "Basic $b64Auth"
    "Accept" = "application/json"
  }

  $uri = "$baseDomain$Endpoint"
  $params = @{
    Uri = $uri
    Method = $Method
    Headers = $headers
    UseBasicParsing = $true
    TimeoutSec = 45
  }
  if ($Body) {
    $params.ContentType = "application/json; charset=utf-8"
    $params.Body = [Text.Encoding]::UTF8.GetBytes(($Body | ConvertTo-Json -Depth 10 -Compress))
  }

  try {
    $res = Invoke-WebRequest @params
    $content = [Text.Encoding]::UTF8.GetString($res.RawContentStream.ToArray())
    if ($content) {
      $content | ConvertFrom-Json
    } else {
      $null
    }
  } catch {
    $msg = $_.ErrorDetails.Message
    if (-not $msg) { $msg = $_.Exception.Message }
    throw "Jira API error ($Method $Endpoint): $msg"
  }
}

# Upserts a Priorities task for an issue's due date. `source` (the issue URL) is the key, so re-pulls update it
# instead of adding a copy; the reminder fires at 08:00 on the due day.
function Push-RelieTask {
  param([string]$Title, [string]$Due, [string]$Source, [string]$Project)
  $api = Join-Path $secretsDir "api.json"
  $saved = if (Test-Path $api) { Get-Content -Raw $api | ConvertFrom-Json } else { $null }
  $port = if ($env:RELIE_PORT) { $env:RELIE_PORT } elseif ($saved) { $saved.port } else { 7777 }
  $relieToken = if ($env:RELIE_TOKEN) { $env:RELIE_TOKEN } elseif ($saved) { $saved.token } else { "" }
  if (-not $relieToken) { return $false }
  $body = @{ title = $Title; due = $Due; dueTime = "08:00"; priority = 1; source = $Source; project = $Project }
  try {
    Invoke-WebRequest -Uri "http://127.0.0.1:$port/api/tasks" -Method Post `
      -Headers @{ "x-relie-token" = $relieToken } -ContentType "application/json; charset=utf-8" `
      -Body ([Text.Encoding]::UTF8.GetBytes(($body | ConvertTo-Json -Compress))) `
      -UseBasicParsing -TimeoutSec 10 | Out-Null
    $true
  } catch {
    $false # non-fatal: the files are still written
  }
}

try {
  switch ($Command) {
    'auth' {
      if (-not $Domain -or -not $Email -or -not $Token) {
        throw "auth requires -Domain, -Email, and -Token"
      }
      $cleanDomain = $Domain.Trim().TrimEnd('/') -replace '^https?://', ''
      $tempConfig = @{
        domain = $cleanDomain
        email = $Email.Trim()
        token = $Token.Trim()
      }
      # Validate credentials
      $user = Invoke-JiraApi -Method 'Get' -Endpoint '/rest/api/2/myself' -Config $tempConfig
      New-Item -ItemType Directory -Path (Split-Path $configFile) -Force | Out-Null
      $tempConfig | ConvertTo-Json | Set-Content -Path $configFile -Encoding UTF8

      @{
        ok = $true
        message = "Authenticated successfully with Jira."
        user = $user.displayName
        email = $user.emailAddress
        domain = $cleanDomain
      } | ConvertTo-Json -Compress
    }

    'status' {
      if (-not (Test-Path $configFile)) {
        @{ ok = $true; configured = $false; message = "Jira is not configured. Run 'jira.ps1 auth' to set up credentials." } | ConvertTo-Json -Compress
        break
      }
      $cfg = Get-JiraConfig
      $user = Invoke-JiraApi -Method 'Get' -Endpoint '/rest/api/2/myself' -Config $cfg
      @{
        ok = $true
        configured = $true
        authenticated = $true
        domain = $cfg.domain
        email = $cfg.email
        user = $user.displayName
      } | ConvertTo-Json -Compress
    }

    'logout' {
      if (Test-Path $configFile) { Remove-Item -Path $configFile -Force }
      @{ ok = $true; message = "Logged out from Jira (removed secrets/plugins/jira.json)." } | ConvertTo-Json -Compress
    }

    'projects' {
      $list = Invoke-JiraApi -Method 'Get' -Endpoint '/rest/api/2/project'
      $projects = @($list | ForEach-Object {
        @{
          id = $_.id
          key = $_.key
          name = $_.name
          projectTypeKey = $_.projectTypeKey
        }
      })
      @{ ok = $true; projects = $projects } | ConvertTo-Json -Compress
    }

    'boards' {
      $endpoint = "/rest/agile/1.0/board"
      if ($Project) { $endpoint += "?projectKeyOrId=$Project" }
      $res = Invoke-JiraApi -Method 'Get' -Endpoint $endpoint
      $boards = @($res.values | ForEach-Object {
        @{
          id = $_.id
          name = $_.name
          type = $_.type
        }
      })
      @{ ok = $true; boards = $boards } | ConvertTo-Json -Compress
    }

    'issues' {
      $query = if ($Jql) { $Jql } elseif ($Project) { "project = '$Project' ORDER BY updated DESC" } else { "assignee = currentUser() ORDER BY updated DESC" }
      $encJql = [Uri]::EscapeDataString($query)
      $res = Invoke-JiraApi -Method 'Get' -Endpoint "/rest/api/2/search/jql?jql=$encJql&maxResults=$Max&fields=summary,status,assignee,priority,duedate,issuetype,updated"
      $items = @($res.issues | ForEach-Object {
        @{
          key = $_.key
          summary = $_.fields.summary
          status = $_.fields.status.name
          type = $_.fields.issuetype.name
          priority = $_.fields.priority.name
          assignee = if ($_.fields.assignee) { $_.fields.assignee.displayName } else { "Unassigned" }
          dueDate = $_.fields.duedate
          updated = $_.fields.updated
        }
      })
      @{ ok = $true; count = $items.Count; more = -not $res.isLast; issues = $items } | ConvertTo-Json -Compress
    }

    'issue' {
      if (-not $Key) { throw "issue command requires -Key <issueKey>" }
      $res = Invoke-JiraApi -Method 'Get' -Endpoint "/rest/api/2/issue/$Key"
      $comments = @($res.fields.comment.comments | ForEach-Object {
        @{
          author = $_.author.displayName
          created = $_.created
          body = $_.body
        }
      })
      @{
        ok = $true
        key = $res.key
        summary = $res.fields.summary
        description = $res.fields.description
        status = $res.fields.status.name
        type = $res.fields.issuetype.name
        priority = $res.fields.priority.name
        assignee = if ($res.fields.assignee) { $res.fields.assignee.displayName } else { "Unassigned" }
        reporter = if ($res.fields.reporter) { $res.fields.reporter.displayName } else { "Unknown" }
        dueDate = $res.fields.duedate
        comments = $comments
      } | ConvertTo-Json -Compress
    }

    'pull' {
      # 1. Determine destination directory
      $targetBase = $ws
      if ($Link) {
        $linkName = $Link.TrimStart('@').ToLower()
        $links = if ($env:RELIE_LINKS) { $env:RELIE_LINKS | ConvertFrom-Json } else { $null }
        if ($links -and $links.$linkName) {
          $targetBase = $links.$linkName
        } else {
          throw "Linked folder @$linkName was not granted to this session. Mention @$linkName in prompt."
        }
      }

      $destDir = if ($env:RELIE_JOB_OUT) {
        $env:RELIE_JOB_OUT
      } elseif ($OutDir -and [System.IO.Path]::IsPathRooted($OutDir)) {
        $OutDir
      } else {
        $folderName = if ($OutDir) { $OutDir } elseif ($Project) { "jira/$Project" } elseif ($Board) { "jira/board-$Board" } else { "jira/my-tasks" }
        Join-Path $targetBase $folderName
      }
      $issuesDir = Join-Path $destDir "issues"

      if (-not (Test-Path $destDir)) { New-Item -ItemType Directory -Path $destDir -Force | Out-Null }
      if (-not (Test-Path $issuesDir)) { New-Item -ItemType Directory -Path $issuesDir -Force | Out-Null }

      # 2. Fetch issues
      $query = if ($Jql) { $Jql } elseif ($Project) { "project = '$Project' ORDER BY status ASC, updated DESC" } elseif ($Board) {
        # Check active sprint for board
        try {
          $sprints = Invoke-JiraApi -Method 'Get' -Endpoint "/rest/agile/1.0/board/$Board/sprint?state=active"
          if ($sprints.values -and $sprints.values.Count -gt 0) {
            $sprintId = $sprints.values[0].id
            "sprint = $sprintId ORDER BY status ASC"
          } else {
            "board = $Board"
          }
        } catch {
          "board = $Board"
        }
      } else {
        "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC"
      }

      $encJql = [Uri]::EscapeDataString($query)
      $res = Invoke-JiraApi -Method 'Get' -Endpoint "/rest/api/2/search/jql?jql=$encJql&maxResults=$Max&fields=summary,description,status,assignee,reporter,priority,duedate,issuetype,comment,updated"
      $cfg = Get-JiraConfig
      $jiraBaseUrl = "https://$($cfg.domain)/browse"

      $rows = @()
      $pulledCount = 0
      $deadlinesPushed = 0

      foreach ($issue in $res.issues) {
        $pulledCount++
        $k = $issue.key
        $summary = $issue.fields.summary
        $status = $issue.fields.status.name
        $type = $issue.fields.issuetype.name
        $priority = if ($issue.fields.priority) { $issue.fields.priority.name } else { "None" }
        $assignee = if ($issue.fields.assignee) { $issue.fields.assignee.displayName } else { "Unassigned" }
        $reporter = if ($issue.fields.reporter) { $issue.fields.reporter.displayName } else { "Unknown" }
        $due = if ($issue.fields.duedate) { $issue.fields.duedate } else { "" }
        $desc = if ($issue.fields.description) { $issue.fields.description } else { "_No description provided._" }
        $linkUrl = "$jiraBaseUrl/$k"

        $rows += "| [$k]($linkUrl) | $type | $($summary -replace '\|', '\|') | **$status** | $priority | $assignee | $due |"

        # Push to Relie priorities if it has a due date
        if ($due) {
          $targetProject = if ($Project) { $Project } elseif ($env:RELIE_PROJECT) { $env:RELIE_PROJECT } else { $null }
          if (Push-RelieTask -Title "[$k] $summary" -Due $due -Source $linkUrl -Project $targetProject) { $deadlinesPushed++ }
        }

        # Write individual issue file
        $commentsSection = ""
        if ($issue.fields.comment -and $issue.fields.comment.comments -and $issue.fields.comment.comments.Count -gt 0) {
          $commentsSection = "`n`n## Comments`n"
          foreach ($c in $issue.fields.comment.comments) {
            $cAuthor = $c.author.displayName
            $cDate = $c.created
            $cBody = $c.body
            $commentsSection += "`n### $cAuthor ($cDate)`n$cBody`n"
          }
        }

        $issueMd = @"
# ${k}: $summary

- **Type:** $type
- **Status:** $status
- **Priority:** $priority
- **Assignee:** $assignee
- **Reporter:** $reporter
- **Due Date:** $(if ($due) { $due } else { "None" })
- **Jira Link:** [$linkUrl]($linkUrl)

## Description
$desc
$commentsSection
"@
        Set-Content -Path (Join-Path $issuesDir "$k.md") -Value $issueMd -Encoding UTF8
      }

      # 3. Write README.md overview
      $now = (Get-Date).ToString("yyyy-MM-dd HH:mm:ss")
      $readmeContent = @"
# Jira Sync: $(if ($Project) { $Project } elseif ($Board) { "Board $Board" } else { "Assigned Tasks" })

_Last synced: ${now}_
_Jira Site: https://$($cfg.domain)_
_Total issues: ${pulledCount}_

| Key | Type | Summary | Status | Priority | Assignee | Due |
|---|---|---|---|---|---|---|
$($rows -join "`n")

---
_Individual tickets are stored in [issues/](./issues/)._
"@
      Set-Content -Path (Join-Path $destDir "README.md") -Value $readmeContent -Encoding UTF8

      @{
        ok = $true
        message = "Successfully pulled $pulledCount issues to $destDir"
        targetFolder = $destDir
        total = $pulledCount
        deadlinesPushed = $deadlinesPushed
      } | ConvertTo-Json -Compress
    }

    'transition' {
      if (-not $Key -or -not $To) { throw "transition requires -Key <issueKey> and -To <statusName>" }
      $transitions = Invoke-JiraApi -Method 'Get' -Endpoint "/rest/api/2/issue/$Key/transitions"
      $target = $transitions.transitions | Where-Object { $_.name -like "*$To*" -or $_.to.name -like "*$To*" } | Select-Object -First 1
      if (-not $target) {
        $valid = ($transitions.transitions | ForEach-Object { $_.name }) -join ', '
        throw "Transition '$To' not found for $Key. Available transitions: $valid"
      }
      $body = @{ transition = @{ id = $target.id } }
      Invoke-JiraApi -Method 'Post' -Endpoint "/rest/api/2/issue/$Key/transitions" -Body $body | Out-Null
      @{
        ok = $true
        message = "Transitioned $Key to '$($target.name)'."
        key = $Key
        status = $target.name
      } | ConvertTo-Json -Compress
    }

    'comment' {
      if (-not $Key -or -not $Text) { throw "comment requires -Key <issueKey> and -Text <commentText>" }
      $body = @{ body = $Text }
      $res = Invoke-JiraApi -Method 'Post' -Endpoint "/rest/api/2/issue/$Key/comment" -Body $body
      @{
        ok = $true
        message = "Added comment to $Key."
        key = $Key
        commentId = $res.id
      } | ConvertTo-Json -Compress
    }

    'create' {
      if (-not $Project -or -not $Summary) { throw "create requires -Project <key> and -Summary <text>" }
      $body = @{
        fields = @{
          project = @{ key = $Project }
          summary = $Summary
          issuetype = @{ name = $Type }
        }
      }
      if ($Description) { $body.fields.description = $Description }
      $res = Invoke-JiraApi -Method 'Post' -Endpoint "/rest/api/2/issue" -Body $body
      $cfg = Get-JiraConfig
      @{
        ok = $true
        message = "Created issue $($res.key)."
        key = $res.key
        link = "https://$($cfg.domain)/browse/$($res.key)"
      } | ConvertTo-Json -Compress
    }
  }
} catch {
  Fail $_.Exception.Message
}
