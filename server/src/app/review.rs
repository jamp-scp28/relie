//! Pre-merge preflight, independent code review orchestration, and bounded fix waves.
use super::{batches, e500, emit, gates, sessions, AppState, Error, Result};
use crate::domain::review::{
    compute_impact_risk_tier, compute_scope_drift, parse_review_block, FindingSeverity,
    ImpactDelta, OutcomeStatus, PreflightPacket, ReviewResult, ReviewVerdict, RiskTier,
    ScopeDrift, SecurityFinding, SecuritySeverity,
};
use crate::infra::{cli, codemap, db, plugins, preflight, security_scan, worktree};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const FIX_TASK_PREFIX: &str = "[Fix Round ";

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StartReviewRequest {
    pub profile: Option<String>,
    pub engine: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FixWaveRequest {
    #[serde(alias = "review_id")]
    pub review_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ReviewProfileInfo {
    pub name: String,
    pub description: String,
    pub file: PathBuf,
}

pub fn risk_tier_str(tier: RiskTier) -> &'static str {
    match tier {
        RiskTier::Low => "low",
        RiskTier::Medium => "medium",
        RiskTier::Critical => "critical",
    }
}

pub fn verdict_str(verdict: ReviewVerdict) -> &'static str {
    match verdict {
        ReviewVerdict::Approve => "APPROVE",
        ReviewVerdict::ApproveWithNotes => "APPROVE_WITH_NOTES",
        ReviewVerdict::ChangesRequested => "CHANGES_REQUESTED",
        ReviewVerdict::Block => "BLOCK",
    }
}

fn outcome_status_str(status: OutcomeStatus) -> &'static str {
    match status {
        OutcomeStatus::Met => "MET",
        OutcomeStatus::Partial => "PARTIAL",
        OutcomeStatus::Drifted => "DRIFTED",
        OutcomeStatus::Missing => "MISSING",
    }
}

fn severity_str(sev: FindingSeverity) -> &'static str {
    match sev {
        FindingSeverity::Blocker => "blocker",
        FindingSeverity::Important => "important",
        FindingSeverity::Minor => "minor",
    }
}

fn normalize_path_for_glob(raw: &str) -> String {
    let mut s = raw.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    s.trim_start_matches('/').to_string()
}

/// Matches a relative file path against a glob pattern supporting `*`, `**`, and `?`.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let pat_norm = normalize_path_for_glob(pattern);
    let path_norm = normalize_path_for_glob(path);
    if pat_norm.is_empty() || path_norm.is_empty() {
        return false;
    }
    let pat_segs: Vec<&str> = pat_norm.split('/').collect();
    let path_segs: Vec<&str> = path_norm.split('/').collect();
    match_segments(&pat_segs, &path_segs)
}

fn match_segments(pat: &[&str], path: &[&str]) -> bool {
    if pat.is_empty() {
        return path.is_empty();
    }
    if pat[0] == "**" {
        if pat.len() == 1 {
            return true;
        }
        for i in 0..=path.len() {
            if match_segments(&pat[1..], &path[i..]) {
                return true;
            }
        }
        return false;
    }
    if path.is_empty() {
        return false;
    }
    match_segment_chars(pat[0].as_bytes(), path[0].as_bytes()) && match_segments(&pat[1..], &path[1..])
}

fn match_segment_chars(pat: &[u8], text: &[u8]) -> bool {
    if pat.is_empty() {
        return text.is_empty();
    }
    if pat[0] == b'*' {
        for i in 0..=text.len() {
            if match_segment_chars(&pat[1..], &text[i..]) {
                return true;
            }
        }
        return false;
    }
    if text.is_empty() {
        return false;
    }
    (pat[0] == b'?' || pat[0] == text[0]) && match_segment_chars(&pat[1..], &text[1..])
}

/// Discovers available review skill profiles from the `code-review` plugin.
pub fn discover_profiles(ws: &Path) -> Vec<ReviewProfileInfo> {
    let from_scan = plugins::scan(ws)
        .into_iter()
        .find(|p| p.name == "code-review" && !p.skills.is_empty());
    let plugin = from_scan
        .or_else(|| {
            let p = plugins::read_plugin(&plugins::builtin_dir().join("code-review"), false);
            (!p.skills.is_empty()).then_some(p)
        })
        .unwrap_or_else(|| {
            let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins/code-review");
            plugins::read_plugin(&manifest_dir, false)
        });
    plugin
        .skills
        .into_iter()
        .map(|sk| ReviewProfileInfo {
            name: sk.name,
            description: sk.description,
            file: sk.file,
        })
        .collect()
}

pub fn list_profiles(s: &AppState) -> Value {
    let profiles: Vec<Value> = discover_profiles(&s.ws)
        .into_iter()
        .map(|p| {
            json!({
                "name": p.name,
                "description": p.description,
                "file": p.file.display().to_string(),
            })
        })
        .collect();
    json!({ "profiles": profiles })
}

pub fn list_reviews(s: &AppState, batch_id: i64) -> Result<Value> {
    let c = s.db.lock();
    let batch = db::get_batch_row(&c, batch_id)
        .map_err(e500)?
        .ok_or_else(|| Error::NotFound(format!("Batch #{batch_id} not found")))?;
    let reviews = db::list_batch_reviews(&c, batch_id).map_err(e500)?;
    let preflight = batch
        .preflight_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    Ok(json!({
        "batchId": batch_id,
        "status": batch.status,
        "riskTier": batch.risk_tier,
        "preflight": preflight,
        "reviews": reviews,
    }))
}

