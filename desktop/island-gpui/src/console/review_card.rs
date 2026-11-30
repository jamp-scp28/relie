//! Compact Decision Packet card rendered inside a batch card (`session.rs`).
//!
//! Displays deterministic preflight signals (risk tier badge, scope drift, verify status,
//! FlowMap delta), the latest independent review round, clickable finding checkboxes, and
//! **Spin Reviewer** / **Fix Selected** actions.

use crate::console::model::{
    BatchReviewRow, BatchRow, ConsoleEvent, ConsoleSink, FlowmapDelta, GoalUiAction,
    PreflightPacket, ReviewFinding, RiskTier,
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

    if let Some(fm) = &pf.flowmap_delta {
        strip = strip.child(render_flowmap_pill(fm));
    }

    strip
}

fn render_flowmap_pill(fm: &FlowmapDelta) -> gpui::Div {
    let color = if !fm.hazards.is_empty() {
        ACCENT_ROSE
    } else if !fm.secondary_blast_radius.is_empty() {
        ACCENT_AMBER
    } else {
        ACCENT_SKY
    };
    pill(
        format!(
            "FlowMap: +{} ~{} -{} · {} blast · {} hazards",
            fm.added_flows.len(),
            fm.modified_flows.len(),
            fm.removed_flows.len(),
            fm.secondary_blast_radius.len(),
            fm.hazards.len()
        ),
        color,
        color,
        color,
    )
}

fn render_finding_row(
    batch_id: i64,
    idx: usize,
    finding: &ReviewFinding,
    checked: bool,
    sink: &ConsoleSink,
) -> gpui::Stateful<gpui::Div> {
    let key = finding_key(idx, finding);
    let (sev_label, sev_color) = severity_style(&finding.severity);
    let s = sink.clone();
    let toggle_id = key.clone();
    let row_id = (batch_id.max(0) as usize).wrapping_mul(1024).wrapping_add(idx);

    div()
        .id(("review-finding", row_id))
        .w_full()
        .min_w(px(0.0))
        .px(px(7.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .bg(alpha(BG_WELL, if checked { 0.85 } else { 0.55 }))
        .border_1()
        .border_color(if checked {
            alpha(ACCENT_SKY, 0.55)
        } else {
            alpha(0xFFFFFF, 0.08)
        })
        .cursor_pointer()
        .hover(|st| st.border_color(alpha(ACCENT_SKY, 0.45)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_: &ClickEvent, _window, _cx| {
            s.emit(ConsoleEvent::GoalUi(GoalUiAction::ToggleReviewFinding {
                batch_id,
                finding_id: toggle_id.clone(),
            }));
        })
        .flex()
        .items_start()
        .gap(px(7.0))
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
        )
        .child(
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
                        .text_color(rgb(TEXT_PRIMARY))
                        .child(truncate_chars(finding.summary.trim(), 160)),
                ),
        )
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
    let review_running = batch
        .reviews
        .iter()
        .any(|r| r.status.eq_ignore_ascii_case("running"));

    let parsed_result = latest_review.and_then(BatchReviewRow::parsed_result);
    let findings = parsed_result
        .map(|r| r.findings.as_slice())
        .unwrap_or(&[]);

    let selected_ids: Vec<String> = findings
        .iter()
        .enumerate()
        .map(|(idx, f)| finding_key(idx, f))
        .filter(|id| selected_findings.contains(id))
        .collect();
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
                                if review_running {
                                    "Reviewing…"
                                } else {
                                    "↻ Spin Reviewer"
                                },
                                Some(ACCENT_VIOLET),
                                false,
                                review_running,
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
                            d.child(action_btn(
                                ("batch-fix-selected", bid as usize),
                                format!("⚒ Fix Selected ({selected_count})"),
                                Some(ACCENT_EMERALD),
                                selected_count > 0,
                                selected_count == 0,
                                move || {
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
                    let checked = selected_findings.contains(&key);
                    render_finding_row(bid, idx, f, checked, sink)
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
}
