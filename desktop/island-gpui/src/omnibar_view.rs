//! Relie's task bar (`ui/components/bars/Omnibar.tsx`) as a native GPUI view.
//!
//! Same behaviour as the web bar: a 1-4 line input (Enter sends, Shift/Ctrl+Enter adds a line, more than
//! 4 lines scroll), the `p:Project` tag shown as a removable chip, Project / Engine / Model pickers,
//! Mic button and `Ctrl+D` dictation (tap toggles, hold ≥ [`crate::DICTATION_HOLD`] is hold-to-talk),
//! `Ctrl+V` image paste, completion pills for the word being typed (`p:` / `@` / `/`), rows that jump
//! straight to a matching goal or session, and a toast line for status and errors.
//!
//! Like the island, the view never does HTTP: [`OmnibarEvent`]s go out (submit, image bytes to upload,
//! a link whose files are needed…) and the host answers with [`OmnibarCommand`]s (sources, the uploaded
//! image's reference, the dictation transcript, toasts). Everything but drawing lives in the pure
//! [`OmnibarModel`], which is unit-tested.

use crate::{win32, DICTATION_HOLD};
use async_channel::{Receiver, Sender};
use gpui::{
    div, ease_out_quint, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, Animation, AnimationExt, BoxShadow,
    ClickEvent, ClipboardItem, Context, FocusHandle, FontWeight, HighlightStyle, Hsla, KeyDownEvent,
    KeyUpEvent, MouseButton, MouseDownEvent, SharedString, StyledText, Task, Window,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

// ---- Data ----

/// Which agent CLI runs the task (`Engine` in `CanvasDashboard.tsx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Claude,
    Agy,
}

impl Engine {
    pub fn label(self) -> &'static str {
        match self {
            Engine::Claude => "Claude",
            Engine::Agy => "Antigravity (agy)",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Engine::Claude => "✦",
            Engine::Agy => "⚡",
        }
    }
}

/// One entry of the model picker (`useModels()` item).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
}

impl ModelOption {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self { id: id.into(), label: label.into() }
    }
    pub fn default_cli() -> Self {
        Self::new("", "Default (CLI)")
    }
}

/// A completion pill (`Suggestion` in `ui/lib/suggest.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Suggestion {
    pub label: String,
    pub hint: String,
    pub insert: String,
}

impl Suggestion {
    fn new(label: impl Into<String>, hint: impl Into<String>, insert: impl Into<String>) -> Self {
        Self { label: label.into(), hint: hint.into(), insert: insert.into() }
    }
}

/// What `@` and `/` complete to (`Sources` in `ui/lib/suggest.ts`, minus projects which load separately).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Sources {
    pub links: Vec<String>,
    pub services: Vec<String>,
    /// Library paths.
    pub files: Vec<String>,
    /// Files of a linked folder, loaded on demand (see [`OmnibarEvent::NeedLinkFiles`]).
    pub link_files: HashMap<String, Vec<String>>,
    /// Only offered as the first word.
    pub commands: Vec<Suggestion>,
    /// `/name` anywhere in the message.
    pub skills: Vec<Suggestion>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JumpKind {
    Goal,
    Session,
}

/// A goal or agent session the user can jump to by typing part of its title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JumpTarget {
    pub kind: JumpKind,
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToastKind {
    #[default]
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub kind: ToastKind,
    pub text: String,
    pub until: Instant,
}

