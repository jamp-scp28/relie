//! Selectable text element and window-scoped multi-block text selection for GPUI.
//!
//! GPUI's built-in `StyledText` and plain string children do not support mouse drag selection
//! or `Ctrl+C` copying. Wrapping text in [`SelectableText`] (via [`selectable_text`] or
//! [`selectable_styled`]) registers each laid-out text block with the window's
//! [`TextSelectionState`] global so users can:
//! - click and drag across one or multiple blocks (paragraphs, headings, bullets, code blocks,
//!   table cells, logs, cards) to highlight any range of text;
//! - double-click to select a word, or triple-click to select an entire block;
//! - copy the selection with `Ctrl+C` or right-click.

use gpui::{
    fill, point, px, rgb, App, Bounds, CursorStyle, Element, ElementId, Global, GlobalElementId,
    HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, StyledText, TextLayout, Window,
    WindowId,
};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

/// Callback invoked when a link in [`SelectableText`] is clicked without drag selection.
pub type LinkClickHandler = Rc<dyn Fn(&str, &mut Window, &mut App) + 'static>;

/// Maximum pointer travel (in logical pixels) still treated as a click rather than a drag.
const CLICK_SLOP_PX: f32 = 3.0;

/// Sky-blue translucent highlight behind selected text (readable on dark slate surfaces).
fn selection_bg() -> Hsla {
    let mut c: Hsla = rgb(0x38BDF8).into();
    c.a = 0.30;
    c
}

/// A position within the window's ordered list of [`SelectableText`] entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextPos {
    pub entry_idx: usize,
    pub byte_idx: usize,
}

#[derive(Clone)]
struct SelectableEntry {
    bounds: Bounds<Pixels>,
    text: SharedString,
    layout: TextLayout,
    links: Vec<(Range<usize>, String)>,
    on_link_click: Option<LinkClickHandler>,
}

#[derive(Default)]
struct WindowSelection {
    entries: Vec<SelectableEntry>,
    anchor: Option<TextPos>,
    head: Option<TextPos>,
    dragging: bool,
    mouse_down_pos: Option<Point<Pixels>>,
    drag_moved: bool,
}

impl WindowSelection {
    fn clear_selection(&mut self) -> bool {
        let had = self.has_non_empty_selection() || self.dragging;
        self.anchor = None;
        self.head = None;
        self.dragging = false;
        self.mouse_down_pos = None;
        self.drag_moved = false;
        had
    }

    fn has_non_empty_selection(&self) -> bool {
        match (self.anchor, self.head) {
            (Some(a), Some(h)) => a != h,
            _ => false,
        }
    }

    fn normalized_bounds(&self) -> Option<(TextPos, TextPos)> {
        let (a, h) = (self.anchor?, self.head?);
        if a == h {
            None
        } else if a <= h {
            Some((a, h))
        } else {
            Some((h, a))
        }
    }
}

/// GPUI [`Global`] holding per-window text selection state.
#[derive(Default)]
pub struct TextSelectionState {
    windows: HashMap<WindowId, WindowSelection>,
}

impl Global for TextSelectionState {}

impl TextSelectionState {
    fn window_mut(&mut self, id: WindowId) -> &mut WindowSelection {
        self.windows.entry(id).or_default()
    }

    fn window(&self, id: WindowId) -> Option<&WindowSelection> {
        self.windows.get(&id)
    }

    fn push_entry(
        &mut self,
        window_id: WindowId,
        bounds: Bounds<Pixels>,
        text: SharedString,
        layout: TextLayout,
        links: Vec<(Range<usize>, String)>,
        on_link_click: Option<LinkClickHandler>,
    ) -> usize {
        let ws = self.window_mut(window_id);
        let idx = ws.entries.len();
        ws.entries.push(SelectableEntry {
            bounds,
            text,
            layout,
            links,
            on_link_click,
        });
        idx
    }

    fn update_entry(
        &mut self,
        window_id: WindowId,
        idx: usize,
        bounds: Bounds<Pixels>,
        text: SharedString,
        layout: TextLayout,
        links: Vec<(Range<usize>, String)>,
        on_link_click: Option<LinkClickHandler>,
    ) {
        if let Some(entry) = self.window_mut(window_id).entries.get_mut(idx) {
            entry.bounds = bounds;
            entry.text = text;
            entry.layout = layout;
            entry.links = links;
            entry.on_link_click = on_link_click;
        }
    }
}

