# Skill: Git in Linked Repos
**Description:** Reads status/log/diff and creates branches, commits, pulls and pushes in repos the user linked with @name. Safe wrapper only, no force.

## Instructions
Git runs **only** through this tool, from the workspace root (never call `git` directly):

`git.ps1 <link> <op> [args]`

`<link>` is the name the user mentioned, e.g. `my-app` for `@my-app`. It only works for repos linked to *this* task. If the tool says a link isn't available, tell the user to mention `@name` in the prompt.

| Need | Command |
|---|---|
| What changed / which branch | `<link> status` |
| Recent history | `<link> log` |
| Review changes (optionally one path) | `<link> diff [path]` |
| Branches and their upstreams | `<link> branches` |
| Start work on a new branch | `<link> new-branch feat/short-name` |
| Commit | `<link> commit "imperative summary" [file ...]` |
| Update from remote | `<link> pull` (fast-forward only) |
| Publish | `<link> push` (current branch; sets upstream the first time) |

## Rules
1. **Look before you change:** run `status` (and `diff` before committing) so you know what you're committing.
2. **Commit only what the task touched.** Pass the files explicitly. Committing everything is allowed but sweeps in unrelated work.
3. Messages: short imperative summary, e.g. `Fix typo in README install steps`.
4. **Push only when the user asked for it** ("commit and push", "publish", "open it on GitHub"). Otherwise commit and tell them it's ready to push.
5. Changes to `main`/`master` the user didn't ask for go on a `new-branch` first.
6. If anything is `REFUSED` (secrets, invalid name, no upstream, rejected push), stop and report the message. Never work around it: no force, no reset, no editing `.gitignore` just to get a commit through.
7. If `pull` fails because histories diverged, report it. The user decides how to merge.
8. Reply with what you did: branch, commit hash + message, and whether it was pushed.
