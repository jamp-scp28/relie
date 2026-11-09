# Jira Plugin

**Description:** Jira Cloud integration: inspect projects and boards, pull and organize tickets locally into structured Markdown, push task deadlines to Priorities, and transition issues.
**Version:** 1.0.0
**Mention:** @jira

## Capabilities
- **Board & Issue Pulling**: Mirrors active sprints, backlogs, or JQL searches into local Markdown trees with an overview index and per-ticket documentation.
- **Priorities Integration**: Pushes issue due dates straight into Relie's work priorities board with a reminder on the due day (one task per issue).
- **Issue Actions**: Transition ticket statuses, post comments, inspect details, and create new tickets.
- **Credentials**: Set up in the Plugins hub; the Atlassian email and API token are checked, then stored locally in `workspace/secrets/plugins/jira.json`.
