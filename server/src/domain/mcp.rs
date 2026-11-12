//! Domain model for Model Context Protocol (MCP) servers:
//! configurations, duplicate prevention rules, and translation to ACP stdio/http format.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;

fn default_stdio() -> String {
    "stdio".into()
}

fn default_relie_source() -> String {
    "relie".into()
}

/// A configured MCP server definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    pub name: String,
    #[serde(default = "default_stdio")]
    pub server_type: String, // "stdio", "http", "sse"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub env: HashMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, String>,
    #[serde(default = "default_relie_source")]
    pub source: String, // "relie", "claude", "claude.ai", "agy"
    #[serde(default)]
    pub read_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl McpServerConfig {
    /// Translates this MCP server into the ACP `session/new` (`mcpServers`) object, or `None` when it can't be
    /// expressed there (a claude.ai connector has no URL; claude loads those itself).
    ///
    /// ACP requires every field of the variant: `headers` (http/sse) and `args` + `env` (stdio) must be arrays even
    /// when empty, and stdio carries no `type`. Leaving one out fails `session/new` with "Invalid params"
    /// ("headers: expected array, received undefined", "command: expected string"...) and the whole turn dies.
    pub fn to_acp_value(&self) -> Option<Value> {
        let pairs = |m: &HashMap<String, String>| -> Vec<Value> {
            let mut v: Vec<_> = m.iter().map(|(k, v)| json!({ "name": k, "value": v })).collect();
            v.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
            v
        };
        if self.server_type == "http" || self.server_type == "sse" {
            let url = self.url.as_deref().map(str::trim).filter(|u| !u.is_empty())?;
            Some(json!({
                "type": self.server_type,
                "name": self.name,
                "url": url,
                "headers": pairs(&self.headers),
            }))
        } else {
            let command = self.command.as_deref().map(str::trim).filter(|c| !c.is_empty())?;
            Some(json!({
                "name": self.name,
                "command": command,
                "args": self.args,
                "env": pairs(&self.env),
            }))
        }
    }

    /// This server in Claude Code's own config format (the `~/.claude.json` shape), for servers whose original entry
    /// isn't at hand (Antigravity's). `None` when it has no URL or command (claude.ai connectors).
    pub fn to_claude_value(&self) -> Option<Value> {
        if self.server_type == "http" || self.server_type == "sse" {
            let url = self.url.as_deref().map(str::trim).filter(|u| !u.is_empty())?;
            let mut v = json!({ "type": self.server_type, "url": url });
            if !self.headers.is_empty() {
                v["headers"] = json!(self.headers);
            }
            Some(v)
        } else {
            let command = self.command.as_deref().map(str::trim).filter(|c| !c.is_empty())?;
            Some(json!({ "type": "stdio", "command": command, "args": self.args, "env": self.env }))
        }
    }
}

/// Reasons why adding an MCP server would cause a duplicate / conflict.
#[derive(Debug, PartialEq, Eq)]
pub enum DuplicateConflict {
    NameExists {
        name: String,
        source: String,
    },
    UrlExists {
        existing_name: String,
        source: String,
        url: String,
    },
    CommandExists {
        existing_name: String,
        source: String,
        command: String,
    },
}

impl std::fmt::Display for DuplicateConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NameExists { name, source } => {
                write!(f, "An MCP server named '{name}' already exists in {source}.")
            }
            Self::UrlExists {
                existing_name,
                source,
                url,
            } => {
                write!(
                    f,
                    "Endpoint '{url}' is already registered as '@{existing_name}' in {source}."
                )
            }
            Self::CommandExists {
                existing_name,
                source,
                command,
            } => {
                write!(
                    f,
                    "Command '{command}' is already registered as '@{existing_name}' in {source}."
                )
            }
        }
    }
}