fn to_impact_delta(raw: &codemap::RawImpactDelta) -> ImpactDelta {
    let changed_symbols = raw
        .modified_symbols
        .iter()
        .map(|s| format!("{}:{} {}", s.file, s.line, s.name))
        .collect();
    let impacted_callers = raw
        .untouched_callers
        .iter()
        .map(|c| {
            if c.via_symbols.is_empty() {
                format!("{} (hop {})", c.file, c.hop)
            } else {
                format!("{} (hop {}, via {})", c.file, c.hop, c.via_symbols.join(", "))
            }
        })
        .collect();
    let mut impacted_files_set = BTreeSet::new();
    for c in &raw.untouched_callers {
        impacted_files_set.insert(c.file.clone());
    }
    for g in &raw.cochange_gaps {
        impacted_files_set.insert(g.missing_file.clone());
    }
    let mut hazards = Vec::new();
    for g in &raw.cochange_gaps {
        hazards.push(format!(
            "co-change gap: {} usually changes with {} ({}/{}, {:.0}%)",
            g.changed_file,
            g.missing_file,
            g.cochange_count,
            g.changed_file_commits,
            g.confidence * 100.0
        ));
    }
    for t in &raw.test_gaps {
        hazards.push(format!("test gap: {} ({})", t.changed_file, t.reason));
    }

    ImpactDelta {
        changed_symbols,
        impacted_callers,
        impacted_files: impacted_files_set.into_iter().collect(),
        breaking_changes: Vec::new(),
        hazards,
    }
}

fn to_security_findings(raw: &[security_scan::RawSecurityFinding]) -> Vec<SecurityFinding> {
    raw.iter()
        .enumerate()
        .map(|(idx, f)| {
            let severity = match (f.source, f.severity) {
                (security_scan::FindingSource::SecretScan, security_scan::FindingSeverity::Error) => {
                    SecuritySeverity::Critical
                }
                (_, security_scan::FindingSeverity::Error) => SecuritySeverity::High,
                (_, security_scan::FindingSeverity::Warning) => SecuritySeverity::Medium,
                (_, security_scan::FindingSeverity::Info | security_scan::FindingSeverity::Hint) => {
                    SecuritySeverity::Low
                }
            };
            SecurityFinding {
                id: format!("SEC-{}", idx + 1),
                severity,
                rule: f.rule_id.clone(),
                file: f.file.clone(),
                line: (f.line > 0).then_some(f.line),
                summary: f.message.clone(),
            }
        })
        .collect()
}

/// Builds a deterministic `PreflightPacket` from raw preflight signals, planned tasks, and repo config.
pub fn build_preflight_packet(
    batch: &db::BatchRow,
    tasks: &[db::BatchTaskRow],
    raw: &preflight::RawPreflight,
    cfg: &gates::ReviewConfig,
) -> PreflightPacket {
    let planned: Vec<String> = tasks
        .iter()
        .filter(|t| !t.title.starts_with(FIX_TASK_PREFIX))
        .flat_map(|t| t.owned_files.iter().cloned())
        .collect();
    let scope_drift = if planned.is_empty() {
        ScopeDrift::default()
    } else {
        compute_scope_drift(&planned, &raw.changed_files)
    };

    let critical_paths_hit: Vec<String> = raw
        .changed_files
        .iter()
        .filter(|f| cfg.critical_paths.iter().any(|pat| glob_match(pat, f)))
        .cloned()
        .collect();

    let impact_delta = raw.impact.as_ref().map(to_impact_delta);
    let security_findings = to_security_findings(&raw.security_findings);

    let verify_passed = raw.verify.as_ref().map(|v| v.passed);
    let verify_summary = raw.verify.as_ref().map(|v| {
        let mut s = format!("exit={:?} timed_out={}", v.exit_code, v.timed_out);
        if !v.output_tail.trim().is_empty() {
            s.push('\n');
            s.push_str(v.output_tail.trim());
        }
        s
    });

    let lines_changed = (raw.insertions + raw.deletions) as usize;
    let files_changed = raw.changed_files.len();
    let risk_tier = compute_impact_risk_tier(
        &critical_paths_hit,
        &scope_drift,
        impact_delta.as_ref(),
        &security_findings,
        files_changed,
        lines_changed,
        verify_passed,
    );

    let mut risk_reasons = Vec::new();
    if !critical_paths_hit.is_empty() {
        risk_reasons.push(format!("Critical paths hit: {}", critical_paths_hit.join(", ")));
    }
    if verify_passed == Some(false) {
        risk_reasons.push("Verification command failed".into());
    }
    let high_sec_count = security_findings
        .iter()
        .filter(|f| matches!(f.severity, SecuritySeverity::Critical | SecuritySeverity::High))
        .count();
    let med_sec_count = security_findings
        .iter()
        .filter(|f| matches!(f.severity, SecuritySeverity::Medium))
        .count();
    if high_sec_count > 0 {
        risk_reasons.push(format!("High/critical security findings: {high_sec_count}"));
    } else if med_sec_count > 0 {
        risk_reasons.push(format!("Medium security findings: {med_sec_count}"));
    }
    if let Some(ref imp) = impact_delta {
        if !imp.hazards.is_empty() || !imp.breaking_changes.is_empty() {
            risk_reasons.push(format!(
                "Impact hazards/breaking changes: {} hazards, {} breaking",
                imp.hazards.len(),
                imp.breaking_changes.len()
            ));
        } else if !imp.impacted_callers.is_empty() || !imp.impacted_files.is_empty() {
            risk_reasons.push(format!(
                "Blast radius: {} callers, {} impacted files",
                imp.impacted_callers.len(),
                imp.impacted_files.len()
            ));
        }
    }
    if lines_changed >= 800 || files_changed >= 20 {
        risk_reasons.push(format!("Large diff ({files_changed} files, {lines_changed} lines)"));
    } else if lines_changed >= 200 || files_changed >= 6 {
        risk_reasons.push(format!("Moderate diff ({files_changed} files, {lines_changed} lines)"));
    }
    if scope_drift.has_drift() {
        risk_reasons.push(format!(
            "Scope drift ({} unexpected, {} untouched)",
            scope_drift.unexpected_files.len(),
            scope_drift.untouched_files.len()
        ));
    }

    PreflightPacket {
        base_branch: batch.base_branch.clone(),
        integration_branch: batch.integration_branch.clone(),
        changed_files: raw.changed_files.clone(),
        insertions: raw.insertions as usize,
        deletions: raw.deletions as usize,
        scope_drift,
        critical_paths_hit,
        verify_cmd: cfg.verify_cmd.clone(),
        verify_passed,
        verify_summary,
        impact_delta,
        security_findings,
        risk_tier,
        risk_reasons,
    }
}

