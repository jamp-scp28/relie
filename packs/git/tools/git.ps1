# Safe git for Relie agents, limited to the linked folders this agent was given (@name in its prompt).
# Usage: git.ps1 <link> <op> [args...]
#   status | log | diff [path] | branches            read
#   new-branch <name>                                 create + switch to a branch
#   commit "<message>" [files...]                     stage files (or everything) and commit
#   pull                                              fast-forward only, never rewrites history
#   push                                              current branch; sets upstream the first time; never forces
# RELIE_LINKS (set by the Relie server per agent) maps link name -> folder. Prints plain text; exit 1 on refusal.
param(
  [Parameter(Mandatory)][string]$Link,
  [Parameter(Mandatory)][ValidateSet('status', 'log', 'diff', 'branches', 'new-branch', 'commit', 'pull', 'push')][string]$Op,
  [Parameter(ValueFromRemainingArguments)][string[]]$Rest = @()
)
# Not 'Stop': git writes normal progress to stderr, and PS 5.1 would turn that into a fatal error.
# Failures are caught by git's exit code instead.

function Fail($msg) { Write-Output "REFUSED: $msg"; exit 1 }

# Run git in the repo; output + exit code pass through.
function G { & git -C $repo @args 2>&1 | ForEach-Object { "$_" }; if ($LASTEXITCODE) { exit $LASTEXITCODE } }

$links = if ($env:RELIE_LINKS) { $env:RELIE_LINKS | ConvertFrom-Json } else { $null }
$name = $Link.TrimStart('@').ToLower()
$repo = if ($links) { $links.$name } else { $null }
if (-not $repo) {
  $names = if ($links) { @($links.PSObject.Properties.Name) } else { @() }
  $known = if ($names.Count) { ($names | ForEach-Object { "@$_" }) -join ', ' } else { 'none' }
  Fail "@$name is not linked to this agent (linked: $known). Ask the user to mention @$name in the prompt."
}
& git -C $repo rev-parse --is-inside-work-tree 2>$null | Out-Null
if ($LASTEXITCODE) { Fail "@$name ($repo) is not a git repository" }

switch ($Op) {
  'status' { G status --short --branch }
  'log' { G log --oneline --decorate -n 20 }
  'branches' { G branch -vv }
  'diff' {
    # Keep it readable for the agent: summary + first 400 lines.
    G diff --stat @Rest
    & git -C $repo diff @Rest 2>&1 | Select-Object -First 400 | ForEach-Object { "$_" }
  }
  'new-branch' {
    $b = $Rest | Select-Object -First 1
    if (-not $b) { Fail 'new-branch needs a branch name' }
    & git -C $repo check-ref-format --branch $b 2>$null | Out-Null
    if ($LASTEXITCODE) { Fail "'$b' is not a valid branch name" }
    G switch -c $b
  }
  'commit' {
    $message = $Rest | Select-Object -First 1
    $files = @($Rest | Select-Object -Skip 1)
    if (-not $message -or -not $message.Trim()) { Fail 'commit needs a message: commit "what changed"' }
    if ($files.Count) { G add -- @files } else { G add -A }
    $staged = @(& git -C $repo diff --cached --name-only)
    if (-not $staged.Count) { Fail 'nothing to commit' }
    # Never commit secrets: unstage everything (files stay on disk) and stop.
    $secret = $staged | Where-Object { $_ -match '(^|/)(\.env(\..*)?|id_rsa[^/]*|id_ed25519[^/]*|.*\.(pem|key|pfx|p12)|credentials[^/]*|secrets?\.[^/]+)$' }
    if ($secret) {
      & git -C $repo reset -q | Out-Null
      Fail "these look like secrets, not committing: $($secret -join ', '). Commit specific files instead, or add them to .gitignore."
    }
    G commit -m $message
    G log -1 --stat --oneline
  }
  'pull' { G pull --ff-only }
  'push' {
    $branch = (& git -C $repo branch --show-current).Trim()
    if (-not $branch) { Fail 'detached HEAD: switch to a branch first' }
    & git -C $repo rev-parse --abbrev-ref --symbolic-full-name '@{u}' 2>$null | Out-Null
    if ($LASTEXITCODE) { G push -u origin $branch } else { G push }
  }
}
