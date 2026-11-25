//! The island's cards, ported from `ui/app/island/page.tsx`: Approval Needed (Deny / Allow), guide step
//! (Skip / Keep / close), Point & Ask (typed question + streamed answer) and the Do-Not-Disturb badge.
//!
//! Data types deserialize from the same camelCase JSON the server sends (`/api/approvals`, `/api/guide`),
//! so the HTTP/SSE client can pass payloads straight through. Rendering only builds elements and emits
//! [`IslandEvent`]s; all state changes go through [`crate::IslandModel`].

use crate::selectable::selectable_text;
use crate::text_input::{
    scrollable_text_box, TextBuffer, TextInputRenderStyle, TextKeyAction, TextKeyConfig,
};
use crate::{IslandEvent, IslandView, VoicePhase};
use gpui::{div, prelude::*, px, rgb, ClickEvent, Context, FontWeight, Hsla, SharedString};
use serde::{Deserialize, Serialize};

/// One pending tool approval (`/api/approvals` item / `approvals` SSE event).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PendingApproval {
    pub id: String,
    #[serde(default, alias = "session")]
    pub session_id: Option<String>,
    pub tool: Option<String>,
    pub summary: Option<String>,
    pub prompt: Option<String>,
}

impl PendingApproval {
    /// What the card shows: summary, else prompt, else tool, else id (same fallback chain as the TSX card).
    pub fn label(&self) -> &str {
        [&self.summary, &self.prompt, &self.tool]
            .into_iter()
            .flatten()
            .map(|s| s.trim())
            .find(|s| !s.is_empty())
            .unwrap_or(&self.id)
    }
}

/// The active walkthrough step (`/api/guide` → `guide`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ActiveGuide {
    pub step_key: String,
    pub caption: String,
    pub detail: String,
    pub step: u32,
    pub total: u32,
    pub level: u32,
    pub force: bool,
}

impl ActiveGuide {
    /// The card is shown while the user is still learning the step (level < 2) or when forced.
    pub fn shows_card(&self) -> bool {
        self.level < 2 || self.force
    }
}

/// Point & Ask card state: the typed question and the streamed answer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PointAsk {
    /// Foreground window title captured by the host when the card opened.
    pub context: Option<String>,
    pub question: String,
    /// Caret position in characters (`0..=question.chars().count()`).
    pub cursor: usize,
    /// Selection anchor in characters (Shift+arrows, Ctrl+A).
    pub anchor: Option<usize>,
    pub answer: String,
    pub busy: bool,
}

/// What a key press in the Point & Ask card means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyAction {
    Ignored,
    Edited,
    Submit(String),
    Close,
    ToggleDictation,
    Paste,
    Copy,
    Cut(String),
}

/// Longest question accepted from the keyboard.
pub const MAX_QUESTION: usize = 500;

impl PointAsk {
    fn key_config() -> TextKeyConfig {
        TextKeyConfig::single_line().with_max_len(MAX_QUESTION)
    }

    fn as_buffer(&self) -> TextBuffer {
        let len = self.question.chars().count();
        TextBuffer {
            text: self.question.clone(),
            cursor: self.cursor.min(len),
            anchor: self.anchor.map(|a| a.min(len)),
        }
    }

    fn sync_from(&mut self, buf: TextBuffer) {
        self.question = buf.text;
        self.cursor = buf.cursor;
        self.anchor = buf.anchor;
    }

    pub fn set_question(&mut self, q: String) {
        self.cursor = q.chars().count();
        self.anchor = None;
        self.question = q;
    }

    pub fn selected_text(&self) -> Option<String> {
        self.as_buffer().selected_text()
    }

    /// Inserts `text` (stripping control chars like `\r`/`\n` into spaces) at the current cursor,
    /// replacing any active selection.
    pub fn insert_str(&mut self, text: &str) -> bool {
        let mut buf = self.as_buffer();
        let changed = buf.insert_str(text, Self::key_config());
        self.sync_from(buf);
        changed
    }

