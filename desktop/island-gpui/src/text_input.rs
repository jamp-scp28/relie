//! Reusable GPUI text editing buffer and renderer.
//!
//! Provides standard desktop text-input behavior across every chat box, form field,
//! and quick-prompt in `island-gpui`:
//! - Cursor navigation: `Left`/`Right`, `Ctrl+Left`/`Ctrl+Right` (word jump),
//!   `Up`/`Down` (multiline), `Home`/`End` (line), `Ctrl+Home`/`Ctrl+End` (buffer).
//! - Selection: `Ctrl+A` (select all), `Shift+Left/Right/Up/Down/Home/End`,
//!   `Ctrl+Shift+Left/Right/Home/End`, `Escape` clears selection first.
//! - Editing: typing or pasting replaces active selection; `Backspace`/`Delete`
//!   delete selection or char; `Ctrl+Backspace`/`Ctrl+Delete` delete word;
//!   `Shift+Enter`/`Ctrl+Enter` insert newline in multiline inputs.
//! - Clipboard: `Ctrl+C` copies selection, `Ctrl+X` cuts selection, `Ctrl+V` signals paste.
//! - Visual rendering: [`render_text_buffer`] and [`styled_line`] draw the caret at the
//!   exact cursor position and highlight the active selection range using GPUI `StyledText`.

use gpui::{div, prelude::*, px, rgb, HighlightStyle, Hsla, StyledText};
use std::ops::Range;

/// Visual caret glyph spliced into the active line's `StyledText`.
pub const CARET: &str = "▏";

/// Default sky-blue caret color.
pub const DEFAULT_CARET_RGB: u32 = 0x38BDF8;

/// Default translucent selection background.
pub fn default_selection_bg() -> Hsla {
    let mut c: Hsla = rgb(DEFAULT_CARET_RGB).into();
    c.a = 0.32;
    c
}

/// Converts a character index (`0..=s.chars().count()`) to a UTF-8 byte offset.
pub fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map(|(i, _)| i).unwrap_or(s.len())
}

/// Configuration for [`TextBuffer::handle_key`] and [`TextBuffer::insert_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextKeyConfig {
    /// Allow `\n` characters (Shift/Ctrl+Enter, pasted newlines, or plain Enter when `!enter_submits`).
    pub multiline: bool,
    /// When `true`, plain `Enter` returns [`TextKeyAction::Submit`].
    /// When `false`, plain `Enter` inserts `\n` (if `multiline`) or returns `Submit` (if single-line).
    pub enter_submits: bool,
    /// Optional maximum character length.
    pub max_len: Option<usize>,
    /// Accept only ASCII digits (`0..=9`).
    pub numeric_only: bool,
}

impl Default for TextKeyConfig {
    fn default() -> Self {
        Self::chat()
    }
}

impl TextKeyConfig {
    /// Multiline chat composer: `Enter` submits, `Shift/Ctrl+Enter` inserts newline.
    pub const fn chat() -> Self {
        Self {
            multiline: true,
            enter_submits: true,
            max_len: None,
            numeric_only: false,
        }
    }

    /// Single-line input: `Enter` submits, newlines collapse to spaces.
    pub const fn single_line() -> Self {
        Self {
            multiline: false,
            enter_submits: true,
            max_len: None,
            numeric_only: false,
        }
    }

    /// Multiline form textarea: plain `Enter` inserts a newline.
    pub const fn multiline_field() -> Self {
        Self {
            multiline: true,
            enter_submits: false,
            max_len: None,
            numeric_only: false,
        }
    }

    /// Single-line numeric input (ASCII digits only).
    pub const fn numeric() -> Self {
        Self {
            multiline: false,
            enter_submits: true,
            max_len: None,
            numeric_only: true,
        }
    }

    pub const fn with_max_len(mut self, max_len: usize) -> Self {
        self.max_len = Some(max_len);
        self
    }
}