/// Notes fade after 3s (like the web `note`), errors stay a little longer.
pub const TOAST_NOTE: Duration = Duration::from_secs(3);
pub const TOAST_ERROR: Duration = Duration::from_secs(6);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picker {
    Project,
    Engine,
    Model,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dictation {
    #[default]
    Off,
    Recording,
    Transcribing,
}

/// Host → omnibar.
#[derive(Debug, Clone, PartialEq)]
pub enum OmnibarCommand {
    SetProjects(Vec<String>),
    SetSources(Sources),
    /// Files of one linked folder, answering [`OmnibarEvent::NeedLinkFiles`].
    SetLinkFiles { link: String, files: Vec<String> },
    SetModels { claude: Vec<ModelOption>, agy: Vec<ModelOption> },
    SetEngine(Engine),
    SetModel(String),
    SetEngineState { engine: Engine, claude_model: String, agy_model: String },
    SetJumpTargets(Vec<JumpTarget>),
    /// `relie:omnibar-add`: text from elsewhere (a file, a ref); a `p:` tag replaces the box's own.
    AddText(String),
    /// A pasted image was uploaded: insert its reference (`withPiece`).
    InsertPiece(String),
    Focus,
    SetDictation(Dictation),
    /// Dictation transcript (`onResult`): appended like [`OmnibarCommand::AddText`].
    DictationResult(String),
    /// The submitted prompt was accepted: clear the box.
    Submitted,
    /// The submit failed: keep the text and show the error.
    SubmitFailed(String),
    Toast { kind: ToastKind, text: String },
    Show,
    Hide,
    Toggle,
    Quit,
}

/// Omnibar → host.
#[derive(Debug, Clone, PartialEq)]
pub enum OmnibarEvent {
    /// The window exists; `hwnd` lets the host track/focus it.
    Ready { hwnd: isize },
    /// GPUI could not create the window.
    Failed(String),
    /// Enter / Send. `project` is the detected `p:` tag (the server re-extracts it from `text` too).
    Submit { text: String, project: Option<String>, engine: Engine, model: String },
    EngineChanged(Engine),
    ModelChanged { engine: Engine, model: String },
    /// The project picker opened: reload `/api/projects` so tags used since show up.
    ReloadProjects,
    /// `@link/…` typed and that folder's files are not loaded yet.
    NeedLinkFiles(String),
    /// `Ctrl+V` with an image on the clipboard: upload it and answer with [`OmnibarCommand::InsertPiece`].
    ImagePasted { mime: &'static str, bytes: Vec<u8> },
    /// `Ctrl+V` with text exceeding [`MAX_TEXT`]: offload it to `/api/attachments` and answer with [`OmnibarCommand::InsertPiece`].
    TextPasted { text: String },
    /// Ctrl+D pressed (auto-repeat swallowed) or Mic clicked: start, or stop a tap-started recording.
    DictationToggle,
    /// D released after holding Ctrl+D ≥ [`DICTATION_HOLD`].
    DictationStop,
    /// Escape while recording: stop and discard.
    DictationCancel,
    Jump(JumpTarget),
    /// Escape with nothing else to close.
    Close,
    VisibilityChanged(bool),
    /// The GPUI loop ended.
    Exited,
}

// ---- Model ----

/// Longest prompt accepted from the keyboard / paste.
pub const MAX_TEXT: usize = 8000;
/// Completion pills shown at most (`MAX` in suggest.ts).
pub const MAX_SUGGESTIONS: usize = 8;
/// Goal/session jump rows shown at most.
pub const MAX_JUMPS: usize = 5;
/// Rows shown before a picker menu scrolls (matches `max-h-64` in Omnibar.tsx).
pub const MAX_PICKER_ROWS: usize = 8;
/// Rough characters per visual line of 13px text in the input.
const CHARS_PER_LINE: usize = 72;
/// 24px line height, 1 line = 28px, 4 lines = 100px (same as the textarea).
pub const LINE_H: f32 = 24.0;
pub const MAX_LINES: usize = 4;
/// Transparent margin around the cards, so their shadows are not cut by the window edge.
const PAD_X: f32 = 20.0;
const PAD_TOP: f32 = 8.0;
const PAD_BOTTOM: f32 = 28.0;
/// Bar height minus the input: border 2 + padding 20 + gap 8 + toolbar 32 + gap 8 + footer.
const FOOTER_H: f32 = 24.0;
const BAR_CHROME: f32 = 2.0 + 20.0 + 8.0 + 32.0 + 8.0 + FOOTER_H;
const PANEL_GAP: f32 = 8.0;
/// Panel border 2 + padding 12.
const PANEL_CHROME: f32 = 14.0;
const SECTION_H: f32 = 24.0;
const SECTION_GAP: f32 = 4.0;
const ROW_H: f32 = 32.0;

fn char_to_byte(s: &str, idx: usize) -> usize {
    s.char_indices().nth(idx).map(|(i, _)| i).unwrap_or(s.len())
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    needle.is_empty() || hay.to_lowercase().contains(&needle.to_lowercase())
}

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// Byte range of the whole `p:Name` / `project:Name` word and the name: the first whole word that matches,
/// same rule as the server's `extract_project` (and `TAG` in Omnibar.tsx).
pub fn find_project_tag(text: &str) -> Option<(usize, usize, &str)> {
    let mut start = None;
    for (i, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                let word = &text[s..i];
                let lower = word.to_ascii_lowercase();
                let prefix = if lower.starts_with("p:") {
                    2
                } else if lower.starts_with("project:") {
                    8
                } else {
                    continue;
                };
                let name = &word[prefix..];
                if !name.is_empty() && name.chars().all(is_tag_char) {
                    return Some((s, i, name));
                }
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    None
}

fn quote(s: &str) -> String {
    if s.chars().any(char::is_whitespace) {
        format!("\"{s}\"")
    } else {
        s.to_string()
    }
}

/// Completions for the last word of `query` (port of `suggest()`): `(start byte, items, link to load)`.
pub fn suggest(query: &str, projects: &[String], src: &Sources) -> (usize, Vec<Suggestion>, Option<String>) {
    let start = query.rfind(char::is_whitespace).map(|i| i + query[i..].chars().next().map_or(1, char::len_utf8)).unwrap_or(0);
    let word = &query[start..];
    let lower = word.to_ascii_lowercase();
    let p = lower.strip_prefix("p:").or_else(|| lower.strip_prefix("project:")).map(|_| &word[word.find(':').unwrap() + 1..]);
    if let Some(needle) = p {
        let items = projects
            .iter()
            .filter(|x| contains_ci(x, needle))
            .take(MAX_SUGGESTIONS)
            .map(|x| Suggestion::new(x.clone(), "project", format!("p:{x}")))
            .collect();
        return (start, items, None);
    }
    if let Some(rest) = word.strip_prefix('/') {
        if rest.contains('/') {
            return (start, vec![], None);
        }
        let first = query[..start].trim().is_empty();
        let items = src
            .commands
            .iter()
            .filter(|_| first)
            .chain(src.skills.iter())
            .filter(|c| contains_ci(&c.label, rest))
            .take(MAX_SUGGESTIONS)
            .cloned()
            .collect();
        return (start, items, None);
    }
    let Some(q) = word.strip_prefix('@') else { return (start, vec![], None) };
    if let Some(slash) = q.find('/').filter(|&s| s > 0) {
        let link = q[..slash].to_lowercase();
        if !src.links.iter().any(|l| *l == link) {
            return (start, vec![], None);
        }
        let Some(files) = src.link_files.get(&link) else { return (start, vec![], Some(link)) };
        let rest = &q[slash + 1..];
        let items = files
            .iter()
            .filter(|f| contains_ci(f, rest))
            .take(MAX_SUGGESTIONS)
            .map(|f| {
                let insert =
                    if f.chars().any(char::is_whitespace) { format!("@{link} \"{f}\"") } else { format!("@{link}/{f}") };
                Suggestion::new(f.clone(), format!("@{link}"), insert)
            })
            .collect();
        return (start, items, None);
    }
    let mut items: Vec<Suggestion> = src
        .links
        .iter()
        .filter(|l| contains_ci(l, q))
        .map(|l| Suggestion::new(format!("@{l}"), "linked folder", format!("@{l}")))
        .chain(src.services.iter().filter(|s| contains_ci(s, q)).map(|s| Suggestion::new(format!("@{s}"), "service", format!("@{s}"))))
        .collect();
    if !q.is_empty() {
        items.extend(
            src.files.iter().filter(|f| contains_ci(f, q)).map(|f| Suggestion::new(f.clone(), "library", quote(&format!("library/{f}")))),
        );
        items.truncate(MAX_SUGGESTIONS);
    }
    // A bare @ lists every link and service (capping it hid most MCPs behind the links).
    (start, items, None)
}

/// What a key press means to the view.
#[derive(Debug, Clone, PartialEq)]
pub enum OmniAction {
    Ignored,
    Edited,
    Submit,
    Close,
    ToggleDictation,
    CancelDictation,
    Paste,
    /// Copy the selection (or the whole text when nothing is selected).
    Copy,
    /// Copy the selection to the clipboard and delete it.
    Cut(String),
    Jump(JumpTarget),
}

/// The task bar's state, free of GPUI so it can be tested.
#[derive(Debug, Clone)]
pub struct OmnibarModel {
    pub text: String,
    /// Caret in characters (`0..=text.chars().count()`).
    pub cursor: usize,
    /// Other end of the selection (Shift+arrows, Ctrl+A); the selection is `anchor..cursor`.
    pub anchor: Option<usize>,
    pub engine: Engine,
    pub model: String,
    pub claude_model: String,
    pub agy_model: String,
    pub models_claude: Vec<ModelOption>,
    pub models_agy: Vec<ModelOption>,
    pub projects: Vec<String>,
    pub sources: Sources,
    pub jumps: Vec<JumpTarget>,
    pub picker: Option<Picker>,
    /// Highlighted completion pill.
    pub pick: usize,
    /// Text for which Escape hid the pills (they come back once it changes).
    pub dismissed: Option<String>,
    /// Highlighted jump row (arrows move it when no pills are showing).
    pub jump_pick: Option<usize>,
    pub sending: bool,
    pub dictation: Dictation,
    pub toast: Option<Toast>,
    /// Pasted images still uploading.
    pub uploading: usize,
}

impl Default for OmnibarModel {
    fn default() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            anchor: None,
            engine: Engine::default(),
            model: String::new(),
            claude_model: String::new(),
            agy_model: String::new(),
            models_claude: vec![ModelOption::default_cli()],
            models_agy: vec![ModelOption::default_cli()],
            projects: Vec::new(),
            sources: Sources::default(),
            jumps: Vec::new(),
            picker: None,
            pick: 0,
            dismissed: None,
            jump_pick: None,
            sending: false,
            dictation: Dictation::default(),
            toast: None,
            uploading: 0,
        }
    }
}

impl OmnibarModel {
    /// The box opens with a visible `p:Name ` tag when the user is in a project (an open desk).
    pub fn new(default_project: Option<&str>) -> Self {
        let text = match default_project {
            Some(p) if !p.is_empty() && p.chars().all(is_tag_char) => format!("p:{p} "),
            _ => String::new(),
        };
        Self { cursor: text.chars().count(), text, ..Default::default() }
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn set_text(&mut self, text: String) {
        self.cursor = text.chars().count();
        self.anchor = None;
        self.text = text;
        self.pick = 0;
        self.jump_pick = None;
    }

    pub fn detected_project(&self) -> Option<&str> {
        find_project_tag(&self.text).map(|(_, _, n)| n)
    }

    /// The chip's ✕: drop the tag word and the space after it.
    pub fn remove_project(&mut self) {
        if let Some((s, e, _)) = find_project_tag(&self.text) {
            let mut t = format!("{}{}", &self.text[..s], self.text[e..].trim_start_matches([' ', '\t']));
            if s == 0 {
                t = t.trim_start().to_string();
            }
            self.set_text(t);
        }
    }

    /// Project picker choice: replaces the current tag, or prefixes one.
    pub fn pick_project(&mut self, name: &str) {
        self.picker = None;
        let t = match find_project_tag(&self.text) {
            Some((s, e, _)) => format!("{}p:{name}{}", &self.text[..s], &self.text[e..]),
            None => format!("p:{name} {}", self.text.trim_start()),
        };
        self.set_text(t);
    }

    pub fn model_list(&self) -> &[ModelOption] {
        match self.engine {
            Engine::Claude => &self.models_claude,
            Engine::Agy => &self.models_agy,
        }
    }

    pub fn active_model_label(&self) -> &str {
        self.model_list()
            .iter()
            .find(|m| m.id == self.model)
            .map(|m| m.label.as_str())
            .unwrap_or_else(|| if self.model.is_empty() { "Default (CLI)" } else { self.model.as_str() })
    }

    pub fn select_engine(&mut self, engine: Engine) {
        self.engine = engine;
        self.model = match engine {
            Engine::Claude => self.claude_model.clone(),
            Engine::Agy => self.agy_model.clone(),
        };
    }

    pub fn select_model(&mut self, model: String) {
        match self.engine {
            Engine::Claude => self.claude_model = model.clone(),
            Engine::Agy => self.agy_model = model.clone(),
        }
        self.model = model;
    }

    pub fn set_engine_state(&mut self, engine: Engine, claude_model: String, agy_model: String) {
        self.claude_model = claude_model;
        self.agy_model = agy_model;
        self.select_engine(engine);
    }

    pub fn toggle_picker(&mut self, p: Picker) {
        self.picker = if self.picker == Some(p) { None } else { Some(p) };
    }

    /// Completion pills for the word being typed (only with the caret at the end, like the textarea).
    pub fn suggestions(&self) -> (usize, Vec<Suggestion>, Option<String>) {
        if self.cursor < self.len() || self.dismissed.as_deref() == Some(self.text.as_str()) {
            return (0, vec![], None);
        }
        suggest(&self.text, &self.projects, &self.sources)
    }

    pub fn choose(&mut self, i: usize) -> bool {
        let (start, items, _) = self.suggestions();
        let Some(it) = items.get(i) else { return false };
        let t = format!("{}{} ", &self.text[..start], it.insert);
        self.set_text(t);
        true
    }

    /// Goals and sessions whose title contains the typed text (tag removed), once there are ≥ 2 chars.
    pub fn jump_rows(&self) -> Vec<&JumpTarget> {
        let mut q = self.text.clone();
        if let Some((s, e, _)) = find_project_tag(&q) {
            q.replace_range(s..e, "");
        }
        let q = q.trim();
        if q.chars().count() < 2 || q.starts_with('/') || q.starts_with('@') || q.contains('\n') {
            return vec![];
        }
        self.jumps.iter().filter(|j| contains_ci(&j.title, q)).take(MAX_JUMPS).collect()
    }

    /// The selected character range, ordered and non-empty.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?.min(self.len());
        let c = self.cursor.min(self.len());
        (a != c).then(|| (a.min(c), a.max(c)))
    }

    pub fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection()?;
        Some(self.text.chars().skip(a).take(b - a).collect())
    }

    /// Deletes the selection; true when there was one.
    fn delete_selection(&mut self) -> bool {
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

    fn normalize_paste_text(text: &str, multiline: bool) -> String {
        text.replace("\r\n", "\n")
            .chars()
            .map(|c| match c {
                '\n' if multiline => '\n',
                '\n' | '\r' | '\t' => ' ',
                c => c,
            })
            .filter(|c| *c == '\n' || !c.is_control())
            .collect()
    }

    /// Returns true when inserting `text` (replacing any active selection) would exceed [`MAX_TEXT`].
    pub fn paste_exceeds_limit(&self, text: &str, multiline: bool) -> bool {
        let clean = Self::normalize_paste_text(text, multiline);
        if clean.is_empty() {
            return false;
        }
        let sel_len = self.selection().map(|(a, b)| b - a).unwrap_or(0);
        let remaining = self.len().saturating_sub(sel_len);
        let avail = MAX_TEXT.saturating_sub(remaining);
        clean.chars().count() > avail
    }

    /// Inserts text at the caret (replacing the selection); `multiline` keeps newlines (paste), otherwise they become spaces.
    pub fn insert_str(&mut self, text: &str, multiline: bool) -> bool {
        let clean = Self::normalize_paste_text(text, multiline);
        if clean.is_empty() {
            return false;
        }
        let replaced = self.delete_selection();
        let len = self.len();
        let avail = MAX_TEXT.saturating_sub(len);
        let ins: String = clean.chars().take(avail).collect();
        let added = ins.chars().count();
        if added == 0 {
            return replaced;
        }
        let at = self.cursor.min(len);
        self.text.insert_str(char_to_byte(&self.text, at), &ins);
        self.cursor = at + added;
        self.pick = 0;
        self.jump_pick = None;
        true
    }

    /// `withPiece`: append `piece` at the end with a separating space.
    pub fn insert_piece(&mut self, piece: &str) {
        let mut t = self.text.clone();
        if !t.is_empty() && !t.ends_with(char::is_whitespace) {
            t.push(' ');
        }
        t.push_str(piece);
        t.push(' ');
        self.set_text(t);
    }

    /// `relie:omnibar-add`: a `p:` tag in `text` replaces the box's own tag instead of doubling up.
    pub fn add_text(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let next = match (find_project_tag(text), find_project_tag(&self.text)) {
            (Some((ts, te, name)), Some((s, e, _))) => {
                let rest = format!("{} {}", &text[..ts], &text[te..]);
                let rest = rest.trim();
                let replaced = format!("{}p:{name}{}", &self.text[..s], &self.text[e..]);
                if rest.is_empty() {
                    replaced
                } else {
                    format!("{} {rest} ", replaced.trim_end())
                }
            }
            _ if self.text.trim().is_empty() => format!("{text} "),
            _ => format!("{} {text} ", self.text.trim_end()),
        };
        self.set_text(next);
    }

    /// Takes the prompt to send, or `None` when empty / already sending. The text stays until `Submitted`.
    pub fn begin_submit(&mut self) -> Option<OmnibarEvent> {
        let text = self.text.trim();
        if text.is_empty() || self.sending {
            return None;
        }
        self.sending = true;
        self.picker = None;
        Some(OmnibarEvent::Submit {
            text: text.to_string(),
            project: self.detected_project().map(str::to_string),
            engine: self.engine,
            model: self.model.clone(),
        })
    }

    pub fn toast(&mut self, kind: ToastKind, text: impl Into<String>, now: Instant) {
        let ttl = if kind == ToastKind::Error { TOAST_ERROR } else { TOAST_NOTE };
        self.toast = Some(Toast { kind, text: text.into(), until: now + ttl });
    }

    /// Drops an expired toast; true when something changed.
    pub fn expire_toast(&mut self, now: Instant) -> bool {
        if self.toast.as_ref().is_some_and(|t| t.until <= now) {
            self.toast = None;
            return true;
        }
        false
    }

    /// Applies a host command; returns true when the view should re-render.
    pub fn apply(&mut self, cmd: OmnibarCommand, now: Instant) -> bool {
        match cmd {
            OmnibarCommand::SetProjects(p) => self.projects = p,
            OmnibarCommand::SetSources(s) => self.sources = s,
            OmnibarCommand::SetLinkFiles { link, files } => {
                self.sources.link_files.insert(link, files);
            }
            OmnibarCommand::SetModels { claude, agy } => {
                self.models_claude = std::iter::once(ModelOption::default_cli())
                    .chain(claude.into_iter().filter(|m| !m.id.is_empty()))
                    .collect();
                self.models_agy = std::iter::once(ModelOption::default_cli())
                    .chain(agy.into_iter().filter(|m| !m.id.is_empty()))
                    .collect();
            }
            OmnibarCommand::SetEngine(e) => self.select_engine(e),
            OmnibarCommand::SetModel(m) => self.select_model(m),
            OmnibarCommand::SetEngineState { engine, claude_model, agy_model } => {
                self.set_engine_state(engine, claude_model, agy_model);
            }
            OmnibarCommand::SetJumpTargets(j) => {
                self.jumps = j;
                self.jump_pick = None;
            }
            OmnibarCommand::AddText(t) | OmnibarCommand::DictationResult(t) => self.add_text(&t),
            OmnibarCommand::InsertPiece(p) => {
                self.uploading = self.uploading.saturating_sub(1);
                self.insert_piece(&p);
            }
            OmnibarCommand::Focus => return false,
            OmnibarCommand::SetDictation(d) => self.dictation = d,
            OmnibarCommand::Submitted => {
                self.sending = false;
                self.set_text(String::new());
            }
            OmnibarCommand::SubmitFailed(err) => {
                self.sending = false;
                self.uploading = 0;
                self.toast(ToastKind::Error, err, now);
            }
            OmnibarCommand::Toast { kind, text } => {
                if kind == ToastKind::Error {
                    self.uploading = 0;
                }
                self.toast(kind, text, now);
            }
            OmnibarCommand::Show | OmnibarCommand::Hide | OmnibarCommand::Toggle | OmnibarCommand::Quit => {
                return false;
            }
        }
        true
    }

    /// (line index, column) of the caret over logical (`\n`) lines.
    fn caret_line_col(&self) -> (usize, usize) {
        let before: String = self.text.chars().take(self.cursor).collect();
        let line = before.matches('\n').count();
        let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count());
        (line, col)
    }

    fn move_vertical(&mut self, down: bool) -> bool {
        let lines: Vec<&str> = self.text.split('\n').collect();
        let (line, col) = self.caret_line_col();
        let target = if down { line + 1 } else { line.wrapping_sub(1) };
        let Some(t) = lines.get(target) else { return false };
        let offset: usize = lines[..target].iter().map(|l| l.chars().count() + 1).sum();
        self.cursor = offset + col.min(t.chars().count());
        true
    }

    fn delete_range(&mut self, from: usize, to: usize) {
        let (a, b) = (char_to_byte(&self.text, from), char_to_byte(&self.text, to));
        self.text.drain(a..b);
        self.cursor = from;
        self.anchor = None;
        self.pick = 0;
        self.jump_pick = None;
    }

    /// Moves the caret; with `extend` (Shift held) the selection grows from where the caret was.
    fn move_to(&mut self, to: usize, extend: bool) -> OmniAction {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = to;
        OmniAction::Edited
    }

    /// Text editor keys (no IME). `Ctrl+D`, `Ctrl+V`, `Ctrl+C`, `Ctrl+X` are returned for the view to run.
    pub fn handle_key(&mut self, key: &str, key_char: Option<&str>, ctrl: bool, alt: bool, shift: bool) -> OmniAction {
        use OmniAction::*;
        let len = self.len();
        self.cursor = self.cursor.min(len);
        let pills = self.suggestions().1.len();
        let jumps = self.jump_rows().len();
        let sel = self.selection();
        let key_lower = key.to_ascii_lowercase();
        match key_lower.as_str() {
            "escape" => {
                if self.dictation == Dictation::Recording {
                    return CancelDictation;
                }
                if self.picker.take().is_some() {
                    return Edited;
                }
                if self.anchor.take().is_some() && sel.is_some() {
                    return Edited;
                }
                if pills > 0 {
                    self.dismissed = Some(self.text.clone());
                    return Edited;
                }
                if self.jump_pick.take().is_some() {
                    return Edited;
                }
                return Close;
            }
            "d" | "D" if ctrl && !alt => return ToggleDictation,
            "v" | "V" if ctrl && !alt => return Paste,
            "c" | "C" if ctrl && !alt => return Copy,
            "a" | "A" if ctrl && !alt => {
                if len == 0 {
                    return Ignored;
                }
                self.anchor = Some(0);
                self.cursor = len;
                return Edited;
            }
            "x" | "X" if ctrl && !alt => {
                let Some(cut) = self.selected_text() else { return Ignored };
                self.delete_selection();
                return Cut(cut);
            }
            "enter" | "return" | "numpad_enter" if ctrl || shift => {
                return if self.insert_str("\n", true) { Edited } else { Ignored };
            }
            "enter" | "return" | "numpad_enter" => {
                if pills > 0 {
                    let pick = self.pick.min(pills - 1);
                    return if self.choose(pick) { Edited } else { Ignored };
                }
                if let Some(j) = self.jump_pick.and_then(|i| self.jump_rows().get(i).map(|j| (*j).clone())) {
                    self.jump_pick = None;
                    return Jump(j);
                }
                return if self.text.trim().is_empty() || self.sending { Ignored } else { Submit };
            }
            "tab" if pills > 0 => {
                let pick = self.pick.min(pills - 1);
                return if self.choose(pick) { Edited } else { Ignored };
            }
            "up" | "down" => {
                let down = key == "down";
                self.anchor = None;
                if pills > 0 {
                    self.pick = (self.pick + if down { 1 } else { pills - 1 }) % pills;
                    return Edited;
                }
                if self.move_vertical(down) {
                    return Edited;
                }
                if jumps > 0 {
                    self.jump_pick = match (self.jump_pick, down) {
                        (None, true) => Some(0),
                        (None, false) => Some(jumps - 1),
                        (Some(i), true) => Some((i + 1) % jumps),
                        (Some(0), false) => None,
                        (Some(i), false) => Some(i - 1),
                    };
                    return Edited;
                }
                return if sel.is_some() { Edited } else { Ignored };
            }
            "left" if !alt => {
                if let (Some((a, _)), false) = (sel, shift) {
                    return self.move_to(a, false);
                }
                if self.cursor == 0 {
                    return Ignored;
                }
                let to = if ctrl { self.word_start(self.cursor) } else { self.cursor - 1 };
                return self.move_to(to, shift);
            }
            "right" if !alt => {
                if let (Some((_, b)), false) = (sel, shift) {
                    return self.move_to(b, false);
                }
                if self.cursor >= len {
                    return Ignored;
                }
                let to = if ctrl { self.word_end(self.cursor) } else { self.cursor + 1 };
                return self.move_to(to, shift);
            }
            "home" if !alt => {
                let (_, col) = self.caret_line_col();
                let to = if ctrl { 0 } else { self.cursor - col };
                return if to != self.cursor || sel.is_some() { self.move_to(to, shift) } else { Ignored };
            }
            "end" if !alt => {
                let to = if ctrl {
                    len
                } else {
                    let rest: String = self.text.chars().skip(self.cursor).collect();
                    self.cursor + rest.find('\n').map_or(rest.chars().count(), |b| rest[..b].chars().count())
                };
                return if to != self.cursor || sel.is_some() { self.move_to(to, shift) } else { Ignored };
            }
            "backspace" => {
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
            "delete" => {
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
            "space" if ctrl == alt => return if self.insert_str(" ", false) { Edited } else { Ignored },
            _ => {}
        }
        // Ctrl/Alt chords are shortcuts (AltGr arrives as ctrl+alt with a key_char, so allow that).
        if ctrl != alt {
            return Ignored;
        }
        match key_char {
            Some(c) if !c.is_empty() && !c.chars().any(char::is_control) => {
                if self.insert_str(c, false) {
                    Edited
                } else {
                    Ignored
                }
            }
            _ => Ignored,
        }
    }

    fn word_start(&self, from: usize) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = from;
        while i > 0 && chars[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !chars[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    fn word_end(&self, from: usize) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = from;
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
        i
    }

    /// Visual rows of the input: each logical line word-wrapped at [`CHARS_PER_LINE`] chars. Each row is
    /// `(first char index, char count, last row of its logical line)`. The view draws exactly these rows, so
    /// height, scrolling and the caret's row all agree with what is on screen.
    pub fn visual_rows(&self) -> Vec<(usize, usize, bool)> {
        let mut rows = Vec::new();
        let mut base = 0usize;
        for line in self.text.split('\n') {
            let chars: Vec<char> = line.chars().collect();
            let n = chars.len();
            let mut start = 0usize;
            while n - start > CHARS_PER_LINE {
                let limit = start + CHARS_PER_LINE;
                // Break after the last space that fits; a single overlong word is cut hard.
                let end = (start + 1..=limit).rev().find(|&i| chars[i - 1] == ' ').unwrap_or(limit);
                rows.push((base + start, end - start, false));
                start = end;
            }
            rows.push((base + start, n - start, true));
            base += n + 1;
        }
        rows
    }

    /// Index into [`Self::visual_rows`] of the row holding the caret.
    fn caret_row(&self, rows: &[(usize, usize, bool)]) -> usize {
        rows.iter()
            .position(|&(s, len, last)| self.cursor >= s && (self.cursor < s + len || (last && self.cursor == s + len)))
            .unwrap_or(rows.len().saturating_sub(1))
    }

    /// Visual lines of the input (see [`Self::visual_rows`]).
    pub fn visual_lines(&self) -> usize {
        self.visual_rows().len()
    }

    /// 28px for one line, growing to 100px at 4 lines; more lines scroll inside.
    pub fn input_height(&self) -> f32 {
        4.0 + LINE_H * self.visual_lines().clamp(1, MAX_LINES) as f32
    }

    /// Visual rows to draw: at most [`MAX_LINES`], the window ending at the caret's row once it overflows,
    /// so typing past the 4th row (wrapped or not) scrolls the text up and the caret stays in view.
    pub fn visible_line_range(&self) -> (usize, usize) {
        let rows = self.visual_rows();
        let total = rows.len();
        if total <= MAX_LINES {
            return (0, total);
        }
        let end = (self.caret_row(&rows) + 1).max(MAX_LINES).min(total);
        (end - MAX_LINES, end)
    }

    /// Rows per section of the panel under the bar: an open picker alone, otherwise completions then jumps.
    pub fn panel_sections(&self) -> Vec<usize> {
        if let Some(p) = self.picker {
            return vec![match p {
                Picker::Project => self.projects.len().clamp(1, MAX_PICKER_ROWS),
                Picker::Engine => 2,
                Picker::Model => self.model_rows().clamp(1, MAX_PICKER_ROWS),
            }];
        }
        [self.suggestions().1.len(), self.jump_rows().len()].into_iter().filter(|n| *n > 0).collect()
    }

    fn model_rows(&self) -> usize {
        let list = self.model_list();
        let custom = !self.model.is_empty() && !list.iter().any(|m| m.id == self.model);
        (list.len() + custom as usize).max(1)
    }

    /// Total height the window needs: shadow padding, the bar (input, toolbar, footer) and the panel below it.
    pub fn desired_height(&self) -> f32 {
        let mut h = PAD_TOP + BAR_CHROME + self.input_height() + PAD_BOTTOM;
        let sections = self.panel_sections();
        if !sections.is_empty() {
            h += PANEL_GAP
                + PANEL_CHROME
                + sections.iter().map(|n| SECTION_H + ROW_H * *n as f32).sum::<f32>()
                + SECTION_GAP * (sections.len() - 1) as f32;
        }
        h
    }
}

// ---- View ----

pub struct OmnibarView {
    pub model: OmnibarModel,
    events: Sender<OmnibarEvent>,
    hwnd: Option<win32::Hwnd>,
    visible: bool,
    quit_app_on_close: bool,
    last_size: (f32, f32),
    focus: FocusHandle,
    caret_on: bool,
    wants_focus: bool,
    /// Bumped on every show so the entrance animation replays.
    open_seq: usize,
    /// When Ctrl+D went down (hold-to-talk vs tap).
    dictation_down: Option<Instant>,
    /// Links whose files were already requested.
    requested_links: HashSet<String>,
    _tasks: Vec<Task<()>>,
}

const ACCENT: u32 = 0x22D3EE;
const AZURE: u32 = 0x60A5FA;
const VIOLET: u32 = 0x818CF8;
const SUN: u32 = 0xFBBF24;
const INK: u32 = 0x0B1120;
const TEXT: u32 = 0xF1F5F9;
const MUTED: u32 = 0x94A3B8;
const DIM: u32 = 0x64748B;

fn alpha(hex: u32, a: f32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    c.a = a;
    c
}

fn is_dictation_key(ks: &gpui::Keystroke) -> bool {
    ks.modifiers.control && !ks.modifiers.alt && ks.key.eq_ignore_ascii_case("d")
}

fn shadow(color: Hsla, y: f32, blur: f32, spread: f32) -> BoxShadow {
    BoxShadow { color, offset: point(px(0.0), px(y)), blur_radius: px(blur), spread_radius: px(spread) }
}

/// A small key cap: `↵`, `Esc`, `Ctrl+D`.
fn keycap(label: &'static str) -> gpui::Div {
    div()
        .flex_none()
        .h(px(16.0))
        .px(px(5.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .bg(alpha(0xFFFFFF, 0.05))
        .border_1()
        .border_color(alpha(0xFFFFFF, 0.1))
        .text_size(px(10.0))
        .text_color(rgb(MUTED))
        .child(label)
}

fn hint(key: &'static str, what: &'static str) -> gpui::Div {
    div().flex().items_center().gap(px(4.0)).child(keycap(key)).child(div().text_color(rgb(DIM)).child(what))
}

const CARET: &str = crate::text_input::CARET;

/// One logical line as text plus highlight runs: delegates to [`crate::text_input::styled_line`].
fn styled_line(
    line: &str,
    line_start: usize,
    cursor: usize,
    sel: Option<(usize, usize)>,
    caret_color: Option<Hsla>,
) -> (String, Vec<(std::ops::Range<usize>, HighlightStyle)>) {
    crate::text_input::styled_line(line, line_start, cursor, sel, caret_color, alpha(ACCENT, 0.32))
}

impl OmnibarView {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        commands: Receiver<OmnibarCommand>,
        events: Sender<OmnibarEvent>,
        default_project: Option<&str>,
        visible: bool,
        quit_app_on_close: bool,
    ) -> Self {
        let model = OmnibarModel::new(default_project);
        let initial_size = win32::clamp_omnibar_logical(win32::OMNIBAR_W, model.desired_height());
        let hwnd = win32::hwnd_of(window);
        if let Some(h) = hwnd {
            let ready_events = events.clone();
            let (w, height) = initial_size;
            cx.spawn_in(window, async move |this, cx| {
                win32::apply_activating_overlay_styles(h);
                win32::place_centered_top(h, w, height, win32::OMNIBAR_TOP_MARGIN);
                if visible {
                    win32::set_visible_activating(h, true);
                    let _ = this.update_in(cx, |_, window, _| window.refresh());
                }
                let _ = ready_events.try_send(OmnibarEvent::Ready { hwnd: h.as_isize() });
            })
            .detach();
        }

        let command_loop = cx.spawn_in(window, async move |this, cx| {
            while let Ok(cmd) = commands.recv().await {
                if this.update_in(cx, |view, window, cx| view.handle_command(cmd, window, cx)).is_err() {
                    break;
                }
            }
        });
        // Caret blink and toast expiry; renders only when one of them changed.
        let ticker = cx.spawn_in(window, async move |this, cx| loop {
            let wait = this
                .update_in(cx, |view, window, cx| {
                    let mut dirty = view.model.expire_toast(Instant::now());
                    if view.visible && view.focus.is_focused(window) {
                        view.caret_on = !view.caret_on;
                        dirty = true;
                    }
                    if dirty {
                        cx.notify();
                    }
                    if view.visible || view.model.toast.is_some() {
                        Duration::from_millis(530)
                    } else {
                        Duration::from_secs(2)
                    }
                })
                .ok();
            let Some(wait) = wait else { break };
            cx.background_executor().timer(wait).await;
        });
        Self {
            model,
            events,
            hwnd,
            visible,
            quit_app_on_close,
            last_size: initial_size,
            focus: cx.focus_handle(),
            caret_on: true,
            wants_focus: visible,
            open_seq: 0,
            dictation_down: None,
            requested_links: HashSet::new(),
            _tasks: vec![command_loop, ticker],
        }
    }

    fn emit(&self, ev: OmnibarEvent) {
        let _ = self.events.try_send(ev);
    }

    fn run_win32(&self, cx: &mut Context<Self>, f: impl FnOnce(win32::Hwnd) + 'static) {
        if let Some(h) = self.hwnd {
            cx.foreground_executor().spawn(async move { f(h) }).detach();
        }
    }

    fn set_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        if visible == self.visible {
            if visible {
                // Already open (e.g. the hotkey again from another app): just take the focus back.
                self.wants_focus = true;
                self.run_win32(cx, |h| win32::set_visible_activating(h, true));
                cx.notify();
            }
            return;
        }
        self.visible = visible;
        self.wants_focus = visible;
        if visible {
            self.open_seq += 1;
            self.caret_on = true;
            // Size first, then show: the window never appears at the previous size and jumps.
            self.sync_window(cx);
            self.run_win32(cx, |h| win32::set_visible_activating(h, true));
            window.refresh();
        } else {
            self.model.picker = None;
            self.model.jump_pick = None;
            // Present one empty frame before hiding, so the next show never flashes the old content,
            // then shrink back to minimum height so swapchain/MSAA textures release GPU memory while hidden.
            if let Some(h) = self.hwnd {
                let this = cx.weak_entity();
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |_, cx| {
                        let still_hidden = this.read_with(cx, |v, _| !v.visible).unwrap_or(true);
                        if still_hidden {
                            win32::set_visible_activating(h, false);
                            let min_size = (win32::OMNIBAR_W, win32::OMNIBAR_MIN_H);
                            let should_shrink = this
                                .update(cx, |v, _| {
                                    if v.last_size != min_size {
                                        v.last_size = min_size;
                                        true
                                    } else {
                                        false
                                    }
                                })
                                .unwrap_or(false);
                            if should_shrink {
                                win32::resize_centered_top(
                                    h,
                                    min_size.0,
                                    min_size.1,
                                    win32::OMNIBAR_TOP_MARGIN,
                                );
                            }
                        }
                    });
                });
            }
        }
        self.emit(OmnibarEvent::VisibilityChanged(visible));
        cx.notify();
    }

    fn sync_window(&mut self, cx: &mut Context<Self>) {
        let size = win32::clamp_omnibar_logical(win32::OMNIBAR_W, self.model.desired_height());
        if self.last_size != size {
            self.last_size = size;
            self.run_win32(cx, move |h| {
                win32::resize_centered_top(h, size.0, size.1, win32::OMNIBAR_TOP_MARGIN);
            });
        }
    }

    fn handle_command(&mut self, cmd: OmnibarCommand, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            OmnibarCommand::Show => {
                self.set_visible(true, window, cx);
                return;
            }
            OmnibarCommand::Hide => {
                self.set_visible(false, window, cx);
                return;
            }
            OmnibarCommand::Toggle => {
                self.set_visible(!self.visible, window, cx);
                return;
            }
            OmnibarCommand::Quit => {
                window.remove_window();
                if self.quit_app_on_close {
                    cx.quit();
                }
                return;
            }
            OmnibarCommand::Focus => {
                self.focus.focus(window);
                self.set_visible(true, window, cx);
            }
            _ => {}
        }
        if self.model.apply(cmd, Instant::now()) {
            self.after_edit();
            self.sync_window(cx);
            cx.notify();
        }
    }

    /// Asks the host for an `@link/` folder's files the first time they are needed.
    fn after_edit(&mut self) {
        self.caret_on = true;
        if let (_, _, Some(link)) = self.model.suggestions() {
            if self.requested_links.insert(link.clone()) {
                self.emit(OmnibarEvent::NeedLinkFiles(link));
            }
        }
    }

    fn submit(&mut self) {
        if let Some(ev) = self.model.begin_submit() {
            self.emit(ev);
        }
    }

    fn toggle_dictation(&mut self) {
        self.emit(OmnibarEvent::DictationToggle);
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let item = cx.read_from_clipboard();
        if let Some(img) = crate::extract_clipboard_image(item.as_ref()) {
            self.model.uploading += 1;
            self.emit(OmnibarEvent::ImagePasted { mime: img.mime, bytes: img.bytes });
            self.model.toast(ToastKind::Info, "Attaching image…".to_string(), Instant::now());
            return;
        }
        if let Some(text) = item.and_then(|i| i.text()) {
            if self.model.paste_exceeds_limit(&text, true) {
                self.model.delete_selection();
                self.model.uploading += 1;
                self.emit(OmnibarEvent::TextPasted { text });
                self.model.toast(ToastKind::Info, "Attaching pasted text…".to_string(), Instant::now());
            } else if self.model.insert_str(&text, true) {
                self.after_edit();
            }
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        if ev.is_held && is_dictation_key(ks) {
            // OS auto-repeat while Ctrl+D is held would toggle the mic straight back off.
            cx.stop_propagation();
            return;
        }
        let m = &ks.modifiers;
        match self.model.handle_key(&ks.key, ks.key_char.as_deref(), m.control, m.alt, m.shift) {
            OmniAction::Ignored => return,
            OmniAction::Edited => self.after_edit(),
            OmniAction::Submit => self.submit(),
            OmniAction::Close => {
                self.set_visible(false, window, cx);
                self.emit(OmnibarEvent::Close);
            }
            OmniAction::ToggleDictation => {
                self.dictation_down = Some(Instant::now());
                self.toggle_dictation();
            }
            OmniAction::CancelDictation => self.emit(OmnibarEvent::DictationCancel),
            OmniAction::Paste => self.paste(cx),
            OmniAction::Copy => {
                let text = self.model.selected_text().unwrap_or_else(|| self.model.text.clone());
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            OmniAction::Cut(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.after_edit();
            }
            OmniAction::Jump(j) => self.emit(OmnibarEvent::Jump(j)),
        }
        self.sync_window(cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn on_key_up(&mut self, ev: &KeyUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !ev.keystroke.key.eq_ignore_ascii_case("d") {
            return;
        }
        let Some(since) = self.dictation_down.take() else { return };
        if since.elapsed() >= DICTATION_HOLD {
            self.emit(OmnibarEvent::DictationStop);
        }
        cx.stop_propagation();
    }

    // ---- Rendering pieces ----

    fn icon_button(
        id: impl Into<SharedString>,
        glyph: impl Into<SharedString>,
        active: Option<u32>,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let base = div()
            .id(id.into())
            .size(px(30.0))
            .flex_none()
            .rounded(px(9.0))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.0))
            .cursor_pointer()
            .child(glyph.into());
        let styled = match active {
            Some(c) => base.bg(alpha(c, 0.16)).text_color(rgb(c)).border_1().border_color(alpha(c, 0.45)),
            None => base.text_color(rgb(MUTED)).hover(|s| s.bg(alpha(0xFFFFFF, 0.07)).text_color(rgb(TEXT))),
        };
        styled.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(cx.listener(
            move |view, _: &ClickEvent, window, cx| {
                on_click(view, window, cx);
                view.sync_window(cx);
                cx.notify();
            },
        ))
    }

    /// A toolbar pill: glyph + label, highlighted in `color` while its picker is open.
    fn toolbar_pill(
        id: &'static str,
        glyph: &'static str,
        label: String,
        color: u32,
        open: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .flex_none()
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(9.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(11.5))
            .cursor_pointer()
            .border_1()
            .when(open, |d| d.bg(alpha(color, 0.14)).border_color(alpha(color, 0.45)).text_color(rgb(color)))
            .when(!open, |d| {
                d.border_color(alpha(0xFFFFFF, 0.06))
                    .bg(alpha(0xFFFFFF, 0.025))
                    .text_color(rgb(MUTED))
                    .hover(|s| s.bg(alpha(0xFFFFFF, 0.07)).text_color(rgb(TEXT)))
            })
            .child(div().text_color(rgb(color)).child(glyph))
            .child(div().max_w(px(150.0)).truncate().child(label))
            .child(div().text_size(px(8.0)).text_color(rgb(DIM)).child(if open { "▲" } else { "▼" }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                on_click(view, window, cx);
                view.sync_window(cx);
                cx.notify();
            }))
    }

    /// A row of the results panel: icon tile, label, hint, and an `↵` cap when highlighted.
    fn result_row(
        id: SharedString,
        glyph: &'static str,
        label: String,
        hint: String,
        selected: bool,
        color: u32,
        mono: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .h(px(ROW_H))
            .px(px(8.0))
            .rounded(px(9.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .cursor_pointer()
            .when(selected, |d| d.bg(alpha(color, 0.12)))
            .when(!selected, |d| d.hover(|s| s.bg(alpha(0xFFFFFF, 0.045))))
            .child(
                div()
                    .flex_none()
                    .size(px(22.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.0))
                    .bg(alpha(color, if selected { 0.22 } else { 0.12 }))
                    .text_color(rgb(color))
                    .child(glyph),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(if selected { rgb(0xFFFFFF) } else { rgb(0xE2E8F0) })
                    .when(mono, |d| d.font_family("Cascadia Mono").text_size(px(12.0)))
                    .child(label),
            )
            .when(!hint.is_empty(), |d| d.child(div().flex_none().max_w(px(220.0)).truncate().text_size(px(10.5)).text_color(rgb(DIM)).child(hint)))
            .when(selected, |d| d.child(keycap("↵")))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                on_click(view, window, cx);
                view.focus.focus(window);
                view.after_edit();
                view.sync_window(cx);
                cx.notify();
            }))
    }

    fn section(title: &'static str, right: &'static str) -> gpui::Div {
        div()
            .h(px(SECTION_H))
            .px(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(10.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(DIM))
            .child(title)
            .child(div().font_weight(FontWeight::NORMAL).child(right))
    }

    /// Sections under the bar, matching [`OmnibarModel::panel_sections`]: an open picker alone, otherwise
    /// completions, then goals/sessions to jump to.
    fn panel(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let m = &self.model;
        let mut sections: Vec<gpui::Div> = Vec::new();
        if let Some(picker) = m.picker {
            let mut col = div().flex().flex_col();
            match picker {
                Picker::Project => {
                    col = col.child(Self::section("Project", "scopes the agent"));
                    let current = m.detected_project().map(str::to_string);
                    if m.projects.is_empty() {
                        col = col.child(Self::result_row("proj-none".into(), "▣", "No projects yet".into(), "type p:Name".into(), false, DIM, false, cx, |_, _, _| {}));
                    } else {
                        let visible_rows = m.projects.len().clamp(1, MAX_PICKER_ROWS);
                        let mut list_col = div().id("picker-project-list").max_h(px(ROW_H * visible_rows as f32)).overflow_y_scroll().flex().flex_col();
                        for (i, name) in m.projects.iter().enumerate() {
                            let n = name.clone();
                            let sel = current.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(name));
                            list_col = list_col.child(Self::result_row(
                                format!("proj-{i}").into(),
                                "▣",
                                name.clone(),
                                if sel { "current".into() } else { String::new() },
                                sel,
                                ACCENT,
                                false,
                                cx,
                                move |v, _, _| v.model.pick_project(&n),
                            ));
                        }
                        col = col.child(list_col);
                    }
                }
                Picker::Engine => {
                    col = col.child(Self::section("Engine", "runs the agent"));
                    for (i, e) in [Engine::Claude, Engine::Agy].into_iter().enumerate() {
                        let color = if e == Engine::Claude { SUN } else { AZURE };
                        col = col.child(Self::result_row(
                            format!("engine-{i}").into(),
                            e.icon(),
                            e.label().into(),
                            if m.engine == e { "active".into() } else { String::new() },
                            m.engine == e,
                            color,
                            false,
                            cx,
                            move |v, _, _| {
                                v.model.picker = None;
                                if v.model.engine != e {
                                    v.model.select_engine(e);
                                    v.emit(OmnibarEvent::EngineChanged(e));
                                }
                            },
                        ));
                    }
                }
                Picker::Model => {
                    let heading = if m.engine == Engine::Claude { "Claude model" } else { "Antigravity model" };
                    col = col.child(Self::section(heading, ""));
                    let list = m.model_list().to_vec();
                    let visible_rows = m.model_rows().clamp(1, MAX_PICKER_ROWS);
                    let mut list_col = div().id("picker-model-list").max_h(px(ROW_H * visible_rows as f32)).overflow_y_scroll().flex().flex_col();
                    for (i, opt) in list.iter().enumerate() {
                        let id = opt.id.clone();
                        let sel = m.model == opt.id;
                        list_col = list_col.child(Self::result_row(
                            format!("model-{i}").into(),
                            "◈",
                            opt.label.clone(),
                            if sel { "active".into() } else { String::new() },
                            sel,
                            AZURE,
                            false,
                            cx,
                            move |v, _, _| {
                                v.model.picker = None;
                                if v.model.model != id {
                                    let engine = v.model.engine;
                                    v.model.select_model(id.clone());
                                    v.emit(OmnibarEvent::ModelChanged { engine, model: id.clone() });
                                }
                            },
                        ));
                    }
                    let custom = !m.model.is_empty() && !list.iter().any(|o| o.id == m.model);
                    if custom {
                        list_col = list_col.child(Self::result_row("model-custom".into(), "◈", m.model.clone(), "custom".into(), true, AZURE, false, cx, |v, _, _| v.model.picker = None));
                    } else if list.is_empty() {
                        list_col = list_col.child(Self::result_row("model-none".into(), "◈", "Default (CLI)".into(), String::new(), false, DIM, false, cx, |v, _, _| v.model.picker = None));
                    }
                    col = col.child(list_col);
                }
            }
            sections.push(col);
        } else {
            let (_, items, _) = m.suggestions();
            if !items.is_empty() {
                let pick = m.pick.min(items.len() - 1);
                let mut col = div().flex().flex_col().child(Self::section("Complete", "Tab / ↵ to insert"));
                for (i, it) in items.iter().enumerate() {
                    let (glyph, color) = if it.hint == "project" {
                        ("▣", ACCENT)
                    } else if it.label.starts_with('/') {
                        ("/", VIOLET)
                    } else if it.label.starts_with('@') {
                        ("@", AZURE)
                    } else {
                        ("▤", MUTED)
                    };
                    col = col.child(Self::result_row(
                        format!("pill-{i}").into(),
                        glyph,
                        it.label.clone(),
                        it.hint.clone(),
                        i == pick,
                        color,
                        true,
                        cx,
                        move |v, _, _| {
                            v.model.choose(i);
                        },
                    ));
                }
                sections.push(col);
            }
            let rows: Vec<JumpTarget> = m.jump_rows().into_iter().cloned().collect();
            if !rows.is_empty() {
                let mut col = div().flex().flex_col().child(Self::section("Jump to", "↑↓ to select"));
                for (i, j) in rows.into_iter().enumerate() {
                    let (glyph, color) = match j.kind {
                        JumpKind::Goal => ("◎", SUN),
                        JumpKind::Session => ("▶", ACCENT),
                    };
                    let meta = [j.status.as_deref(), j.project.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                    let target = j.clone();
                    col = col.child(Self::result_row(
                        format!("jump-{i}").into(),
                        glyph,
                        j.title.clone(),
                        meta,
                        m.jump_pick == Some(i),
                        color,
                        false,
                        cx,
                        move |v, _, _| {
                            v.model.jump_pick = None;
                            v.emit(OmnibarEvent::Jump(target.clone()));
                        },
                    ));
                }
                sections.push(col);
            }
        }
        if sections.is_empty() {
            return None;
        }
        Some(
            div()
                .w_full()
                .p(px(6.0))
                .rounded(px(16.0))
                .bg(alpha(INK, 0.97))
                .border_1()
                .border_color(alpha(0xFFFFFF, 0.08))
                .shadow(vec![shadow(alpha(0x000000, 0.5), 10.0, 22.0, -6.0)])
                .flex()
                .flex_col()
                .gap(px(SECTION_GAP))
                .children(sections),
        )
    }

    fn input_box(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &self.model;
        let caret = (!m.sending).then(|| if self.caret_on { rgb(ACCENT).into() } else { alpha(ACCENT, 0.0) });
        let placeholder = match m.dictation {
            Dictation::Recording => Some(("Listening… release Ctrl+D, or tap it again", AZURE)),
            Dictation::Transcribing => Some(("Transcribing…", VIOLET)),
            Dictation::Off if m.text.is_empty() => Some(("Ask Relie anything…   p:project · @folder · /command", DIM)),
            Dictation::Off => None,
        };
        let body = match placeholder {
            Some((text, color)) => {
                let (mut s, mut runs) = styled_line("", 0, 0, None, caret);
                if s == " " {
                    s.clear();
                    runs.clear();
                }
                let b = s.len();
                s.push_str(text);
                runs.push((b..s.len(), HighlightStyle { color: Some(rgb(color).into()), ..Default::default() }));
                div().child(StyledText::new(s).with_highlights(runs))
            }
            None => {
                // Draw only the visible window of visual rows; the caret and selection are styled runs of each
                // row. Rows are bottom-anchored so if the font ever wraps a row once more, the top is clipped
                // instead of the caret's row.
                let rows = m.visual_rows();
                let caret_row = m.caret_row(&rows);
                let (from, to) = m.visible_line_range();
                let sel = m.selection();
                let chars: Vec<char> = m.text.chars().collect();
                let mut col = div().size_full().flex().flex_col().justify_end().text_color(rgb(0xF8FAFC));
                for (i, &(start, len, _)) in rows.iter().enumerate().take(to).skip(from) {
                    let row: String = chars[start..start + len].iter().collect();
                    let cursor = if i == caret_row { m.cursor } else { usize::MAX };
                    let (s, runs) = styled_line(&row, start, cursor, sel, caret);
                    col = col.child(div().flex_none().min_h(px(LINE_H)).child(StyledText::new(s).with_highlights(runs)));
                }
                col
            }
        };
        div()
            .id("omnibar-input")
            .flex_1()
            .min_w(px(0.0))
            .h(px(m.input_height()))
            .px(px(2.0))
            .py(px(2.0))
            .overflow_hidden()
            .text_size(px(15.0))
            .line_height(px(LINE_H))
            .cursor_text()
            .on_mouse_down(MouseButton::Left, cx.listener(|view, _: &MouseDownEvent, window, cx| {
                view.focus.focus(window);
                view.model.picker = None;
                view.model.anchor = None;
                view.caret_on = true;
                view.sync_window(cx);
                cx.notify();
            }))
            .child(body)
    }

    fn brand_badge(&self) -> impl IntoElement {
        let busy = self.model.sending;
        div()
            .flex_none()
            .mt(px(1.0))
            .size(px(26.0))
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .bg(linear_gradient(135.0, linear_color_stop(rgb(ACCENT), 0.0), linear_color_stop(rgb(VIOLET), 1.0)))
            .shadow(vec![shadow(alpha(ACCENT, 0.35), 0.0, 12.0, -2.0)])
            .text_size(px(13.0))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(INK))
            .child(if busy { "…" } else { "✦" })
    }

    fn project_chip(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let name = self.model.detected_project()?.to_string();
        Some(
            div()
                .flex_none()
                .h(px(28.0))
                .pl(px(10.0))
                .pr(px(4.0))
                .rounded(px(9.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .bg(alpha(ACCENT, 0.1))
                .border_1()
                .border_color(alpha(ACCENT, 0.35))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(0x67E8F9))
                .child("▣")
                .child(div().max_w(px(150.0)).truncate().child(name))
                .child(
                    div()
                        .id("chip-remove")
                        .size(px(18.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(9.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(alpha(ACCENT, 0.25)))
                        .child("✕")
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|view, _: &ClickEvent, window, cx| {
                            view.model.remove_project();
                            view.focus.focus(window);
                            view.after_edit();
                            view.sync_window(cx);
                            cx.notify();
                        })),
                ),
        )
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &self.model;
        let picker = m.picker;
        let engine = m.engine;
        let recording = m.dictation == Dictation::Recording;
        let can_send = !m.text.trim().is_empty() && !m.sending;
        let project: gpui::AnyElement = match self.project_chip(cx) {
            Some(chip) => chip.into_any_element(),
            None => Self::toolbar_pill("pick-project", "▣", "Project".into(), ACCENT, picker == Some(Picker::Project), cx, |v, _, _| {
                v.model.toggle_picker(Picker::Project);
                if v.model.picker == Some(Picker::Project) {
                    v.emit(OmnibarEvent::ReloadProjects);
                }
            })
            .into_any_element(),
        };
        let left = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w(px(0.0))
            .child(project)
            .child(Self::toolbar_pill(
                "pick-engine",
                engine.icon(),
                if engine == Engine::Claude { "Claude".into() } else { "Antigravity".into() },
                if engine == Engine::Claude { SUN } else { AZURE },
                picker == Some(Picker::Engine),
                cx,
                |v, _, _| v.model.toggle_picker(Picker::Engine),
            ));
        let model_label: String = m.active_model_label().chars().take(24).collect();
        let left = left.child(Self::toolbar_pill("pick-model", "◈", model_label, AZURE, picker == Some(Picker::Model), cx, |v, _, _| {
            v.model.toggle_picker(Picker::Model)
        }));
        let right = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .child(Self::icon_button(
                "mic",
                if recording { "●" } else { "🎙" },
                match m.dictation {
                    Dictation::Recording => Some(0xF87171),
                    Dictation::Transcribing => Some(VIOLET),
                    Dictation::Off => None,
                },
                cx,
                |v, window, _| {
                    v.focus.focus(window);
                    v.toggle_dictation();
                },
            ))
            .child(
                div()
                    .id("send")
                    .h(px(30.0))
                    .px(px(12.0))
                    .rounded(px(9.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(can_send, |d| {
                        d.text_color(rgb(INK))
                            .bg(linear_gradient(135.0, linear_color_stop(rgb(0xFDE68A), 0.0), linear_color_stop(rgb(SUN), 1.0)))
                            .shadow(vec![shadow(alpha(SUN, 0.35), 0.0, 14.0, -3.0)])
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                    })
                    .when(!can_send, |d| d.text_color(rgb(DIM)).bg(alpha(0xFFFFFF, 0.05)))
                    .child(if m.sending { "Sending…" } else { "Send" })
                    .when(!m.sending, |d| d.child("↵"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|view, _: &ClickEvent, _w, cx| {
                        view.submit();
                        cx.notify();
                    })),
            );
        div().flex().items_center().justify_between().gap(px(8.0)).h(px(32.0)).child(left).child(right)
    }

    /// Bottom strip of the bar: the latest toast, otherwise the key hints.
    fn footer(&self) -> impl IntoElement {
        let base = div()
            .h(px(FOOTER_H))
            .pt(px(6.0))
            .border_t_1()
            .border_color(alpha(0xFFFFFF, 0.06))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .text_size(px(10.5));
        if let Some(t) = self.model.toast.as_ref() {
            let (color, glyph) = match t.kind {
                ToastKind::Info => (0x93C5FD, "•"),
                ToastKind::Success => (0x6EE7B7, "✓"),
                ToastKind::Error => (0xFCA5A5, "!"),
            };
            let text = if self.model.uploading > 0 && t.kind == ToastKind::Info {
                format!("{} ({} uploading)", t.text, self.model.uploading)
            } else {
                t.text.clone()
            };
            return base.child(
                div().flex().items_center().gap(px(6.0)).min_w(px(0.0)).text_color(rgb(color)).child(glyph).child(div().truncate().child(text)),
            );
        }
        let lead = if self.model.selection().is_some() { "Ctrl+C copy · Ctrl+X cut" } else { "Relie" };
        base.child(div().text_color(rgb(DIM)).font_weight(FontWeight::MEDIUM).child(lead)).child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(hint("↵", "send"))
                .child(hint("⇧↵", "new line"))
                .child(hint("Ctrl+D", "talk"))
                .child(hint("Esc", "close")),
        )
    }
}

impl Render for OmnibarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.wants_focus) {
            self.focus.focus(window);
        }
        let root = div()
            .id("omnibar-root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_key_up(cx.listener(Self::on_key_up))
            .size_full()
            .font_family("Segoe UI");
        if !self.visible {
            // Hidden (or about to be): an empty transparent frame, so a later show never flashes stale content.
            return root;
        }
        self.sync_window(cx);
        let focused = self.focus.is_focused(window);
        let mut glow = vec![shadow(alpha(0x000000, 0.55), 12.0, 26.0, -6.0)];
        if focused {
            glow.push(shadow(alpha(ACCENT, 0.16), 0.0, 20.0, -4.0));
        }
        let bar = div()
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(18.0))
            .bg(linear_gradient(180.0, linear_color_stop(alpha(0x131C31, 0.97), 0.0), linear_color_stop(alpha(INK, 0.97), 1.0)))
            .border_1()
            .border_color(if focused { alpha(ACCENT, 0.4) } else { alpha(0xFFFFFF, 0.1) })
            .shadow(glow)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(div().flex().items_start().gap(px(10.0)).child(self.brand_badge()).child(self.input_box(cx)))
            .child(self.toolbar(cx))
            .child(self.footer());
        let panel = self.panel(cx);
        let content = div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(PANEL_GAP))
            .child(bar)
            .children(panel)
            .with_animation(
                SharedString::from(format!("omnibar-open-{}", self.open_seq)),
                Animation::new(Duration::from_millis(260)).with_easing(ease_out_quint()),
                |el, t| el.opacity(t).top(px(-10.0 * (1.0 - t))),
            );
        root.flex().flex_col().pt(px(PAD_TOP)).pb(px(PAD_BOTTOM)).px(px(PAD_X)).child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(text: &str) -> OmnibarModel {
        let mut m = OmnibarModel::default();
        m.set_text(text.to_string());
        m
    }

    #[test]
    fn project_tag_detection_matches_server_rule() {
        assert_eq!(find_project_tag("p:Relie fix it").map(|t| t.2), Some("Relie"));
        assert_eq!(find_project_tag("fix PROJECT:red-huellas now").map(|t| t.2), Some("red-huellas"));
        assert_eq!(find_project_tag("mail p:x.y and p:Ok").map(|t| t.2), Some("Ok"), "dots are not tag chars");
        assert_eq!(find_project_tag("ap:Relie"), None, "whole word only");
        assert_eq!(find_project_tag("p: Relie"), None);
        assert_eq!(OmnibarModel::new(Some("Relie")).text, "p:Relie ");
        assert_eq!(OmnibarModel::new(Some("has space")).text, "", "invalid desk names are not tagged");
    }

    #[test]
    fn chip_remove_and_pick_project() {
        let mut m = model("p:Relie fix the bar");
        m.remove_project();
        assert_eq!(m.text, "fix the bar");
        m.pick_project("Lumigna");
        assert_eq!(m.text, "p:Lumigna fix the bar");
        m.pick_project("Relie");
        assert_eq!(m.text, "p:Relie fix the bar", "replaces, never doubles");
        assert_eq!(m.detected_project(), Some("Relie"));
    }

    #[test]
    fn add_text_replaces_tag() {
        let mut m = model("p:Relie ");
        m.add_text("p:Lumigna check @repo");
        assert_eq!(m.text, "p:Lumigna check @repo ");
        let mut m = model("");
        m.add_text("hello");
        assert_eq!(m.text, "hello ");
        m.add_text("world");
        assert_eq!(m.text, "hello world ");
        m.insert_piece("downloads/attachments/x.png");
        assert_eq!(m.text, "hello world downloads/attachments/x.png ");
    }

    #[test]
    fn paste_exceeds_limit_detects_overflow_respecting_selection() {
        let mut m = model(&"a".repeat(MAX_TEXT - 10));
        assert!(!m.paste_exceeds_limit("1234567890", true));
        assert!(m.paste_exceeds_limit("12345678901", true));
        // Selecting 5 chars frees 5 chars of space.
        m.anchor = Some(0);
        m.cursor = 5;
        assert!(!m.paste_exceeds_limit(&"b".repeat(15), true));
        assert!(m.paste_exceeds_limit(&"b".repeat(16), true));
    }

    #[test]
    fn suggestions_for_projects_mentions_and_commands() {
        let src = Sources {
            links: vec!["relie".into(), "lumigna".into()],
            services: vec!["drive".into()],
            files: vec!["Relie/spec.md".into()],
            commands: vec![Suggestion::new("/remind", "reminder, no agent", "/remind")],
            skills: vec![Suggestion::new("/brief", "skill · brief", "/brief")],
            ..Default::default()
        };
        let projects = vec!["Engineering".to_string(), "Relie".to_string()];
        let (start, items, _) = suggest("do p:eng", &projects, &src);
        assert_eq!((start, items[0].insert.as_str()), (3, "p:Engineering"));
        let (_, items, _) = suggest("/re", &projects, &src);
        assert_eq!(items.len(), 1, "/remind as first word");
        let (_, items, _) = suggest("hi /re", &projects, &src);
        assert!(items.is_empty(), "commands only first; /brief doesn't match 're'");
        let (_, items, _) = suggest("hi /b", &projects, &src);
        assert_eq!(items[0].label, "/brief");
        let (_, items, _) = suggest("@", &projects, &src);
        assert_eq!(items.len(), 3, "bare @: every link and service");
        let (_, items, _) = suggest("@spec", &projects, &src);
        assert_eq!(items[0].insert, "library/Relie/spec.md");
        let (_, items, need) = suggest("@relie/src", &projects, &src);
        assert!(items.is_empty());
        assert_eq!(need.as_deref(), Some("relie"));
        let mut src2 = src.clone();
        src2.link_files.insert("relie".into(), vec!["src/main.rs".into(), "my file.rs".into()]);
        let (_, items, _) = suggest("@relie/", &projects, &src2);
        assert_eq!(items[0].insert, "@relie/src/main.rs");
        assert_eq!(items[1].insert, "@relie \"my file.rs\"");
    }

    #[test]
    fn keys_pick_pills_dismiss_and_submit() {
        let mut m = model("p:R");
        m.projects = vec!["Relie".into(), "RedHuellas".into()];
        assert_eq!(m.handle_key("down", None, false, false, false), OmniAction::Edited);
        assert_eq!(m.pick, 1);
        assert_eq!(m.handle_key("enter", None, false, false, false), OmniAction::Edited);
        assert_eq!(m.text, "p:RedHuellas ");
        for c in ["h", "i"] {
            m.handle_key(c, Some(c), false, false, false);
        }
        assert_eq!(m.handle_key("enter", None, false, false, false), OmniAction::Submit);
        let ev = m.begin_submit().unwrap();
        assert_eq!(
            ev,
            OmnibarEvent::Submit { text: "p:RedHuellas hi".into(), project: Some("RedHuellas".into()), engine: Engine::Claude, model: String::new() }
        );
        assert!(m.begin_submit().is_none(), "no double submit");
        m.apply(OmnibarCommand::Submitted, Instant::now());
        assert!(m.text.is_empty() && !m.sending);

        let mut m = model("@");
        m.sources.links = vec!["relie".into()];
        assert_eq!(m.handle_key("escape", None, false, false, false), OmniAction::Edited, "dismiss pills");
        assert!(m.suggestions().1.is_empty());
        assert_eq!(m.handle_key("escape", None, false, false, false), OmniAction::Close);
    }

    #[test]
    fn wrapped_paragraph_scrolls_to_caret() {
        // One long logical line (no newlines) that wraps into 7 rows: the window must follow the caret.
        let mut m = model("");
        m.insert_str(&"word ".repeat(100), false);
        let rows = m.visual_rows();
        assert!(rows.len() >= 7, "wraps into many rows, got {}", rows.len());
        assert!(rows.iter().all(|r| r.1 <= CHARS_PER_LINE));
        assert_eq!(m.input_height(), 100.0, "caps at 4 rows");
        let total = rows.len();
        assert_eq!(m.visible_line_range(), (total - MAX_LINES, total), "caret at end: last 4 rows shown");
        m.handle_key("home", None, true, false, false);
        assert_eq!(m.cursor, 0);
        assert_eq!(m.visible_line_range(), (0, MAX_LINES), "caret at start: first 4 rows shown");
    }

    #[test]
    fn multiline_growth_and_caret_moves() {
        let mut m = model("one");
        assert_eq!(m.input_height(), 28.0);
        assert_eq!(m.handle_key("enter", None, false, false, true), OmniAction::Edited, "shift+enter newline");
        assert_eq!(m.handle_key("enter", None, true, false, false), OmniAction::Edited, "ctrl+enter newline");
        m.insert_str("three", false);
        assert_eq!(m.text, "one\n\nthree");
        assert_eq!(m.input_height(), 4.0 + 3.0 * LINE_H);
        m.insert_str("\nfour\nfive\nsix", true);
        assert_eq!(m.input_height(), 100.0, "caps at 4 lines");
        assert_eq!(m.visible_line_range(), (2, 6), "window ends at the caret line");
        m.handle_key("up", None, false, false, false);
        m.handle_key("up", None, false, false, false);
        m.handle_key("up", None, false, false, false);
        m.handle_key("up", None, false, false, false);
        assert_eq!(m.caret_line_col(), (1, 0));
        assert_eq!(m.visible_line_range(), (0, 4));
        m.handle_key("end", None, true, false, false);
        assert_eq!(m.cursor, m.len());
        m.handle_key("backspace", None, true, false, false);
        assert!(m.text.ends_with("five\n"), "ctrl+backspace deletes a word");
    }

    #[test]
    fn jump_rows_filter_and_select() {
        let mut m = model("p:Relie omni");
        m.jumps = vec![
            JumpTarget { kind: JumpKind::Goal, id: "53".into(), title: "Omnibar in GPUI".into(), status: Some("working".into()), project: None },
            JumpTarget { kind: JumpKind::Session, id: "s1".into(), title: "voice fix".into(), status: None, project: None },
        ];
        assert_eq!(m.jump_rows().len(), 1, "tag ignored, case-insensitive");
        assert_eq!(m.handle_key("down", None, false, false, false), OmniAction::Edited);
        assert_eq!(m.jump_pick, Some(0));
        match m.handle_key("enter", None, false, false, false) {
            OmniAction::Jump(j) => assert_eq!(j.id, "53"),
            other => panic!("expected jump, got {other:?}"),
        }
        assert!(model("o").jump_rows().is_empty(), "needs 2 chars");
    }

    #[test]
    fn shortcuts_dictation_and_toasts() {
        let mut m = model("");
        assert_eq!(m.handle_key("d", Some("d"), true, false, false), OmniAction::ToggleDictation);
        assert_eq!(m.handle_key("v", Some("v"), true, false, false), OmniAction::Paste);
        assert_eq!(m.handle_key("q", Some("@"), true, true, false), OmniAction::Edited, "AltGr text");
        m.dictation = Dictation::Recording;
        assert_eq!(m.handle_key("escape", None, false, false, false), OmniAction::CancelDictation);
        m.apply(OmnibarCommand::DictationResult("hola".into()), Instant::now());
        assert_eq!(m.text, "@ hola ");
        let now = Instant::now();
        m.apply(OmnibarCommand::SubmitFailed("boom".into()), now);
        assert_eq!(m.toast.as_ref().map(|t| t.kind), Some(ToastKind::Error));
        assert!(!m.expire_toast(now + Duration::from_secs(1)));
        assert!(m.expire_toast(now + TOAST_ERROR));
        assert!(m.toast.is_none());
    }

    #[test]
    fn select_all_cut_and_replace() {
        let mut m = model("hello world");
        assert_eq!(m.handle_key("a", Some("a"), true, false, false), OmniAction::Edited, "ctrl+a");
        assert_eq!(m.selected_text().as_deref(), Some("hello world"));
        m.handle_key("x", Some("x"), false, false, false);
        assert_eq!(m.text, "x", "typing replaces the selection");
        let mut m = model("hello world");
        m.handle_key("left", None, true, false, true);
        assert_eq!(m.selected_text().as_deref(), Some("world"), "ctrl+shift+left selects a word");
        assert_eq!(m.handle_key("x", Some("x"), true, false, false), OmniAction::Cut("world".into()));
        assert_eq!(m.text, "hello ");
        let mut m = model("abc");
        m.handle_key("home", None, false, false, true);
        assert_eq!(m.selection(), Some((0, 3)), "shift+home");
        m.handle_key("left", None, false, false, false);
        assert_eq!((m.selection(), m.cursor), (None, 0), "left collapses to the start");
        m.handle_key("a", None, true, false, false);
        assert_eq!(m.handle_key("backspace", None, false, false, false), OmniAction::Edited);
        assert!(m.text.is_empty());
        let mut m = model("abc");
        m.handle_key("a", None, true, false, false);
        assert_eq!(m.handle_key("escape", None, false, false, false), OmniAction::Edited, "esc clears selection first");
        assert_eq!(m.handle_key("escape", None, false, false, false), OmniAction::Close);
    }

    #[test]
    fn styled_line_caret_and_selection_runs() {
        let caret = Some(rgb(ACCENT).into());
        let (s, runs) = styled_line("abc", 0, 1, Some((1, 3)), caret);
        assert_eq!(s, format!("a{CARET}bc"));
        assert_eq!(runs.len(), 3, "caret + two selected chars");
        assert_eq!(runs[0].0, 1..1 + CARET.len());
        let (s, runs) = styled_line("", 0, 5, None, caret);
        assert_eq!((s.as_str(), runs.len()), (" ", 0), "caret on another line: empty line keeps its height");
    }

    #[test]
    fn desired_height_grows_with_panels() {
        let mut m = model("p:");
        let base = OmnibarModel::default().desired_height();
        m.projects = vec!["A".into(), "B".into()];
        assert!(m.desired_height() > base, "pills add height");
        m.projects = (0..6).map(|i| format!("P{i}")).collect();
        let with_pills = m.desired_height();
        m.picker = Some(Picker::Engine);
        assert!(m.desired_height() < with_pills, "an open picker replaces the completions");
        let mut m = model("ab");
        m.jumps = vec![JumpTarget { kind: JumpKind::Goal, id: "1".into(), title: "ab".into(), status: None, project: None }];
        assert_eq!(m.desired_height(), base + PANEL_GAP + PANEL_CHROME + SECTION_H + ROW_H, "matches the drawn panel");
    }

    #[test]
    fn models_include_default_and_switch_per_engine() {
        let mut m = OmnibarModel::default();
        assert_eq!(m.active_model_label(), "Default (CLI)");
        assert_eq!(m.model_list(), &[ModelOption::default_cli()]);

        m.apply(
            OmnibarCommand::SetModels {
                claude: vec![ModelOption::new("opus", "Opus 5.5"), ModelOption::new("sonnet", "Sonnet 5.5")],
                agy: (0..18).map(|i| ModelOption::new(format!("agy-{i}"), format!("Agy {i}"))).collect(),
            },
            Instant::now(),
        );
        assert_eq!(m.models_claude[0], ModelOption::default_cli());
        assert_eq!(m.models_claude.len(), 3);
        assert_eq!(m.models_agy[0], ModelOption::default_cli());
        assert_eq!(m.models_agy.len(), 19);

        m.apply(
            OmnibarCommand::SetEngineState {
                engine: Engine::Agy,
                claude_model: "opus".into(),
                agy_model: "agy-2".into(),
            },
            Instant::now(),
        );
        assert_eq!(m.engine, Engine::Agy);
        assert_eq!(m.model, "agy-2");
        assert_eq!(m.active_model_label(), "Agy 2");

        // Switching engine immediately shows that engine's own saved model.
        m.select_engine(Engine::Claude);
        assert_eq!(m.model, "opus");
        assert_eq!(m.active_model_label(), "Opus 5.5");

        // Changing the Claude model keeps the Antigravity model intact.
        m.select_model(String::new());
        assert_eq!(m.active_model_label(), "Default (CLI)");
        m.select_engine(Engine::Agy);
        assert_eq!(m.model, "agy-2");

        // Long Antigravity model lists cap visible picker rows and stay under OMNIBAR_MAX_H.
        m.picker = Some(Picker::Model);
        assert_eq!(m.panel_sections(), vec![MAX_PICKER_ROWS]);
        assert!(m.desired_height() <= win32::OMNIBAR_MAX_H);
    }
}
