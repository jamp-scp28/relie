//! Pure pre-merge review & gating domain types, deterministic risk/drift checks, and `<review-result>` parser.
//! No I/O (no git, processes, DB, or network).
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Per-repo `[review]` configuration (loaded from `maps/<link>/repo.toml`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewConfig {
    /// Glob patterns for high-risk paths (e.g. DB migrations, auth, gates).
    #[serde(alias = "critical_paths")]
    pub critical_paths: Vec<String>,
    /// Command to run on the integrated branch before merging.
    #[serde(alias = "verify_cmd")]
    pub verify_cmd: Option<String>,
    /// Whether to run `flowmap delta` on Rust/C# repositories.
    pub flowmap: bool,
    /// Auto-review trigger policy: `"off"`, `"critical"`, or `"always"`.
    #[serde(alias = "auto_review")]
    pub auto_review: String,
    /// Default review skill profile (e.g. `"two-stage"`).
    #[serde(alias = "default_profile")]
    pub default_profile: String,
    /// Optional cross-model engine override for the reviewer agent.
    #[serde(alias = "reviewer_engine")]
    pub reviewer_engine: Option<String>,
    /// Optional cross-model model override for the reviewer agent.
    #[serde(alias = "reviewer_model")]
    pub reviewer_model: Option<String>,
    /// Maximum automatic review-fix rounds before escalating to the supervisor.
    #[serde(alias = "max_fix_rounds")]
    pub max_fix_rounds: u32,
}

impl Default for ReviewConfig {
    fn default() -> Self {
        Self {
            critical_paths: Vec::new(),
            verify_cmd: None,
            flowmap: false,
            auto_review: "off".into(),
            default_profile: "two-stage".into(),
            reviewer_engine: None,
            reviewer_model: None,
            max_fix_rounds: 2,
        }
    }
}

/// Deterministic risk classification for a batch or branch preflight.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    #[serde(alias = "LOW", alias = "Low")]
    Low,
    #[serde(alias = "MEDIUM", alias = "Medium")]
    Medium,
    #[serde(alias = "CRITICAL", alias = "Critical")]
    Critical,
}

/// Comparison between planned `owned_files` and actual changed files on the integration branch.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ScopeDrift {
    pub in_scope_files: Vec<String>,
    pub unexpected_files: Vec<String>,
    pub untouched_files: Vec<String>,
}

impl ScopeDrift {
    /// True when any unexpected file was touched or any planned file was left untouched.
    pub fn has_drift(&self) -> bool {
        !self.unexpected_files.is_empty() || !self.untouched_files.is_empty()
    }
}

/// Behavioral blast-radius summary produced by `flowmap delta`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct FlowmapDelta {
    pub added_flows: Vec<String>,
    pub modified_flows: Vec<String>,
    pub removed_flows: Vec<String>,
    pub secondary_blast_radius: Vec<String>,
    pub hazards: Vec<String>,
}

/// Structural and behavioral impact summary computed across changed files/symbols.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ImpactDelta {
    #[serde(alias = "changed_symbols")]
    pub changed_symbols: Vec<String>,
    #[serde(alias = "impacted_callers")]
    pub impacted_callers: Vec<String>,
    #[serde(alias = "impacted_files")]
    pub impacted_files: Vec<String>,
    #[serde(alias = "breaking_changes")]
    pub breaking_changes: Vec<String>,
    pub hazards: Vec<String>,
}

/// Severity of a deterministic security or secret-scan finding.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum SecuritySeverity {
    #[serde(alias = "CRITICAL", alias = "Critical")]
    Critical,
    #[serde(alias = "HIGH", alias = "High")]
    High,
    #[default]
    #[serde(alias = "MEDIUM", alias = "Medium")]
    Medium,
    #[serde(alias = "LOW", alias = "Low")]
    Low,
}

/// Deterministic security or secret-scan finding attached to a preflight packet.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct SecurityFinding {
    pub id: String,
    pub severity: SecuritySeverity,
    pub rule: String,
    pub file: String,
    pub line: Option<usize>,
    pub summary: String,
}