/// Outcome of handling one keystroke in a [`TextBuffer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextKeyAction {
    /// Not handled by the text editor; caller may treat as a shell/view shortcut.
    Ignored,
    /// Text, cursor, or selection changed (or key was consumed by the editor).
    Edited,
    /// Plain `Enter` pressed when configured to submit.
    Submit,
    /// `Ctrl+C` with a non-empty selection; caller writes this string to the clipboard.
    Copy(String),
    /// `Ctrl+X` with a non-empty selection (selection was removed); caller writes to clipboard.
    Cut(String),
    /// `Ctrl+V` pressed; caller reads clipboard (and checks images if applicable) then calls `insert_str`.
    Paste,
}

/// Pure, GPUI-independent text input state: text, character-indexed caret, and selection anchor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextBuffer {
    pub text: String,
    /// Caret position in Unicode scalar values (`0..=self.len()`).
    pub cursor: usize,
    /// Other end of the selection (`Shift+arrows`, `Ctrl+A`); active range is `min(anchor, cursor)..max(anchor, cursor)`.
    pub anchor: Option<usize>,
}

impl From<String> for TextBuffer {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

impl From<&str> for TextBuffer {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl TextBuffer {
    /// Creates a buffer with `text` and the caret placed at the end.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.chars().count();
        Self { text, cursor, anchor: None }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn trim(&self) -> &str {
        self.text.trim()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Length in Unicode scalar values.
    pub fn len(&self) -> usize {
        self.text.chars().count()
    }

    /// Number of logical lines (`>= 1`).
    pub fn line_count(&self) -> usize {
        self.text.split('\n').count().max(1)
    }

    /// Replaces the entire buffer and places the caret at the end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.text.chars().count();
        self.anchor = None;
    }

    /// Empties the buffer and resets caret and selection.
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = None;
    }

    /// Appends a whitespace-separated piece (dictation transcript, pasted image reference)
    /// at the end of the buffer and moves the caret to the end.
    pub fn append_piece(&mut self, piece: &str) {
        let p = piece.trim();
        if p.is_empty() {
            return;
        }
        if !self.text.is_empty() && !self.text.ends_with(char::is_whitespace) {
            self.text.push(' ');
        }
        self.text.push_str(p);
        self.cursor = self.text.chars().count();
        self.anchor = None;
    }

    /// Ordered non-empty selection range in character indices, if any.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let len = self.len();
        let a = self.anchor?.min(len);
        let c = self.cursor.min(len);
        (a != c).then(|| (a.min(c), a.max(c)))
    }

