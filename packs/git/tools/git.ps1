# Git for Relie agents, limited to the linked folders this agent was given (@name in its prompt).
# Usage: git.ps1 <link>[:<worktree>] <op> [args...]      (op list: see the git skill)
# Rewrites history (rebase, squash, fixup, amend, reset, force push) with guard rails: force pushes use
# --force-with-lease and never hit main/master or the remote's default branch, a hard reset needs a clean tree,
# commits never carry secrets, nothing ever opens an editor.
# RELIE_LINKS (set by the Relie server per agent) maps link name -> folder. Prints plain text; exit 1 on refusal.
param(
  [Parameter(Mandatory)][string]$Link,
  [Parameter(Mandatory)][ValidateSet(
    'status', 'log', 'diff', 'show', 'branches', 'remotes', 'reflog', 'conflicts',
    'new-branch', 'switch', 'rename-branch', 'delete-branch',
    'add', 'commit', 'amend', 'reword', 'undo', 'squash', 'fixup',
    'rebase', 'merge', 'cherry-pick', 'revert', 'reset', 'stash',
    'fetch', 'pull', 'push', 'worktree')][string]$Op,
  [Parameter(ValueFromRemainingArguments)][string[]]$Rest = @()
)
# Not 'Stop': git writes normal progress to stderr, and PS 5.1 would turn that into a fatal error.
# Failures are caught by git's exit code instead.

function Fail($msg) { Write-Output "REFUSED: $msg"; exit 1 }

# Run git in the repo; output + exit code pass through.
function G { & git -C $repo @args 2>&1 | ForEach-Object { "$_" }; if ($LASTEXITCODE) { exit $LASTEXITCODE } }
# Quiet git, for checks: output only.
function Q { & git -C $repo @args 2>$null }

# Refs, paths and messages come from the agent: an argument starting with '-' would be read as a git option
# (--exec, --output, -c ...). Only the listed flags get through.
function Plain([string[]]$xs, [string[]]$flags = @()) {
  foreach ($x in $xs) { if ($x -like '-*' -and $flags -notcontains $x) { Fail "option '$x' isn't allowed here" } }
}
function Need($v, $what) { if (-not $v -or -not "$v".Trim()) { Fail $what } }

function Branch { (Q branch --show-current | Out-String).Trim() }
function Dirty { [bool](Q status --porcelain | Out-String).Trim() }

# Never commit secrets: unstage everything (files stay on disk) and stop.
function NoSecrets {
  $staged = @(Q diff --cached --name-only)
  $secret = $staged | Where-Object { $_ -match '(^|/)(\.env(\..*)?|id_rsa[^/]*|id_ed25519[^/]*|.*\.(pem|key|pfx|p12)|credentials[^/]*|secrets?\.[^/]+)$' }
  if ($secret) {
    Q reset -q | Out-Null
    Fail "these look like secrets, not committing: $($secret -join ', '). Commit specific files instead, or add them to .gitignore."
  }
  $staged
}
# No files: everything (commit), or only what's already staged (amend, fixup: $all = $false).
function Stage([string[]]$files, $all = $true) { if ($files.Count) { Plain $files; G add -- @files } elseif ($all) { G add -A } }

# Force pushes never go to the shared trunk.
function Protected($b) {
  $default = (Q symbolic-ref --short refs/remotes/origin/HEAD | Out-String).Trim() -replace '^origin/', ''
  $b -in @('main', 'master', $default) -and $b
}

# Nothing may wait on an editor or a password prompt: rebase/merge/revert keep their default messages.
$env:GIT_EDITOR = 'true'
$env:GIT_SEQUENCE_EDITOR = 'true'
$env:GIT_TERMINAL_PROMPT = '0'

$links = if ($env:RELIE_LINKS) { $env:RELIE_LINKS | ConvertFrom-Json } else { $null }
$name, $wt = $Link.TrimStart('@').ToLower() -split ':', 2
$repo = if ($links) { $links.$name } else { $null }
if (-not $repo) {
  $names = if ($links) { @($links.PSObject.Properties.Name) } else { @() }
  $known = if ($names.Count) { ($names | ForEach-Object { "@$_" }) -join ', ' } else { 'none' }
  Fail "@$name is not linked to this agent (linked: $known). Ask the user to mention @$name in the prompt."
}
$main = $repo
Q rev-parse --is-inside-work-tree | Out-Null
if ($LASTEXITCODE) { Fail "@$name ($repo) is not a git repository" }
# Worktrees live inside the linked folder (.worktrees/<name>), so the agent can edit them.
if ($wt) {
  if ($wt -notmatch '^[a-z0-9][a-z0-9._-]*$') { Fail "'$wt' is not a worktree name" }
  $repo = Join-Path $main ".worktrees\$wt"
  if (-not (Test-Path $repo)) { Fail "no worktree '$wt' (see: $name worktree list)" }
}