/// Normalizes a URL for duplicate detection (lowercases scheme + host, strips trailing slash).
fn normalize_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        let (host_part, path_part) = match rest.split_once('/') {
            Some((h, p)) => (h.to_ascii_lowercase(), format!("/{p}")),
            None => (rest.to_ascii_lowercase(), String::new()),
        };
        format!("{}://{}{}", scheme.to_ascii_lowercase(), host_part, path_part)
    } else {
        trimmed.to_ascii_lowercase()
    }
}

/// Normalizes a command line (executable + args joined).
fn normalize_cmd(cmd: Option<&str>, args: &[String]) -> String {
    let mut parts = Vec::new();
    if let Some(c) = cmd.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(c.to_ascii_lowercase());
    }
    for a in args {
        let a_trim = a.trim();
        if !a_trim.is_empty() {
            parts.push(a_trim.to_string());
        }
    }
    parts.join(" ")
}

/// Checks whether `candidate` duplicates an already registered MCP server in `existing`.
pub fn check_duplicate(
    candidate: &McpServerConfig,
    existing: &[McpServerConfig],
) -> Result<(), DuplicateConflict> {
    let cand_name = candidate.name.trim();

    // 1. Exact name match (case-insensitive)
    if let Some(hit) = existing
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case(cand_name))
    {
        return Err(DuplicateConflict::NameExists {
            name: hit.name.clone(),
            source: hit.source.clone(),
        });
    }

    // 2. HTTP/SSE URL duplicate match
    if let Some(cand_url) = candidate.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        let cand_norm = normalize_url(cand_url);
        if let Some(hit) = existing.iter().find(|e| {
            e.url
                .as_deref()
                .map(normalize_url)
                .is_some_and(|u| u == cand_norm)
        }) {
            return Err(DuplicateConflict::UrlExists {
                existing_name: hit.name.clone(),
                source: hit.source.clone(),
                url: cand_url.to_string(),
            });
        }
    }

    // 3. Stdio command + args duplicate match
    let cand_cmd_norm = normalize_cmd(candidate.command.as_deref(), &candidate.args);
    if !cand_cmd_norm.is_empty() {
        if let Some(hit) = existing.iter().find(|e| {
            let hit_norm = normalize_cmd(e.command.as_deref(), &e.args);
            !hit_norm.is_empty() && hit_norm == cand_cmd_norm
        }) {
            return Err(DuplicateConflict::CommandExists {
                existing_name: hit.name.clone(),
                source: hit.source.clone(),
                command: cand_cmd_norm,
            });
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_name_duplicate_case_insensitive() {
        let existing = vec![McpServerConfig {
            name: "jira".into(),
            server_type: "sse".into(),
            command: None,
            args: vec![],
            env: HashMap::new(),
            url: Some("https://mcp.atlassian.com/v1/sse".into()),
            headers: HashMap::new(),
            source: "claude".into(),
            read_only: true,
            description: None,
        }];

        let cand = McpServerConfig {
            name: "JIRA".into(),
            server_type: "http".into(),
            command: None,
            args: vec![],
            env: HashMap::new(),
            url: Some("https://different.example.com".into()),
            headers: HashMap::new(),
            source: "relie".into(),
            read_only: false,
            description: None,
        };

        assert_eq!(
            check_duplicate(&cand, &existing),
            Err(DuplicateConflict::NameExists {
                name: "jira".into(),
                source: "claude".into(),
            })
        );
    }

    #[test]
    fn detects_url_duplicate_different_name() {
        let existing = vec![McpServerConfig {
            name: "atlassian".into(),
            server_type: "http".into(),
            command: None,
            args: vec![],
            env: HashMap::new(),
            url: Some("https://mcp.atlassian.com/v2/mcp/".into()),
            headers: HashMap::new(),
            source: "claude".into(),
            read_only: true,
            description: None,
        }];

        let cand = McpServerConfig {
            name: "my-jira".into(),
            server_type: "http".into(),
            command: None,
            args: vec![],
            env: HashMap::new(),
            url: Some("https://mcp.atlassian.com/v2/mcp".into()),
            headers: HashMap::new(),
            source: "relie".into(),
            read_only: false,
            description: None,
        };

        assert_eq!(
            check_duplicate(&cand, &existing),
            Err(DuplicateConflict::UrlExists {
                existing_name: "atlassian".into(),
                source: "claude".into(),
                url: "https://mcp.atlassian.com/v2/mcp".into(),
            })
        );
    }

    #[test]
    fn detects_command_duplicate() {
        let existing = vec![McpServerConfig {
            name: "magic".into(),
            server_type: "stdio".into(),
            command: Some("npx".into()),
            args: vec!["-y".into(), "@21st-dev/magic@latest".into()],
            env: HashMap::new(),
            url: None,
            headers: HashMap::new(),
            source: "claude".into(),
            read_only: true,
            description: None,
        }];

        let cand = McpServerConfig {
            name: "magic-duplicate".into(),
            server_type: "stdio".into(),
            command: Some("npx".into()),
            args: vec!["-y".into(), "@21st-dev/magic@latest".into()],
            env: HashMap::new(),
            url: None,
            headers: HashMap::new(),
            source: "relie".into(),
            read_only: false,
            description: None,
        };

        assert_eq!(
            check_duplicate(&cand, &existing),
            Err(DuplicateConflict::CommandExists {
                existing_name: "magic".into(),
                source: "claude".into(),
                command: "npx -y @21st-dev/magic@latest".into(),
            })
        );
    }

    #[test]
    fn serializes_to_acp_stdio_and_http() {
        let mut env = HashMap::new();
        env.insert("KEY".into(), "VAL".into());
        let stdio = McpServerConfig {
            name: "local".into(),
            server_type: "stdio".into(),
            command: Some("node".into()),
            args: vec!["server.js".into()],
            env,
            url: None,
            headers: HashMap::new(),
            source: "relie".into(),
            read_only: false,
            description: None,
        };
        let acp_val = stdio.to_acp_value().unwrap();
        assert_eq!(acp_val["name"], "local");
        assert_eq!(acp_val["command"], "node");
        assert_eq!(acp_val["env"][0]["name"], "KEY");
        assert_eq!(acp_val["env"][0]["value"], "VAL");
        assert!(acp_val.get("type").is_none(), "ACP stdio servers carry no type");

        // An OAuth HTTP server (Atlassian Rovo) has no headers in ~/.claude.json: ACP still needs `headers: []`.
        let http = McpServerConfig {
            name: "atlassian".into(),
            server_type: "http".into(),
            command: None,
            args: vec![],
            env: HashMap::new(),
            url: Some("https://mcp.atlassian.com/v2/mcp".into()),
            headers: HashMap::new(),
            source: "claude".into(),
            read_only: true,
            description: None,
        };
        let v = http.to_acp_value().unwrap();
        assert_eq!(v["type"], "http");
        assert_eq!(v["url"], "https://mcp.atlassian.com/v2/mcp");
        assert_eq!(v["headers"], json!([]));

        // Stdio with no env still sends `args: []` and `env: []`.
        let bare = McpServerConfig { command: Some("npx".into()), server_type: "stdio".into(), url: None, ..http.clone() };
        let v = bare.to_acp_value().unwrap();
        assert_eq!(v["args"], json!([]));
        assert_eq!(v["env"], json!([]));

        // A claude.ai connector (no URL) can't go through ACP at all.
        let cloud = McpServerConfig { url: None, source: "claude.ai".into(), ..http.clone() };
        assert!(cloud.to_acp_value().is_none());
        assert!(cloud.to_claude_value().is_none());

        // Claude's own format: headers left out when empty, so the OAuth token key (type+url+headers) matches
        // what `claude mcp add` saved.
        assert_eq!(http.to_claude_value().unwrap(), json!({ "type": "http", "url": "https://mcp.atlassian.com/v2/mcp" }));
        assert_eq!(bare.to_claude_value().unwrap(), json!({ "type": "stdio", "command": "npx", "args": [], "env": {} }));
    }
}