    /// The currently selected substring, if any.
    pub fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection()?;
        let start = char_to_byte_idx(&self.text, a);
        let end = char_to_byte_idx(&self.text, b);
        Some(self.text[start..end].to_string())
    }

    /// Selects the entire buffer. Returns `false` when the buffer is empty.
    pub fn select_all(&mut self) -> bool {
        let len = self.len();
        if len == 0 {
            return false;
        }
        self.anchor = Some(0);
        self.cursor = len;
        true
    }

    /// Clears the selection anchor without moving the caret. Returns `true` if there was a selection.
    pub fn clear_selection(&mut self) -> bool {
        let had = self.selection().is_some();
        self.anchor = None;
        had
    }

    /// Deletes the active selection; returns `true` when there was one.
    pub fn delete_selection(&mut self) -> bool {
        match self.selection() {
            Some((a, b)) => {
                self.delete_range(a, b);
                true
            }
            None => {
                self.anchor = None;
                false
            }
        }
    }

    /// Deletes character range `from..to`, placing the caret at `from` and clearing selection.
    pub fn delete_range(&mut self, from: usize, to: usize) {
        let len = self.len();
        let a = from.min(len);
        let b = to.min(len).max(a);
        let (ba, bb) = (char_to_byte_idx(&self.text, a), char_to_byte_idx(&self.text, b));
        self.text.drain(ba..bb);
        self.cursor = a;
        self.anchor = None;
    }

    /// Inserts `text` at the caret (replacing any active selection), normalizing line endings
    /// and respecting `cfg.multiline`, `cfg.numeric_only`, and `cfg.max_len`.
    pub fn insert_str(&mut self, text: &str, cfg: TextKeyConfig) -> bool {
        let clean: String = text
            .replace("\r\n", "\n")
            .chars()
            .filter_map(|c| {
                if cfg.numeric_only {
                    return c.is_ascii_digit().then_some(c);
                }
                match c {
                    '\n' if cfg.multiline => Some('\n'),
                    '\n' | '\r' | '\t' => Some(' '),
                    c if c.is_control() => None,
                    c => Some(c),
                }
            })
            .collect();
        if clean.is_empty() {
            return false;
        }
        let replaced = self.delete_selection();
        let len = self.len();
        let ins: String = match cfg.max_len {
            Some(max) => {
                let avail = max.saturating_sub(len);
                clean.chars().take(avail).collect()
            }
            None => clean,
        };
        let added = ins.chars().count();
        if added == 0 {
            return replaced;
        }
        let at = self.cursor.min(len);
        let byte_idx = char_to_byte_idx(&self.text, at);
        self.text.insert_str(byte_idx, &ins);
        self.cursor = at + added;
        true
    }

    /// `(line_index, column)` of the caret over logical (`\n`) lines.
    pub fn caret_line_col(&self) -> (usize, usize) {
        let len = self.len();
        let c = self.cursor.min(len);
        let byte = char_to_byte_idx(&self.text, c);
        let before = &self.text[..byte];
        let line = before.matches('\n').count();
        let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count());
        (line, col)
    }

    /// Moves the caret one logical line up (`down = false`) or down (`down = true`).
    /// When `extend` is true, extends the selection from the previous caret position.
    /// Returns `false` if already on the first/last line.
    pub fn move_vertical(&mut self, down: bool, extend: bool) -> bool {
        let lines: Vec<&str> = self.text.split('\n').collect();
        let (line, col) = self.caret_line_col();
        let target = if down { line + 1 } else { line.wrapping_sub(1) };
        let Some(t) = lines.get(target) else { return false };
        let offset: usize = lines[..target].iter().map(|l| l.chars().count() + 1).sum();
        let to = offset + col.min(t.chars().count());
        self.move_to(to, extend);
        true
    }

    /// Moves the caret to `to`; when `extend` is `true` (Shift held), preserves or starts the anchor.
    pub fn move_to(&mut self, to: usize, extend: bool) {
        let len = self.len();
        let cur = self.cursor.min(len);
        if extend {
            self.anchor.get_or_insert(cur);
        } else {
            self.anchor = None;
        }
        self.cursor = to.min(len);
    }

    /// Character index of the start of the previous word from `from`.
    pub fn word_start(&self, from: usize) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = from.min(chars.len());
        while i > 0 && chars[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !chars[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    /// Character index of the end of the next word from `from`.
    pub fn word_end(&self, from: usize) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = from.min(chars.len());
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
        i
    }

    /// Character index of the end of the logical line containing `pos`.
    fn line_end(&self, pos: usize) -> usize {
        let byte = char_to_byte_idx(&self.text, pos);
        let rest = &self.text[byte..];
        pos + rest
            .find('\n')
            .map_or_else(|| rest.chars().count(), |b| rest[..b].chars().count())
    }

    /// Processes a keystroke and returns what happened.
    pub fn handle_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        shift: bool,
        cfg: TextKeyConfig,
    ) -> TextKeyAction {
        use TextKeyAction::*;
        let len = self.len();
        self.cursor = self.cursor.min(len);
        let sel = self.selection();
        let key_lower = key.to_ascii_lowercase();

        match key_lower.as_str() {
            "escape" if !ctrl && !alt && !shift => {
                if self.clear_selection() {
                    return Edited;
                }
                return Ignored;
            }
            "a" if ctrl && !alt && !shift => {
                return if self.select_all() { Edited } else { Ignored };
            }
            "c" if ctrl && !alt && !shift => {
                return match self.selected_text() {
                    Some(text) => Copy(text),
                    None => Ignored,
                };
            }
            "x" if ctrl && !alt && !shift => {
                return match self.selected_text() {
                    Some(text) => {
                        self.delete_selection();
                        Cut(text)
                    }
                    None => Ignored,
                };
            }
            "v" if ctrl && !alt && !shift => return Paste,
            "enter" | "return" | "numpad_enter" => {
                if alt {
                    return Ignored;
                }
                if (ctrl || shift) && cfg.multiline {
                    return if self.insert_str("\n", cfg) { Edited } else { Ignored };
                }
                if !ctrl && !shift {
                    if cfg.enter_submits || !cfg.multiline {
                        return Submit;
                    }
                    return if self.insert_str("\n", cfg) { Edited } else { Ignored };
                }
                return Ignored;
            }
            "left" if !alt => {
                if let (Some((a, _)), false) = (sel, shift) {
                    self.move_to(a, false);
                    return Edited;
                }
                if self.cursor == 0 {
                    return if sel.is_some() && !shift {
                        self.anchor = None;
                        Edited
                    } else {
                        Ignored
                    };
                }
                let to = if ctrl { self.word_start(self.cursor) } else { self.cursor - 1 };
                self.move_to(to, shift);
                return Edited;
            }
            "right" if !alt => {
                if let (Some((_, b)), false) = (sel, shift) {
                    self.move_to(b, false);
                    return Edited;
                }
                if self.cursor >= len {
                    return if sel.is_some() && !shift {
                        self.anchor = None;
                        Edited
                    } else {
                        Ignored
                    };
                }
                let to = if ctrl { self.word_end(self.cursor) } else { self.cursor + 1 };
                self.move_to(to, shift);
                return Edited;
            }
            "up" if !alt && !ctrl => {
                if cfg.multiline && self.move_vertical(false, shift) {
                    return Edited;
                }
                if self.cursor > 0 {
                    self.move_to(0, shift);
                    return Edited;
                }
                return if !shift && self.clear_selection() { Edited } else { Ignored };
            }
            "down" if !alt && !ctrl => {
                if cfg.multiline && self.move_vertical(true, shift) {
                    return Edited;
                }
                if self.cursor < len {
                    self.move_to(len, shift);
                    return Edited;
                }
                return if !shift && self.clear_selection() { Edited } else { Ignored };
            }
            "home" if !alt => {
                let (_, col) = self.caret_line_col();
                let to = if ctrl { 0 } else { self.cursor - col };
                if to != self.cursor || sel.is_some() {
                    self.move_to(to, shift);
                    return Edited;
                }
                return Ignored;
            }
            "end" if !alt => {
                let to = if ctrl { len } else { self.line_end(self.cursor) };
                if to != self.cursor || sel.is_some() {
                    self.move_to(to, shift);
                    return Edited;
                }
                return Ignored;
            }
            "backspace" if !alt => {
                if self.delete_selection() {
                    return Edited;
                }
                if self.cursor == 0 {
                    return Ignored;
                }
                let from = if ctrl { self.word_start(self.cursor) } else { self.cursor - 1 };
                self.delete_range(from, self.cursor);
                return Edited;
            }
            "delete" if !alt => {
                if self.delete_selection() {
                    return Edited;
                }
                if self.cursor >= len {
                    return Ignored;
                }
                let to = if ctrl { self.word_end(self.cursor) } else { self.cursor + 1 };
                self.delete_range(self.cursor, to);
                return Edited;
            }
            // GPUI on Windows reports VK_SPACE with key_char = None.
            "space" if ctrl == alt => {
                return if self.insert_str(" ", cfg) { Edited } else { Ignored };
            }
            _ => {}
        }

        // Ctrl/Alt chords are shortcuts (AltGr arrives as ctrl+alt with a key_char, so allow that).
        if ctrl != alt {
            return Ignored;
        }
        match key_char {
            Some(c) if !c.is_empty() && !c.chars().any(char::is_control) => {
                if self.insert_str(c, cfg) {
                    Edited
                } else {
                    Ignored
                }
            }
            _ => Ignored,
        }
    }
}