/// Runs deterministic preflight checks on a batch's integration branch and persists the packet + risk tier.
pub async fn run_and_persist_preflight(
    s: &AppState,
    batch: &db::BatchRow,
    tasks: &[db::BatchTaskRow],
    effective_worktree: &Path,
) -> Option<PreflightPacket> {
    if batch.repo_root.is_empty() || batch.integration_branch.is_empty() {
        return None;
    }
    let repo_cfg = gates::load_repo_config(&s.ws, &batch.repo_root);
    let repo_name = Path::new(&batch.repo_root)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("repo");
    let map_dir = codemap::map_dir(&s.ws, repo_name);
    let opts = preflight::PreflightOptions {
        verify_cmd: repo_cfg.review.verify_cmd.as_deref(),
        impact_analysis: repo_cfg.review.impact_analysis,
        impact_map_dir: repo_cfg.review.impact_analysis.then_some(map_dir.as_path()),
        security_scan: repo_cfg.review.security_scan,
        opengrep: repo_cfg.review.opengrep,
    };
    let raw = preflight::run_preflight(
        Path::new(&batch.repo_root),
        effective_worktree,
        &batch.base_branch,
        &batch.integration_branch,
        &opts,
    )
    .await;

    let pkt = build_preflight_packet(batch, tasks, &raw, &repo_cfg.review);
    let tier_str = risk_tier_str(pkt.risk_tier);
    if let Ok(json_str) = serde_json::to_string(&pkt) {
        let now = chrono::Utc::now().to_rfc3339();
        let c = s.db.lock();
        let _ = db::set_batch_preflight(&c, batch.id, &json_str, tier_str, &now);
        if let Some(g) = batch.goal_id {
            let _ = db::add_event(
                &c,
                g,
                "note",
                None,
                &format!(
                    "preflight for batch #{}: risk={} ({} files, +{} -{})",
                    batch.id,
                    tier_str,
                    pkt.changed_files.len(),
                    pkt.insertions,
                    pkt.deletions
                ),
                &now,
            );
        }
    }
    Some(pkt)
}

fn review_worktree_path(ws: &Path, repo_root: &str, batch_id: i64) -> PathBuf {
    let repo = Path::new(repo_root);
    let repo_name = repo
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    worktree::worktree_base(repo, Some(ws)).join(format!("{repo_name}-b{batch_id}-rev"))
}

fn replace_repo_dir(base_dirs: &[String], repo_root: &str, wt_str: &str) -> Vec<String> {
    let mut dirs = base_dirs.to_vec();
    let mut replaced = false;
    for d in &mut dirs {
        if d == repo_root {
            *d = wt_str.to_string();
            replaced = true;
        }
    }
    if !replaced {
        dirs.push(wt_str.to_string());
    }
    dirs
}

fn build_review_prompt(
    batch: &db::BatchRow,
    tasks: &[db::BatchTaskRow],
    round: i64,
    profile_name: &str,
    skill_md: &str,
    wt_str: &str,
) -> String {
    let mut out = format!(
        "You are an independent pre-merge code reviewer (Round {round}, profile `{profile_name}`) for Parallel Batch #{} (\"{}\").\n\n\
         Repository worktree (checked out at integration branch `{}`): `{wt_str}`\n\
         Base branch: `{}`\n\
         Integration branch: `{}`\n\
         Inspect the diff with `git diff {}..{}` and read the changed files.\n\
         Do NOT modify files, create commits, or spawn sub-sessions.\n\n",
        batch.id,
        batch.title,
        batch.integration_branch,
        batch.base_branch,
        batch.integration_branch,
        batch.base_branch,
        batch.integration_branch,
    );

    if let Some(ref exp) = batch.expected_result {
        if !exp.trim().is_empty() {
            out.push_str(&format!("## Expected Batch Result\n{}\n\n", exp.trim()));
        }
    }

    out.push_str("## Planned Tasks & Contracts\n");
    for t in tasks {
        out.push_str(&format!("- [W{}] #{} ({}) {}", t.wave, t.id, t.status, t.title));
        if !t.owned_files.is_empty() {
            out.push_str(&format!(" | owned_files: {}", t.owned_files.join(", ")));
        }
        if !t.expected_outcome.trim().is_empty() {
            out.push_str(&format!(" | expected_outcome: {}", t.expected_outcome.trim()));
        }
        out.push('\n');
    }
    out.push('\n');

    if let Some(ref preflight_raw) = batch.preflight_json {
        out.push_str("## Deterministic Preflight Packet\n```json\n");
        out.push_str(preflight_raw);
        out.push_str("\n```\n\n");
    }

    if !skill_md.trim().is_empty() {
        out.push_str("## Review Skill Instructions\n");
        out.push_str(skill_md.trim());
        out.push_str("\n\n");
    }

    out.push_str(
        "Remember: base every claim on observed files, diffs, or command output, and end your response with a single `<review-result>` JSON block.",
    );
    out
}

