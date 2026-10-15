# Skill: Projects
**Mention:** @projects
**Description:** Files linked folders, library files/folders and agent sessions under a project (its cubicle in the Office), when the user asks.

A project groups everything about one piece of work: its agents (sessions), linked folders (`@name`) and library
files or folders. Agents later hired with `p:Project` are told about all of it, and **get the project's linked
folders as if the user had @mentioned them**. So only file things the user asked you to.

## Tool
- `projects.ps1 list`: projects, what's already `filed` under each, `links`, `library` folders, open `sessions`.
- `projects.ps1 tag <link|library|session> <ref> <Project>`: ref is the link name, the path inside `library/`
  (file or folder, e.g. `taxes/2025`) or the session id. An empty project (`""`) takes it out.

## How
1. Run `list` first and match the user's words to what exists: a folder named like the project, a link whose path
   sits under the folder they mean, sessions whose titles are about it. Prefer a library folder over its files.
2. Reuse an existing project name (same spelling) unless the user names a new one. Names: letters, digits, `-`, `_`.
3. If a match is a guess, ask before tagging. Reply with a short list of what you filed where.