    /// Single-line editor backed by [`TextBuffer`]: supports Ctrl+A, Ctrl+Left/Right,
    /// Shift+arrows, Home/End, Backspace/Delete (with Ctrl word delete), Ctrl+C/X/V,
    /// Enter submits, Escape clears selection then closes, Ctrl+D dictates.
    pub fn handle_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        shift: bool,
    ) -> KeyAction {
        let key_lower = key.to_ascii_lowercase();
        if key_lower == "d" && ctrl && !alt && !shift {
            return KeyAction::ToggleDictation;
        }
        if key_lower == "c" && ctrl && !alt && !shift {
            return KeyAction::Copy;
        }
        if key_lower == "escape" && !ctrl && !alt && !shift {
            let mut buf = self.as_buffer();
            if buf.clear_selection() {
                self.sync_from(buf);
                return KeyAction::Edited;
            }
            return KeyAction::Close;
        }
        let mut buf = self.as_buffer();
        let action = buf.handle_key(key, key_char, ctrl, alt, shift, Self::key_config());
        self.sync_from(buf);
        match action {
            TextKeyAction::Ignored => KeyAction::Ignored,
            TextKeyAction::Edited => KeyAction::Edited,
            TextKeyAction::Paste => KeyAction::Paste,
            TextKeyAction::Copy(_) => KeyAction::Copy,
            TextKeyAction::Cut(s) => KeyAction::Cut(s),
            TextKeyAction::Submit => {
                let q = self.question.trim();
                if q.is_empty() || self.busy {
                    return KeyAction::Ignored;
                }
                let q = q.to_string();
                self.question.clear();
                self.cursor = 0;
                self.anchor = None;
                self.busy = true;
                self.answer.clear();
                KeyAction::Submit(q)
            }
        }
    }
}

// ---- Layout estimates (used to size the window before GPUI lays it out) ----

/// Rough characters per line of 12px text inside a 280px card.
const CHARS_PER_LINE: usize = 40;
const LINE_H: f32 = 16.0;

fn lines(text: &str, max_lines: usize) -> usize {
    let n = text.chars().count();
    if n == 0 {
        0
    } else {
        n.div_ceil(CHARS_PER_LINE).clamp(1, max_lines)
    }
}

pub fn approval_height(a: &PendingApproval) -> f32 {
    // padding + header + up to 2 body lines (line-clamp-2) + buttons + gap
    16.0 + 16.0 + lines(a.label(), 2) as f32 * LINE_H + 32.0 + 6.0
}

pub fn guide_height(g: &ActiveGuide) -> f32 {
    16.0 + 16.0 + lines(&g.caption, 3) as f32 * LINE_H + lines(&g.detail, 3) as f32 * 15.0 + 32.0 + 6.0
}

pub fn point_ask_height(p: &PointAsk) -> f32 {
    let answer = if p.answer.is_empty() && !p.busy { 0.0 } else { 8.0 + lines(&p.answer, 12).max(1) as f32 * LINE_H };
    16.0 + 16.0 + 30.0 + answer + 6.0
}

// ---- Rendering ----

fn alpha(hex: u32, a: f32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    c.a = a;
    c
}

fn card(accent: u32) -> gpui::Div {
    div()
        .w_full()
        .mt(px(6.0))
        .p(px(8.0))
        .rounded(px(12.0))
        .bg(alpha(0x020617, 0.95))
        .border_1()
        .border_color(alpha(accent, 0.35))
        .flex()
        .flex_col()
        .gap(px(4.0))
}

