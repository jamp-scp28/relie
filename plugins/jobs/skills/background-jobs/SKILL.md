# Skill: Background Jobs
**Description:** Schedules recurring background jobs (running plugin tools like Jira sync or hiring agents on a schedule), files their output under projects, and performs follow-up actions on generated tickets or documents.

Background jobs allow Relie to automatically run tasks on a schedule (e.g. every 5 minutes, every hour, once a day) without requiring manual interaction:
1. **Tool Jobs (Recommended for data pulling)**: Runs a plugin tool (like `jira-api.ps1 pull ...`) on an interval. Zero AI token cost, fast, predictable.
2. **Agent Jobs**: Spawns an autonomous agent session with a saved prompt and @mentions on an interval to perform recurring reasoning, triage, or analysis.

All outputs written by a job are automatically organized inside `library/<Project>/<job-name>/`, tagged to the project, and indexed in Relie's Library and Project Desk.

## Tool Commands
Use `jobs.ps1`:
- `jobs.ps1 list`: List all active jobs, their schedules, last run statuses, and available plugin tools.
- `jobs.ps1 add -Name <name> -EveryMin <min> [-Project <project>] [-Kind <tool|agent>] [-Tool <tool>] [-Args <args...>] [-Prompt <text>] [-OutDir <dir>] [-Approved]`:
  Creates a new scheduled background job.
- `jobs.ps1 run -Name <name>`: Triggers an immediate run of the job.
- `jobs.ps1 pause -Name <name>`: Pauses recurring execution.
- `jobs.ps1 resume -Name <name>`: Resumes a paused job.
- `jobs.ps1 approve -Name <name>`: Approves a job created with approval pending.
- `jobs.ps1 remove -Name <name>`: Deletes the job.
- `jobs.ps1 log -Name <name>`: Reads the log of the latest run.

## Common Workflows

### 1. Scheduling Recurring Jira Pulls for a Project
When the user asks to periodically fetch Jira tickets (e.g. open tickets, unassigned tickets, or sprint items):
```powershell
# Example: Pull tickets for project AGIL every 5 minutes and file under project AGIL
jobs.ps1 add -Name jira-agil-open -EveryMin 5 -Project AGIL -Tool jira-api.ps1 -Args @("pull", "-Project", "AGIL") -Approved
jobs.ps1 run -Name jira-agil-open
```
Or with custom JQL (e.g. only open tickets without work):
```powershell
jobs.ps1 add -Name jira-agil-todo -EveryMin 10 -Project AGIL -Tool jira-api.ps1 -Args @("pull", "-Project", "AGIL", "-Jql", "project = 'AGIL' AND status in ('To Do', 'Open') AND assignee is EMPTY ORDER BY created DESC") -Approved
jobs.ps1 run -Name jira-agil-todo
```

### 2. How the Output is Filed and Discovered
The job automatically writes:
- An overview table at `library/<Project>/<job-name>/README.md`
- Individual ticket markdown files at `library/<Project>/<job-name>/issues/<KEY>.md`
- Updates the project tag so it appears in the Relie UI under that Project's Library and Canvas Bento Desk.

### 3. Referencing and Batch-Processing Pulled Tickets
Once tickets are pulled:
1. The user and agents can reference them anytime:
   - "What new tickets arrived in @AGIL?"
   - Read `library/AGIL/jira-agil-open/README.md` or `library/AGIL/jira-agil-open/issues/`.
2. When the user says *"hey agent, for all those Jira tickets, do X, Y, Z"*:
   - List the files in `library/<Project>/<job-name>/issues/`
   - Read each ticket file to extract summary, requirements, and comments.
   - Execute the requested action (e.g. use `git.ps1` to branch, run tests, generate files).
   - If requested, update the ticket using `jira-api.ps1 comment -Key <KEY> -Text "..."` or `jira-api.ps1 transition -Key <KEY> -To "In Progress"`.
