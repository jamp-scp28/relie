//! Notes hub: the quick notepad (`GET/POST /api/notes`, `PATCH/DELETE /api/notes/{id}`).
//!
//! Plain-text notes, newest edit first; the first line reads as the title. `Ctrl+N` anywhere in
//! the Console (or on the Ops view) opens this hub with the draft box focused, `Ctrl+Enter` saves,
//! `Esc` leaves the field. Each note can be copied, edited in place, or deleted (two-step confirm).
//!
//! Text fields keep their text in a thread-local [`NotesUiState`] (the hub renderers are
//! stateless), and the Console view routes keys and `Ctrl+V` here while a field is focused.

use crate::console::hubs_work::{
    action_btn, alpha, card_box, empty_state_card, hub_shell, small_chip_btn,
};
use crate::console::model::{ConsoleEvent, ConsoleModel, ConsoleSink, ConsoleTab, NoteRow};
use crate::text_input::{
    render_text_buffer, ActiveCursor, TextBuffer, TextInputRenderStyle, TextKeyAction,
    TextKeyConfig,
};
use gpui::{
    div, prelude::*, px, rgb, AnyElement, ClickEvent, ClipboardItem, FontWeight, SharedString,
};
use std::cell::RefCell;

const SURFACE_INPUT: u32 = 0x080E1A;
const BORDER_HEX: u32 = 0x94A3B8;
const INK: u32 = 0xE2E8F0;
const INK_BRIGHT: u32 = 0xF8FAFC;
const MUTED: u32 = 0x94A3B8;
const FAINT: u32 = 0x64748B;
const AZURE: u32 = 0x38BDF8;
const APRICOT: u32 = 0xFB923C;
const EMERALD: u32 = 0x34D399;
const RED: u32 = 0xF87171;

/// Show the search box once there are more notes than this.
const SEARCH_MIN_NOTES: usize = 3;

/// Which Notes text field has keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteField {
    Draft,
    Search,
    Edit(i64),
}

#[derive(Debug, Clone, Default)]
pub struct NotesUiState {
    pub draft: String,
    pub search: String,
    /// The note being edited and its working text.
    pub editing: Option<(i64, String)>,
    pub focus: Option<NoteField>,
    pub confirm_delete: Option<i64>,
    pub copied: Option<i64>,
    cursor: ActiveCursor,
    cursor_field: Option<NoteField>,
    pending_clipboard: Option<String>,
}

impl NotesUiState {
    fn focus(&mut self, field: Option<NoteField>) {
        self.focus = field;
        if self.cursor_field != field {
            self.cursor_field = field;
            self.cursor.reset();
        }
    }

    fn config(field: NoteField) -> TextKeyConfig {
        match field {
            NoteField::Search => TextKeyConfig::single_line(),
            NoteField::Draft | NoteField::Edit(_) => TextKeyConfig::multiline_field(),
        }
    }

    fn text_mut(&mut self, field: NoteField) -> Option<&mut String> {
        match field {
            NoteField::Draft => Some(&mut self.draft),
            NoteField::Search => Some(&mut self.search),
            NoteField::Edit(id) => match &mut self.editing {
                Some((eid, text)) if *eid == id => Some(text),
                _ => None,
            },
        }
    }

    fn start_edit(&mut self, note: &NoteRow) {
        self.editing = Some((note.id, note.text.clone()));
        self.confirm_delete = None;
        self.focus(Some(NoteField::Edit(note.id)));
    }

    fn cancel_edit(&mut self) {
        self.editing = None;
        if matches!(self.focus, Some(NoteField::Edit(_))) {
            self.focus(None);
        }
    }

