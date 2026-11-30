//! Native GPUI modal previewer for `.md`, text/code, and image files.
//!
//! Provides:
//! - [`FilePreviewState`]: pure-Rust state for the active preview (path, kind, text content,
//!   truncation/error metadata, and classification/formatting helpers).
//! - [`FilePreviewAction`]: user actions emitted by the modal (`CopyPath`, `OpenExternally`, `Close`).
//! - [`render_file_preview_modal`]: native GPUI modal overlay with backdrop, header actions,
//!   and specialized renderers for Markdown, text/code, and image files.

use crate::console::session::{parse_inline_markdown, parse_message_blocks, MessageBlock};
use crate::selectable::{selectable_styled, selectable_text, SelectableText};
use gpui::{
    div, img, prelude::*, px, rgb, AnyElement, App, ClipboardItem, FontWeight, Hsla, MouseButton,
    ObjectFit, SharedString, StyledText, Window,
};
use std::path::{Path, PathBuf};

/// Maximum bytes read into memory for text/markdown previews (512 KiB).
pub const MAX_PREVIEW_BYTES: usize = 512 * 1024;

// Palette aligned with `console::view`.
const BG_BACKDROP: u32 = 0x020617;
const BG_MODAL: u32 = 0x0F172A;
const BG_HEADER: u32 = 0x111C33;
const BG_WELL: u32 = 0x0B1120;
const BORDER: u32 = 0x1E293B;
const TEXT_PRIMARY: u32 = 0xF8FAFC;
const TEXT_BODY: u32 = 0xE2E8F0;
const TEXT_MUTED: u32 = 0x94A3B8;
const TEXT_DIM: u32 = 0x64748B;
const ACCENT_SKY: u32 = 0x38BDF8;
const ACCENT_GREEN: u32 = 0x34D399;
const ACCENT_AMBER: u32 = 0xFBBF24;
const ACCENT_RED: u32 = 0xF87171;

fn alpha(hex: u32, a: f32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    c.a = a.clamp(0.0, 1.0);
    c
}

fn mono_font() -> &'static str {
    if cfg!(target_os = "windows") {
        "Cascadia Mono"
    } else {
        "monospace"
    }
}

/// Visual preview mode determined from a file's extension and content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePreviewKind {
    Markdown,
    Text,
    Image,
    Binary,
}

impl FilePreviewKind {
    /// Short uppercase badge label shown in the modal header.
    pub fn badge_label(self) -> &'static str {
        match self {
            Self::Markdown => "MD",
            Self::Text => "TEXT",
            Self::Image => "IMAGE",
            Self::Binary => "FILE",
        }
    }

    fn badge_accent(self) -> u32 {
        match self {
            Self::Markdown => ACCENT_SKY,
            Self::Text => ACCENT_GREEN,
            Self::Image => ACCENT_AMBER,
            Self::Binary => TEXT_MUTED,
        }
    }
}

/// Actions emitted by the file preview modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilePreviewAction {
    CopyPath(String),
    OpenExternally(PathBuf),
    Close,
}

/// State for an open (or closed) file preview modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePreviewState {
    pub open: bool,
    pub path: PathBuf,
    pub title: String,
    pub extension: String,
    pub kind: FilePreviewKind,
    pub content: Option<String>,
    pub size_bytes: Option<u64>,
    pub line_count: usize,
    pub truncated: bool,
    pub error: Option<String>,
}

impl Default for FilePreviewState {
    fn default() -> Self {
        Self {
            open: false,
            path: PathBuf::new(),
            title: String::new(),
            extension: String::new(),
            kind: FilePreviewKind::Text,
            content: None,
            size_bytes: None,
            line_count: 0,
            truncated: false,
            error: None,
        }
    }
}

