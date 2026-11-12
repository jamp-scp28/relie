# Jira API Plugin

**Description:** Jira REST fallback for what the Atlassian Rovo MCP (@atlassian) doesn't do: pull tickets into local Markdown, push deadlines to Priorities, boards and sprints. Everyday Jira/Confluence work goes through @atlassian.
**Version:** 1.0.0
**Mention:** @jira-api

## Capabilities
- **Board & Issue Pulling**: Mirrors active sprints, backlogs, or JQL searches into local Markdown trees with an overview index and per-ticket documentation.
- **Priorities Integration**: Pushes issue due dates straight into Relie's work priorities board with a reminder on the due day (one task per issue).
- **Issue Actions**: Create, update and delete issues and sub-tasks, assign them (me, a name, an email or nobody), transition statuses, set due dates, priorities and labels, and list, add, edit or delete comments.
- **Credentials**: Set up in the Plugins hub; the Atlassian email and API token are checked, then stored locally in `workspace/secrets/plugins/jira-api.json`.