$a, $b, $c, $null = $Rest + @($null, $null, $null)
switch ($Op) {
  # ---------- read ----------
  'status' {
    G status --short --branch
    $gd = (Q rev-parse --absolute-git-dir | Out-String).Trim()
    if ((Test-Path (Join-Path $gd 'rebase-merge')) -or (Test-Path (Join-Path $gd 'rebase-apply'))) { 'A rebase is in progress: fix conflicts, add them, then rebase continue (or rebase abort).' }
  }
  'log' {
    # log [n] [range|branch]
    $n = if ($a -match '^\d+$') { $a } else { '20' }
    $range = @($Rest | Where-Object { $_ -notmatch '^\d+$' })
    Plain $range
    G log --oneline --decorate --graph -n $n @range
  }
  'diff' {
    Plain $Rest @('--staged', '--cached', '--stat', '--name-only')
    # Keep it readable for the agent: summary + first 400 lines.
    G diff --stat @Rest
    & git -C $repo diff @Rest 2>&1 | Select-Object -First 400 | ForEach-Object { "$_" }
  }
  'show' { Plain $Rest; & git -C $repo show --stat --patch @Rest 2>&1 | Select-Object -First 400 | ForEach-Object { "$_" } }
  'branches' { G branch -vv }
  'remotes' { G remote -v }
  'reflog' { G reflog -n 30 }
  'conflicts' { G diff --name-only --diff-filter=U }

  # ---------- branches ----------
  'new-branch' {
    # new-branch <name> [from]   (from: a branch/commit to start at, e.g. the branch below it in a stack)
    Need $a 'new-branch needs a branch name'
    Plain @($a, $b)
    Q check-ref-format --branch $a | Out-Null
    if ($LASTEXITCODE) { Fail "'$a' is not a valid branch name" }
    if ($b) { G switch -c $a $b } else { G switch -c $a }
  }
  'switch' { Need $a 'switch needs a branch'; Plain @($a); G switch $a }
  'rename-branch' {
    # rename-branch <new>  |  rename-branch <old> <new>
    Need $a 'rename-branch needs a name'
    Plain @($a, $b)
    if ($b) { G branch -m $a $b } else { G branch -m $a }
  }
  'delete-branch' {
    # delete-branch <name> [force]   (force: also when it isn't merged; the commits stay in the reflog)
    Need $a 'delete-branch needs a branch'
    Plain @($a)
    if ($a -eq (Branch)) { Fail "can't delete the branch you're on" }
    if ($b -eq 'force') { G branch -D $a } else { G branch -d $a }
  }

  # ---------- commits ----------
  'add' { Need $a 'add needs files (to stage resolved conflicts or a partial commit)'; Stage $Rest; G status --short }
  'commit' {
    Need $a 'commit needs a message: commit "what changed"'
    Stage @($Rest | Select-Object -Skip 1)
    if (-not @(NoSecrets).Count) { Fail 'nothing to commit' }
    G commit -m $a
    G log -1 --stat --oneline
  }
  'amend' {
    # amend [files...]: fold these (or the staged) changes into the last commit, same message
    Stage $Rest $false
    NoSecrets | Out-Null
    G commit --amend --no-edit
    G log -1 --stat --oneline
  }
  'reword' { Need $a 'reword needs the new message'; G commit --amend --only -m $a; G log -1 --oneline }
  'undo' { G reset --soft HEAD~1; 'Last commit undone; its changes are staged.'; G status --short }
  'squash' {
    # squash <base> "<message>": every commit after <base> becomes one
    Need $a 'squash needs a base (e.g. main) and a message'
    Need $b 'squash needs a message: squash main "what the branch does"'
    Plain @($a)
    Q merge-base --is-ancestor $a HEAD
    if ($LASTEXITCODE) { Fail "'$a' is not behind HEAD; rebase onto it first" }
    if (Dirty) { Fail 'uncommitted changes; commit or stash them first' }
    G reset --soft $(Q merge-base $a HEAD)
    NoSecrets | Out-Null
    G commit -m $b
    G log --oneline -n 3
  }
  'fixup' {
    # fixup <commit> [files...]: fold staged/given changes into an older commit, then rewrite the branch
    Need $a 'fixup needs the commit to fix'
    Plain @($a)
    # pin it now: "HEAD~1" would mean something else once the fixup commit lands
    $a = (Q rev-parse --verify "$a^{commit}" | Out-String).Trim()
    if (-not $a) { Fail 'no such commit' }
    Stage @($Rest | Select-Object -Skip 1) $false
    if (-not @(NoSecrets).Count) { Fail 'nothing to fold in: pass files or add them first' }
    G commit --fixup $a
    G rebase -i --autosquash --update-refs --autostash "$a~1"
    G log --oneline -n 10
  }

  # ---------- history ----------
  'rebase' {
    # rebase <onto> | continue | abort | skip     (--update-refs: stacked branches on top move along)
    Need $a 'rebase needs a branch to rebase onto, or continue / abort / skip'
    if ($a -in 'continue', 'abort', 'skip') { G rebase "--$a"; return }
    Plain @($a)
    if (Dirty) { Fail 'uncommitted changes; commit or stash them first' }
    G rebase --update-refs $a
    G log --oneline --decorate -n 15
  }
  'merge' {
    # merge <branch> [no-ff | ff-only | squash] | abort
    Need $a 'merge needs a branch'
    if ($a -eq 'abort') { G merge --abort; return }
    Plain @($a)
    $mode = if ($b) { @{ 'no-ff' = '--no-ff'; 'ff-only' = '--ff-only'; 'squash' = '--squash' }[$b] }
    if ($b -and -not $mode) { Fail "merge mode: no-ff, ff-only or squash" }
    if ($mode) { G merge --no-edit $mode $a } else { G merge --no-edit $a }
  }
  'cherry-pick' {
    Need $a 'cherry-pick needs commits, or continue / abort'
    if ($a -in 'continue', 'abort', 'skip') { G cherry-pick "--$a"; return }
    Plain $Rest
    G cherry-pick @Rest
  }
  'revert' { Need $a 'revert needs a commit'; Plain @($a); G revert --no-edit $a }
  'reset' {
    # reset <commit> [soft | mixed | hard]: move the branch; hard also drops working changes (only on a clean tree)
    Need $a 'reset needs a commit'
    Plain @($a)
    $mode = if ($b) { $b } else { 'mixed' }
    if ($mode -notin 'soft', 'mixed', 'hard') { Fail 'reset mode: soft, mixed or hard' }
    if ($mode -eq 'hard' -and (Dirty)) { Fail 'hard reset would lose uncommitted changes; commit or stash them first' }
    G reset "--$mode" $a
    G log --oneline -n 5
  }
  'stash' {
    # stash [push "<msg>" | pop | apply | drop | list | show]   (push includes untracked files)
    switch ($a) {
      { $_ -in $null, 'push' } { if ($b) { G stash push -u -m $b } else { G stash push -u } }
      'list' { G stash list }
      { $_ -in 'pop', 'apply', 'drop', 'show' } { Plain @($b); if ($b) { G stash $a $b } else { G stash $a } }
      default { Fail 'stash: push "<msg>", pop, apply, drop, list or show' }
    }
  }

  # ---------- remote ----------
  'fetch' { G fetch --prune }
  'pull' { if ($a -eq 'rebase') { G pull --rebase --autostash } else { G pull --ff-only } }
  'push' {
    # push [force] [branch...]: current branch by default; several for a stack; sets upstream the first time
    $force = $a -eq 'force'
    $branches = @($Rest | Where-Object { $_ -ne 'force' })
    Plain $branches
    if (-not $branches.Count) {
      $cur = Branch
      if (-not $cur) { Fail 'detached HEAD: switch to a branch first' }
      $branches = @($cur)
    }
    foreach ($br in $branches) {
      if ($force -and (Protected $br)) { Fail "won't force-push '$br' (shared trunk); push a branch and open a PR" }
      $flags = @()
      Q rev-parse --abbrev-ref --symbolic-full-name "$br@{u}" | Out-Null
      if ($LASTEXITCODE) { $flags += '-u' }
      if ($force) { $flags += '--force-with-lease' }
      G push @flags origin $br
    }
  }

  # ---------- worktrees ----------
  'worktree' {
    # worktree list | add <name> [branch] [from] | remove <name> [force]
    # A worktree is <link>/.worktrees/<name>; run any op in it as "<link>:<name> <op>".
    switch ($a) {
      { $_ -in $null, 'list' } { G worktree list }
      'add' {
        Need $b 'worktree add needs a name'
        if ($b -notmatch '^[A-Za-z0-9][A-Za-z0-9._-]*$') { Fail "'$b' is not a worktree name" }
        $branch, $from, $null = @($Rest | Select-Object -Skip 2) + @($null, $null)
        if (-not $branch) { $branch = $b }
        Plain @($branch, $from)
        $path = Join-Path $main ".worktrees\$($b.ToLower())"
        # keep .worktrees/ out of the repo's own status, locally
        $exclude = Join-Path (Q -C $main rev-parse --git-common-dir) 'info\exclude'
        if (-not (Select-String -Quiet -SimpleMatch '.worktrees/' -Path $exclude -ErrorAction SilentlyContinue)) {
          New-Item -ItemType Directory -Force (Split-Path $exclude) | Out-Null
          Add-Content $exclude '.worktrees/'
        }
        Q show-ref --verify --quiet "refs/heads/$branch"
        if (-not $LASTEXITCODE) { G worktree add $path $branch }
        elseif ($from) { G worktree add -b $branch $path $from }
        else { G worktree add -b $branch $path }
        "Worktree ready: $path  (use: $name`:$($b.ToLower()) <op>)"
      }
      'remove' {
        Need $b 'worktree remove needs a name'
        $path = Join-Path $main ".worktrees\$($b.ToLower())"
        if ($c -eq 'force') { G worktree remove --force $path } else { G worktree remove $path }
        G worktree prune
      }
      default { Fail 'worktree: list, add <name> [branch] [from], remove <name> [force]' }
    }
  }
}