impl FilePreviewState {
    /// Classifies a file path by its extension into Markdown, Image, Text, or Binary.
    pub fn classify_path(path: &Path) -> FilePreviewKind {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "md" | "markdown" | "mdx" => FilePreviewKind::Markdown,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" => {
                FilePreviewKind::Image
            }
            "exe" | "dll" | "so" | "dylib" | "bin" | "zip" | "tar" | "gz" | "7z" | "rar"
            | "pdf" | "woff" | "woff2" | "ttf" | "otf" | "mp3" | "mp4" | "wav" | "ogg"
            | "webm" | "pdb" | "obj" | "lib" | "a" => FilePreviewKind::Binary,
            _ => FilePreviewKind::Text,
        }
    }

    /// Formats a byte count into a human-readable size string.
    pub fn format_size(bytes: u64) -> String {
        const KB: f64 = 1024.0;
        const MB: f64 = 1024.0 * 1024.0;
        const GB: f64 = 1024.0 * 1024.0 * 1024.0;
        let b = bytes as f64;
        if bytes < 1024 {
            format!("{bytes} B")
        } else if b < MB {
            format!("{:.1} KB", b / KB)
        } else if b < GB {
            format!("{:.1} MB", b / MB)
        } else {
            format!("{:.2} GB", b / GB)
        }
    }

    /// Opens a file from disk and builds a [`FilePreviewState`].
    pub fn open_path(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_path_buf();
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| path.display().to_string());
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let mut kind = Self::classify_path(&path);

        let meta = match std::fs::metadata(&path) {
            Ok(m) => m,
            Err(err) => {
                return Self {
                    open: true,
                    path,
                    title,
                    extension,
                    kind,
                    content: None,
                    size_bytes: None,
                    line_count: 0,
                    truncated: false,
                    error: Some(format!("Unable to read file: {err}")),
                };
            }
        };

        let size_bytes = Some(meta.len());
        if matches!(kind, FilePreviewKind::Image | FilePreviewKind::Binary) {
            return Self {
                open: true,
                path,
                title,
                extension,
                kind,
                content: None,
                size_bytes,
                line_count: 0,
                truncated: false,
                error: None,
            };
        }

        match read_preview_text(&path, MAX_PREVIEW_BYTES) {
            Ok(Some((text, truncated))) => {
                let line_count = if text.is_empty() { 0 } else { text.lines().count() };
                Self {
                    open: true,
                    path,
                    title,
                    extension,
                    kind,
                    content: Some(text),
                    size_bytes,
                    line_count,
                    truncated,
                    error: None,
                }
            }
            Ok(None) => {
                kind = FilePreviewKind::Binary;
                Self {
                    open: true,
                    path,
                    title,
                    extension,
                    kind,
                    content: None,
                    size_bytes,
                    line_count: 0,
                    truncated: false,
                    error: None,
                }
            }
            Err(err) => Self {
                open: true,
                path,
                title,
                extension,
                kind,
                content: None,
                size_bytes,
                line_count: 0,
                truncated: false,
                error: Some(format!("Unable to read file: {err}")),
            },
        }
    }

    /// Builds an in-memory preview state (useful for synthetic content and unit tests).
    pub fn from_content(path: impl Into<PathBuf>, content: impl Into<String>) -> Self {
        let path = path.into();
        let content = content.into();
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| path.display().to_string());
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let kind = Self::classify_path(&path);
        let size_bytes = Some(content.len() as u64);
        let line_count = if content.is_empty() {
            0
        } else {
            content.lines().count()
        };
        Self {
            open: true,
            path,
            title,
            extension,
            kind,
            content: Some(content),
            size_bytes,
            line_count,
            truncated: false,
            error: None,
        }
    }

    /// Closes the preview modal and clears loaded content.
    pub fn close(&mut self) {
        self.open = false;
        self.content = None;
        self.error = None;
    }

    /// Returns whether the preview modal is currently open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Returns the displayable string representation of the previewed path.
    pub fn path_string(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

/// Reads up to `max_bytes` from `path`. Returns `Ok(None)` when the file contains binary NUL
/// bytes or invalid UTF-8 (outside a truncated multi-byte boundary).
fn read_preview_text(path: &Path, max_bytes: usize) -> std::io::Result<Option<(String, bool)>> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut buf = vec![0u8; max_bytes + 1];
    let mut total = 0usize;
    while total < buf.len() {
        let n = file.read(&mut buf[total..])?;
        if n == 0 {
            break;
        }
        total += n;
    }
    let truncated = total > max_bytes;
    let slice = &buf[..total.min(max_bytes)];

    if slice.contains(&0) {
        return Ok(None);
    }

    let valid_slice = if truncated {
        // Trim any trailing incomplete UTF-8 codepoint at the truncation boundary.
        let mut end = slice.len();
        while end > 0 && std::str::from_utf8(&slice[..end]).is_err() {
            if slice.len() - end >= 4 {
                return Ok(None);
            }
            end -= 1;
        }
        &slice[..end]
    } else {
        slice
    };

    match std::str::from_utf8(valid_slice) {
        Ok(s) => Ok(Some((s.to_string(), truncated))),
        Err(_) => Ok(None),
    }
}