/// Starts an independent review session for `batch_id`.
pub async fn start_review(s: &AppState, batch_id: i64, req: StartReviewRequest) -> Result<Value> {
    static RSEQ: AtomicU64 = AtomicU64::new(0);
    let lock = batches::batch_lock(batch_id);
    let _guard = lock.lock().await;

    let (batch, tasks, reviews, source_meta) = {
        let c = s.db.lock();
        let b = db::get_batch_row(&c, batch_id)
            .map_err(e500)?
            .ok_or_else(|| Error::NotFound(format!("Batch #{batch_id} not found")))?;
        let t = db::list_batch_tasks(&c, batch_id).map_err(e500)?;
        let r = db::list_batch_reviews(&c, batch_id).map_err(e500)?;
        let meta = db::session_meta(&c, &b.source_session_id).ok();
        (b, t, r, meta)
    };

    if batch.status == "running" || tasks.iter().any(|t| t.status == "running" || t.status == "merging") {
        return Err(Error::Conflict("Batch is currently running".into()));
    }
    if batch.status == "merged" {
        return Err(Error::Conflict("Batch is already merged".into()));
    }
    if reviews.iter().any(|r| r.status == "running") {
        return Err(Error::Conflict("A review is already running for this batch".into()));
    }
    if batch.repo_root.is_empty() || batch.integration_branch.is_empty() {
        return Err(Error::Bad("Batch has no git integration branch".into()));
    }

    let repo_cfg = gates::load_repo_config(&s.ws, &batch.repo_root);
    let profiles = discover_profiles(&s.ws);
    let requested_profile = req
        .profile
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string);
    let profile_name = requested_profile
        .clone()
        .or_else(|| repo_cfg.review.default_profile.clone())
        .unwrap_or_else(|| "two-stage".into());

    let matched_profile = profiles.iter().find(|p| p.name == profile_name);
    if requested_profile.is_some() && matched_profile.is_none() {
        return Err(Error::Bad(format!("Unknown review profile \"{profile_name}\"")));
    }
    let skill_md = matched_profile
        .and_then(|p| std::fs::read_to_string(&p.file).ok())
        .unwrap_or_default();

    let engine = req
        .engine
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_string)
        .or_else(|| repo_cfg.review.reviewer_engine.clone())
        .or_else(|| source_meta.as_ref().map(|m| m.engine.clone()))
        .unwrap_or_else(|| s.settings.read().unwrap().engine.clone());
    if cli::acp_command(&engine, &[], None).is_none() {
        return Err(Error::Bad(format!("Unknown engine \"{engine}\"")));
    }
    let model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string)
        .or_else(|| repo_cfg.review.reviewer_model.clone())
        .or_else(|| {
            let same_engine = source_meta.as_ref().is_some_and(|m| m.engine == engine);
            if same_engine {
                source_meta.as_ref().and_then(|m| m.model.clone())
            } else {
                None
            }
        });

    let rev_wt = review_worktree_path(&s.ws, &batch.repo_root, batch_id);
    let r_clone = batch.repo_root.clone();
    let wt_clone = rev_wt.clone();
    let ws_clone = s.ws.clone();
    let int_br = batch.integration_branch.clone();
    tokio::task::spawn_blocking(move || {
        worktree::ensure_outside_workspace(&wt_clone, &ws_clone)?;
        worktree::attach_worktree(Path::new(&r_clone), &wt_clone, &int_br)
    })
    .await
    .map_err(e500)?
    .map_err(Error::Bad)?;

    let wt_str = rev_wt.display().to_string();
    let base_dirs = source_meta.as_ref().map(|m| m.dirs.as_slice()).unwrap_or(&[]);
    let rev_dirs = replace_repo_dir(base_dirs, &batch.repo_root, &wt_str);
    let round = reviews.iter().map(|r| r.round).max().unwrap_or(0) + 1;
    let prompt = build_review_prompt(&batch, &tasks, round, &profile_name, &skill_md, &wt_str);

    let now = chrono::Utc::now();
    let now_str = now.to_rfc3339();
    let session_id = format!("sess-{}-r{}", now.timestamp_millis(), RSEQ.fetch_add(1, Ordering::Relaxed) % 1000);
    let sess_title = format!("Review R{round} ({profile_name}): {}", batch.title);

    let review_id = {
        let c = s.db.lock();
        db::create_session(&c, &session_id, &sess_title, &engine, batch.project.as_deref(), &now_str).map_err(e500)?;
        db::set_dirs(&c, &session_id, &rev_dirs).map_err(e500)?;
        db::set_mcp(&c, &session_id, &[]).map_err(e500)?;
        if let Some(ref m) = model {
            db::set_model(&c, &session_id, Some(m)).map_err(e500)?;
        }
        db::set_lineage(&c, &session_id, batch.goal_id, Some(&batch.source_session_id), 1).map_err(e500)?;
        let rid = db::create_review(&c, batch_id, round, &profile_name, Some(&session_id), "running", &now_str).map_err(e500)?;
        db::update_batch_status(&c, batch_id, "reviewing", &now_str).map_err(e500)?;
        if let Some(g) = batch.goal_id {
            let _ = db::add_event(
                &c,
                g,
                "note",
                None,
                &format!("started review round {round} ({profile_name}) for batch #{batch_id}"),
                &now_str,
            );
        }
        rid
    };

    drop(_guard);
    sessions::emit_session(s, &session_id);
    emit(s, json!({ "type": "batches" }));
    emit(s, json!({ "type": "batch_review", "batchId": batch_id, "reviewId": review_id }));

    if let Err(e) = sessions::start_turn(s.clone(), session_id.clone(), prompt).await {
        let now_err = chrono::Utc::now().to_rfc3339();
        {
            let c = s.db.lock();
            let _ = db::update_review_result(&c, review_id, "failed", None, &e.to_string(), None, &now_err);
            let _ = db::update_batch_status(&c, batch_id, "completed", &now_err);
        }
        let r_clean = batch.repo_root.clone();
        let wt_clean = rev_wt.clone();
        let _ = tokio::task::spawn_blocking(move || worktree::remove_worktree(Path::new(&r_clean), &wt_clean)).await;
        emit(s, json!({ "type": "batches" }));
        emit(s, json!({ "type": "batch_review", "batchId": batch_id, "reviewId": review_id }));
        return Err(e);
    }

    let c = s.db.lock();
    let review = db::list_batch_reviews(&c, batch_id)
        .map_err(e500)?
        .into_iter()
        .find(|r| r.id == review_id);
    Ok(json!({ "review": review }))
}