/// Zero-LLM deterministic preflight summary attached to an integration branch before merge.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct PreflightPacket {
    pub base_branch: String,
    pub integration_branch: String,
    pub changed_files: Vec<String>,
    pub insertions: usize,
    pub deletions: usize,
    pub scope_drift: ScopeDrift,
    pub critical_paths_hit: Vec<String>,
    pub verify_cmd: Option<String>,
    pub verify_passed: Option<bool>,
    pub verify_summary: Option<String>,
    pub flowmap_delta: Option<FlowmapDelta>,
    #[serde(alias = "impact_delta")]
    pub impact_delta: Option<ImpactDelta>,
    #[serde(alias = "security_findings")]
    pub security_findings: Vec<SecurityFinding>,
    pub risk_tier: RiskTier,
    pub risk_reasons: Vec<String>,
}

impl Default for PreflightPacket {
    fn default() -> Self {
        Self {
            base_branch: String::new(),
            integration_branch: String::new(),
            changed_files: Vec::new(),
            insertions: 0,
            deletions: 0,
            scope_drift: ScopeDrift::default(),
            critical_paths_hit: Vec::new(),
            verify_cmd: None,
            verify_passed: None,
            verify_summary: None,
            flowmap_delta: None,
            impact_delta: None,
            security_findings: Vec::new(),
            risk_tier: RiskTier::Low,
            risk_reasons: Vec::new(),
        }
    }
}

/// Overall reviewer decision emitted in `<review-result>`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReviewVerdict {
    #[serde(alias = "approve", alias = "Approve")]
    Approve,
    #[serde(alias = "approve_with_notes", alias = "ApproveWithNotes")]
    ApproveWithNotes,
    #[serde(alias = "changes_requested", alias = "ChangesRequested")]
    ChangesRequested,
    #[serde(alias = "block", alias = "Block")]
    Block,
}

/// Status of an expected outcome in the reviewer's expected-vs-actual check.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OutcomeStatus {
    #[serde(alias = "met", alias = "Met")]
    Met,
    #[serde(alias = "partial", alias = "Partial")]
    Partial,
    #[serde(alias = "drifted", alias = "Drifted")]
    Drifted,
    #[default]
    #[serde(alias = "missing", alias = "Missing")]
    Missing,
}

/// One planned outcome compared against the actual diff.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct OutcomeCheck {
    #[serde(alias = "outcome")]
    pub expected: String,
    pub status: OutcomeStatus,
    #[serde(alias = "notes", alias = "actual")]
    pub evidence: String,
}

/// Severity of a structured review finding.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum FindingSeverity {
    #[serde(alias = "BLOCKER", alias = "Blocker")]
    Blocker,
    #[default]
    #[serde(alias = "IMPORTANT", alias = "Important")]
    Important,
    #[serde(alias = "MINOR", alias = "Minor")]
    Minor,
}

/// Actionable issue reported by an independent reviewer agent.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewFinding {
    pub id: String,
    pub severity: FindingSeverity,
    pub category: String,
    pub location: String,
    pub summary: String,
    #[serde(alias = "suggested_fix")]
    pub suggested_fix: String,
}

/// Parsed contents of a `<review-result>...</review-result>` JSON block.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewResult {
    pub verdict: ReviewVerdict,
    #[serde(default)]
    pub summary: String,
    #[serde(default, alias = "outcome_checks")]
    pub outcomes: Vec<OutcomeCheck>,
    #[serde(default)]
    pub findings: Vec<ReviewFinding>,
}

fn normalize_rel_path(raw: &str) -> String {
    let mut s = raw.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    s.trim_start_matches('/').to_string()
}