/// Builds a single line's display string and `HighlightStyle` runs, splicing in the caret
/// glyph at `cursor` (when `caret_color` is `Some`) and highlighting characters inside `sel`.
pub fn styled_line(
    line: &str,
    line_start: usize,
    cursor: usize,
    sel: Option<(usize, usize)>,
    caret_color: Option<Hsla>,
    sel_bg: Hsla,
) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let mut out = String::with_capacity(line.len() + 4);
    let mut runs = Vec::new();
    let caret_style = HighlightStyle {
        color: Some(caret_color.unwrap_or_else(|| {
            let mut c: Hsla = rgb(0).into();
            c.a = 0.0;
            c
        })),
        ..Default::default()
    };
    let sel_style = HighlightStyle {
        background_color: Some(sel_bg),
        color: Some(rgb(0xFFFFFF).into()),
        ..Default::default()
    };
    let n = line.chars().count();
    for (k, ch) in line.chars().chain(std::iter::once('\0')).enumerate() {
        let at = line_start + k;
        if at == cursor && caret_color.is_some() {
            let b = out.len();
            out.push_str(CARET);
            runs.push((b..out.len(), caret_style.clone()));
        }
        if k == n {
            break;
        }
        let b = out.len();
        out.push(ch);
        if sel.is_some_and(|(a, z)| at >= a && at < z) {
            runs.push((b..out.len(), sel_style.clone()));
        }
    }
    if out.is_empty() {
        out.push(' ');
    }
    (out, runs)
}