/// Resets the frame's registered text entries for `window` at the start of `Render::render`.
/// Preserves the active selection across frames.
pub fn begin_frame(window: &Window, cx: &mut App) {
    let wid = window.window_handle().window_id();
    cx.default_global::<TextSelectionState>()
        .window_mut(wid)
        .entries
        .clear();
}

/// Clears any active text selection in `window`. Returns `true` if a selection was cleared.
pub fn clear(window: &Window, cx: &mut App) -> bool {
    let wid = window.window_handle().window_id();
    cx.default_global::<TextSelectionState>()
        .window_mut(wid)
        .clear_selection()
}

/// Handles a left `MouseDownEvent` on the window root. Returns `true` if UI should re-render.
pub fn on_mouse_down(ev: &MouseDownEvent, window: &Window, cx: &mut App) -> bool {
    let wid = window.window_handle().window_id();
    let state = cx.default_global::<TextSelectionState>();
    let ws = state.window_mut(wid);

    let Some(hit) = hit_test(&ws.entries, ev.position, false) else {
        return ws.clear_selection();
    };

    if ev.click_count >= 3 {
        let len = ws.entries[hit.entry_idx].text.len();
        ws.anchor = Some(TextPos { entry_idx: hit.entry_idx, byte_idx: 0 });
        ws.head = Some(TextPos { entry_idx: hit.entry_idx, byte_idx: len });
        ws.dragging = false;
        ws.mouse_down_pos = None;
        ws.drag_moved = false;
        return true;
    }

    if ev.click_count == 2 {
        let text = &ws.entries[hit.entry_idx].text;
        let (start, end) = word_bounds_at(text, hit.byte_idx);
        ws.anchor = Some(TextPos { entry_idx: hit.entry_idx, byte_idx: start });
        ws.head = Some(TextPos { entry_idx: hit.entry_idx, byte_idx: end });
        ws.dragging = false;
        ws.mouse_down_pos = None;
        ws.drag_moved = false;
        return true;
    }

    let had_selection = ws.has_non_empty_selection();
    ws.anchor = Some(hit);
    ws.head = Some(hit);
    ws.dragging = true;
    ws.mouse_down_pos = Some(ev.position);
    ws.drag_moved = false;
    had_selection
}

/// Handles a `MouseMoveEvent` on the window root. Returns `true` if selection changed.
pub fn on_mouse_move(ev: &MouseMoveEvent, window: &Window, cx: &mut App) -> bool {
    let wid = window.window_handle().window_id();
    let Some(ws) = cx.default_global::<TextSelectionState>().windows.get_mut(&wid) else {
        return false;
    };
    if !ws.dragging {
        return false;
    }
    if let Some(down_pos) = ws.mouse_down_pos {
        if exceeded_click_slop(down_pos, ev.position) {
            ws.drag_moved = true;
        }
    }
    let Some(hit) = hit_test(&ws.entries, ev.position, true) else {
        return false;
    };
    if ws.head == Some(hit) {
        return false;
    }
    ws.head = Some(hit);
    true
}

/// Handles a left `MouseUpEvent` on the window root. Returns `true` if selection changed
/// or a link click callback was triggered.
pub fn on_mouse_up(ev: &MouseUpEvent, window: &mut Window, cx: &mut App) -> bool {
    let wid = window.window_handle().window_id();
    let link_click = {
        let Some(ws) = cx.default_global::<TextSelectionState>().windows.get_mut(&wid) else {
            return false;
        };
        if !ws.dragging {
            return false;
        }
        ws.dragging = false;
        let had_selection = ws.has_non_empty_selection();
        let drag_moved =
            ws.drag_moved || ws.mouse_down_pos.is_some_and(|p| exceeded_click_slop(p, ev.position));
        ws.mouse_down_pos = None;
        ws.drag_moved = false;

        if ev.click_count <= 1 && !had_selection {
            ws.anchor = None;
            ws.head = None;
        }

        if ev.click_count <= 1 && !had_selection && !drag_moved {
            hit_test(&ws.entries, ev.position, false).and_then(|hit| {
                let entry = ws.entries.get(hit.entry_idx)?;
                let url = link_at(&entry.links, hit.byte_idx)?;
                let cb = entry.on_link_click.clone()?;
                Some((url.to_string(), cb))
            })
        } else {
            None
        }
    };

    if let Some((url, cb)) = link_click {
        // Defer link callback until after the current mouse-up listener returns so
        // handlers that update the enclosing view entity never trigger a GPUI
        // double-lease panic when `on_mouse_up` is called from `cx.listener(...)`.
        window.defer(cx, move |window, cx| {
            cb(&url, window, cx);
        });
        return true;
    }
    false
}