fn header(text: impl Into<SharedString>, color: u32) -> gpui::Div {
    div().text_size(px(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(color)).child(text.into())
}

fn button(
    id: &'static str,
    label: &'static str,
    primary: Option<u32>,
    cx: &mut Context<IslandView>,
    on_click: impl Fn(&mut IslandView) + 'static,
) -> impl IntoElement {
    let base = div()
        .id(id)
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(8.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .child(label);
    let styled = match primary {
        Some(c) => base.bg(alpha(c, 0.9)).text_color(rgb(0x020617)).hover(move |s| s.bg(rgb(c))),
        None => base
            .bg(alpha(0xFFFFFF, 0.05))
            .border_1()
            .border_color(alpha(0xFFFFFF, 0.1))
            .text_color(rgb(0xCBD5E1))
            .hover(|s| s.bg(alpha(0xFFFFFF, 0.1))),
    };
    styled.on_click(cx.listener(move |view, _: &ClickEvent, _window, cx| {
        on_click(view);
        cx.notify();
    }))
}

fn button_row() -> gpui::Div {
    div().flex().justify_end().gap(px(6.0)).mt(px(4.0))
}

/// "Approval Needed" card for the oldest pending approval; `more` = how many others are queued.
pub fn approval_card(a: &PendingApproval, more: usize, cx: &mut Context<IslandView>) -> impl IntoElement {
    let (deny_id, allow_id) = (a.id.clone(), a.id.clone());
    let title = if more > 0 { format!("✦ Approval Needed · +{more}") } else { "✦ Approval Needed".into() };
    let body: String = a.label().chars().take(CHARS_PER_LINE * 2).collect();
    card(0xFBBF24)
        .child(header(title, 0xFCD34D))
        .child(div().text_size(px(12.0)).text_color(rgb(0xE2E8F0)).child(selectable_text(body)))
        .child(
            button_row()
                .child(button("approval-deny", "Deny", None, cx, move |v| v.answer_approval(&deny_id, false)))
                .child(button("approval-allow", "Allow", Some(0xFBBF24), cx, move |v| {
                    v.answer_approval(&allow_id, true)
                })),
        )
}

/// Guide step card ("Step n/m", caption, detail, Skip / Keep, ✕ clears the guide).
pub fn guide_card(g: &ActiveGuide, cx: &mut Context<IslandView>) -> impl IntoElement {
    card(0x22D3EE)
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(header(format!("◉ Step {}/{}", g.step, g.total), 0x67E8F9))
                .child(
                    div()
                        .id("guide-close")
                        .px(px(4.0))
                        .text_size(px(11.0))
                        .text_color(rgb(0x94A3B8))
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(0xF1F5F9)))
                        .child("✕")
                        .on_click(cx.listener(|view, _: &ClickEvent, _w, cx| {
                            view.emit(IslandEvent::GuideClear);
                            view.model.guide = None;
                            cx.notify();
                        })),
                ),
        )
        .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(0xF1F5F9)).child(g.caption.clone()))
        .when(!g.detail.is_empty(), |d| {
            d.child(div().text_size(px(11.0)).text_color(rgb(0x94A3B8)).child(g.detail.clone()))
        })
        .child(
            button_row()
                .child(button("guide-skip", "Skip", None, cx, |v| v.guide_feedback(false)))
                .child(button("guide-keep", "Keep", Some(0x22D3EE), cx, |v| v.guide_feedback(true))),
        )
}

