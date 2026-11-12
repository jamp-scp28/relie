# Skill: Jira API (REST fallback)
**Description:** Jira REST fallback for what the Atlassian Rovo MCP doesn't cover: pull tickets into local Markdown, push deadlines to Priorities, boards and sprints.

## Rovo first, this tool second
The Atlassian Rovo MCP (`@atlassian`) is the main way to work with Jira and Confluence. When its tools are in your session, use them for searching, reading, creating, commenting on and transitioning issues.
Use `jira-api.ps1` only for:
- `pull` (local Markdown mirror) and pushing deadlines to Priorities: Relie-only features Rovo can't do.
- boards and sprints (`boards`, `pull -Board`): Rovo has no agile board API.
- anything else when Rovo has no tool for it, or isn't connected in this session.

## Instructions
Jira runs **only** through the `jira-api.ps1` tool (its exact command is in your Tools list): `jira-api.ps1 <command> [arguments...]`.

| User says | Command |
|---|---|
| "configure Jira", "log in to Jira with token..." | `auth -Domain <domain> -Email <email> -Token <token>` |
| "is Jira connected?", "check Jira status" | `status` |
| "list my Jira projects" | `projects` |
| "list Jira boards" | `boards` |
| "pull Jira board", "pull project PROJ", "organize Jira tickets locally" | `pull -Project <key>` or `pull -Board <id>` |
| "pull my assigned Jira tasks" | `pull -Jql "assignee = currentUser() AND status != Done"` |
| "show Jira ticket PROJ-123" | `issue -Key PROJ-123` |
| "search Jira issues for login bug" | `issues -Jql "text ~ 'login bug'"` |
| "move PROJ-123 to Done", "transition PROJ-123 to In Progress" | `transition -Key PROJ-123 -To Done` |
| "comment on PROJ-123: fixed in PR 42" | `comment -Key PROJ-123 -Text "fixed in PR 42"` |
| "create a task in PROJ: implement OAuth" | `create -Project PROJ -Summary "implement OAuth" -Type Task -Description "..."` |
| "add a subtask to PROJ-123: write tests" | `subtask -Parent PROJ-123 -Summary "write tests"` (finds the project's sub-task type itself) |
| "list the subtasks of PROJ-123" | `subtasks -Key PROJ-123` |
| "assign PROJ-123 to Ana", "assign it to me", "unassign PROJ-123" | `assign -Key PROJ-123 -Assignee "Ana"` / `-Assignee me` / `-Assignee none` |
| "who is Ana in Jira?" | `users -Query Ana` (gives the accountId when a name matches several people) |
| "rename PROJ-123", "set due date / priority / labels" | `update -Key PROJ-123 [-Summary ..] [-Description ..] [-Assignee ..] [-Priority High] [-Due 2026-12-01] [-Labels "a,b"] [-Parent KEY] [-Type ..]` |
| "show the comments on PROJ-123" | `comments -Key PROJ-123` (each has an `id`) |
| "edit / delete my comment on PROJ-123" | `comment-edit -Key PROJ-123 -CommentId <id> -Text "..."` / `comment-delete -Key PROJ-123 -CommentId <id>` |
| "delete PROJ-123" | `delete -Key PROJ-123` (add `-WithSubtasks` if it has sub-tasks) |

`create` and `subtask` also take `-Assignee`, `-Priority`, `-Due` and `-Labels`. In `update`, `-Due none`, `-Assignee none` and `-Labels none` clear the field.
`-Assignee` takes `me`, `none`, an email, a display name or an accountId; if a name is ambiguous the tool lists the matches, so ask the user which one.
**Deleting is permanent** (issues and comments): confirm with the user before `delete` or `comment-delete` unless they asked for that exact deletion.

## Authentication Setup
If `status` reports unconfigured or unauthorized, tell the user to connect Jira in Relie: **Plugins hub → jira → Setup**
(domain, Atlassian email, and an API token from `https://id.atlassian.com/manage-profile/security/api-tokens`).
Relie checks the token and saves it in `workspace/secrets/plugins/jira-api.json`.

Only if the user pastes the three values into the task themselves, run `jira-api.ps1 auth -Domain <domain> -Email <email> -Token <token>`.
Never echo the token back in your reply.

## What a `pull` does
When you run `jira-api.ps1 pull -Project <key>`:
- The tool mirrors the issues under `<working-folder>/jira/<project>/`:
  - `README.md`: Overview table with ticket keys, summaries, assignees, priorities, statuses, and links.
  - `issues/<KEY>.md`: Detailed Markdown file per ticket with full description, criteria, and recent comments.
  - **Deadlines to Priorities**: Issues with due dates go to Relie's **Priorities** board with a reminder at 08:00 that day. One task per issue: pulling again updates it, never duplicates it.
- If the user mentioned a linked folder (e.g. `@work`), pass `-Link work` and the files land there. Otherwise they land in `workspace/jira/<project>/`.

## Reply
Summarize cleanly:
- Total tickets pulled or updated.
- Grouping by status (To Do, In Progress, Done).
- Upcoming deadlines and assigned owners.
- The path of the local `README.md` and `issues/` folder.