/// Returns the currently selected text in `window`, if any.
pub fn selected_text(window: &Window, cx: &App) -> Option<String> {
    let wid = window.window_handle().window_id();
    let ws = cx.try_global::<TextSelectionState>()?.window(wid)?;
    let (start, end) = ws.normalized_bounds()?;
    extract_selected_text(&ws.entries, start, end)
}

/// Right-click helper: returns the active selection if non-empty, or the clicked block's text
/// if the user right-clicked directly on a [`SelectableText`] block.
pub fn copy_on_right_click(
    ev: &MouseDownEvent,
    window: &Window,
    cx: &mut App,
) -> Option<String> {
    if let Some(sel) = selected_text(window, cx) {
        return Some(sel);
    }
    let wid = window.window_handle().window_id();
    let ws = cx.default_global::<TextSelectionState>().window_mut(wid);
    let hit = hit_test(&ws.entries, ev.position, false)?;
    let text = ws.entries.get(hit.entry_idx)?.text.to_string();
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Wraps a plain string in a [`SelectableText`] element.
pub fn selectable_text(text: impl Into<SharedString>) -> SelectableText {
    let s: SharedString = text.into();
    let styled = StyledText::new(s.clone());
    SelectableText {
        styled,
        text: s,
        entry_idx: None,
        links: Vec::new(),
        on_link_click: None,
    }
}

/// Wraps a pre-styled [`StyledText`] (e.g. with inline markdown highlights) in a [`SelectableText`].
/// `plain` must match the plain text passed to `StyledText::new`.
pub fn selectable_styled(plain: impl Into<SharedString>, styled: StyledText) -> SelectableText {
    SelectableText {
        styled,
        text: plain.into(),
        entry_idx: None,
        links: Vec::new(),
        on_link_click: None,
    }
}

/// A GPUI [`Element`] that renders [`StyledText`] and participates in window-wide text selection.
pub struct SelectableText {
    styled: StyledText,
    text: SharedString,
    entry_idx: Option<usize>,
    links: Vec<(Range<usize>, String)>,
    on_link_click: Option<LinkClickHandler>,
}

impl SelectableText {
    /// Attaches clickable link byte ranges and their target URLs/identifiers.
    pub fn with_links(mut self, links: Vec<(Range<usize>, String)>) -> Self {
        self.links = links;
        self
    }

    /// Registers a callback invoked when a link range is clicked without drag selection.
    pub fn on_link_click(
        mut self,
        handler: impl Fn(&str, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_link_click = Some(Rc::new(handler));
        self
    }
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.styled.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.styled.prepaint(id, inspector_id, bounds, state, window, cx);
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        window.set_cursor_style(CursorStyle::IBeam, &hitbox);

        let layout = self.styled.layout().clone();
        for (range, _) in &self.links {
            for rect in text_range_rects(&layout, range.clone()) {
                let link_hitbox = window.insert_hitbox(rect, HitboxBehavior::Normal);
                window.set_cursor_style(CursorStyle::PointingHand, &link_hitbox);
            }
        }

        let wid = window.window_handle().window_id();
        let global = cx.default_global::<TextSelectionState>();
        if let Some(idx) = self.entry_idx {
            global.update_entry(
                wid,
                idx,
                bounds,
                self.text.clone(),
                layout,
                self.links.clone(),
                self.on_link_click.clone(),
            );
        } else {
            let idx = global.push_entry(
                wid,
                bounds,
                self.text.clone(),
                layout,
                self.links.clone(),
                self.on_link_click.clone(),
            );
            self.entry_idx = Some(idx);
        }
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(entry_idx) = self.entry_idx {
            let wid = window.window_handle().window_id();
            let range = cx
                .try_global::<TextSelectionState>()
                .and_then(|g| g.window(wid))
                .and_then(|ws| {
                    let (start, end) = ws.normalized_bounds()?;
                    compute_range(start, end, entry_idx, self.text.len())
                });
            if let Some(range) = range {
                paint_selection_quads(self.styled.layout(), range, window);
            }
        }
        self.styled.paint(id, inspector_id, bounds, state, prepaint, window, cx);
    }
}

impl IntoElement for SelectableText {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

fn text_range_rects(layout: &TextLayout, range: Range<usize>) -> Vec<Bounds<Pixels>> {
    let layout_len = layout.len();
    if layout_len == 0 {
        return Vec::new();
    }
    let start = range.start.min(layout_len);
    let end = range.end.min(layout_len);
    if start >= end {
        return Vec::new();
    }
    let (Some(p1), Some(p2)) = (layout.position_for_index(start), layout.position_for_index(end))
    else {
        return Vec::new();
    };

    let line_height = layout.line_height();
    let bounds = layout.bounds();

    if (p1.y - p2.y).abs() < px(1.0) {
        return if p2.x > p1.x {
            vec![Bounds::from_corners(p1, point(p2.x, p1.y + line_height))]
        } else {
            Vec::new()
        };
    }

    let mut rects = Vec::new();
    // First visual line: from `p1.x` to the right edge of the text bounds.
    if bounds.right() > p1.x {
        rects.push(Bounds::from_corners(p1, point(bounds.right(), p1.y + line_height)));
    }
    // Any intermediate wrapped lines between first and last.
    if p2.y - p1.y > line_height * 1.5 {
        rects.push(Bounds::from_corners(
            point(bounds.left(), p1.y + line_height),
            point(bounds.right(), p2.y),
        ));
    }
    // Last visual line: from the left edge of the text bounds to `p2.x`.
    if p2.x > bounds.left() {
        rects.push(Bounds::from_corners(
            point(bounds.left(), p2.y),
            point(p2.x, p2.y + line_height),
        ));
    }
    rects
}

fn paint_selection_quads(layout: &TextLayout, range: Range<usize>, window: &mut Window) {
    let bg = selection_bg();
    for rect in text_range_rects(layout, range) {
        window.paint_quad(fill(rect, bg));
    }
}

fn link_at(links: &[(Range<usize>, String)], byte_idx: usize) -> Option<&str> {
    links
        .iter()
        .find(|(range, _)| range.contains(&byte_idx))
        .map(|(_, url)| url.as_str())
}

fn exceeded_click_slop(a: Point<Pixels>, b: Point<Pixels>) -> bool {
    let dx = f32::from(b.x - a.x);
    let dy = f32::from(b.y - a.y);
    dx * dx + dy * dy > CLICK_SLOP_PX * CLICK_SLOP_PX
}

fn hit_test(
    entries: &[SelectableEntry],
    pos: Point<Pixels>,
    allow_far: bool,
) -> Option<TextPos> {
    if entries.is_empty() {
        return None;
    }

    // Exact bounds hit first.
    for (idx, entry) in entries.iter().enumerate() {
        if entry.bounds.contains(&pos) {
            let byte_idx = index_in_entry(entry, pos);
            return Some(TextPos { entry_idx: idx, byte_idx });
        }
    }

    // Find nearest entry by vertical then horizontal distance.
    let mut best: Option<(f32, f32, usize)> = None;
    for (idx, entry) in entries.iter().enumerate() {
        let b = entry.bounds;
        let v_dist = if pos.y < b.top() {
            f32::from(b.top() - pos.y)
        } else if pos.y > b.bottom() {
            f32::from(pos.y - b.bottom())
        } else {
            0.0
        };
        let h_dist = if pos.x < b.left() {
            f32::from(b.left() - pos.x)
        } else if pos.x > b.right() {
            f32::from(pos.x - b.right())
        } else {
            0.0
        };
        let better = match best {
            None => true,
            Some((bv, bh, _)) => v_dist < bv || ((v_dist - bv).abs() < 0.5 && h_dist < bh),
        };
        if better {
            best = Some((v_dist, h_dist, idx));
        }
    }

    let (v_dist, h_dist, idx) = best?;
    if !allow_far && (v_dist > 8.0 || h_dist > 12.0) {
        return None;
    }

    let entry = &entries[idx];
    let byte_idx = index_in_entry(entry, pos);
    Some(TextPos { entry_idx: idx, byte_idx })
}

fn index_in_entry(entry: &SelectableEntry, pos: Point<Pixels>) -> usize {
    let raw = match entry.layout.index_for_position(pos) {
        Ok(i) | Err(i) => i,
    };
    clamp_char_boundary(&entry.text, raw)
}

fn clamp_char_boundary(text: &str, idx: usize) -> usize {
    let mut i = idx.min(text.len());
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn compute_range(
    start: TextPos,
    end: TextPos,
    entry_idx: usize,
    entry_len: usize,
) -> Option<Range<usize>> {
    if entry_idx < start.entry_idx || entry_idx > end.entry_idx {
        return None;
    }
    let s = if entry_idx == start.entry_idx {
        start.byte_idx.min(entry_len)
    } else {
        0
    };
    let e = if entry_idx == end.entry_idx {
        end.byte_idx.min(entry_len)
    } else {
        entry_len
    };
    (s < e).then_some(s..e)
}

fn extract_selected_text(
    entries: &[SelectableEntry],
    start: TextPos,
    end: TextPos,
) -> Option<String> {
    if entries.is_empty() || start >= end {
        return None;
    }
    let last = end.entry_idx.min(entries.len() - 1);
    let mut parts = Vec::new();
    for idx in start.entry_idx..=last {
        let text = &entries[idx].text;
        if let Some(range) = compute_range(start, end, idx, text.len()) {
            let slice = &text[range];
            if !slice.is_empty() {
                parts.push(slice);
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word_bounds_at(text: &str, byte_idx: usize) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    let idx = clamp_char_boundary(text, byte_idx);
    let pivot = if idx < text.len() {
        idx
    } else {
        text.char_indices().last().map(|(i, _)| i).unwrap_or(0)
    };
    let Some(ch) = text[pivot..].chars().next() else {
        return (0, 0);
    };
    let target_word = is_word_char(ch);

    let mut start = pivot;
    for (i, c) in text[..pivot].char_indices().rev() {
        if is_word_char(c) == target_word && c.is_whitespace() == ch.is_whitespace() {
            start = i;
        } else {
            break;
        }
    }

    let mut end = pivot + ch.len_utf8();
    for (rel, c) in text[end..].char_indices() {
        if is_word_char(c) == target_word && c.is_whitespace() == ch.is_whitespace() {
            end = pivot + ch.len_utf8() + rel + c.len_utf8();
        } else {
            break;
        }
    }

    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_bounds_selects_identifiers_and_punctuation() {
        let s = "hello world_123! next";
        assert_eq!(word_bounds_at(s, 1), (0, 5));
        assert_eq!(word_bounds_at(s, 8), (6, 15));
        assert_eq!(word_bounds_at(s, 15), (15, 16));
        assert_eq!(word_bounds_at(s, 100), (17, 21));
        assert_eq!(word_bounds_at("", 0), (0, 0));
    }

    #[test]
    fn compute_range_spans_multiple_entries() {
        let start = TextPos { entry_idx: 1, byte_idx: 4 };
        let end = TextPos { entry_idx: 3, byte_idx: 2 };
        assert_eq!(compute_range(start, end, 0, 10), None);
        assert_eq!(compute_range(start, end, 1, 10), Some(4..10));
        assert_eq!(compute_range(start, end, 2, 7), Some(0..7));
        assert_eq!(compute_range(start, end, 3, 10), Some(0..2));
        assert_eq!(compute_range(start, end, 4, 10), None);
    }

    #[test]
    fn clamp_char_boundary_respects_utf8() {
        let s = "café";
        // 'é' is bytes 3..5
        assert_eq!(clamp_char_boundary(s, 4), 3);
        assert_eq!(clamp_char_boundary(s, 5), 5);
        assert_eq!(clamp_char_boundary(s, 99), 5);
    }

    #[test]
    fn link_at_matches_half_open_byte_ranges() {
        let links = vec![
            (4..12, "https://example.com".to_string()),
            (20..25, "file:///tmp/a.rs".to_string()),
        ];
        assert_eq!(link_at(&links, 3), None);
        assert_eq!(link_at(&links, 4), Some("https://example.com"));
        assert_eq!(link_at(&links, 11), Some("https://example.com"));
        assert_eq!(link_at(&links, 12), None);
        assert_eq!(link_at(&links, 20), Some("file:///tmp/a.rs"));
        assert_eq!(link_at(&links, 24), Some("file:///tmp/a.rs"));
        assert_eq!(link_at(&links, 25), None);
    }

    #[test]
    fn click_slop_distinguishes_jitter_from_drag() {
        let origin = point(px(10.0), px(20.0));
        assert!(!exceeded_click_slop(origin, point(px(10.0), px(20.0))));
        assert!(!exceeded_click_slop(origin, point(px(12.0), px(22.0))));
        assert!(exceeded_click_slop(origin, point(px(14.0), px(20.0))));
        assert!(exceeded_click_slop(origin, point(px(10.0), px(23.5))));
    }

    #[test]
    fn selectable_text_builder_stores_links_and_callback() {
        let el = selectable_text("visit docs here")
            .with_links(vec![(6..10, "https://docs.rs".to_string())])
            .on_link_click(|_url, _window, _cx| {});
        assert_eq!(el.links, vec![(6..10, "https://docs.rs".to_string())]);
        assert!(el.on_link_click.is_some());
    }
}