    /// Saves the draft (new note) or the note being edited. False when there was nothing to save.
    fn submit(&mut self, field: NoteField, sink: &ConsoleSink) -> bool {
        match field {
            NoteField::Draft => {
                let text = self.draft.trim().to_string();
                if text.is_empty() {
                    return false;
                }
                sink.emit(ConsoleEvent::AddNote { text });
                self.draft.clear();
                self.cursor.reset();
                true
            }
            NoteField::Edit(id) => {
                let Some((eid, text)) = self.editing.clone() else { return false };
                let text = text.trim().to_string();
                if eid != id || text.is_empty() {
                    return false;
                }
                sink.emit(ConsoleEvent::UpdateNote { note_id: id, text });
                self.cancel_edit();
                true
            }
            NoteField::Search => false,
        }
    }

    /// Handles a key while a Notes field is focused. Returns `true` when consumed.
    pub fn handle_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        shift: bool,
        sink: &ConsoleSink,
    ) -> bool {
        let Some(field) = self.focus else { return false };
        if self.text_mut(field).is_none() {
            self.focus(None);
            return false;
        }
        if key == "escape" && !ctrl && !alt && !shift {
            let mut cursor = self.cursor;
            let cleared = self
                .text_mut(field)
                .map(|t| cursor.edit(t, |b| b.clear_selection()))
                .unwrap_or(false);
            self.cursor = cursor;
            if !cleared {
                match field {
                    NoteField::Edit(_) => self.cancel_edit(),
                    _ => self.focus(None),
                }
            }
            return true;
        }
        if matches!(key, "enter" | "return" | "numpad_enter") && ctrl && !alt {
            self.submit(field, sink);
            return true;
        }
        let cfg = Self::config(field);
        let mut cursor = self.cursor;
        let action = match self.text_mut(field) {
            Some(text) => cursor.edit(text, |b| b.handle_key(key, key_char, ctrl, alt, shift, cfg)),
            None => TextKeyAction::Ignored,
        };
        self.cursor = cursor;
        match action {
            TextKeyAction::Edited => true,
            TextKeyAction::Copy(s) | TextKeyAction::Cut(s) => {
                self.pending_clipboard = Some(s);
                true
            }
            // Enter in the single-line search box: nothing to submit, but don't leak to the shell.
            TextKeyAction::Submit => true,
            TextKeyAction::Paste | TextKeyAction::Ignored => false,
        }
    }

    /// Inserts pasted text into the focused field. False when no Notes field has focus.
    pub fn paste_text(&mut self, text: &str) -> bool {
        let Some(field) = self.focus else { return false };
        let cfg = Self::config(field);
        let mut cursor = self.cursor;
        let done = match self.text_mut(field) {
            Some(buf) => cursor.edit(buf, |b| b.insert_str(text, cfg)),
            None => false,
        };
        self.cursor = cursor;
        done
    }
}

thread_local! {
    static UI_STATE: RefCell<NotesUiState> = RefCell::new(NotesUiState::default());
}

fn with_ui<R>(f: impl FnOnce(&mut NotesUiState) -> R) -> R {
    UI_STATE.with(|cell| f(&mut cell.borrow_mut()))
}

/// Focuses the new-note box (what `Ctrl+N` does once the hub is showing).
pub fn focus_draft() {
    with_ui(|ui| {
        ui.editing = None;
        ui.focus(Some(NoteField::Draft));
    });
}

/// True while a Notes text field has keyboard focus.
pub fn has_focus() -> bool {
    with_ui(|ui| ui.focus.is_some())
}

/// Routes a key to the focused Notes field. Returns `true` when consumed.
pub fn handle_key(
    key: &str,
    key_char: Option<&str>,
    ctrl: bool,
    alt: bool,
    shift: bool,
    sink: &ConsoleSink,
) -> bool {
    with_ui(|ui| ui.handle_key(key, key_char, ctrl, alt, shift, sink))
}

/// Pastes clipboard text into the focused Notes field.
pub fn paste_text(text: &str) -> bool {
    with_ui(|ui| ui.paste_text(text))
}

/// Drains text copied/cut from a Notes field with `Ctrl+C`/`Ctrl+X`.
pub fn take_clipboard() -> Option<String> {
    with_ui(|ui| ui.pending_clipboard.take())
}