/// Lightweight cursor+selection state for forms that store text in plain `String` fields
/// and only have one active text input at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ActiveCursor {
    pub cursor: usize,
    pub anchor: Option<usize>,
    /// Tracks whether `cursor` has been initialized for the currently focused field.
    pub initialized: bool,
}

impl ActiveCursor {
    /// Resets the cursor so the next edit/render places it at the end of the newly focused field.
    pub fn reset(&mut self) {
        self.cursor = 0;
        self.anchor = None;
        self.initialized = false;
    }

    /// Builds a temporary [`TextBuffer`] view of `text` with this cursor/selection state.
    pub fn buffer_for(&self, text: &str) -> TextBuffer {
        let len = text.chars().count();
        let cursor = if self.initialized { self.cursor.min(len) } else { len };
        let anchor = if self.initialized { self.anchor.map(|a| a.min(len)) } else { None };
        TextBuffer { text: text.to_string(), cursor, anchor }
    }

    /// Runs `f` on a [`TextBuffer`] synchronized with `text` and writes back text, cursor, and anchor.
    pub fn edit<R>(&mut self, text: &mut String, f: impl FnOnce(&mut TextBuffer) -> R) -> R {
        let mut buf = self.buffer_for(text);
        let out = f(&mut buf);
        *text = buf.text;
        self.cursor = buf.cursor;
        self.anchor = buf.anchor;
        self.initialized = true;
        out
    }
}

/// Visual options for [`render_text_buffer`].
#[derive(Debug, Clone, Copy)]
pub struct TextInputRenderStyle {
    pub focused: bool,
    pub caret_visible: bool,
    pub line_height: f32,
    pub text_color: u32,
    pub placeholder_color: u32,
    pub caret_color: u32,
}

impl Default for TextInputRenderStyle {
    fn default() -> Self {
        Self {
            focused: false,
            caret_visible: true,
            line_height: 18.0,
            text_color: 0xF8FAFC,
            placeholder_color: 0x64748B,
            caret_color: DEFAULT_CARET_RGB,
        }
    }
}

/// Renders a [`TextBuffer`] as a reusable GPUI `Div` with placeholder, exact caret placement,
/// and selection highlighting across single or multiple lines.
pub fn render_text_buffer(
    buf: &TextBuffer,
    placeholder: &str,
    style: TextInputRenderStyle,
) -> gpui::Div {
    let lines = text_buffer_lines(buf, placeholder, style);
    if buf.is_empty() {
        return lines.into_iter().next().unwrap_or_else(div);
    }
    div().flex().flex_col().text_color(rgb(style.text_color)).children(lines)
}

