//! Compact Decision Packet card rendered inside a batch card (`session.rs`).
//!
//! Displays deterministic preflight signals (risk tier badge, scope drift, verify status,
//! Impact delta), the latest independent review round, clickable finding checkboxes, and
//! **Spin Reviewer** / **Fix Selected** actions.

use crate::console::model::{
    BatchReviewRow, BatchRow, ConsoleEvent, ConsoleSink, GoalUiAction, ImpactDelta,
    PreflightPacket, ReviewFinding, RiskTier, SecurityFinding, SecuritySeverity,
};
use gpui::{div, prelude::*, px, rgb, ClickEvent, FontWeight, Hsla, MouseButton, SharedString};
use std::collections::BTreeSet;

const BG_WELL: u32 = 0x020617;
const TEXT_PRIMARY: u32 = 0xF1F5F9;
const TEXT_BODY: u32 = 0xE2E8F0;
const TEXT_MUTED: u32 = 0x94A3B8;
const TEXT_FAINT: u32 = 0x64748B;

const ACCENT_SKY: u32 = 0x38BDF8;
const ACCENT_EMERALD: u32 = 0x34D399;
const ACCENT_AMBER: u32 = 0xFBBF24;
const ACCENT_ROSE: u32 = 0xFB7185;
const ACCENT_VIOLET: u32 = 0xA78BFA;

#[inline]
fn alpha(hex: u32, a: f32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    c.a = a.clamp(0.0, 1.0);
    c
}

#[inline]
fn mono_font() -> &'static str {
    "Cascadia Mono"
}