/// Handles completion of a reviewer session: parses `<review-result>`, updates DB, and spawns a fix wave if configured.
pub async fn on_review_session_done(s: &AppState, session_id: &str, ok: bool, err_msg: Option<&str>) {
    let (review, batch, reply) = {
        let c = s.db.lock();
        let Some(rev) = db::find_review_by_session(&c, session_id).ok().flatten() else {
            return;
        };
        if rev.status != "running" {
            return;
        }
        let Some(b) = db::get_batch_row(&c, rev.batch_id).ok().flatten() else {
            return;
        };
        let reply = db::get_turns(&c, session_id)
            .ok()
            .and_then(|turns| {
                turns
                    .into_iter()
                    .rev()
                    .find(|t| t["role"].as_str() == Some("agent"))
                    .and_then(|t| t["text"].as_str().map(str::to_string))
            })
            .unwrap_or_default();
        (rev, b, reply)
    };

    if !batch.repo_root.is_empty() {
        let rev_wt = review_worktree_path(&s.ws, &batch.repo_root, batch.id);
        let r = batch.repo_root.clone();
        let _ = tokio::task::spawn_blocking(move || worktree::remove_worktree(Path::new(&r), &rev_wt)).await;
    }

    let now = chrono::Utc::now().to_rfc3339();
    if !ok {
        let summary = err_msg.unwrap_or("Review session failed");
        let c = s.db.lock();
        let _ = db::update_review_result(&c, review.id, "failed", None, summary, None, &now);
        let _ = db::update_batch_status(&c, batch.id, "completed", &now);
        drop(c);
        emit(s, json!({ "type": "batches" }));
        emit(s, json!({ "type": "batch_review", "batchId": batch.id, "reviewId": review.id }));
        return;
    }

    let parsed = match parse_review_block(&reply) {
        Ok(res) => res,
        Err(parse_err) => {
            let summary = format!("Failed to parse <review-result>: {parse_err}");
            let c = s.db.lock();
            let _ = db::update_review_result(&c, review.id, "failed", None, &summary, None, &now);
            let _ = db::update_batch_status(&c, batch.id, "completed", &now);
            if let Some(g) = batch.goal_id {
                let _ = db::add_event(&c, g, "note", None, &format!("review round {} for batch #{} failed: {summary}", review.round, batch.id), &now);
            }
            drop(c);
            emit(s, json!({ "type": "batches" }));
            emit(s, json!({ "type": "batch_review", "batchId": batch.id, "reviewId": review.id }));
            return;
        }
    };

    let v_str = verdict_str(parsed.verdict);
    let result_json = serde_json::to_string(&parsed).unwrap_or_else(|_| "{}".into());
    let summary = if parsed.summary.trim().is_empty() {
        format!("Verdict: {v_str}")
    } else {
        parsed.summary.trim().to_string()
    };

    {
        let c = s.db.lock();
        let _ = db::update_review_result(&c, review.id, "completed", Some(v_str), &summary, Some(&result_json), &now);
        if let Some(g) = batch.goal_id {
            let _ = db::add_event(
                &c,
                g,
                "note",
                None,
                &format!("review round {} for batch #{}: {v_str} — {summary}", review.round, batch.id),
                &now,
            );
        }
    }

    match parsed.verdict {
        ReviewVerdict::Approve | ReviewVerdict::ApproveWithNotes => {
            let removed = {
                let c = s.db.lock();
                let _ = db::update_batch_status(&c, batch.id, "completed", &now);
                let block_pattern = format!("[Gate] Review BLOCKED batch #{} (%", batch.id);
                c.execute(
                    "DELETE FROM proposals WHERE kind = 'gate' AND text LIKE ?1",
                    [&block_pattern],
                )
                .unwrap_or(0)
            };
            emit(s, json!({ "type": "batches" }));
            emit(s, json!({ "type": "batch_review", "batchId": batch.id, "reviewId": review.id }));
            if removed > 0 {
                emit(s, json!({ "type": "proposals" }));
            }
            emit(s, json!({ "type": "goals" }));
        }
        ReviewVerdict::Block => {
            let c = s.db.lock();
            let _ = db::update_batch_status(&c, batch.id, "blocked", &now);
            let gate_text = format!(
                "[Gate] Review BLOCKED batch #{} ({}) — {}",
                batch.id, batch.title, summary
            );
            let block_pattern = format!("[Gate] Review BLOCKED batch #{} (%", batch.id);
            let _ = c.execute(
                "DELETE FROM proposals WHERE kind = 'gate' AND text LIKE ?1",
                [&block_pattern],
            );
            let _ = c.execute(
                "INSERT INTO proposals (session_id, text, created_at, goal_id, kind) VALUES (?1, ?2, ?3, ?4, 'gate')",
                rusqlite::params![&batch.source_session_id, &gate_text, &now, batch.goal_id],
            );
            drop(c);
            emit(s, json!({ "type": "batches" }));
            emit(s, json!({ "type": "batch_review", "batchId": batch.id, "reviewId": review.id }));
            emit(s, json!({ "type": "proposals" }));
            emit(s, json!({ "type": "goals" }));
        }
        ReviewVerdict::ChangesRequested => {
            let max_fix_rounds = gates::load_repo_config(&s.ws, &batch.repo_root)
                .review
                .max_fix_rounds
                .unwrap_or(2);
            if (review.round as u32) <= max_fix_rounds {
                if let Err(e) = spawn_fix_wave_inner(s, batch.id, Some(review.id), true).await {
                    let now2 = chrono::Utc::now().to_rfc3339();
                    let c = s.db.lock();
                    let _ = db::update_batch_status(&c, batch.id, "changes_requested", &now2);
                    if let Some(g) = batch.goal_id {
                        let _ = db::add_event(&c, g, "note", None, &format!("auto-fix skipped for batch #{}: {e}", batch.id), &now2);
                    }
                    drop(c);
                    emit(s, json!({ "type": "batches" }));
                    emit(s, json!({ "type": "batch_review", "batchId": batch.id, "reviewId": review.id }));
                    emit(s, json!({ "type": "goals" }));
                }
            } else {
                let c = s.db.lock();
                let _ = db::update_batch_status(&c, batch.id, "changes_requested", &now);
                if let Some(g) = batch.goal_id {
                    let _ = db::add_event(
                        &c,
                        g,
                        "note",
                        None,
                        &format!(
                            "batch #{} exceeded max_fix_rounds ({max_fix_rounds}) at round {}; escalating",
                            batch.id, review.round
                        ),
                        &now,
                    );
                }
                drop(c);
                emit(s, json!({ "type": "batches" }));
                emit(s, json!({ "type": "batch_review", "batchId": batch.id, "reviewId": review.id }));
                emit(s, json!({ "type": "goals" }));
            }
        }
    }
}