/// Point & Ask card: title with the captured window, the question line (keyboard goes to the island's
/// focus handle while open) and the streamed answer bubble.
pub fn point_ask_card(p: &PointAsk, phase: VoicePhase, caret_on: bool, cx: &mut Context<IslandView>) -> impl IntoElement {
    let title = match &p.context {
        Some(t) if !t.is_empty() => format!("Point & Ask · {}", t.chars().take(28).collect::<String>()),
        _ => "Point & Ask".to_string(),
    };
    let (placeholder, placeholder_color) = if phase == VoicePhase::Listening {
        ("● Listening… release Ctrl+D, or tap again", 0x60A5FA)
    } else if phase == VoicePhase::Thinking && !p.busy {
        ("Transcribing…", 0x818CF8)
    } else {
        ("Ask or press Ctrl+D to talk…", 0x64748B)
    };
    let voice_placeholder = phase == VoicePhase::Listening || (phase == VoicePhase::Thinking && !p.busy);
    let input_style = TextInputRenderStyle {
        focused: !p.busy,
        caret_visible: caret_on,
        line_height: 16.0,
        text_color: 0xF8FAFC,
        placeholder_color,
        caret_color: 0x22D3EE,
    };
    card(0x60A5FA)
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(header(title, 0x93C5FD))
                .child(
                    div()
                        .id("point-ask-close")
                        .px(px(4.0))
                        .text_size(px(11.0))
                        .text_color(rgb(0x94A3B8))
                        .cursor_pointer()
                        .hover(|s| s.text_color(rgb(0xF1F5F9)))
                        .child("✕")
                        .on_click(cx.listener(|view, _: &ClickEvent, _w, cx| {
                            view.close_point_ask();
                            cx.notify();
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .items_center()
                .child({
                    // Capped like the Console inputs so a long paste scrolls inside the box
                    // instead of stretching the card past the island.
                    let input_box = div()
                        .id("point-ask-input")
                        .flex_1()
                        .min_w(px(0.0))
                        .max_h(px(112.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(8.0))
                        .bg(alpha(0xFFFFFF, 0.05))
                        .border_1()
                        .border_color(alpha(0x22D3EE, if p.question.is_empty() { 0.15 } else { 0.5 }))
                        .text_size(px(12.0))
                        .cursor_text()
                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(|view, _, window, cx| {
                            view.focus_input(window);
                            cx.notify();
                        }));
                    if voice_placeholder {
                        input_box
                            .overflow_hidden()
                            .child(div().text_color(rgb(placeholder_color)).child(placeholder))
                    } else {
                        scrollable_text_box(
                            "point-ask-input",
                            input_box.overflow_y_scroll(),
                            &p.as_buffer(),
                            placeholder,
                            input_style,
                        )
                    }
                })
                .child(button("point-ask-send", if p.busy { "…" } else { "Ask" }, Some(0x22D3EE), cx, |v| {
                    v.submit_point_ask()
                })),
        )
        .when(p.busy || !p.answer.is_empty(), |d| {
            d.child(
                div()
                    .mt(px(4.0))
                    .p(px(6.0))
                    .rounded(px(8.0))
                    .bg(alpha(0xFFFFFF, 0.04))
                    .text_size(px(12.0))
                    .text_color(rgb(0xE2E8F0))
                    .child(selectable_text(if p.answer.is_empty() { "Thinking…".to_string() } else { p.answer.clone() })),
            )
        })
}

/// Small DND toggle under the face; shows how many notifications were held back.
pub fn dnd_badge(on: bool, missed: u32, cx: &mut Context<IslandView>) -> impl IntoElement {
    let label = match (on, missed) {
        (true, 0) => "🔕".to_string(),
        (true, n) => format!("🔕 {n}"),
        (false, _) => "☾".to_string(),
    };
    div()
        .id("dnd")
        .absolute()
        .bottom(px(2.0))
        .left(px(2.0))
        .px(px(4.0))
        .h(px(16.0))
        .rounded_full()
        .flex()
        .items_center()
        .text_size(px(10.0))
        .bg(if on { alpha(0xF59E0B, 0.9) } else { alpha(0x0F172A, 0.85) })
        .text_color(if on { rgb(0x0F172A) } else { rgb(0x94A3B8) })
        .border_1()
        .border_color(alpha(0xFFFFFF, 0.1))
        .cursor_pointer()
        .hover(|s| s.border_color(alpha(0xFFFFFF, 0.35)))
        .child(label)
        .on_click(cx.listener(|view, _: &ClickEvent, _w, cx| {
            view.toggle_dnd();
            cx.notify();
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_label_fallback_chain() {
        let mut a = PendingApproval { id: "a1".into(), ..Default::default() };
        assert_eq!(a.label(), "a1");
        a.tool = Some("Bash".into());
        assert_eq!(a.label(), "Bash");
        a.prompt = Some("  ".into());
        assert_eq!(a.label(), "Bash", "blank fields are skipped");
        a.prompt = Some("run tests".into());
        assert_eq!(a.label(), "run tests");
        a.summary = Some("Run cargo test".into());
        assert_eq!(a.label(), "Run cargo test");
    }

    #[test]
    fn payloads_parse_server_camel_case() {
        let a: PendingApproval =
            serde_json::from_str(r#"{"id":"x","sessionId":"s","tool":"Edit","extra":1}"#).unwrap();
        assert_eq!((a.session_id.as_deref(), a.tool.as_deref()), (Some("s"), Some("Edit")));
        let g: ActiveGuide =
            serde_json::from_str(r#"{"stepKey":"k","caption":"Click Save","detail":"","step":2,"total":5,"level":2,"force":true}"#)
                .unwrap();
        assert_eq!((g.step, g.total, g.step_key.as_str()), (2, 5, "k"));
        assert!(g.shows_card(), "forced");
        assert!(ActiveGuide { level: 1, force: false, ..g.clone() }.shows_card(), "still learning");
        assert!(!ActiveGuide { level: 2, force: false, ..g }.shows_card(), "learned and not forced");
    }

    #[test]
    fn point_ask_typing_and_submit() {
        let mut p = PointAsk::default();
        assert_eq!(p.handle_key("enter", None, false, false, false), KeyAction::Ignored, "empty question");
        for c in ["h", "i"] {
            assert_eq!(p.handle_key(c, Some(c), false, false, false), KeyAction::Edited);
        }
        assert_eq!(p.handle_key("space", None, false, false, false), KeyAction::Edited);
        assert_eq!(p.handle_key("?", Some("?"), false, false, false), KeyAction::Edited);
        assert_eq!(p.handle_key("backspace", None, false, false, false), KeyAction::Edited);
        assert_eq!(p.question, "hi ");
        assert_eq!(p.handle_key("enter", None, false, false, false), KeyAction::Submit("hi".into()));
        assert!(p.question.is_empty(), "question clears on submit");
        assert!(p.busy);
        assert_eq!(p.handle_key("enter", None, false, false, false), KeyAction::Ignored, "no double submit");
    }

    #[test]
    fn point_ask_shortcuts_and_altgr() {
        let mut p = PointAsk::default();
        assert_eq!(p.handle_key("escape", None, false, false, false), KeyAction::Close);
        assert_eq!(p.handle_key("d", Some("d"), true, false, false), KeyAction::ToggleDictation);
        assert_eq!(p.handle_key("v", Some("v"), true, false, false), KeyAction::Paste);
        assert_eq!(p.handle_key("c", Some("c"), true, false, false), KeyAction::Copy);
        assert_eq!(p.handle_key("k", Some("k"), true, false, false), KeyAction::Ignored, "ctrl chords are not text");
        // AltGr+Q on a Spanish layout types '@'.
        assert_eq!(p.handle_key("q", Some("@"), true, true, false), KeyAction::Edited);
        assert_eq!(p.handle_key("tab", Some("\t"), false, false, false), KeyAction::Ignored);
        assert_eq!(p.question, "@");
    }

    #[test]
    fn point_ask_cursor_and_paste() {
        let mut p = PointAsk::default();
        assert!(p.insert_str("ab\ncd"));
        assert_eq!(p.question, "ab cd");
        assert_eq!(p.cursor, 5);
        assert_eq!(p.handle_key("left", None, false, false, false), KeyAction::Edited);
        assert_eq!(p.handle_key("left", None, false, false, false), KeyAction::Edited);
        assert_eq!(p.handle_key("delete", None, false, false, false), KeyAction::Edited);
        assert_eq!(p.question, "ab d");
        assert_eq!(p.handle_key("home", None, false, false, false), KeyAction::Edited);
        assert_eq!(p.handle_key("z", Some("z"), false, false, false), KeyAction::Edited);
        assert_eq!(p.question, "zab d");
        assert_eq!(p.handle_key("end", None, false, false, false), KeyAction::Edited);
        assert_eq!(p.cursor, 5);
        // Ctrl+A selects all and Backspace clears it.
        assert_eq!(p.handle_key("a", Some("a"), true, false, false), KeyAction::Edited);
        assert_eq!(p.selected_text().as_deref(), Some("zab d"));
        assert_eq!(p.handle_key("backspace", None, false, false, false), KeyAction::Edited);
        assert!(p.question.is_empty());
    }

    #[test]
    fn point_ask_length_is_capped() {
        let mut p = PointAsk { question: "x".repeat(MAX_QUESTION), ..Default::default() };
        assert_eq!(p.handle_key("y", Some("y"), false, false, false), KeyAction::Ignored);
    }

    #[test]
    fn height_estimates_grow_with_content() {
        let short = PendingApproval { id: "1".into(), summary: Some("ok".into()), ..Default::default() };
        let long = PendingApproval { summary: Some("word ".repeat(60)), ..short.clone() };
        assert!(approval_height(&long) > approval_height(&short));
        // line-clamp-2: longer text stops growing.
        let longer = PendingApproval { summary: Some("word ".repeat(600)), ..short };
        assert_eq!(approval_height(&long), approval_height(&longer));
        let idle = PointAsk::default();
        let answered = PointAsk { answer: "a ".repeat(100), ..Default::default() };
        assert!(point_ask_height(&answered) > point_ask_height(&idle));
    }
}
