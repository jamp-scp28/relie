# Background Jobs Plugin

**Description:** Schedule and manage recurring background tasks: run plugin tools (e.g. Jira sync, git pulls) or hire autonomous agents on an interval, automatically filed under projects in the Library.
**Version:** 1.0.0

## Capabilities
- **Script Jobs**: Cheap, zero-token recurring execution of installed plugin tools (such as pulling Jira tickets, syncing repositories, or backing up notes).
- **Agent Jobs**: Scheduled autonomous agent turns with a preconfigured prompt and @mentions for complex periodic research, reviews, or digest creation.
- **Project Filing**: Every job's output directory is created inside `library/<Project>/<job-name>` and linked automatically to the project in Relie. All markdown files and tickets are indexed into the project wiki.
- **Safe Approvals**: Jobs created by agents are held for user confirmation before their first run unless explicitly approved.