/// Spawns a fix wave from the latest (or specified) completed review's actionable findings.
pub async fn spawn_fix_wave(s: &AppState, batch_id: i64, review_id: Option<i64>) -> Result<Value> {
    spawn_fix_wave_inner(s, batch_id, review_id, false).await
}

async fn spawn_fix_wave_inner(
    s: &AppState,
    batch_id: i64,
    review_id: Option<i64>,
    enforce_max_rounds: bool,
) -> Result<Value> {
    let lock = batches::batch_lock(batch_id);
    let _guard = lock.lock().await;

    let (batch, tasks, reviews) = {
        let c = s.db.lock();
        let b = db::get_batch_row(&c, batch_id)
            .map_err(e500)?
            .ok_or_else(|| Error::NotFound(format!("Batch #{batch_id} not found")))?;
        let t = db::list_batch_tasks(&c, batch_id).map_err(e500)?;
        let r = db::list_batch_reviews(&c, batch_id).map_err(e500)?;
        (b, t, r)
    };

    if batch.status == "running" || tasks.iter().any(|t| t.status == "running" || t.status == "merging") {
        return Err(Error::Conflict("Batch is currently running".into()));
    }
    if batch.status == "merged" {
        return Err(Error::Conflict("Batch is already merged".into()));
    }

    let review = if let Some(rid) = review_id {
        reviews
            .into_iter()
            .find(|r| r.id == rid)
            .ok_or_else(|| Error::NotFound(format!("Review #{rid} not found for batch #{batch_id}")))?
    } else {
        reviews
            .into_iter()
            .rev()
            .find(|r| r.result_json.is_some())
            .ok_or_else(|| Error::Bad("No completed review result available to fix".into()))?
    };

    if enforce_max_rounds {
        let max_fix_rounds = gates::load_repo_config(&s.ws, &batch.repo_root)
            .review
            .max_fix_rounds
            .unwrap_or(2);
        if (review.round as u32) > max_fix_rounds {
            return Err(Error::Conflict(format!(
                "Review round {} exceeds max_fix_rounds ({max_fix_rounds})",
                review.round
            )));
        }
    }

    let raw_json = review
        .result_json
        .as_deref()
        .ok_or_else(|| Error::Bad("Selected review has no parsed result".into()))?;
    let parsed: ReviewResult = serde_json::from_str(raw_json)
        .map_err(|e| Error::Bad(format!("Invalid review result JSON: {e}")))?;

    let mut actionable: Vec<_> = parsed
        .findings
        .iter()
        .filter(|f| matches!(f.severity, FindingSeverity::Blocker | FindingSeverity::Important))
        .collect();
    if actionable.is_empty() {
        actionable = parsed.findings.iter().collect();
    }
    let unmet_outcomes: Vec<_> = parsed
        .outcomes
        .iter()
        .filter(|o| o.status != OutcomeStatus::Met)
        .collect();

    if actionable.is_empty() && unmet_outcomes.is_empty() {
        return Err(Error::Bad("Review has no actionable findings or unmet outcomes".into()));
    }

    let mut owned_files_set = BTreeSet::new();
    for f in &actionable {
        let path_part = f.location.split(':').next().unwrap_or("").trim();
        if !path_part.is_empty() {
            owned_files_set.insert(normalize_path_for_glob(path_part));
        }
    }
    let owned_files: Vec<String> = owned_files_set.into_iter().collect();

    let mut prompt = format!(
        "Fix the issues identified in Code Review Round {} for Parallel Batch #{batch_id} (\"{}\").\n\n\
         Review summary: {}\n\n",
        review.round, batch.title, parsed.summary
    );

    if !unmet_outcomes.is_empty() {
        prompt.push_str("## Unmet / Drifted Outcomes\n");
        for o in &unmet_outcomes {
            prompt.push_str(&format!(
                "- [{}] {} — {}\n",
                outcome_status_str(o.status),
                o.expected,
                o.evidence
            ));
        }
        prompt.push('\n');
    }

    if !actionable.is_empty() {
        prompt.push_str("## Findings to Fix\n");
        for f in &actionable {
            prompt.push_str(&format!(
                "- [{}] {} ({}) at `{}`: {}\n  Suggested fix: {}\n",
                severity_str(f.severity),
                f.id,
                f.category,
                f.location,
                f.summary,
                f.suggested_fix
            ));
        }
        prompt.push('\n');
    }

    let verify_cmd = gates::load_repo_config(&s.ws, &batch.repo_root).review.verify_cmd;
    if let Some(ref cmd) = verify_cmd {
        prompt.push_str(&format!("Run `{cmd}` after applying fixes and verify it passes.\n"));
    }

    let next_wave = tasks.iter().map(|t| t.wave).max().unwrap_or(1) + 1;
    let next_ord = tasks.iter().map(|t| t.ord).max().unwrap_or(0) + 1;
    let fix_title = format!("{FIX_TASK_PREFIX}{}] Address review findings", review.round);
    let expected_outcome = format!("Resolve {} findings from review round {}", actionable.len(), review.round);
    let now = chrono::Utc::now().to_rfc3339();

    let task_id = {
        let c = s.db.lock();
        let tid = db::add_batch_task(
            &c,
            batch_id,
            next_ord,
            next_wave,
            &fix_title,
            &prompt,
            "",
            None,
            None,
            "queued",
            &now,
        )
        .map_err(e500)?;
        db::set_task_contract(&c, tid, &owned_files, &expected_outcome, &now).map_err(e500)?;
        db::update_batch_status(&c, batch_id, "running", &now).map_err(e500)?;
        if let Some(g) = batch.goal_id {
            let _ = db::add_event(
                &c,
                g,
                "note",
                None,
                &format!("spawned fix wave (W{next_wave}, task #{tid}) for batch #{batch_id} from review round {}", review.round),
                &now,
            );
        }
        tid
    };

    drop(_guard);
    emit(s, json!({ "type": "batches" }));
    emit(s, json!({ "type": "goals" }));

    batches::dispatch_ready(s, batch_id).await;

    Ok(json!({ "ok": true, "taskId": task_id, "wave": next_wave, "reviewId": review.id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_match_supports_wildcards_and_double_star() {
        assert!(glob_match("server/src/infra/db/**", "server/src/infra/db/batches.rs"));
        assert!(glob_match("server/src/infra/db/**", "./server\\src\\infra\\db\\mod.rs"));
        assert!(!glob_match("server/src/infra/db/**", "server/src/app/batches.rs"));
        assert!(glob_match("**/gates.rs", "server/src/app/gates.rs"));
        assert!(glob_match("*.rs", "lib.rs"));
        assert!(!glob_match("*.rs", "server/lib.rs"));
        assert!(glob_match("server/src/app/?.rs", "server/src/app/a.rs"));
    }

    fn test_state(tag: &str) -> AppState {
        let ws = std::env::temp_dir().join(format!("relie-review-app-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let conn = db::open(&ws).unwrap();
        AppState {
            ws,
            db: std::sync::Arc::new(parking_lot::Mutex::new(conn)),
            procs: Default::default(),
            events: tokio::sync::broadcast::channel(16).0,
            sse: Default::default(),
            mcp: Default::default(),
            port: 0,
            token: "t".into(), agent_token: "agent-t".into(), talk_token: "talk-t".into(), session_tokens: Default::default(),
            settings: Default::default(),
            approvals: Default::default(),
            queues: Default::default(),
            activity: Default::default(),
        }
    }

    #[test]
    fn list_profiles_discovers_builtin_code_review_profiles() {
        let s = test_state("profiles");
        let val = list_profiles(&s);
        let names: Vec<&str> = val["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p["name"].as_str())
            .collect();
        assert!(names.contains(&"two-stage"), "missing two-stage in {names:?}");
        assert!(names.contains(&"adversarial"));
        assert!(names.contains(&"silent-failure-hunter"));
        assert!(names.contains(&"test-and-contract"));
        let _ = std::fs::remove_dir_all(&s.ws);
    }

    #[test]
    fn build_preflight_packet_computes_drift_critical_paths_and_risk_tier() {
        let batch = db::BatchRow {
            id: 1,
            goal_id: None,
            source_session_id: "s0".into(),
            title: "B".into(),
            project: None,
            repo_root: "C:/repo".into(),
            base_branch: "main".into(),
            integration_branch: "relie/b1".into(),
            integration_worktree: String::new(),
            status: "completed".into(),
            max_concurrency: 2,
            expected_result: None,
            preflight_json: None,
            risk_tier: None,
        };
        let tasks = vec![db::BatchTaskRow {
            id: 10,
            batch_id: 1,
            ord: 0,
            wave: 1,
            title: "T1".into(),
            prompt: "p".into(),
            extra_context: String::new(),
            engine: None,
            model: None,
            status: "merged".into(),
            session_id: None,
            worktree_path: String::new(),
            branch_name: String::new(),
            error: None,
            owned_files: vec!["server/src/app/review.rs".into()],
            expected_outcome: "review module".into(),
        }];
        let raw = preflight::RawPreflight {
            changed_files: vec![
                "server/src/app/review.rs".into(),
                "server/src/infra/db/batches.rs".into(),
            ],
            insertions: 40,
            deletions: 5,
            verify: Some(preflight::VerifyResult {
                command: "cargo test".into(),
                passed: true,
                exit_code: Some(0),
                timed_out: false,
                output_tail: "ok".into(),
            }),
            ..Default::default()
        };
        let cfg = gates::ReviewConfig {
            critical_paths: vec!["server/src/infra/db/**".into()],
            verify_cmd: Some("cargo test".into()),
            ..Default::default()
        };

        let pkt = build_preflight_packet(&batch, &tasks, &raw, &cfg);
        assert_eq!(pkt.risk_tier, RiskTier::Critical);
        assert_eq!(pkt.critical_paths_hit, vec!["server/src/infra/db/batches.rs"]);
        assert_eq!(pkt.scope_drift.in_scope_files, vec!["server/src/app/review.rs"]);
        assert_eq!(pkt.scope_drift.unexpected_files, vec!["server/src/infra/db/batches.rs"]);
        assert!(pkt.verify_passed == Some(true));
    }

    #[test]
    fn build_preflight_packet_maps_impact_and_security_findings() {
        let batch = db::BatchRow {
            id: 2,
            goal_id: None,
            source_session_id: "s0".into(),
            title: "B2".into(),
            project: None,
            repo_root: "C:/repo".into(),
            base_branch: "main".into(),
            integration_branch: "relie/b2".into(),
            integration_worktree: String::new(),
            status: "completed".into(),
            max_concurrency: 2,
            expected_result: None,
            preflight_json: None,
            risk_tier: None,
        };
        let raw = preflight::RawPreflight {
            changed_files: vec!["src/auth.rs".into()],
            insertions: 10,
            deletions: 2,
            impact: Some(codemap::RawImpactDelta {
                changed_files: vec!["src/auth.rs".into()],
                modified_symbols: vec![codemap::ModifiedSymbol {
                    file: "src/auth.rs".into(),
                    name: "verify_token".into(),
                    line: 12,
                    scopes: vec![],
                }],
                untouched_callers: vec![codemap::UntouchedCaller {
                    file: "src/api.rs".into(),
                    hop: 1,
                    via_symbols: vec!["verify_token".into()],
                    defs: vec![],
                }],
                cochange_gaps: vec![],
                test_gaps: vec![],
            }),
            security_findings: vec![security_scan::RawSecurityFinding {
                rule_id: "aws-access-key".into(),
                source: security_scan::FindingSource::SecretScan,
                severity: security_scan::FindingSeverity::Error,
                file: "src/auth.rs".into(),
                line: 42,
                end_line: None,
                column: None,
                message: "AWS access key detected".into(),
                snippet: None,
                cwe: None,
            }],
            ..Default::default()
        };
        let cfg = gates::ReviewConfig::default();

        let pkt = build_preflight_packet(&batch, &[], &raw, &cfg);
        assert_eq!(pkt.risk_tier, RiskTier::Critical);
        let imp = pkt.impact_delta.expect("impact_delta expected");
        assert_eq!(imp.changed_symbols, vec!["src/auth.rs:12 verify_token"]);
        assert_eq!(imp.impacted_callers, vec!["src/api.rs (hop 1, via verify_token)"]);
        assert_eq!(imp.impacted_files, vec!["src/api.rs"]);
        assert_eq!(pkt.security_findings.len(), 1);
        assert_eq!(pkt.security_findings[0].id, "SEC-1");
        assert_eq!(pkt.security_findings[0].severity, SecuritySeverity::Critical);
        assert_eq!(pkt.security_findings[0].line, Some(42));
    }

    #[tokio::test]
    async fn on_review_session_done_respects_max_fix_rounds_and_spawns_fix_wave() {
        let s = test_state("fix-rounds");
        std::fs::create_dir_all(s.ws.join("maps/demo")).unwrap();
        std::fs::write(
            s.ws.join("maps/demo/repo.toml"),
            "[review]\nmax_fix_rounds = 1\n",
        )
        .unwrap();

        let (bid, r1_id, r2_id) = {
            let c = s.db.lock();
            db::create_session(&c, "s-src", "src", "codex", None, "t0").unwrap();
            let bid = db::create_batch(&c, None, "s-src", "Demo", None, "C:/repos/demo", "main", "relie/b1", 2, "t0").unwrap();
            db::add_batch_task(&c, bid, 0, 1, "Initial", "do it", "", None, None, "merged", "t0").unwrap();

            db::create_session(&c, "s-rev1", "rev1", "codex", None, "t1").unwrap();
            db::add_turn(
                &c,
                "s-rev1",
                "agent",
                r#"<review-result>{"verdict":"CHANGES_REQUESTED","summary":"Need null check","outcomes":[],"findings":[{"id":"F1","severity":"important","category":"bug","location":"server/src/app/review.rs:10","summary":"Missing check","suggested_fix":"Add guard"}]}</review-result>"#,
                "t1",
            )
            .unwrap();
            let r1 = db::create_review(&c, bid, 1, "two-stage", Some("s-rev1"), "running", "t1").unwrap();

            db::create_session(&c, "s-rev2", "rev2", "codex", None, "t2").unwrap();
            db::add_turn(
                &c,
                "s-rev2",
                "agent",
                r#"<review-result>{"verdict":"CHANGES_REQUESTED","summary":"Still broken","outcomes":[],"findings":[{"id":"F2","severity":"blocker","category":"bug","location":"server/src/app/review.rs:20","summary":"Still missing","suggested_fix":"Fix it"}]}</review-result>"#,
                "t2",
            )
            .unwrap();
            let r2 = db::create_review(&c, bid, 2, "two-stage", Some("s-rev2"), "running", "t2").unwrap();
            db::update_batch_status(&c, bid, "reviewing", "t1").unwrap();
            (bid, r1, r2)
        };

        // Round 1 <= max_fix_rounds (1): spawns fix wave (creates W2 queued task).
        // Note: dispatch_ready will fail to spawn ACP in unit test without repo, marking task failed or batch failed,
        // so we assert the fix task was created in W2 with expected contract.
        on_review_session_done(&s, "s-rev1", true, None).await;
        {
            let c = s.db.lock();
            let reviews = db::list_batch_reviews(&c, bid).unwrap();
            let r1 = reviews.iter().find(|r| r.id == r1_id).unwrap();
            assert_eq!(r1.status, "completed");
            assert_eq!(r1.verdict.as_deref(), Some("CHANGES_REQUESTED"));
            let tasks = db::list_batch_tasks(&c, bid).unwrap();
            assert_eq!(tasks.len(), 2);
            assert_eq!(tasks[1].wave, 2);
            assert!(tasks[1].title.starts_with("[Fix Round 1]"));
            assert_eq!(tasks[1].owned_files, vec!["server/src/app/review.rs"]);
            db::update_batch_status(&c, bid, "reviewing", "t2").unwrap();
        }

        // Round 2 > max_fix_rounds (1): does NOT spawn another fix wave; escalates as changes_requested.
        on_review_session_done(&s, "s-rev2", true, None).await;
        {
            let c = s.db.lock();
            let reviews = db::list_batch_reviews(&c, bid).unwrap();
            let r2 = reviews.iter().find(|r| r.id == r2_id).unwrap();
            assert_eq!(r2.status, "completed");
            assert_eq!(r2.verdict.as_deref(), Some("CHANGES_REQUESTED"));
            let tasks = db::list_batch_tasks(&c, bid).unwrap();
            assert_eq!(tasks.len(), 2, "must not spawn fix wave beyond max_fix_rounds");
            let b = db::get_batch_row(&c, bid).unwrap().unwrap();
            assert_eq!(b.status, "changes_requested");
        }

        let _ = std::fs::remove_dir_all(&s.ws);
    }
}