/// Opens `path` with the operating system's default external handler.
pub fn open_externally(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use windows::core::HSTRING;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWDEFAULT;

        let target = HSTRING::from(path.as_os_str());
        let ret = unsafe {
            ShellExecuteW(
                None,
                windows::core::w!("open"),
                &target,
                None,
                None,
                SW_SHOWDEFAULT,
            )
        };
        if ret.0 as isize <= 32 {
            return Err(format!(
                "Unable to open externally: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Unable to open externally: {e}"))
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Unable to open externally: {e}"))
    }
}

/// Executes a [`FilePreviewAction`] against `state` and GPUI `App` context.
/// Returns an optional status message suitable for a toast notification.
pub fn handle_file_preview_action(
    state: &mut FilePreviewState,
    action: FilePreviewAction,
    cx: &mut App,
) -> Option<String> {
    match action {
        FilePreviewAction::CopyPath(path) => {
            cx.write_to_clipboard(ClipboardItem::new_string(path));
            Some("Path copied to clipboard".to_string())
        }
        FilePreviewAction::OpenExternally(path) => match open_externally(&path) {
            Ok(()) => None,
            Err(err) => Some(err),
        },
        FilePreviewAction::Close => {
            state.close();
            None
        }
    }
}

// ───────────────────────────── GPUI Modal Renderer ─────────────────────────────

fn header_button(
    id: impl Into<SharedString>,
    label: &'static str,
    accent: Option<u32>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let border_col = accent
        .map(|c| alpha(c, 0.35))
        .unwrap_or_else(|| alpha(BORDER, 0.9));
    let bg_col = accent
        .map(|c| alpha(c, 0.12))
        .unwrap_or_else(|| alpha(BG_WELL, 0.8));
    let hover_bg = accent
        .map(|c| alpha(c, 0.22))
        .unwrap_or_else(|| alpha(0xFFFFFF, 0.08));
    let text_col = accent.unwrap_or(TEXT_BODY);

    div()
        .id(SharedString::from(id.into()))
        .flex_none()
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .bg(bg_col)
        .border_1()
        .border_color(border_col)
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(text_col))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .child(label)
        .into_any_element()
}

fn render_inline_text(text: &str) -> SelectableText {
    let (plain, runs, links) = parse_inline_markdown(text);
    let mut el = if runs.is_empty() {
        selectable_text(plain)
    } else {
        let styled = StyledText::new(plain.clone()).with_highlights(runs);
        selectable_styled(plain, styled)
    };
    if !links.is_empty() {
        el = el.with_links(links);
    }
    el
}

fn render_markdown_block(block: &MessageBlock) -> gpui::Div {
    match block {
        MessageBlock::Heading(h) => div()
            .pt(px(6.0))
            .text_size(px(14.5))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(TEXT_PRIMARY))
            .child(render_inline_text(h)),
        MessageBlock::Bullet(item) => div()
            .pl(px(8.0))
            .flex()
            .items_start()
            .gap(px(6.0))
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.0))
                    .line_height(px(18.0))
                    .text_color(rgb(ACCENT_SKY))
                    .child("•"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.5))
                    .line_height(px(18.5))
                    .text_color(rgb(TEXT_BODY))
                    .child(render_inline_text(item)),
            ),
        MessageBlock::OrderedItem { marker, text } => div()
            .pl(px(6.0))
            .flex()
            .items_start()
            .gap(px(6.0))
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.0))
                    .line_height(px(18.0))
                    .text_color(rgb(ACCENT_SKY))
                    .child(format!("{marker}.")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.5))
                    .line_height(px(18.5))
                    .text_color(rgb(TEXT_BODY))
                    .child(render_inline_text(text)),
            ),
        MessageBlock::Quote(q) => div()
            .pl(px(10.0))
            .py(px(2.0))
            .border_l_2()
            .border_color(alpha(ACCENT_SKY, 0.45))
            .text_size(px(12.5))
            .line_height(px(18.5))
            .text_color(rgb(TEXT_MUTED))
            .child(render_inline_text(q)),
        MessageBlock::Rule => div()
            .w_full()
            .h(px(1.0))
            .my(px(4.0))
            .bg(alpha(0xFFFFFF, 0.10)),
        MessageBlock::Table { headers, rows } => div()
            .w_full()
            .rounded(px(8.0))
            .border_1()
            .border_color(alpha(0xFFFFFF, 0.10))
            .bg(alpha(BG_WELL, 0.55))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .bg(alpha(0xFFFFFF, 0.05))
                    .border_b_1()
                    .border_color(alpha(0xFFFFFF, 0.10))
                    .flex()
                    .items_start()
                    .children(headers.iter().map(|h| {
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(8.0))
                            .py(px(6.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .line_height(px(16.0))
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(render_inline_text(h))
                    })),
            )
            .children(rows.iter().enumerate().map(|(r_idx, row)| {
                div()
                    .w_full()
                    .when(r_idx > 0, |d| {
                        d.border_t_1().border_color(alpha(0xFFFFFF, 0.06))
                    })
                    .flex()
                    .items_start()
                    .children(row.iter().map(|cell| {
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .text_size(px(11.5))
                            .line_height(px(16.0))
                            .text_color(rgb(TEXT_BODY))
                            .child(render_inline_text(cell))
                    }))
            })),
        MessageBlock::Code { lang, content } => div()
            .w_full()
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(alpha(BG_WELL, 0.90))
            .border_1()
            .border_color(alpha(0xFFFFFF, 0.08))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .when(!lang.is_empty(), |d| {
                d.child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(9.5))
                        .text_color(rgb(TEXT_DIM))
                        .child(lang.clone()),
                )
            })
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.5))
                    .line_height(px(16.5))
                    .text_color(rgb(0xCBD5E1))
                    .child(selectable_text(content.clone())),
            ),
        MessageBlock::Paragraph(p) => div()
            .text_size(px(12.5))
            .line_height(px(18.5))
            .text_color(rgb(TEXT_BODY))
            .child(render_inline_text(p)),
    }
}