/// Clears local state (tests / window reset).
pub fn reset_ui_state() {
    with_ui(|ui| *ui = NotesUiState::default());
}

// ───────────────────────────── pure helpers ─────────────────────────────

/// Notes whose text contains `query` (case-insensitive); all of them for a blank query.
pub fn filter_notes<'a>(notes: &'a [NoteRow], query: &str) -> Vec<&'a NoteRow> {
    let q = query.trim().to_lowercase();
    notes
        .iter()
        .filter(|n| q.is_empty() || n.text.to_lowercase().contains(&q))
        .collect()
}

/// Milliseconds since the Unix epoch for an RFC 3339 timestamp (`2026-11-29T14:05:09.123+00:00`,
/// `...Z`, or with a `-05:00` offset). `None` when it doesn't parse.
pub fn rfc3339_ms(ts: &str) -> Option<u64> {
    let ts = ts.trim();
    let num = |s: &str| s.parse::<i64>().ok();
    let (date, rest) = ts.split_once(['T', ' '])?;
    let mut d = date.splitn(3, '-');
    let (y, mo, day) = (num(d.next()?)?, num(d.next()?)?, num(d.next()?)?);
    let (clock, offset_min) = if let Some(c) = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z')) {
        (c, 0)
    } else if let Some(i) = rest.rfind(['+', '-']) {
        let (c, off) = rest.split_at(i);
        let sign = if off.starts_with('-') { -1 } else { 1 };
        let (oh, om) = off[1..].split_once(':').unwrap_or((&off[1..], "0"));
        (c, sign * (num(oh)? * 60 + num(om)?))
    } else {
        (rest, 0)
    };
    let mut t = clock.splitn(3, ':');
    let (h, mi) = (num(t.next()?)?, num(t.next()?)?);
    let sec: f64 = t.next().unwrap_or("0").parse().ok()?;
    // Days from civil (Howard Hinnant's algorithm).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + h * 3600 + mi * 60 - offset_min * 60;
    let ms = secs as f64 * 1000.0 + sec * 1000.0;
    (ms >= 0.0).then_some(ms as u64)
}