/// Compares `planned` owned files against `changed` files from git, normalizing separators and `./` prefixes.
pub fn compute_scope_drift(planned: &[String], changed: &[String]) -> ScopeDrift {
    let planned_set: BTreeSet<String> = planned.iter().map(|p| normalize_rel_path(p)).filter(|p| !p.is_empty()).collect();
    let changed_set: BTreeSet<String> = changed.iter().map(|p| normalize_rel_path(p)).filter(|p| !p.is_empty()).collect();

    let in_scope_files = changed_set.intersection(&planned_set).cloned().collect();
    let unexpected_files = changed_set.difference(&planned_set).cloned().collect();
    let untouched_files = planned_set.difference(&changed_set).cloned().collect();

    ScopeDrift { in_scope_files, unexpected_files, untouched_files }
}

/// Computes a deterministic `RiskTier` from preflight signals.
pub fn compute_risk_tier(
    critical_paths_hit: &[String],
    scope_drift: &ScopeDrift,
    flowmap_delta: Option<&FlowmapDelta>,
    files_changed: usize,
    lines_changed: usize,
    verify_passed: Option<bool>,
) -> RiskTier {
    let has_hazards = flowmap_delta.is_some_and(|d| !d.hazards.is_empty());
    if !critical_paths_hit.is_empty() || verify_passed == Some(false) || has_hazards || lines_changed >= 800 || files_changed >= 20 {
        return RiskTier::Critical;
    }

    let has_secondary_blast = flowmap_delta.is_some_and(|d| !d.secondary_blast_radius.is_empty() || !d.removed_flows.is_empty());
    if scope_drift.has_drift() || has_secondary_blast || lines_changed >= 200 || files_changed >= 6 {
        return RiskTier::Medium;
    }

    RiskTier::Low
}

/// Computes a deterministic `RiskTier` from preflight, impact-delta, and security-finding signals.
pub fn compute_impact_risk_tier(
    critical_paths_hit: &[String],
    scope_drift: &ScopeDrift,
    impact_delta: Option<&ImpactDelta>,
    security_findings: &[SecurityFinding],
    files_changed: usize,
    lines_changed: usize,
    verify_passed: Option<bool>,
) -> RiskTier {
    let has_critical_security = security_findings
        .iter()
        .any(|f| matches!(f.severity, SecuritySeverity::Critical | SecuritySeverity::High));
    let has_impact_hazards =
        impact_delta.is_some_and(|d| !d.hazards.is_empty() || !d.breaking_changes.is_empty());

    if !critical_paths_hit.is_empty()
        || verify_passed == Some(false)
        || has_critical_security
        || has_impact_hazards
        || lines_changed >= 800
        || files_changed >= 20
    {
        return RiskTier::Critical;
    }

    let has_medium_security =
        security_findings.iter().any(|f| matches!(f.severity, SecuritySeverity::Medium));
    let has_blast_radius = impact_delta
        .is_some_and(|d| !d.impacted_callers.is_empty() || !d.impacted_files.is_empty());

    if scope_drift.has_drift()
        || has_medium_security
        || has_blast_radius
        || lines_changed >= 200
        || files_changed >= 6
    {
        return RiskTier::Medium;
    }

    RiskTier::Low
}

/// Extracts and deserializes the last `<review-result>...</review-result>` JSON block from an agent reply.
pub fn parse_review_block(text: &str) -> Result<ReviewResult, String> {
    const OPEN: &str = "<review-result>";
    const CLOSE: &str = "</review-result>";

    let start = text.rfind(OPEN).ok_or_else(|| "missing <review-result> block".to_string())?;
    let end = text.rfind(CLOSE).ok_or_else(|| "missing </review-result> closing tag".to_string())?;
    let content_start = start + OPEN.len();
    if end < content_start {
        return Err("malformed <review-result> block: closing tag precedes opening tag".into());
    }

    let inner = strip_code_fence(text[content_start..end].trim());
    serde_json::from_str::<ReviewResult>(inner).map_err(|e| format!("invalid <review-result> JSON: {e}"))
}