fn render_markdown_body(content: &str, truncated: bool) -> AnyElement {
    let blocks = parse_message_blocks(content);
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .when(truncated, |d| {
            d.child(truncation_banner())
        })
        .when(blocks.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_DIM))
                    .child("(Empty markdown file)"),
            )
        })
        .children(blocks.iter().map(render_markdown_block))
        .into_any_element()
}

fn render_text_body(content: &str, truncated: bool) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .when(truncated, |d| d.child(truncation_banner()))
        .child(
            div()
                .w_full()
                .p(px(12.0))
                .rounded(px(8.0))
                .bg(rgb(BG_WELL))
                .border_1()
                .border_color(alpha(BORDER, 0.9))
                .font_family(mono_font())
                .text_size(px(11.5))
                .line_height(px(17.0))
                .text_color(rgb(TEXT_BODY))
                .child(if content.is_empty() {
                    selectable_text("(Empty file)")
                } else {
                    selectable_text(content.to_string())
                }),
        )
        .into_any_element()
}

fn render_image_body(state: &FilePreviewState) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .child(
            div()
                .w_full()
                .min_h(px(260.0))
                .p(px(16.0))
                .rounded(px(8.0))
                .bg(rgb(BG_WELL))
                .border_1()
                .border_color(alpha(BORDER, 0.9))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(state.path.clone())
                        .max_w_full()
                        .max_h(px(460.0))
                        .object_fit(ObjectFit::Contain),
                ),
        )
        .into_any_element()
}

fn render_binary_body(state: &FilePreviewState) -> AnyElement {
    let size_note = state
        .size_bytes
        .map(FilePreviewState::format_size)
        .unwrap_or_else(|| "Unknown size".to_string());
    div()
        .w_full()
        .p(px(20.0))
        .rounded(px(8.0))
        .bg(rgb(BG_WELL))
        .border_1()
        .border_color(alpha(BORDER, 0.9))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT_PRIMARY))
                .child("Binary or unsupported preview format"),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(TEXT_MUTED))
                .child(format!(
                    "This file ({size_note}) cannot be rendered inline. Use \"Open Externally\" to view it in its default application."
                )),
        )
        .into_any_element()
}

fn render_error_body(err: &str) -> AnyElement {
    div()
        .w_full()
        .p(px(14.0))
        .rounded(px(8.0))
        .bg(alpha(ACCENT_RED, 0.10))
        .border_1()
        .border_color(alpha(ACCENT_RED, 0.35))
        .text_size(px(12.0))
        .text_color(rgb(ACCENT_RED))
        .child(err.to_string())
        .into_any_element()
}