/// `"edited 4m ago"`-style age for a note's `updatedAt`.
pub fn note_age(updated_at: &str, now_ms: u64) -> String {
    match rfc3339_ms(updated_at) {
        Some(ms) => match crate::ops_model::ago(ms, now_ms).as_str() {
            "now" => "just now".to_string(),
            a => format!("{a} ago"),
        },
        None => String::new(),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ───────────────────────────── rendering ─────────────────────────────

fn update_ui(window: &mut gpui::Window, f: impl FnOnce(&mut NotesUiState)) {
    with_ui(f);
    window.refresh();
}

fn note_input(
    id: impl Into<SharedString>,
    value: &str,
    placeholder: &str,
    focused: bool,
    cursor: &ActiveCursor,
    min_lines: f32,
    on_focus: impl Fn(&ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let buf = if focused {
        cursor.buffer_for(value)
    } else {
        TextBuffer::new(value)
    };
    let line_h = 17.0;
    div()
        .id(id.into())
        .w_full()
        .min_h(px(min_lines * line_h + 14.0))
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(9.0))
        .bg(alpha(SURFACE_INPUT, 0.92))
        .border_1()
        .border_color(if focused {
            alpha(AZURE, 0.72)
        } else {
            alpha(BORDER_HEX, 0.22)
        })
        .text_size(px(12.0))
        .cursor_text()
        .overflow_hidden()
        .child(render_text_buffer(
            &buf,
            placeholder,
            TextInputRenderStyle {
                focused,
                caret_visible: true,
                line_height: line_h,
                text_color: INK_BRIGHT,
                placeholder_color: FAINT,
                caret_color: AZURE,
            },
        ))
        .on_click(on_focus)
        .into_any_element()
}

fn hint(text: &str) -> AnyElement {
    div()
        .text_size(px(10.0))
        .text_color(rgb(FAINT))
        .child(text.to_string())
        .into_any_element()
}

/// Renders the Notes hub.
pub fn render(model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    let ui = with_ui(|s| s.clone());
    let notes = &model.work.notes.notes;
    let shown = filter_notes(notes, &ui.search);
    let now = now_ms();
    let mut body: Vec<AnyElement> = Vec::new();

    // ── New note ──
    let draft_focused = ui.focus == Some(NoteField::Draft);
    let can_add = !ui.draft.trim().is_empty();
    let add_sink = sink.clone();
    body.push(
        card_box()
            .border_color(alpha(if draft_focused { AZURE } else { BORDER_HEX }, 0.30))
            .child(note_input(
                "notes-draft",
                &ui.draft,
                "Write a note…  (Ctrl+N to jump here, Ctrl+Enter to save)",
                draft_focused,
                &ui.cursor,
                3.0,
                |_, window, _| update_ui(window, |s| s.focus(Some(NoteField::Draft))),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(hint(if draft_focused {
                        "Enter: new line · Ctrl+Enter: save · Esc: leave"
                    } else {
                        "Click the box or press Ctrl+N to write"
                    }))
                    .child(action_btn(
                        "notes-add",
                        "+ Add note",
                        AZURE,
                        can_add,
                        move |_, window, _| {
                            update_ui(window, |s| {
                                s.submit(NoteField::Draft, &add_sink);
                            });
                        },
                    )),
            )
            .into_any_element(),
    );

    // ── Search ──
    if notes.len() > SEARCH_MIN_NOTES || !ui.search.is_empty() {
        let search_focused = ui.focus == Some(NoteField::Search);
        let mut row = div().w_full().flex().items_center().gap(px(6.0)).child(
            div().flex_1().min_w(px(0.0)).child(note_input(
                "notes-search",
                &ui.search,
                "Search notes",
                search_focused,
                &ui.cursor,
                1.0,
                |_, window, _| update_ui(window, |s| s.focus(Some(NoteField::Search))),
            )),
        );
        if !ui.search.is_empty() {
            row = row.child(small_chip_btn(
                "notes-search-clear",
                "Clear",
                MUTED,
                false,
                |_, window, _| {
                    update_ui(window, |s| {
                        s.search.clear();
                        if s.focus == Some(NoteField::Search) {
                            s.cursor.reset();
                        }
                    })
                },
            ));
        }
        body.push(row.into_any_element());
    }

    // ── List ──
    if shown.is_empty() {
        body.push(empty_state_card(if notes.is_empty() {
            "No notes yet. Write one above."
        } else {
            "No note matches."
        }));
    } else {
        let mut list = div().w_full().flex().flex_col().gap(px(8.0));
        for note in shown {
            list = list.child(render_note(note, &ui, sink, now));
        }
        body.push(list.into_any_element());
    }

    let count = if ui.search.trim().is_empty() {
        format!("{}", notes.len())
    } else {
        format!("{}/{}", filter_notes(notes, &ui.search).len(), notes.len())
    };
    hub_shell(
        ConsoleTab::Notes,
        "Quick notes kept at hand. Newest edit first; the first line reads as the title.",
        count,
        Vec::new(),
        body,
        sink,
    )
}

fn render_note(note: &NoteRow, ui: &NotesUiState, sink: &ConsoleSink, now: u64) -> AnyElement {
    let id = note.id;
    let editing = ui.editing.as_ref().filter(|(eid, _)| *eid == id);

    if let Some((_, text)) = editing {
        let focused = ui.focus == Some(NoteField::Edit(id));
        let can_save = !text.trim().is_empty();
        let save_sink = sink.clone();
        let lines = text.lines().count().clamp(3, 12) as f32;
        return card_box()
            .border_color(alpha(AZURE, 0.45))
            .child(note_input(
                SharedString::from(format!("note-edit-{id}")),
                text,
                "Note text",
                focused,
                &ui.cursor,
                lines,
                move |_, window, _| update_ui(window, |s| s.focus(Some(NoteField::Edit(id)))),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(hint("Ctrl+Enter: save · Esc: cancel"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(action_btn(
                                SharedString::from(format!("note-cancel-{id}")),
                                "Cancel",
                                MUTED,
                                false,
                                |_, window, _| update_ui(window, |s| s.cancel_edit()),
                            ))
                            .child(action_btn(
                                SharedString::from(format!("note-save-{id}")),
                                "Save",
                                AZURE,
                                can_save,
                                move |_, window, _| {
                                    update_ui(window, |s| {
                                        s.submit(NoteField::Edit(id), &save_sink);
                                    })
                                },
                            )),
                    ),
            )
            .into_any_element();
    }

    let mut lines = note.text.lines();
    let title = lines.next().unwrap_or("").to_string();
    let rest: Vec<String> = lines.map(str::to_string).collect();
    let copied = ui.copied == Some(id);
    let confirming = ui.confirm_delete == Some(id);
    let copy_text = note.text.clone();
    let edit_note = note.clone();
    let del_sink = sink.clone();

    let mut text_col = div().w_full().min_w(px(0.0)).flex().flex_col().gap(px(2.0)).child(
        div()
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(INK_BRIGHT))
            .child(title),
    );
    for line in rest {
        text_col = text_col.child(
            div()
                .min_h(px(15.0))
                .text_size(px(12.0))
                .text_color(rgb(INK))
                .child(line),
        );
    }

    let delete_btn = if confirming {
        small_chip_btn(
            SharedString::from(format!("note-del-yes-{id}")),
            "Delete?",
            RED,
            true,
            move |_, window, _| {
                del_sink.emit(ConsoleEvent::DeleteNote { note_id: id });
                update_ui(window, |s| s.confirm_delete = None);
            },
        )
    } else {
        small_chip_btn(
            SharedString::from(format!("note-del-{id}")),
            "Delete",
            RED,
            false,
            move |_, window, _| update_ui(window, |s| s.confirm_delete = Some(id)),
        )
    };

    card_box()
        .child(text_col)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .font_family("Cascadia Mono")
                        .text_size(px(10.0))
                        .text_color(rgb(FAINT))
                        .truncate()
                        .child(note_age(&note.updated_at, now)),
                )
                .child(small_chip_btn(
                    SharedString::from(format!("note-copy-{id}")),
                    if copied { "Copied" } else { "Copy" },
                    if copied { EMERALD } else { AZURE },
                    copied,
                    move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                        update_ui(window, |s| s.copied = Some(id));
                    },
                ))
                .child(small_chip_btn(
                    SharedString::from(format!("note-edit-btn-{id}")),
                    "Edit",
                    APRICOT,
                    false,
                    move |_, window, _| update_ui(window, |s| s.start_edit(&edit_note)),
                ))
                .child(delete_btn),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: i64, text: &str) -> NoteRow {
        NoteRow { id, text: text.into(), updated_at: "2026-11-29T10:00:00+00:00".into() }
    }

    struct Events(async_channel::Receiver<ConsoleEvent>);
    impl Events {
        fn drain(&self) -> Vec<ConsoleEvent> {
            std::iter::from_fn(|| self.0.try_recv().ok()).collect()
        }
    }

    fn sink() -> (ConsoleSink, Events) {
        let (s, rx) = ConsoleSink::channel();
        (s, Events(rx))
    }

    #[test]
    fn filter_is_case_insensitive_and_blank_shows_all() {
        let notes = vec![note(1, "Buy milk"), note(2, "Call DENTIST\nTuesday")];
        assert_eq!(filter_notes(&notes, "  ").len(), 2);
        let hits = filter_notes(&notes, "dentist");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, 2);
        assert!(filter_notes(&notes, "zzz").is_empty());
    }

    #[test]
    fn parses_rfc3339_with_offsets_and_fractions() {
        assert_eq!(rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339_ms("1970-01-01T00:00:01.250+00:00"), Some(1250));
        // 05:00 at -05:00 is 10:00 UTC.
        assert_eq!(
            rfc3339_ms("2026-11-29T05:00:00-05:00"),
            rfc3339_ms("2026-11-29T10:00:00Z")
        );
        assert_eq!(rfc3339_ms("2000-03-01T00:00:00Z"), Some(951_868_800_000));
        assert_eq!(rfc3339_ms("garbage"), None);
    }

    #[test]
    fn note_age_reads_relative() {
        let t = rfc3339_ms("2026-11-29T10:00:00Z").unwrap();
        assert_eq!(note_age("2026-11-29T10:00:00Z", t + 10_000), "just now");
        assert_eq!(note_age("2026-11-29T10:00:00Z", t + 5 * 60_000), "5m ago");
        assert_eq!(note_age("nope", t), "");
    }

    #[test]
    fn typing_and_ctrl_enter_adds_a_note_and_clears_the_draft() {
        let (sink, events) = sink();
        let mut ui = NotesUiState::default();
        assert!(!ui.handle_key("a", Some("a"), false, false, false, &sink), "no focus, not consumed");
        ui.focus(Some(NoteField::Draft));
        for c in ["h", "i"] {
            assert!(ui.handle_key(c, Some(c), false, false, false, &sink));
        }
        // Plain Enter is a newline in the draft, not a save.
        assert!(ui.handle_key("enter", None, false, false, false, &sink));
        assert!(ui.paste_text("there"));
        assert_eq!(ui.draft, "hi\nthere");
        assert!(events.drain().is_empty());
        assert!(ui.handle_key("enter", None, true, false, false, &sink));
        assert!(ui.draft.is_empty());
        assert!(matches!(
            events.drain().as_slice(),
            [ConsoleEvent::AddNote { text }] if text == "hi\nthere"
        ));
    }

    #[test]
    fn blank_draft_is_not_saved() {
        let (sink, events) = sink();
        let mut ui = NotesUiState::default();
        ui.focus(Some(NoteField::Draft));
        ui.paste_text("   ");
        assert!(ui.handle_key("enter", None, true, false, false, &sink));
        assert!(events.drain().is_empty());
    }

    #[test]
    fn editing_saves_with_ctrl_enter_and_escape_cancels() {
        let (sink, events) = sink();
        let mut ui = NotesUiState::default();
        let n = note(7, "old");
        ui.start_edit(&n);
        assert_eq!(ui.focus, Some(NoteField::Edit(7)));
        ui.handle_key("!", Some("!"), false, false, false, &sink);
        assert!(ui.handle_key("enter", None, true, false, false, &sink));
        assert!(ui.editing.is_none());
        assert!(matches!(
            events.drain().as_slice(),
            [ConsoleEvent::UpdateNote { note_id: 7, text }] if text == "old!"
        ));

        ui.start_edit(&n);
        assert!(ui.handle_key("escape", None, false, false, false, &sink));
        assert!(ui.editing.is_none());
        assert_eq!(ui.focus, None);
        assert!(events.drain().is_empty());
    }

    #[test]
    fn escape_leaves_the_draft_and_unhandled_keys_fall_through() {
        let (sink, _) = sink();
        let mut ui = NotesUiState::default();
        ui.focus(Some(NoteField::Draft));
        // Ctrl+Tab isn't a text edit: the Console shell should still get it.
        assert!(!ui.handle_key("tab", None, true, false, false, &sink));
        assert!(ui.handle_key("escape", None, false, false, false, &sink));
        assert_eq!(ui.focus, None);
        assert!(!ui.handle_key("escape", None, false, false, false, &sink));
    }
}
