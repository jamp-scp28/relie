# Skill: Code map
**Description:** Finds your way in a linked repo fast: its CODEMAP.md (key definitions with line numbers, kept fresh by Relie) and its ARCHITECTURE.md (what the parts are and how they fit). Builds the map, writes or updates ARCHITECTURE.md.

Two files, two jobs:

| | CODEMAP.md | ARCHITECTURE.md |
|---|---|---|
| Where | `workspace/maps/<link>/` (never in the repo) | the repo's root, committed with it |
| Says | **where** things are: the definitions the rest of the repo uses most, ranked, with line numbers | **why** and **how**: the parts, how a request flows through them, the rules the code follows |
| Written by | Relie, a parser (no tokens). Refreshed before every agent that gets the repo | an agent (you), following this skill |

When a repo has them, your prompt lists them next to the repo's path: `- "relie" (path: …) · map: maps/relie/CODEMAP.md · architecture: ARCHITECTURE.md`.

## Using them
1. **Before exploring a repo, read its ARCHITECTURE.md, then its CODEMAP.md.** Then go straight to the files and lines
   they point at, instead of listing folders and grepping around.
2. The map is fresh as of the start of your turn. Its `N│` line numbers are where the definition *was*; read the real
   file before editing, and expect them to drift once you (or the user) change the file.
3. The map shows what's used most, not everything. A definition that isn't there still exists: search for it.

## Tool
- `codemap.ps1 list`: linked repos, whether each has a map and an ARCHITECTURE.md.
- `codemap.ps1 build <link> [-Force] [-Tokens N]`: builds the map (the first time opts the repo in for automatic
  refreshes) or refreshes it now. Only files that changed are parsed; `-Force` parses all. `-Tokens` sets the budget
  (default 4096; bigger repos may want 6000-8000), kept for later refreshes.
- `codemap.ps1 show <link>`: prints the map.

Build one only when the user asks, or when you're about to do sizable work in a repo that has none (it's free and
takes a second or two). Languages: Rust, TypeScript/TSX, JavaScript, Python, C#, Go, Java.

## Write ARCHITECTURE.md
When the user asks (or the Architecture button sent you):
1. Read the code map, the README, the build files (Cargo.toml, package.json, *.csproj…), then the entry points and
   the most-referenced modules the map ranks first.
2. Write `ARCHITECTURE.md` at the repo root, **under 150 lines**, about what doesn't change every week:
   - one paragraph: what the program is and its main parts (processes, crates/packages, front/back);
   - a **code map by folder**: each important folder or module, one line on what it owns ("`server/src/app/`: use
     cases, one file per feature; no SQL here");
   - how one typical request or action flows end to end, naming the files;
   - invariants and conventions a newcomer would break (layering rules, where state lives, what must never happen);
   - where to start for common changes ("new API route: …").
   Name files and modules, not line numbers or signatures: those are the code map's job and they go stale.
3. Don't commit unless the user asked; say it's ready to review.

## Keeping ARCHITECTURE.md current
At the end of a task in a repo that has one, update it **only if your change made it wrong**: you added, removed or
renamed a module or folder, changed how a flow goes, or added a rule. A bug fix or a new function inside an existing
module doesn't touch it. Keep the edit to the lines that changed.