fn truncate_chars(s: &str, max: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn pill(label: impl Into<SharedString>, fg: u32, bg_hex: u32, border_hex: u32) -> gpui::Div {
    div()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(px(6.0))
        .bg(alpha(bg_hex, 0.16))
        .border_1()
        .border_color(alpha(border_hex, 0.42))
        .font_family(mono_font())
        .text_size(px(9.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .child(label.into())
}

fn action_btn(
    id: (&'static str, usize),
    label: impl Into<SharedString>,
    accent: Option<u32>,
    filled: bool,
    disabled: bool,
    on_press: impl Fn() + 'static,
) -> gpui::Stateful<gpui::Div> {
    let base = div()
        .id(id)
        .px(px(9.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .border_1()
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(label.into());

    let styled = if disabled {
        base.bg(alpha(0xFFFFFF, 0.03))
            .border_color(alpha(0xFFFFFF, 0.08))
            .text_color(alpha(TEXT_MUTED, 0.45))
    } else if let Some(c) = accent {
        if filled {
            base.bg(alpha(c, 0.88))
                .border_color(alpha(c, 0.95))
                .text_color(rgb(BG_WELL))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(c)))
        } else {
            base.bg(alpha(c, 0.14))
                .border_color(alpha(c, 0.42))
                .text_color(rgb(c))
                .cursor_pointer()
                .hover(move |s| s.bg(alpha(c, 0.24)).border_color(alpha(c, 0.68)))
        }
    } else {
        base.bg(alpha(0xFFFFFF, 0.05))
            .border_color(alpha(0xFFFFFF, 0.12))
            .text_color(rgb(TEXT_BODY))
            .cursor_pointer()
            .hover(|s| s.bg(alpha(0xFFFFFF, 0.10)).border_color(alpha(0xFFFFFF, 0.22)))
    };

    styled
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(!disabled, |d| {
            d.on_click(move |_: &ClickEvent, _window, _cx| {
                on_press();
            })
        })
}

fn risk_badge_style(tier: Option<RiskTier>) -> (&'static str, u32) {
    match tier {
        Some(RiskTier::Low) => ("LOW RISK", ACCENT_EMERALD),
        Some(RiskTier::Medium) => ("MEDIUM RISK", ACCENT_AMBER),
        Some(RiskTier::Critical) => ("CRITICAL RISK", ACCENT_ROSE),
        None => ("UNASSESSED", TEXT_MUTED),
    }
}

fn verdict_badge_style(review: &BatchReviewRow) -> (String, u32) {
    let status = review.status.trim().to_ascii_lowercase();
    if status == "running" {
        return (format!("R{} · RUNNING", review.round), ACCENT_SKY);
    }
    if let Some(v) = review.verdict.as_deref().filter(|s| !s.trim().is_empty()) {
        let upper = v.trim().to_ascii_uppercase();
        let color = match upper.as_str() {
            "APPROVE" => ACCENT_EMERALD,
            "APPROVE_WITH_NOTES" => ACCENT_SKY,
            "CHANGES_REQUESTED" => ACCENT_AMBER,
            "BLOCK" => ACCENT_ROSE,
            _ => ACCENT_VIOLET,
        };
        return (format!("R{} · {upper}", review.round), color);
    }
    let color = if status == "failed" { ACCENT_ROSE } else { TEXT_MUTED };
    (format!("R{} · {}", review.round, status.to_ascii_uppercase()), color)
}

fn finding_key(idx: usize, f: &ReviewFinding) -> String {
    if f.id.trim().is_empty() {
        format!("idx-{idx}")
    } else {
        f.id.trim().to_string()
    }
}

fn severity_style(severity: &str) -> (&'static str, u32) {
    match severity.trim().to_ascii_lowercase().as_str() {
        "blocker" => ("BLOCKER", ACCENT_ROSE),
        "important" => ("IMPORTANT", ACCENT_AMBER),
        _ => ("MINOR", TEXT_MUTED),
    }
}

fn render_preflight_strip(pf: &PreflightPacket) -> gpui::Div {
    let drift_pill = if pf.scope_drift.has_drift() {
        pill(
            format!(
                "Drift: +{} unexp / {} untouched",
                pf.scope_drift.unexpected_files.len(),
                pf.scope_drift.untouched_files.len()
            ),
            ACCENT_AMBER,
            ACCENT_AMBER,
            ACCENT_AMBER,
        )
    } else {
        pill(
            format!("In scope ({})", pf.scope_drift.in_scope_files.len()),
            ACCENT_EMERALD,
            ACCENT_EMERALD,
            ACCENT_EMERALD,
        )
    };

    let (verify_label, verify_color) = match pf.verify_passed {
        Some(true) => ("✓ Verify passed".to_string(), ACCENT_EMERALD),
        Some(false) => ("✕ Verify failed".to_string(), ACCENT_ROSE),
        None => ("Verify: n/a".to_string(), TEXT_MUTED),
    };

    let mut strip = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(5.0))
        .child(pill(
            format!(
                "{} files · +{} -{}",
                pf.changed_files.len(),
                pf.insertions,
                pf.deletions
            ),
            TEXT_BODY,
            TEXT_MUTED,
            TEXT_MUTED,
        ))
        .child(drift_pill)
        .child(pill(verify_label, verify_color, verify_color, verify_color));

    if !pf.critical_paths_hit.is_empty() {
        strip = strip.child(pill(
            format!("{} critical path(s)", pf.critical_paths_hit.len()),
            ACCENT_ROSE,
            ACCENT_ROSE,
            ACCENT_ROSE,
        ));
    }

    if let Some(imp) = &pf.impact_delta {
        strip = strip.child(render_impact_pill(imp));
    }

    if !pf.security_findings.is_empty() {
        strip = strip.child(render_security_pill(&pf.security_findings));
    }

    strip
}

fn impact_pill_spec(imp: &ImpactDelta) -> (String, u32) {
    let color = if !imp.hazards.is_empty() || !imp.breaking_changes.is_empty() {
        ACCENT_ROSE
    } else if !imp.impacted_callers.is_empty() || !imp.impacted_files.is_empty() {
        ACCENT_AMBER
    } else {
        ACCENT_SKY
    };
    let label = format!(
        "Impact: {} syms · {} callers · {} files · {} break · {} hazards",
        imp.changed_symbols.len(),
        imp.impacted_callers.len(),
        imp.impacted_files.len(),
        imp.breaking_changes.len(),
        imp.hazards.len()
    );
    (label, color)
}

fn render_impact_pill(imp: &ImpactDelta) -> gpui::Div {
    let (label, color) = impact_pill_spec(imp);
    pill(label, color, color, color)
}

fn security_pill_spec(findings: &[SecurityFinding]) -> (String, u32) {
    let high_plus = findings
        .iter()
        .filter(|f| matches!(f.severity, SecuritySeverity::Critical | SecuritySeverity::High))
        .count();
    let medium = findings
        .iter()
        .filter(|f| matches!(f.severity, SecuritySeverity::Medium))
        .count();
    let color = if high_plus > 0 {
        ACCENT_ROSE
    } else if medium > 0 {
        ACCENT_AMBER
    } else {
        ACCENT_SKY
    };
    let label = if high_plus > 0 {
        format!("Security: {} ({high_plus} high+)", findings.len())
    } else {
        format!("Security: {}", findings.len())
    };
    (label, color)
}

fn render_security_pill(findings: &[SecurityFinding]) -> gpui::Div {
    let (label, color) = security_pill_spec(findings);
    pill(label, color, color, color)
}

/// Formats high/critical security findings into concise one-line summaries for the preflight strip.
fn high_severity_security_summaries(findings: &[SecurityFinding]) -> Vec<String> {
    findings
        .iter()
        .filter(|f| matches!(f.severity, SecuritySeverity::Critical | SecuritySeverity::High))
        .map(|f| {
            let sev = match f.severity {
                SecuritySeverity::Critical => "CRITICAL",
                SecuritySeverity::High => "HIGH",
                SecuritySeverity::Medium => "MEDIUM",
                SecuritySeverity::Low => "LOW",
            };
            let loc = match (f.file.trim(), f.line) {
                ("", _) => String::new(),
                (file, Some(line)) => format!(" {file}:{line}"),
                (file, None) => format!(" {file}"),
            };
            let detail = if !f.summary.trim().is_empty() {
                f.summary.trim()
            } else if !f.rule.trim().is_empty() {
                f.rule.trim()
            } else {
                "Security finding"
            };
            truncate_chars(&format!("[{sev}]{loc} — {detail}"), 160)
        })
        .collect()
}

fn render_finding_row(
    batch_id: i64,
    idx: usize,
    finding: &ReviewFinding,
    checked: bool,
    interactive: bool,
    sink: &ConsoleSink,
) -> gpui::Stateful<gpui::Div> {
    let key = finding_key(idx, finding);
    let (sev_label, sev_color) = severity_style(&finding.severity);
    let s = sink.clone();
    let toggle_id = key.clone();
    let row_id = (batch_id.max(0) as usize).wrapping_mul(1024).wrapping_add(idx);

    let mut row = div()
        .id(("review-finding", row_id))
        .w_full()
        .min_w(px(0.0))
        .px(px(7.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .bg(alpha(
            BG_WELL,
            if !interactive {
                0.42
            } else if checked {
                0.85
            } else {
                0.55
            },
        ))
        .border_1()
        .border_color(if interactive && checked {
            alpha(ACCENT_SKY, 0.55)
        } else {
            alpha(0xFFFFFF, if interactive { 0.08 } else { 0.05 })
        })
        .flex()
        .items_start()
        .gap(px(7.0));

    if interactive {
        row = row
            .cursor_pointer()
            .hover(|st| st.border_color(alpha(ACCENT_SKY, 0.45)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_: &ClickEvent, _window, _cx| {
                s.emit(ConsoleEvent::GoalUi(GoalUiAction::ToggleReviewFinding {
                    batch_id,
                    finding_id: toggle_id.clone(),
                }));
            })
            .child(
                div()
                    .flex_none()
                    .mt(px(1.0))
                    .w(px(14.0))
                    .h(px(14.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(if checked {
                        alpha(ACCENT_SKY, 1.0)
                    } else {
                        alpha(TEXT_MUTED, 0.50)
                    })
                    .bg(if checked {
                        alpha(ACCENT_SKY, 0.25)
                    } else {
                        alpha(0xFFFFFF, 0.03)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(mono_font())
                    .text_size(px(9.5))
                    .text_color(rgb(ACCENT_SKY))
                    .child(if checked { "✓" } else { "" }),
            );
    }

    row.child(
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0))
                    .child(pill(sev_label, sev_color, sev_color, sev_color))
                    .when(!finding.location.trim().is_empty(), |d| {
                        d.child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(9.5))
                                .text_color(rgb(TEXT_FAINT))
                                .child(truncate_chars(finding.location.trim(), 56)),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(if interactive {
                        rgb(TEXT_PRIMARY)
                    } else {
                        rgb(TEXT_MUTED)
                    })
                    .child(truncate_chars(finding.summary.trim(), 160)),
            ),
    )
}

/// Computed interactive state for the Decision Packet card's buttons and finding checkboxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecisionPacketControls {
    pub review_running: bool,
    pub batch_running: bool,
    pub fix_running: bool,
    pub terminal: bool,
    pub actions_locked: bool,
    pub findings_interactive: bool,
}

pub fn decision_packet_controls(batch: &BatchRow) -> DecisionPacketControls {
    let review_running = batch.is_review_running();
    let batch_running = batch.is_active();
    let has_active_fix_task = batch.tasks.iter().any(|t| {
        t.title.starts_with("[Fix R")
            && matches!(
                t.status.trim().to_ascii_lowercase().as_str(),
                "queued" | "running" | "merging"
            )
    });
    let fix_running = batch_running && (has_active_fix_task || !batch.reviews.is_empty());
    let terminal = batch.is_terminal();
    let actions_locked = review_running || batch_running || terminal;
    DecisionPacketControls {
        review_running,
        batch_running,
        fix_running,
        terminal,
        actions_locked,
        findings_interactive: !actions_locked,
    }
}

/// Renders the compact Decision Packet card for a batch, or `None` when not applicable.
pub fn render_decision_packet(
    batch: &BatchRow,
    selected_findings: &BTreeSet<String>,
    sink: &ConsoleSink,
) -> Option<gpui::Div> {
    let status_lower = batch.status.trim().to_ascii_lowercase();
    let reviewable = matches!(status_lower.as_str(), "completed" | "failed" | "reviewing");
    if batch.preflight.is_none()
        && batch.reviews.is_empty()
        && batch.risk_tier.is_none()
        && !reviewable
    {
        return None;
    }

    let tier = batch
        .risk_tier
        .or_else(|| batch.preflight.as_ref().map(|p| p.risk_tier));
    let (risk_label, risk_color) = risk_badge_style(tier);
    let latest_review = batch.reviews.last();
    let ctrls = decision_packet_controls(batch);

    let parsed_result = latest_review.and_then(BatchReviewRow::parsed_result);
    let findings = parsed_result
        .map(|r| r.findings.as_slice())
        .unwrap_or(&[]);

    let selected_ids: Vec<String> = if ctrls.findings_interactive {
        findings
            .iter()
            .enumerate()
            .map(|(idx, f)| finding_key(idx, f))
            .filter(|id| selected_findings.contains(id))
            .collect()
    } else {
        Vec::new()
    };
    let selected_count = selected_ids.len();
    let bid = batch.id;

    let mut card = div()
        .w_full()
        .min_w(px(0.0))
        .p(px(9.0))
        .rounded(px(10.0))
        .bg(alpha(BG_WELL, 0.72))
        .border_1()
        .border_color(alpha(risk_color, 0.32))
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .w_full()
                .min_w(px(0.0))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(9.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(TEXT_MUTED))
                                .child("DECISION PACKET"),
                        )
                        .child(pill(risk_label, risk_color, risk_color, risk_color))
                        .when_some(latest_review, |d, rev| {
                            let (v_label, v_color) = verdict_badge_style(rev);
                            d.child(pill(v_label, v_color, v_color, v_color))
                        })
                        .when(ctrls.fix_running, |d| {
                            d.child(pill(
                                "FIXING…",
                                ACCENT_EMERALD,
                                ACCENT_EMERALD,
                                ACCENT_EMERALD,
                            ))
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child({
                            let s = sink.clone();
                            action_btn(
                                ("batch-spin-review", bid as usize),
                                if ctrls.review_running {
                                    "Reviewing…"
                                } else {
                                    "↻ Spin Reviewer"
                                },
                                Some(ACCENT_VIOLET),
                                false,
                                ctrls.actions_locked,
                                move || {
                                    s.emit(ConsoleEvent::ReviewBatch {
                                        batch_id: bid,
                                        profile: None,
                                    });
                                },
                            )
                        })
                        .when(!findings.is_empty(), |d| {
                            let s = sink.clone();
                            let ids = selected_ids.clone();
                            let label = if ctrls.fix_running {
                                "⚒ Fixing…".to_string()
                            } else {
                                format!("⚒ Fix Selected ({selected_count})")
                            };
                            let disabled = ctrls.actions_locked || selected_count == 0;
                            d.child(action_btn(
                                ("batch-fix-selected", bid as usize),
                                label,
                                Some(ACCENT_EMERALD),
                                !disabled,
                                disabled,
                                move || {
                                    s.emit(ConsoleEvent::GoalUi(
                                        GoalUiAction::ClearReviewFindings { batch_id: bid },
                                    ));
                                    s.emit(ConsoleEvent::FixBatchFindings {
                                        batch_id: bid,
                                        finding_ids: ids.clone(),
                                    });
                                },
                            ))
                        }),
                ),
        );

    if let Some(pf) = &batch.preflight {
        card = card.child(render_preflight_strip(pf));
        if let Some(summary) = pf.verify_summary.as_deref().filter(|s| !s.trim().is_empty()) {
            if pf.verify_passed == Some(false) {
                card = card.child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(9.5))
                        .text_color(rgb(ACCENT_ROSE))
                        .child(truncate_chars(summary.trim(), 160)),
                );
            }
        }
        for line in high_severity_security_summaries(&pf.security_findings) {
            card = card.child(
                div()
                    .font_family(mono_font())
                    .text_size(px(9.5))
                    .text_color(rgb(ACCENT_ROSE))
                    .child(line),
            );
        }
    }

    if let Some(rev) = latest_review {
        let summary = parsed_result
            .map(|r| r.summary.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(rev.summary.as_str());
        if !summary.trim().is_empty() {
            card = card.child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(TEXT_BODY))
                    .child(truncate_chars(summary.trim(), 220)),
            );
        }
    }

    if !findings.is_empty() {
        card = card.child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(findings.iter().enumerate().map(|(idx, f)| {
                    let key = finding_key(idx, f);
                    let checked = ctrls.findings_interactive && selected_findings.contains(&key);
                    render_finding_row(bid, idx, f, checked, ctrls.findings_interactive, sink)
                })),
        );
    }

    Some(card)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::model::{ConsoleModel, ConsoleSink, ReviewResult};

    #[test]
    fn decision_packet_renders_preflight_and_findings() {
        let (sink, _rx) = ConsoleSink::channel();
        let batch = BatchRow {
            id: 42,
            title: "Batch 42".into(),
            status: "completed".into(),
            risk_tier: Some(RiskTier::Medium),
            preflight: Some(PreflightPacket {
                changed_files: vec!["a.rs".into(), "b.rs".into()],
                insertions: 18,
                deletions: 4,
                verify_passed: Some(true),
                risk_tier: RiskTier::Medium,
                ..Default::default()
            }),
            reviews: vec![BatchReviewRow {
                id: 1,
                batch_id: 42,
                round: 1,
                status: "completed".into(),
                verdict: Some("CHANGES_REQUESTED".into()),
                summary: "Needs error handling.".into(),
                result: Some(ReviewResult {
                    verdict: "CHANGES_REQUESTED".into(),
                    summary: "Needs error handling.".into(),
                    findings: vec![ReviewFinding {
                        id: "F1".into(),
                        severity: "important".into(),
                        location: "a.rs:12".into(),
                        summary: "Handle None".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        };

        let mut selected = BTreeSet::new();
        selected.insert("F1".to_string());
        assert!(render_decision_packet(&batch, &selected, &sink).is_some());

        let mut m = ConsoleModel::new(true);
        m.goal = Some(crate::console::model::GoalDetailState::for_goal(1, None));
        assert!(m.apply_goal_ui(GoalUiAction::ToggleReviewFinding {
            batch_id: 42,
            finding_id: "F1".into(),
        }));
        assert!(m.goal.as_ref().unwrap().selected_findings[&42].contains("F1"));
        assert!(m.apply_goal_ui(GoalUiAction::ToggleReviewFinding {
            batch_id: 42,
            finding_id: "F1".into(),
        }));
        assert!(!m.goal.as_ref().unwrap().selected_findings[&42].contains("F1"));
    }

    #[test]
    fn impact_and_security_pills_and_high_severity_summary() {
        let (sink, _rx) = ConsoleSink::channel();
        let impact = ImpactDelta {
            changed_symbols: vec!["auth::verify".into(), "auth::issue".into()],
            impacted_callers: vec!["api::login".into()],
            impacted_files: vec!["src/api.rs".into()],
            breaking_changes: vec!["removed old_verify".into()],
            hazards: vec![],
        };
        let (imp_label, imp_color) = impact_pill_spec(&impact);
        assert_eq!(
            imp_label,
            "Impact: 2 syms · 1 callers · 1 files · 1 break · 0 hazards"
        );
        assert_eq!(imp_color, ACCENT_ROSE);

        let caller_only = ImpactDelta {
            changed_symbols: vec!["f".into()],
            impacted_callers: vec!["c".into()],
            ..Default::default()
        };
        assert_eq!(impact_pill_spec(&caller_only).1, ACCENT_AMBER);

        let findings = vec![
            SecurityFinding {
                id: "SEC-1".into(),
                severity: SecuritySeverity::Low,
                rule: "weak-hash".into(),
                file: "src/hash.rs".into(),
                line: Some(10),
                summary: "Prefer SHA-256".into(),
            },
            SecurityFinding {
                id: "SEC-2".into(),
                severity: SecuritySeverity::Critical,
                rule: "hardcoded-secret".into(),
                file: "src/auth.rs".into(),
                line: Some(42),
                summary: "Hardcoded API key".into(),
            },
        ];
        let (sec_label, sec_color) = security_pill_spec(&findings);
        assert_eq!(sec_label, "Security: 2 (1 high+)");
        assert_eq!(sec_color, ACCENT_ROSE);

        let summaries = high_severity_security_summaries(&findings);
        assert_eq!(
            summaries,
            vec!["[CRITICAL] src/auth.rs:42 — Hardcoded API key".to_string()]
        );

        let med_only = vec![SecurityFinding {
            severity: SecuritySeverity::Medium,
            ..Default::default()
        }];
        let (med_label, med_color) = security_pill_spec(&med_only);
        assert_eq!(med_label, "Security: 1");
        assert_eq!(med_color, ACCENT_AMBER);
        assert!(high_severity_security_summaries(&med_only).is_empty());

        let batch = BatchRow {
            id: 77,
            title: "Batch 77".into(),
            status: "completed".into(),
            risk_tier: Some(RiskTier::Critical),
            preflight: Some(PreflightPacket {
                changed_files: vec!["src/auth.rs".into()],
                insertions: 5,
                deletions: 1,
                impact_delta: Some(impact),
                security_findings: findings,
                risk_tier: RiskTier::Critical,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(render_decision_packet(&batch, &BTreeSet::new(), &sink).is_some());

        // Verify camelCase & snake_case wire compatibility with server PreflightPacket.
        let json = r#"{
            "changedFiles": ["a.rs"],
            "impact_delta": { "changed_symbols": ["foo"], "impactedCallers": ["bar"] },
            "security_findings": [{ "id": "S1", "severity": "High", "file": "a.rs", "line": 3, "summary": "SQLi" }]
        }"#;
        let parsed: PreflightPacket = serde_json::from_str(json).unwrap();
        assert_eq!(
            parsed.impact_delta.as_ref().unwrap().changed_symbols,
            vec!["foo"]
        );
        assert_eq!(
            parsed.impact_delta.as_ref().unwrap().impacted_callers,
            vec!["bar"]
        );
        assert_eq!(parsed.security_findings.len(), 1);
        assert_eq!(parsed.security_findings[0].severity, SecuritySeverity::High);
    }

    #[test]
    fn decision_packet_locks_findings_and_buttons_while_fix_wave_running() {
        use crate::console::model::{BatchTaskRow, ConsoleCommand};

        let review = BatchReviewRow {
            id: 1,
            batch_id: 29,
            round: 1,
            status: "completed".into(),
            verdict: Some("CHANGES_REQUESTED".into()),
            summary: "Fix findings".into(),
            result: Some(ReviewResult {
                verdict: "CHANGES_REQUESTED".into(),
                summary: "Fix findings".into(),
                findings: vec![ReviewFinding {
                    id: "F1".into(),
                    severity: "important".into(),
                    location: "a.rs:10".into(),
                    summary: "Handle error".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        };

        // 1. Completed batch with review findings is interactive.
        let completed_batch = BatchRow {
            id: 29,
            status: "completed".into(),
            reviews: vec![review.clone()],
            ..Default::default()
        };
        let c1 = decision_packet_controls(&completed_batch);
        assert!(!c1.fix_running);
        assert!(!c1.review_running);
        assert!(!c1.actions_locked);
        assert!(c1.findings_interactive);

        // 2. While fix wave is running (e.g. after switching tabs and returning), controls & findings lock.
        let fixing_batch = BatchRow {
            id: 29,
            status: "running".into(),
            tasks: vec![BatchTaskRow {
                id: 10,
                batch_id: 29,
                wave: 2,
                title: "[Fix R1] Address review findings".into(),
                status: "running".into(),
                ..Default::default()
            }],
            reviews: vec![review.clone()],
            ..Default::default()
        };
        let c2 = decision_packet_controls(&fixing_batch);
        assert!(c2.fix_running);
        assert!(c2.batch_running);
        assert!(c2.actions_locked);
        assert!(!c2.findings_interactive);

        // 3. While reviewer is running or batch is merged, controls & findings lock.
        let reviewing_batch = BatchRow {
            id: 29,
            status: "reviewing".into(),
            reviews: vec![BatchReviewRow {
                id: 2,
                batch_id: 29,
                round: 2,
                status: "running".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let c3 = decision_packet_controls(&reviewing_batch);
        assert!(c3.review_running);
        assert!(c3.actions_locked);
        assert!(!c3.findings_interactive);

        let merged_batch = BatchRow {
            id: 29,
            status: "merged".into(),
            reviews: vec![review],
            ..Default::default()
        };
        let c4 = decision_packet_controls(&merged_batch);
        assert!(c4.terminal);
        assert!(c4.actions_locked);
        assert!(!c4.findings_interactive);

        // 4. Model rejects ToggleReviewFinding while locked and clears stale selection when batch becomes running.
        let mut m = ConsoleModel::new(true);
        m.goal = Some(crate::console::model::GoalDetailState::for_goal(90, None));
        m.apply(ConsoleCommand::SetGoalBatches {
            goal_id: 90,
            batches: vec![completed_batch],
        });
        assert!(m.apply_goal_ui(GoalUiAction::ToggleReviewFinding {
            batch_id: 29,
            finding_id: "F1".into(),
        }));
        assert!(m.goal.as_ref().unwrap().selected_findings[&29].contains("F1"));

        m.apply(ConsoleCommand::SetGoalBatches {
            goal_id: 90,
            batches: vec![fixing_batch],
        });
        assert!(!m.goal.as_ref().unwrap().selected_findings.contains_key(&29));
        assert!(!m.apply_goal_ui(GoalUiAction::ToggleReviewFinding {
            batch_id: 29,
            finding_id: "F1".into(),
        }));
    }
}