/// One `Div` per logical line of `buf` (or a single placeholder line when empty), with the
/// caret and selection painted in. [`render_text_buffer`] stacks them; [`scrollable_text_box`]
/// makes them direct children of the scroll box so it can scroll the caret's line into view.
pub fn text_buffer_lines(
    buf: &TextBuffer,
    placeholder: &str,
    style: TextInputRenderStyle,
) -> Vec<gpui::Div> {
    let caret: Option<Hsla> = if style.focused {
        let mut c: Hsla = rgb(style.caret_color).into();
        if !style.caret_visible {
            c.a = 0.0;
        }
        Some(c)
    } else {
        None
    };
    let sel_bg = default_selection_bg();

    if buf.is_empty() {
        let mut s = String::with_capacity(placeholder.len() + CARET.len());
        let mut runs = Vec::new();
        if let Some(caret_hsla) = caret {
            s.push_str(CARET);
            runs.push((
                0..s.len(),
                HighlightStyle { color: Some(caret_hsla), ..Default::default() },
            ));
        }
        let b = s.len();
        s.push_str(placeholder);
        runs.push((
            b..s.len(),
            HighlightStyle {
                color: Some(rgb(style.placeholder_color).into()),
                ..Default::default()
            },
        ));
        return vec![div()
            .flex_none()
            .min_h(px(style.line_height))
            .child(StyledText::new(s).with_highlights(runs))];
    }

    let sel = if style.focused { buf.selection() } else { None };
    let cursor = if style.focused { buf.cursor.min(buf.len()) } else { usize::MAX };
    let mut lines = Vec::new();
    let mut line_start = 0usize;
    for line in buf.text.split('\n') {
        let line_len = line.chars().count();
        let line_cursor = if cursor >= line_start && cursor <= line_start + line_len {
            cursor
        } else {
            usize::MAX
        };
        let (s, runs) = styled_line(line, line_start, line_cursor, sel, caret, sel_bg);
        lines.push(
            div()
                .flex_none()
                .min_h(px(style.line_height))
                .child(StyledText::new(s).with_highlights(runs)),
        );
        line_start += line_len + 1;
    }
    lines
}

/// Index of the logical line (split on `\n`) holding `cursor` (a char index) in `text`.
pub fn caret_line_index(text: &str, cursor: usize) -> usize {
    text.chars().take(cursor).filter(|&c| c == '\n').count()
}

/// Per-input scroll state for [`scrollable_text_box`]: the handle plus the last
/// (text length, cursor, line count) seen, so the caret is followed only when it moves.
struct InputScroll {
    handle: gpui::ScrollHandle,
    last: Option<(usize, usize, usize)>,
}

