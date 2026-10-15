# Skill: Jira Integration (@jira)

**Mention:** @jira
**Description:** Connects to Jira: inspect projects and boards, pull and organize tickets locally into Markdown, push deadlines to Priorities, and update ticket statuses.

## Instructions
Jira runs **only** through the `jira.ps1` tool (its exact command is in your Tools list): `jira.ps1 <command> [arguments...]`.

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

## Authentication Setup
If `status` reports unconfigured or unauthorized, tell the user to connect Jira in Relie: **Packs hub → jira → Setup**
(domain, Atlassian email, and an API token from `https://id.atlassian.com/manage-profile/security/api-tokens`).
Relie checks the token and saves it in `workspace/secrets/packs/jira.json`.

Only if the user pastes the three values into the task themselves, run `jira.ps1 auth -Domain <domain> -Email <email> -Token <token>`.
Never echo the token back in your reply.

## What a `pull` does
When you run `jira.ps1 pull -Project <key>`:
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