fn truncation_banner() -> gpui::Div {
    div()
        .w_full()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(alpha(ACCENT_AMBER, 0.10))
        .border_1()
        .border_color(alpha(ACCENT_AMBER, 0.35))
        .text_size(px(11.0))
        .text_color(rgb(ACCENT_AMBER))
        .child(format!(
            "Preview truncated at {}. Use \"Open Externally\" to view the full file.",
            FilePreviewState::format_size(MAX_PREVIEW_BYTES as u64)
        ))
}

/// Renders the native GPUI file preview modal when `state.open` is `true`.
/// Returns `None` when closed so callers can attach it cleanly via `.children(...)`.
pub fn render_file_preview_modal(
    state: &FilePreviewState,
    on_action: impl Fn(FilePreviewAction, &mut Window, &mut App) + Clone + 'static,
) -> Option<AnyElement> {
    if !state.open {
        return None;
    }

    let path_str = state.path_string();
    let mut meta_parts = Vec::new();
    if let Some(bytes) = state.size_bytes {
        meta_parts.push(FilePreviewState::format_size(bytes));
    }
    if matches!(state.kind, FilePreviewKind::Markdown | FilePreviewKind::Text)
        && state.line_count > 0
    {
        meta_parts.push(format!("{} lines", state.line_count));
    }
    let meta_text = meta_parts.join(" · ");

    let backdrop_cb = on_action.clone();
    let copy_cb = on_action.clone();
    let open_cb = on_action.clone();
    let close_cb = on_action;

    let copy_path = path_str.clone();
    let open_path = state.path.clone();

    let body = if let Some(err) = &state.error {
        render_error_body(err)
    } else {
        match state.kind {
            FilePreviewKind::Markdown => {
                render_markdown_body(state.content.as_deref().unwrap_or(""), state.truncated)
            }
            FilePreviewKind::Text => {
                render_text_body(state.content.as_deref().unwrap_or(""), state.truncated)
            }
            FilePreviewKind::Image => render_image_body(state),
            FilePreviewKind::Binary => render_binary_body(state),
        }
    };

    let badge_accent = state.kind.badge_accent();

    Some(
        div()
            .id("file-preview-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(alpha(BG_BACKDROP, 0.74))
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.0))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                backdrop_cb(FilePreviewAction::Close, window, cx);
            })
            .on_scroll_wheel(|_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .id("file-preview-dialog")
                    .occlude()
                    .w_full()
                    .max_w(px(860.0))
                    .h_full()
                    .max_h(px(640.0))
                    .rounded(px(12.0))
                    .bg(rgb(BG_MODAL))
                    .border_1()
                    .border_color(alpha(ACCENT_SKY, 0.25))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_scroll_wheel(|_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        // Modal Header
                        div()
                            .flex_none()
                            .px(px(14.0))
                            .py(px(10.0))
                            .bg(rgb(BG_HEADER))
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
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
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .px(px(6.0))
                                                    .py(px(1.5))
                                                    .rounded(px(4.0))
                                                    .bg(alpha(badge_accent, 0.14))
                                                    .border_1()
                                                    .border_color(alpha(badge_accent, 0.35))
                                                    .font_family(mono_font())
                                                    .text_size(px(9.5))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(badge_accent))
                                                    .child(state.kind.badge_label()),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(TEXT_PRIMARY))
                                                    .truncate()
                                                    .child(state.title.clone()),
                                            )
                                            .when(!meta_text.is_empty(), |d| {
                                                d.child(
                                                    div()
                                                        .flex_none()
                                                        .font_family(mono_font())
                                                        .text_size(px(10.0))
                                                        .text_color(rgb(TEXT_DIM))
                                                        .child(meta_text),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono_font())
                                            .text_size(px(10.0))
                                            .text_color(rgb(TEXT_MUTED))
                                            .truncate()
                                            .child(path_str),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(header_button(
                                        "file-preview-copy-path",
                                        "Copy Path",
                                        None,
                                        move |window, cx| {
                                            copy_cb(
                                                FilePreviewAction::CopyPath(copy_path.clone()),
                                                window,
                                                cx,
                                            );
                                        },
                                    ))
                                    .child(header_button(
                                        "file-preview-open-externally",
                                        "Open Externally",
                                        Some(ACCENT_SKY),
                                        move |window, cx| {
                                            open_cb(
                                                FilePreviewAction::OpenExternally(
                                                    open_path.clone(),
                                                ),
                                                window,
                                                cx,
                                            );
                                        },
                                    ))
                                    .child(header_button(
                                        "file-preview-close",
                                        "✕ Close",
                                        Some(ACCENT_RED),
                                        move |window, cx| {
                                            close_cb(FilePreviewAction::Close, window, cx);
                                        },
                                    )),
                            ),
                    )
                    .child(
                        // Scrollable Preview Body
                        div()
                            .id("file-preview-body")
                            .flex_1()
                            .min_h(px(0.0))
                            .overflow_y_scroll()
                            .p(px(16.0))
                            .child(body),
                    ),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "relie_file_preview_test_{}_{}_{}",
            std::process::id(),
            nanos,
            name
        ))
    }

    #[test]
    fn classifies_markdown_image_text_and_binary_extensions() {
        assert_eq!(
            FilePreviewState::classify_path(Path::new("README.md")),
            FilePreviewKind::Markdown
        );
        assert_eq!(
            FilePreviewState::classify_path(Path::new("notes.MARKDOWN")),
            FilePreviewKind::Markdown
        );
        assert_eq!(
            FilePreviewState::classify_path(Path::new("shot.png")),
            FilePreviewKind::Image
        );
        assert_eq!(
            FilePreviewState::classify_path(Path::new("photo.JPEG")),
            FilePreviewKind::Image
        );
        assert_eq!(
            FilePreviewState::classify_path(Path::new("main.rs")),
            FilePreviewKind::Text
        );
        assert_eq!(
            FilePreviewState::classify_path(Path::new("config.toml")),
            FilePreviewKind::Text
        );
        assert_eq!(
            FilePreviewState::classify_path(Path::new("archive.zip")),
            FilePreviewKind::Binary
        );
    }

    #[test]
    fn from_content_populates_markdown_and_close_resets_state() {
        let mut state = FilePreviewState::from_content("docs/plan.md", "# Title\n\n- item 1\n");
        assert!(state.is_open());
        assert_eq!(state.title, "plan.md");
        assert_eq!(state.kind, FilePreviewKind::Markdown);
        assert_eq!(state.line_count, 3);
        assert!(!state.truncated);
        assert!(state.error.is_none());

        state.close();
        assert!(!state.is_open());
        assert!(state.content.is_none());
    }

    #[test]
    fn open_path_reads_text_and_detects_binary_files() {
        let md_path = temp_path("sample.md");
        std::fs::write(&md_path, "# Hello\n\nBody text").expect("write md");
        let md_state = FilePreviewState::open_path(&md_path);
        assert!(md_state.is_open());
        assert_eq!(md_state.kind, FilePreviewKind::Markdown);
        assert_eq!(md_state.content.as_deref(), Some("# Hello\n\nBody text"));
        assert_eq!(md_state.line_count, 3);
        assert!(md_state.error.is_none());
        let _ = std::fs::remove_file(&md_path);

        let bin_path = temp_path("blob.dat");
        std::fs::write(&bin_path, [0u8, 159, 146, 150, 0]).expect("write bin");
        let bin_state = FilePreviewState::open_path(&bin_path);
        assert!(bin_state.is_open());
        assert_eq!(bin_state.kind, FilePreviewKind::Binary);
        assert!(bin_state.content.is_none());
        assert!(bin_state.error.is_none());
        let _ = std::fs::remove_file(&bin_path);
    }

    #[test]
    fn open_path_reports_missing_file_error() {
        let missing = temp_path("does_not_exist.rs");
        let state = FilePreviewState::open_path(&missing);
        assert!(state.is_open());
        assert!(state.error.is_some());
        assert!(state.content.is_none());
    }

    #[test]
    fn open_path_truncates_large_text_cleanly() {
        let big_path = temp_path("large.log");
        let line = "0123456789abcdef".repeat(4) + "\n";
        let payload = line.repeat((MAX_PREVIEW_BYTES / line.len()) + 32);
        std::fs::write(&big_path, payload.as_bytes()).expect("write large");

        let state = FilePreviewState::open_path(&big_path);
        assert!(state.is_open());
        assert!(state.truncated);
        assert_eq!(state.kind, FilePreviewKind::Text);
        assert!(state.content.as_ref().is_some_and(|c| c.len() <= MAX_PREVIEW_BYTES));
        let _ = std::fs::remove_file(&big_path);
    }

    #[test]
    fn formats_file_sizes() {
        assert_eq!(FilePreviewState::format_size(512), "512 B");
        assert_eq!(FilePreviewState::format_size(1536), "1.5 KB");
        assert_eq!(FilePreviewState::format_size(2 * 1024 * 1024), "2.0 MB");
    }
}
