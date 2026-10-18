# Skill: Git in Linked Repos
**Description:** Full git in repos the user linked with @name: branches, commits, history cleanup (squash, fixup, rebase, amend), stacked branches, worktrees, stash, pull/push incl. force-with-lease. Guarded wrapper, no raw git.

## Instructions
Git runs **only** through this tool, from the workspace root (never call `git` directly):

`git.ps1 <link> <op> [args]`  ·  in a worktree: `git.ps1 <link>:<worktree> <op> [args]`

`<link>` is the name the user mentioned, e.g. `my-app` for `@my-app`. It only works for repos linked to *this* task. If the tool says a link isn't available, tell the user to mention `@name` in the prompt.

| Need | Command |
|---|---|
| What changed / branch / rebase in progress | `<link> status` |
| History (count, branch or range optional) | `<link> log [n] [main..HEAD]` |
| Review changes | `<link> diff [--staged] [path]` · one commit: `<link> show <commit>` |
| Branches, remotes, recent HEAD moves | `<link> branches` · `<link> remotes` · `<link> reflog` |
| New branch (optionally from another) | `<link> new-branch feat/x [from]` |
| Switch / rename / delete | `<link> switch <b>` · `rename-branch [old] <new>` · `delete-branch <b> [force]` |
| Commit | `<link> commit "imperative summary" [file ...]` (no files = everything) |
| Stage only (conflicts, partial commits) | `<link> add <file ...>` |
| Fix the last commit | `<link> amend [file ...]` (same message) · `<link> reword "new message"` |
| Undo the last commit, keep its changes | `<link> undo` |
| Fold a change into an older commit | `<link> fixup <commit> [file ...]` (rewrites the branch) |
| Squash a branch to one commit | `<link> squash main "feat: what it does"` |
| Rebase / continue after conflicts | `<link> rebase main` · `rebase continue` · `rebase abort` · `rebase skip` |
| Merge | `<link> merge <b> [no-ff \| ff-only \| squash]` · `merge abort` |
| Pick / revert commits | `<link> cherry-pick <c ...>` (`continue`/`abort`) · `<link> revert <c>` |
| Move the branch back | `<link> reset <commit> [soft \| mixed \| hard]` (hard only on a clean tree) |
| Park work | `<link> stash ["msg"]` · `stash pop` · `stash list` · `stash apply/drop/show [n]` |
| Conflicted files | `<link> conflicts` |
| Remote | `<link> fetch` · `<link> pull [rebase]` · `<link> push [force] [branch ...]` |
| Worktrees | `<link> worktree add <name> [branch] [from]` · `worktree list` · `worktree remove <name> [force]` |

## Stacked branches
A stack is branches built on each other: `main ← feat/api ← feat/ui`.
- Build it: `new-branch feat/api`, commit; `new-branch feat/ui`, commit (each starts from the one below).
- Restack after main moves: switch to the **top** branch and `rebase main`. Every branch below in the stack moves with it (`--update-refs`).
- Fix a lower branch: from the top, `fixup <commit-in-lower-branch> [files]`; branches update together.
- Publish: `push force feat/api feat/ui` after a rebase (force-with-lease), plain `push feat/api feat/ui` otherwise.

## Worktrees
`worktree add hotfix fix/login main` makes `<repo>/.worktrees/hotfix` on a new branch `fix/login` from `main` (an existing branch is checked out as-is). Edit files there, run ops as `<link>:hotfix <op>`, and `worktree remove hotfix` when done. Use one to work on something else without touching the main checkout.

## Rules
1. **Look before you change:** `status` (and `diff` before committing) so you know what you're committing.
2. **Commit only what the task touched.** Pass the files explicitly.
3. Messages: short imperative summary, e.g. `Fix typo in README install steps`.
4. **Push only when the user asked for it.** Force-push only a branch you rewrote (rebase, squash, fixup, amend, reset) and only when asked to publish. `main`/`master` are never force-pushed; the tool refuses.
5. History rewrites (squash, fixup, rebase, reset, amend) are fine on your own branches. On a branch others already pulled, ask first.
6. Changes to `main`/`master` the user didn't ask for go on a `new-branch` first.
7. **Conflicts:** `status` + `conflicts`, edit the files to resolve, `add` them, `rebase continue` (or `cherry-pick continue`). If it's not clear how to resolve, `rebase abort` and report.
8. If anything is `REFUSED`, stop and report the message. Never work around it (no editing `.gitignore` just to get a commit through).
9. Lost something? `reflog` shows where HEAD was; `reset <hash>` or `new-branch rescue <hash>` gets it back.
10. Reply with what you did: branch(es), commit hashes + messages, and whether it was pushed.