thread_local! {
    // GPUI renders on one thread; keyed by the input's stable name.
    static INPUT_SCROLLS: std::cell::RefCell<std::collections::HashMap<&'static str, InputScroll>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Returns the scroll handle for input `key` and whether the caret moved (or the text changed)
/// since the last render, updating the stored signature.
fn input_scroll(key: &'static str, sig: (usize, usize, usize)) -> (gpui::ScrollHandle, bool) {
    INPUT_SCROLLS.with(|m| {
        let mut m = m.borrow_mut();
        let st = m.entry(key).or_insert_with(|| InputScroll {
            handle: gpui::ScrollHandle::new(),
            last: None,
        });
        let moved = st.last != Some(sig);
        st.last = Some(sig);
        (st.handle.clone(), moved)
    })
}

/// Clamps a vertical scroll offset (0 at top, negative going down) to `[-max, 0]`.
pub fn clamp_scroll_y(y: f32, max: f32) -> f32 {
    y.clamp(-max.max(0.0), 0.0)
}

/// Fills a capped-height text box (`container` must already have `.id(..)`, a `max_h` and
/// `.overflow_y_scroll()`) with `buf`'s lines and makes it scroll like a real text area:
/// - the wheel/trackpad scrolls only the box while its text overflows (GPUI 0.2 otherwise also
///   scrolls every scrolling ancestor, so the page jumps under the pointer);
/// - when the caret moves or the text changes (typing, paste, arrows, Ctrl+Home/End), the
///   caret's line is scrolled into view.
///
/// `key` must be unique per input and stable across renders.
pub fn scrollable_text_box(
    key: &'static str,
    container: gpui::Stateful<gpui::Div>,
    buf: &TextBuffer,
    placeholder: &str,
    style: TextInputRenderStyle,
) -> gpui::Stateful<gpui::Div> {
    let len = buf.len();
    let cursor = buf.cursor.min(len);
    let lines = text_buffer_lines(buf, placeholder, style);
    let (handle, moved) = input_scroll(key, (len, cursor, lines.len()));
    if moved && style.focused && !buf.is_empty() {
        handle.scroll_to_item(caret_line_index(&buf.text, cursor));
    }
    let wheel = handle.clone();
    container
        .flex()
        .flex_col()
        .text_color(rgb(style.text_color))
        .track_scroll(&handle)
        .on_scroll_wheel(move |_, window, cx| {
            // GPUI's own scroll listener on this box already ran (it is registered after ours
            // and bubble listeners run in reverse); keep the event from reaching ancestors.
            let max = f32::from(wheel.max_offset().height);
            if max > 0.5 {
                let mut off = wheel.offset();
                off.y = px(clamp_scroll_y(f32::from(off.y), max));
                wheel.set_offset(off);
                cx.stop_propagation();
                window.refresh();
            }
        })
        .children(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_line_index_counts_newlines_before_cursor() {
        let text = "one
two
three";
        assert_eq!(caret_line_index(text, 0), 0);
        assert_eq!(caret_line_index(text, 3), 0); // end of "one"
        assert_eq!(caret_line_index(text, 4), 1); // start of "two"
        assert_eq!(caret_line_index(text, 13), 2); // end of buffer
        assert_eq!(caret_line_index(text, 999), 2);
        assert_eq!(caret_line_index("", 0), 0);
        // char indices, not bytes
        assert_eq!(caret_line_index("ñ
é", 2), 1);
    }

    #[test]
    fn text_buffer_lines_one_child_per_logical_line() {
        let style = TextInputRenderStyle { focused: true, ..Default::default() };
        let pasted = (0..40).map(|i| format!("line {i}")).collect::<Vec<_>>().join("
");
        assert_eq!(text_buffer_lines(&TextBuffer::new(&pasted), "ph", style).len(), 40);
        assert_eq!(text_buffer_lines(&TextBuffer::new(""), "ph", style).len(), 1);
        assert_eq!(text_buffer_lines(&TextBuffer::new("a
"), "ph", style).len(), 2);
    }

    #[test]
    fn input_scroll_follows_caret_only_when_it_moves() {
        let key = "test-input-scroll";
        let (_, first) = input_scroll(key, (10, 10, 1));
        assert!(first, "first render follows the caret");
        let (_, same) = input_scroll(key, (10, 10, 1));
        assert!(!same, "wheel-only re-renders must not snap back to the caret");
        let (_, pasted) = input_scroll(key, (500, 500, 30));
        assert!(pasted, "a paste moves the caret and is followed");
        let (_, arrow) = input_scroll(key, (500, 20, 30));
        assert!(arrow, "arrow keys are followed");
    }

    #[test]
    fn clamp_scroll_y_keeps_offset_inside_content() {
        assert_eq!(clamp_scroll_y(-50.0, 200.0), -50.0);
        assert_eq!(clamp_scroll_y(-500.0, 200.0), -200.0);
        assert_eq!(clamp_scroll_y(30.0, 200.0), 0.0);
        assert_eq!(clamp_scroll_y(-10.0, 0.0), 0.0);
        assert_eq!(clamp_scroll_y(-10.0, -5.0), 0.0);
    }

    #[test]
    fn ctrl_a_selects_all_and_backspace_clears() {
        let mut buf = TextBuffer::new("hello world");
        let cfg = TextKeyConfig::chat();
        assert_eq!(buf.handle_key("a", Some("a"), true, false, false, cfg), TextKeyAction::Edited);
        assert_eq!(buf.selection(), Some((0, 11)));
        assert_eq!(buf.selected_text().as_deref(), Some("hello world"));
        assert_eq!(
            buf.handle_key("backspace", None, false, false, false, cfg),
            TextKeyAction::Edited
        );
        assert!(buf.is_empty());
        assert_eq!(buf.cursor, 0);
        assert_eq!(buf.selection(), None);
    }

    #[test]
    fn ctrl_arrows_and_shift_word_selection() {
        let mut buf = TextBuffer::new("one two three");
        let cfg = TextKeyConfig::chat();
        // Ctrl+Left jumps over "three"
        assert_eq!(buf.handle_key("left", None, true, false, false, cfg), TextKeyAction::Edited);
        assert_eq!(buf.cursor, 8);
        // Ctrl+Left jumps over "two "
        assert_eq!(buf.handle_key("left", None, true, false, false, cfg), TextKeyAction::Edited);
        assert_eq!(buf.cursor, 4);
        // Ctrl+Shift+Right selects "two"
        assert_eq!(buf.handle_key("right", None, true, false, true, cfg), TextKeyAction::Edited);
        assert_eq!(buf.selected_text().as_deref(), Some("two"));
        // Typing replaces the selected word
        assert_eq!(buf.handle_key("2", Some("2"), false, false, false, cfg), TextKeyAction::Edited);
        assert_eq!(buf.as_str(), "one 2 three");
        assert_eq!(buf.cursor, 5);
    }

    #[test]
    fn copy_cut_paste_and_escape_selection() {
        let mut buf = TextBuffer::new("alpha beta");
        let cfg = TextKeyConfig::chat();
        buf.handle_key("left", None, true, false, true, cfg);
        assert_eq!(
            buf.handle_key("c", Some("c"), true, false, false, cfg),
            TextKeyAction::Copy("beta".into())
        );
        assert_eq!(buf.as_str(), "alpha beta");
        assert_eq!(
            buf.handle_key("x", Some("x"), true, false, false, cfg),
            TextKeyAction::Cut("beta".into())
        );
        assert_eq!(buf.as_str(), "alpha ");
        assert_eq!(buf.handle_key("v", Some("v"), true, false, false, cfg), TextKeyAction::Paste);
        assert!(buf.insert_str("gamma", cfg));
        assert_eq!(buf.as_str(), "alpha gamma");

        buf.select_all();
        assert_eq!(buf.handle_key("escape", None, false, false, false, cfg), TextKeyAction::Edited);
        assert_eq!(buf.selection(), None);
        assert_eq!(buf.handle_key("escape", None, false, false, false, cfg), TextKeyAction::Ignored);
    }

    #[test]
    fn multiline_home_end_up_down_and_ctrl_delete() {
        let mut buf = TextBuffer::new("first line\nsecond line");
        let cfg = TextKeyConfig::chat();
        // Home goes to start of second line
        buf.handle_key("home", None, false, false, false, cfg);
        assert_eq!(buf.cursor, 11);
        // Ctrl+Delete deletes "second"
        buf.handle_key("delete", None, true, false, false, cfg);
        assert_eq!(buf.as_str(), "first line\n line");
        // Up moves to first line at col 0
        buf.handle_key("up", None, false, false, false, cfg);
        assert_eq!(buf.cursor, 0);
        // End goes to end of first line
        buf.handle_key("end", None, false, false, false, cfg);
        assert_eq!(buf.cursor, 10);
        // Ctrl+Home / Ctrl+End jump to buffer boundaries
        buf.handle_key("home", None, true, false, false, cfg);
        assert_eq!(buf.cursor, 0);
        buf.handle_key("end", None, true, false, false, cfg);
        assert_eq!(buf.cursor, buf.len());
    }

    #[test]
    fn ctrl_backspace_and_shell_shortcuts_ignored() {
        let mut buf = TextBuffer::new("hello world");
        let cfg = TextKeyConfig::chat();
        assert_eq!(
            buf.handle_key("backspace", None, true, false, false, cfg),
            TextKeyAction::Edited
        );
        assert_eq!(buf.as_str(), "hello ");
        assert_eq!(buf.handle_key("1", Some("1"), true, false, false, cfg), TextKeyAction::Ignored);
        assert_eq!(buf.handle_key("tab", None, true, false, false, cfg), TextKeyAction::Ignored);
    }

    #[test]
    fn numeric_and_max_len_constraints() {
        let mut buf = TextBuffer::default();
        let cfg = TextKeyConfig::numeric().with_max_len(3);
        assert_eq!(buf.handle_key("a", Some("a"), false, false, false, cfg), TextKeyAction::Ignored);
        assert_eq!(buf.handle_key("1", Some("1"), false, false, false, cfg), TextKeyAction::Edited);
        assert!(buf.insert_str("2345", cfg));
        assert_eq!(buf.as_str(), "123");
    }

    #[test]
    fn styled_line_places_caret_and_selection() {
        let caret = Some(rgb(DEFAULT_CARET_RGB).into());
        let (s, runs) = styled_line("abc", 0, 1, Some((1, 3)), caret, default_selection_bg());
        assert_eq!(s, format!("a{CARET}bc"));
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].0, 1..1 + CARET.len());
    }
}