fn strip_code_fence(s: &str) -> &str {
    let Some(rest) = s.strip_prefix("```") else {
        return s;
    };
    let after_lang = rest.find('\n').map(|i| &rest[i + 1..]).unwrap_or(rest);
    after_lang.trim().strip_suffix("```").map(str::trim).unwrap_or(after_lang.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_config_defaults_and_aliases() {
        let cfg = ReviewConfig::default();
        assert_eq!(cfg.auto_review, "off");
        assert_eq!(cfg.default_profile, "two-stage");
        assert_eq!(cfg.max_fix_rounds, 2);
        assert!(!cfg.flowmap);

        let snake_json = r#"{
            "critical_paths": ["server/src/infra/db/**"],
            "verify_cmd": "cargo test -q",
            "flowmap": true,
            "auto_review": "critical",
            "default_profile": "adversarial",
            "reviewer_engine": "claude",
            "reviewer_model": "opus",
            "max_fix_rounds": 3
        }"#;
        let parsed: ReviewConfig = serde_json::from_str(snake_json).unwrap();
        assert_eq!(parsed.critical_paths, vec!["server/src/infra/db/**"]);
        assert_eq!(parsed.verify_cmd.as_deref(), Some("cargo test -q"));
        assert!(parsed.flowmap);
        assert_eq!(parsed.auto_review, "critical");
        assert_eq!(parsed.default_profile, "adversarial");
        assert_eq!(parsed.reviewer_engine.as_deref(), Some("claude"));
        assert_eq!(parsed.reviewer_model.as_deref(), Some("opus"));
        assert_eq!(parsed.max_fix_rounds, 3);
    }

    #[test]
    fn scope_drift_normalizes_and_classifies() {
        let planned = vec!["./server/src/domain/review.rs".into(), "server\\src\\domain\\mod.rs".into(), "server/src/unused.rs".into()];
        let changed = vec!["server/src/domain/review.rs".into(), "server/src/domain/mod.rs".into(), "server/src/extra.rs".into()];

        let drift = compute_scope_drift(&planned, &changed);
        assert_eq!(drift.in_scope_files, vec!["server/src/domain/mod.rs", "server/src/domain/review.rs"]);
        assert_eq!(drift.unexpected_files, vec!["server/src/extra.rs"]);
        assert_eq!(drift.untouched_files, vec!["server/src/unused.rs"]);
        assert!(drift.has_drift());

        let clean = compute_scope_drift(&["a.rs".into()], &["./a.rs".into()]);
        assert!(!clean.has_drift());
    }

    #[test]
    fn risk_tier_classification() {
        let clean = ScopeDrift { in_scope_files: vec!["a.rs".into()], ..Default::default() };
        assert_eq!(compute_risk_tier(&[], &clean, None, 1, 40, Some(true)), RiskTier::Low);

        let drifted = ScopeDrift { unexpected_files: vec!["b.rs".into()], ..Default::default() };
        assert_eq!(compute_risk_tier(&[], &drifted, None, 2, 50, Some(true)), RiskTier::Medium);
        assert_eq!(compute_risk_tier(&[], &clean, None, 7, 100, Some(true)), RiskTier::Medium);
        assert_eq!(compute_risk_tier(&[], &clean, None, 2, 250, None), RiskTier::Medium);

        let blast = FlowmapDelta { secondary_blast_radius: vec!["flow_b".into()], ..Default::default() };
        assert_eq!(compute_risk_tier(&[], &clean, Some(&blast), 1, 20, Some(true)), RiskTier::Medium);

        assert_eq!(compute_risk_tier(&["server/src/app/gates.rs".into()], &clean, None, 1, 10, Some(true)), RiskTier::Critical);
        assert_eq!(compute_risk_tier(&[], &clean, None, 1, 10, Some(false)), RiskTier::Critical);
        let hazard = FlowmapDelta { hazards: vec!["dropped auth guard".into()], ..Default::default() };
        assert_eq!(compute_risk_tier(&[], &clean, Some(&hazard), 1, 10, Some(true)), RiskTier::Critical);
        assert_eq!(compute_risk_tier(&[], &clean, None, 25, 100, Some(true)), RiskTier::Critical);
        assert_eq!(compute_risk_tier(&[], &clean, None, 3, 900, Some(true)), RiskTier::Critical);
    }

    #[test]
    fn parse_review_block_handles_fenced_and_errors() {
        let reply = r#"
Looks mostly solid.

<review-result>
```json
{
  "verdict": "CHANGES_REQUESTED",
  "summary": "One silent error path needs handling.",
  "outcomes": [
    { "expected": "Domain types compile", "status": "MET", "evidence": "cargo test passed" }
  ],
  "findings": [
    {
      "id": "F1",
      "severity": "important",
      "category": "silent-failure",
      "location": "server/src/domain/review.rs:12",
      "summary": "Swallowed parse error",
      "suggested_fix": "Return Err with context"
    }
  ]
}
```
</review-result>
"#;
        let parsed = parse_review_block(reply).unwrap();
        assert_eq!(parsed.verdict, ReviewVerdict::ChangesRequested);
        assert_eq!(parsed.outcomes.len(), 1);
        assert_eq!(parsed.outcomes[0].status, OutcomeStatus::Met);
        assert_eq!(parsed.findings.len(), 1);
        assert_eq!(parsed.findings[0].severity, FindingSeverity::Important);
        assert_eq!(parsed.findings[0].suggested_fix, "Return Err with context");

        assert!(parse_review_block("no tags here").is_err());
        assert!(parse_review_block("<review-result>unclosed").is_err());
        assert!(parse_review_block("</review-result><review-result>{}").is_err());
        assert!(parse_review_block("<review-result>{not json}</review-result>").is_err());
    }

    #[test]
    fn preflight_packet_round_trip() {
        let pkt = PreflightPacket {
            base_branch: "main".into(),
            integration_branch: "relie/goal-88-b28".into(),
            changed_files: vec!["server/src/domain/review.rs".into()],
            insertions: 120,
            deletions: 5,
            impact_delta: Some(ImpactDelta {
                changed_symbols: vec!["compute_impact_risk_tier".into()],
                impacted_callers: vec!["build_preflight".into()],
                impacted_files: vec!["server/src/app/review.rs".into()],
                breaking_changes: Vec::new(),
                hazards: Vec::new(),
            }),
            security_findings: vec![SecurityFinding {
                id: "SEC-1".into(),
                severity: SecuritySeverity::High,
                rule: "hardcoded-secret".into(),
                file: "server/src/config.rs".into(),
                line: Some(42),
                summary: "Potential API token literal".into(),
            }],
            risk_tier: RiskTier::Low,
            ..Default::default()
        };
        let json = serde_json::to_string(&pkt).unwrap();
        let back: PreflightPacket = serde_json::from_str(&json).unwrap();
        assert_eq!(pkt, back);
    }

    #[test]
    fn impact_delta_and_security_finding_serde_aliases() {
        let impact_json = r#"{
            "changed_symbols": ["parse_token"],
            "impacted_callers": ["auth_middleware"],
            "impacted_files": ["server/src/auth.rs"],
            "breaking_changes": ["removed legacy field"],
            "hazards": ["auth bypass risk"]
        }"#;
        let impact: ImpactDelta = serde_json::from_str(impact_json).unwrap();
        assert_eq!(impact.changed_symbols, vec!["parse_token"]);
        assert_eq!(impact.impacted_callers, vec!["auth_middleware"]);
        assert_eq!(impact.impacted_files, vec!["server/src/auth.rs"]);
        assert_eq!(impact.breaking_changes, vec!["removed legacy field"]);
        assert_eq!(impact.hazards, vec!["auth bypass risk"]);

        let round_trip = serde_json::to_string(&impact).unwrap();
        assert!(round_trip.contains("changedSymbols"));
        assert_eq!(serde_json::from_str::<ImpactDelta>(&round_trip).unwrap(), impact);

        let finding_json = r#"{
            "id": "SEC-42",
            "severity": "CRITICAL",
            "rule": "sql-injection",
            "file": "server/src/db.rs",
            "line": 99,
            "summary": "Unparameterized query"
        }"#;
        let finding: SecurityFinding = serde_json::from_str(finding_json).unwrap();
        assert_eq!(finding.severity, SecuritySeverity::Critical);
        assert_eq!(finding.line, Some(99));

        let low_finding: SecurityFinding = serde_json::from_str(r#"{"severity":"Low"}"#).unwrap();
        assert_eq!(low_finding.severity, SecuritySeverity::Low);
        let default_finding: SecurityFinding = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(default_finding.severity, SecuritySeverity::Medium);
    }

    #[test]
    fn impact_risk_tier_classification() {
        let clean = ScopeDrift { in_scope_files: vec!["a.rs".into()], ..Default::default() };
        let low_impact = ImpactDelta {
            changed_symbols: vec!["helper".into()],
            ..Default::default()
        };
        let low_sec = vec![SecurityFinding {
            severity: SecuritySeverity::Low,
            ..Default::default()
        }];
        assert_eq!(
            compute_impact_risk_tier(&[], &clean, Some(&low_impact), &low_sec, 1, 40, Some(true)),
            RiskTier::Low
        );

        let caller_impact = ImpactDelta {
            impacted_callers: vec!["caller_fn".into()],
            ..Default::default()
        };
        assert_eq!(
            compute_impact_risk_tier(&[], &clean, Some(&caller_impact), &[], 1, 20, Some(true)),
            RiskTier::Medium
        );
        let med_sec = vec![SecurityFinding {
            severity: SecuritySeverity::Medium,
            ..Default::default()
        }];
        assert_eq!(
            compute_impact_risk_tier(&[], &clean, None, &med_sec, 1, 20, Some(true)),
            RiskTier::Medium
        );
        let drifted = ScopeDrift { unexpected_files: vec!["b.rs".into()], ..Default::default() };
        assert_eq!(
            compute_impact_risk_tier(&[], &drifted, None, &[], 2, 50, Some(true)),
            RiskTier::Medium
        );
        assert_eq!(
            compute_impact_risk_tier(&[], &clean, None, &[], 7, 100, Some(true)),
            RiskTier::Medium
        );
        assert_eq!(
            compute_impact_risk_tier(&[], &clean, None, &[], 2, 250, None),
            RiskTier::Medium
        );

        let breaking_impact = ImpactDelta {
            breaking_changes: vec!["changed public signature".into()],
            ..Default::default()
        };
        assert_eq!(
            compute_impact_risk_tier(&[], &clean, Some(&breaking_impact), &[], 1, 10, Some(true)),
            RiskTier::Critical
        );
        let hazard_impact = ImpactDelta {
            hazards: vec!["dropped auth guard".into()],
            ..Default::default()
        };
        assert_eq!(
            compute_impact_risk_tier(&[], &clean, Some(&hazard_impact), &[], 1, 10, Some(true)),
            RiskTier::Critical
        );
        let high_sec = vec![SecurityFinding {
            severity: SecuritySeverity::High,
            ..Default::default()
        }];
        assert_eq!(
            compute_impact_risk_tier(&[], &clean, None, &high_sec, 1, 10, Some(true)),
            RiskTier::Critical
        );
        let crit_sec = vec![SecurityFinding {
            severity: SecuritySeverity::Critical,
            ..Default::default()
        }];
        assert_eq!(
            compute_impact_risk_tier(&[], &clean, None, &crit_sec, 1, 10, Some(true)),
            RiskTier::Critical
        );
        assert_eq!(
            compute_impact_risk_tier(&["server/src/app/gates.rs".into()], &clean, None, &[], 1, 10, Some(true)),
            RiskTier::Critical
        );
        assert_eq!(
            compute_impact_risk_tier(&[], &clean, None, &[], 1, 10, Some(false)),
            RiskTier::Critical
        );
        assert_eq!(
            compute_impact_risk_tier(&[], &clean, None, &[], 25, 100, Some(true)),
            RiskTier::Critical
        );
        assert_eq!(
            compute_impact_risk_tier(&[], &clean, None, &[], 3, 900, Some(true)),
            RiskTier::Critical
        );
    }
}
