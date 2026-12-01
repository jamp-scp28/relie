//! Work & Knowledge hub panels for the native GPUI Brain Console.
//!
//! Covers:
//! - **Projects**: active/archived/all filtering, category grouping, CRUD (create/archive/delete),
//!   project item chips (`@link`, `library/...`, `ref:...`), and item/project tagging.
//! - **History**: closed-session search (server FTS + instant local filtering) and one-click open.
//! - **Library**: hierarchical folder tree, duplicate detection (`×N`), wiki index gap badges,
//!   FTS5 search with snippets, new folder action, Explorer reveal, and trash confirmation.
//! - **Links**: project-grouped external repos/folders, codemap build/rebuild (`Map`/`Remap`),
//!   architecture/index agent actions, add single or each-subfolder link, unlink, and connected
//!   MCP services copy-mention pills.
//! - **Launchpad**: one-click URL & agent prompt shortcuts, `{blanks}` template extraction &
//!   inline fill panel, plus shortcut creation and removal.
//! - **Learn**: spaced-repetition subjects with mastery/due/new stats, progress bar, Study launch,
//!   Paste notes / Add unit, Explorer reveal, New subject, Teach me, and pending source ingestion.
//! - Plus complete panels for the remaining `HubGroup::Work` tabs (**Jobs**, **Routines**,
//!   **Memories**) so every work hub renders natively.
//!
//! Pure filtering, grouping, template parsing, and event-construction helpers live alongside the
//! GPUI builders and are unit-tested without requiring a window (`cargo test -p island-gpui console::hubs_work`).

use crate::console::model::{
    ConsoleEvent, ConsoleModel, ConsoleSink, ConsoleTab, ConsoleTarget, HistoryHubState, JobKind,
    JobRow, LaunchpadHubState, LearnHubState, LearnSubjectRow, LibraryDocRow, LibraryHubState,
    LinkRow, MemoriesHubState, MemoryRow, ProjectContextRow, ProjectFilter, ProjectItemRow,
    ProjectsHubState, RoutineRow, SessionSummary, ShortcutKind, ShortcutRow,
};
use crate::text_input::{
    render_text_buffer, ActiveCursor, TextBuffer, TextInputRenderStyle, TextKeyAction,
    TextKeyConfig,
};
use gpui::{
    div, prelude::*, px, relative, rgb, AnyElement, App, ClickEvent, ClipboardItem, FontWeight,
    Rgba, SharedString, Window,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};

/// Callback invoked when the user clicks "Open" on a Library document to preview it inline.
pub type FilePreviewHandler = Rc<dyn Fn(&str, &mut Window, &mut App) + 'static>;

// ───────────────────────────── theme palette ─────────────────────────────

const SURFACE_CARD: u32 = 0x0F172A;
const SURFACE_ALT: u32 = 0x131C2E;
const SURFACE_INPUT: u32 = 0x080E1A;
const BORDER_HEX: u32 = 0x94A3B8;

const INK: u32 = 0xE2E8F0;
const INK_BRIGHT: u32 = 0xF8FAFC;
const MUTED: u32 = 0x94A3B8;
const FAINT: u32 = 0x64748B;

const AZURE: u32 = 0x38BDF8;
const SUN: u32 = 0xFBBF24;
const APRICOT: u32 = 0xFB923C;
const EMERALD: u32 = 0x34D399;
const RED: u32 = 0xF87171;
const VIOLET: u32 = 0xA78BFA;

/// Preset categories matching `PROJECT_CATEGORIES` in `ui/components/drawer/ProjectTag.tsx`.
pub const PROJECT_CATEGORIES: &[&str] = &[
    "Software Development",
    "Personal",
    "Business",
    "Research",
    "Study",
    "Operations",
];

/// Prompt injection budget for persistent memories (`MEMORIES_MAX_CHARS` in `MemoriesPanel.tsx`).
pub const MEMORIES_MAX_CHARS: usize = 2400;

#[inline]
pub(crate) fn alpha(hex: u32, a: f32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a: a.clamp(0.0, 1.0),
    }
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    hay.to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

// ───────────────────────────── local interactive UI state ─────────────────────────────

/// Lightweight ephemeral UI state (expanded accordions, confirm-delete gates, inline form drafts,
/// and interactive filter overrides) so click actions inside the stateless `render(&ConsoleModel, &ConsoleSink)`
/// signature stay responsive across `window.refresh()`.
#[derive(Debug, Clone, Default)]
pub struct WorkHubUiState {
    // Projects
    pub projects_filter_override: Option<ProjectFilter>,
    pub projects_category_filter: Option<String>,
    pub projects_search_draft: Option<String>,
    pub projects_collapsed: HashSet<String>,
    pub projects_expanded_items: HashSet<String>,
    pub projects_new_open: bool,
    pub projects_new_name: String,
    pub projects_new_category: String,
    pub projects_confirm_delete: Option<String>,
    pub projects_tag_open_for: Option<String>,
    pub projects_tag_kind: String,
    pub projects_tag_ref: String,

    // History
    pub history_search_draft: Option<String>,

    // Library (folders default to collapsed for fast rendering on large libraries)
    pub library_search_draft: Option<String>,
    pub library_new_folder_open: bool,
    pub library_new_folder_path: String,
    pub library_expanded_folders: HashSet<String>,
    pub library_visible_limits: HashMap<String, usize>,
    pub library_confirm_trash: Option<String>,

    // Links
    pub links_search_draft: Option<String>,
    pub links_show_archived_override: Option<bool>,
    pub links_collapsed_groups: HashSet<String>,
    pub links_add_open: bool,
    pub links_add_each: bool,
    pub links_add_name: String,
    pub links_add_path: String,
    pub links_confirm_unlink: Option<String>,
    pub links_copied_service: Option<String>,

    // Launchpad
    pub launchpad_search_draft: Option<String>,
    pub launchpad_add_open: bool,
    pub launchpad_new_kind: ShortcutKind,
    pub launchpad_new_label: String,
    pub launchpad_new_value: String,
    pub launchpad_filling_id: Option<i64>,
    pub launchpad_filling_values: HashMap<String, String>,

    // Learn
    pub learn_new_subject_open: bool,
    pub learn_new_subject_name: String,
    pub learn_teach_open: bool,
    pub learn_teach_topic: String,
    pub learn_note_subject: Option<String>,
    pub learn_note_title: String,
    pub learn_note_text: String,

    // Routines
    pub routines_expanded: HashSet<String>,

    // Memories
    pub memories_search_draft: Option<String>,
    pub memories_scope_filter: Option<String>,
    pub memories_kind_filter: Option<String>,
    pub memories_add_open: bool,
    pub memories_new_key: String,
    pub memories_new_kind: String,
    pub memories_new_project: String,
    pub memories_new_content: String,

    // Active text input cursor & clipboard state
    pub active_field: Option<String>,
    pub cursor: ActiveCursor,
    pub last_field_tag: String,
    pub pending_clipboard: Option<String>,
}

fn field_belongs_to_tab(field_id: &str, tab: ConsoleTab) -> bool {
    match tab {
        ConsoleTab::Projects => field_id.starts_with("proj-"),
        ConsoleTab::History => field_id.starts_with("hist-"),
        ConsoleTab::Library => field_id.starts_with("lib-"),
        ConsoleTab::Links => field_id.starts_with("links-"),
        ConsoleTab::Launchpad => field_id.starts_with("lp-"),
        ConsoleTab::Learn => field_id.starts_with("learn-"),
        _ => false,
    }
}

impl WorkHubUiState {
    fn sync_cursor_field(&mut self, tag: &str) {
        if self.last_field_tag != tag {
            self.last_field_tag = tag.to_string();
            self.cursor.reset();
        }
    }

    fn field_mut(&mut self, id: &str) -> Option<&mut String> {
        match id {
            "proj-new-name" => Some(&mut self.projects_new_name),
            "proj-new-cat" => Some(&mut self.projects_new_category),
            "proj-search" => Some(self.projects_search_draft.get_or_insert_with(String::new)),
            _ if id.starts_with("proj-tag-ref-") => Some(&mut self.projects_tag_ref),
            "hist-search" => Some(self.history_search_draft.get_or_insert_with(String::new)),
            "lib-search" => Some(self.library_search_draft.get_or_insert_with(String::new)),
            "lib-nf" => Some(&mut self.library_new_folder_path),
            "links-add-name" => Some(&mut self.links_add_name),
            "links-add-path" => Some(&mut self.links_add_path),
            "links-search" => Some(self.links_search_draft.get_or_insert_with(String::new)),
            "lp-search" => Some(self.launchpad_search_draft.get_or_insert_with(String::new)),
            "lp-new-label" => Some(&mut self.launchpad_new_label),
            "lp-new-val" => Some(&mut self.launchpad_new_value),
            _ if id.starts_with("lp-blank-") => {
                let var = &id["lp-blank-".len()..];
                Some(self.launchpad_filling_values.entry(var.to_string()).or_default())
            }
            "learn-teach" => Some(&mut self.learn_teach_topic),
            "learn-subj" => Some(&mut self.learn_new_subject_name),
            _ if id.starts_with("learn-nt-title-") => Some(&mut self.learn_note_title),
            _ if id.starts_with("learn-nt-body-") => Some(&mut self.learn_note_text),
            "mem-new-key" => Some(&mut self.memories_new_key),
            "mem-new-content" => Some(&mut self.memories_new_content),
            "mem-new-proj" => Some(&mut self.memories_new_project),
            "mem-search" => Some(self.memories_search_draft.get_or_insert_with(String::new)),
            _ => None,
        }
    }

    fn handle_key(
        &mut self,
        tab: ConsoleTab,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        shift: bool,
        sink: &ConsoleSink,
    ) -> bool {
        let Some(field_id) = self.active_field.clone() else {
            return false;
        };
        if !field_belongs_to_tab(&field_id, tab) {
            return false;
        }
        self.sync_cursor_field(&field_id);

        let key_lower = key.to_ascii_lowercase();
        if key_lower == "escape" && !ctrl && !alt && !shift {
            let mut cursor = self.cursor;
            let cleared = self
                .field_mut(&field_id)
                .is_some_and(|buf| cursor.edit(buf, |b| b.clear_selection()));
            self.cursor = cursor;
            if cleared {
                return true;
            }
            self.active_field = None;
            self.cursor.reset();
            return true;
        }

        if tab == ConsoleTab::Links && (field_id == "links-add-name" || field_id == "links-add-path") {
            if key_lower == "tab" && !ctrl && !alt && !self.links_add_each {
                let next = if field_id == "links-add-name" {
                    "links-add-path"
                } else {
                    "links-add-name"
                };
                self.active_field = Some(next.to_string());
                self.cursor.reset();
                return true;
            }
            if key_lower == "enter" && !ctrl && !alt && !shift {
                let each = self.links_add_each;
                let path = self.links_add_path.trim().to_string();
                let name = if each {
                    String::new()
                } else if self.links_add_name.trim().is_empty() && !path.is_empty() {
                    derive_link_name_from_path(&path)
                } else {
                    self.links_add_name.trim().trim_start_matches('@').to_string()
                };
                if !path.is_empty() && (each || !name.is_empty()) {
                    sink.emit(ConsoleEvent::AddLink { name, path, each });
                    self.links_add_name.clear();
                    self.links_add_path.clear();
                    self.links_add_open = false;
                    self.active_field = None;
                    self.cursor.reset();
                }
                return true;
            }
        }

        let cfg = if field_id.starts_with("learn-nt-body-") {
            TextKeyConfig::multiline_field()
        } else {
            TextKeyConfig::single_line()
        };
        let mut cursor = self.cursor;
        let mut clip: Option<String> = None;
        let handled = if let Some(buf) = self.field_mut(&field_id) {
            match cursor.edit(buf, |b| b.handle_key(&key_lower, key_char, ctrl, alt, shift, cfg)) {
                TextKeyAction::Edited => true,
                TextKeyAction::Copy(s) | TextKeyAction::Cut(s) => {
                    clip = Some(s);
                    true
                }
                TextKeyAction::Ignored | TextKeyAction::Submit | TextKeyAction::Paste => false,
            }
        } else {
            false
        };
        self.cursor = cursor;
        if let Some(s) = clip {
            self.pending_clipboard = Some(s);
        }
        handled
    }
}

/// Returns `true` when `tab` is owned by the Work & Knowledge hubs module.
pub fn handles_tab(tab: ConsoleTab) -> bool {
    matches!(
        tab,
        ConsoleTab::Projects
            | ConsoleTab::History
            | ConsoleTab::Library
            | ConsoleTab::Links
            | ConsoleTab::Launchpad
            | ConsoleTab::Learn
    )
}

/// Routes a keyboard event to the active Work hub's focused input field.
pub fn handle_key(
    tab: ConsoleTab,
    key: &str,
    key_char: Option<&str>,
    ctrl: bool,
    alt: bool,
    shift: bool,
    _model: &ConsoleModel,
    sink: &ConsoleSink,
) -> bool {
    if !handles_tab(tab) {
        return false;
    }
    ui_state()
        .lock()
        .map(|mut ui| ui.handle_key(tab, key, key_char, ctrl, alt, shift, sink))
        .unwrap_or(false)
}

/// Pastes clipboard text into whichever Work hub input field is focused.
pub fn paste_text(tab: ConsoleTab, text: &str) -> bool {
    if !handles_tab(tab) {
        return false;
    }
    let Ok(mut ui) = ui_state().lock() else {
        return false;
    };
    let Some(field_id) = ui.active_field.clone() else {
        return false;
    };
    if !field_belongs_to_tab(&field_id, tab) {
        return false;
    }
    ui.sync_cursor_field(&field_id);
    let clean = if field_id.starts_with("learn-nt-body-") {
        text.to_string()
    } else {
        text.replace(['\r', '\n'], " ").trim().to_string()
    };
    let cfg = if field_id.starts_with("learn-nt-body-") {
        TextKeyConfig::multiline_field()
    } else {
        TextKeyConfig::single_line()
    };
    let mut cursor = ui.cursor;
    let Some(buf) = ui.field_mut(&field_id) else {
        return false;
    };
    cursor.edit(buf, |b| b.insert_str(&clean, cfg));
    ui.cursor = cursor;
    if field_id == "links-add-path" {
        let path_now = ui.links_add_path.clone();
        if ui.links_add_name.trim().is_empty() && !path_now.trim().is_empty() {
            ui.links_add_name = derive_link_name_from_path(&path_now);
        }
    }
    true
}

/// Drains any pending clipboard write queued by copy/cut in a Work hub input.
pub fn take_clipboard() -> Option<String> {
    ui_state()
        .lock()
        .ok()
        .and_then(|mut ui| ui.pending_clipboard.take())
}

fn ui_state() -> &'static Mutex<WorkHubUiState> {
    static STATE: OnceLock<Mutex<WorkHubUiState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(WorkHubUiState::default()))
}

fn read_ui() -> WorkHubUiState {
    ui_state()
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

fn update_ui(window: &mut Window, f: impl FnOnce(&mut WorkHubUiState)) {
    if let Ok(mut guard) = ui_state().lock() {
        f(&mut guard);
    }
    window.refresh();
}

// ───────────────────────────── pure domain helpers ─────────────────────────────

/// Unified project record built from `projects`, `archived`, `meta`, `items`, and `contexts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEntry {
    pub name: String,
    pub category: String,
    pub archived: bool,
    pub tools: Vec<String>,
    pub items: Vec<ProjectItemRow>,
    pub context: Option<ProjectContextRow>,
}

/// One category bucket of projects (`Uncategorized` always sorts last).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectGroup {
    pub category: String,
    pub projects: Vec<ProjectEntry>,
}

/// Strips optional `p:` / `project:` prefix and trims whitespace from a project name.
pub fn clean_project_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let stripped = if lower.starts_with("project:") {
        &trimmed[8..]
    } else if lower.starts_with("p:") {
        &trimmed[2..]
    } else {
        trimmed
    };
    stripped.trim().to_string()
}

/// Merges all known project lists, metadata, tagged items, and contexts into sorted entries.
pub fn build_project_entries(state: &ProjectsHubState) -> Vec<ProjectEntry> {
    let mut meta_by_key: HashMap<String, &crate::console::model::ProjectMetaRow> = HashMap::new();
    for m in &state.meta {
        let key = m.name.trim().to_ascii_lowercase();
        if !key.is_empty() && key != "general" {
            meta_by_key.insert(key, m);
        }
    }

    let mut ctx_by_key: HashMap<String, ProjectContextRow> = HashMap::new();
    for (k, v) in &state.contexts {
        ctx_by_key.insert(k.trim().to_ascii_lowercase(), v.clone());
    }

    let mut map: HashMap<String, ProjectEntry> = HashMap::new();
    let ensure = |map: &mut HashMap<String, ProjectEntry>, raw_name: &str| -> Option<String> {
        let clean = raw_name.trim();
        let key = clean.to_ascii_lowercase();
        if key.is_empty() || key == "general" {
            return None;
        }
        map.entry(key.clone()).or_insert_with(|| {
            let meta = meta_by_key.get(&key).copied();
            ProjectEntry {
                name: meta.map(|m| m.name.clone()).unwrap_or_else(|| clean.to_string()),
                category: meta.map(|m| m.category.clone()).unwrap_or_default(),
                archived: meta.is_some_and(|m| m.archived),
                tools: meta.map(|m| m.tools.clone()).unwrap_or_default(),
                items: Vec::new(),
                context: ctx_by_key.get(&key).cloned(),
            }
        });
        Some(key)
    };

    for n in &state.projects {
        let _ = ensure(&mut map, n);
    }
    for n in &state.archived {
        if let Some(key) = ensure(&mut map, n) {
            if let Some(entry) = map.get_mut(&key) {
                entry.archived = true;
            }
        }
    }
    for m in &state.meta {
        if let Some(key) = ensure(&mut map, &m.name) {
            if let Some(entry) = map.get_mut(&key) {
                entry.category = m.category.clone();
                entry.archived = m.archived;
                entry.tools = m.tools.clone();
            }
        }
    }
    for it in &state.items {
        if let Some(key) = ensure(&mut map, &it.project) {
            if let Some(entry) = map.get_mut(&key) {
                entry.items.push(it.clone());
            }
        }
    }

    let mut out: Vec<ProjectEntry> = map.into_values().collect();
    out.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    out
}

/// Filters project entries by active/archived tab, optional category, and search query, then groups
/// them by category (`Uncategorized` last).
pub fn filter_and_group_projects(
    entries: &[ProjectEntry],
    filter: ProjectFilter,
    category_filter: Option<&str>,
    search: &str,
) -> Vec<ProjectGroup> {
    let q = search.trim();
    let cat_filter = category_filter.map(str::trim).filter(|s| !s.is_empty());

    let mut by_cat: BTreeMap<String, Vec<ProjectEntry>> = BTreeMap::new();
    for entry in entries {
        let tab_ok = match filter {
            ProjectFilter::Active => !entry.archived,
            ProjectFilter::Archived => entry.archived,
            ProjectFilter::All => true,
        };
        if !tab_ok {
            continue;
        }
        if let Some(cf) = cat_filter {
            if cf == "__uncategorized__" {
                if !entry.category.trim().is_empty() {
                    continue;
                }
            } else if !entry.category.eq_ignore_ascii_case(cf) {
                continue;
            }
        }
        if !q.is_empty() {
            let matches = contains_ci(&entry.name, q)
                || contains_ci(&entry.category, q)
                || entry.items.iter().any(|it| contains_ci(&it.item_ref, q));
            if !matches {
                continue;
            }
        }
        let cat = if entry.category.trim().is_empty() {
            "Uncategorized".to_string()
        } else {
            entry.category.trim().to_string()
        };
        by_cat.entry(cat).or_default().push(entry.clone());
    }

    let uncategorized = by_cat.remove("Uncategorized");
    let mut groups: Vec<ProjectGroup> = by_cat
        .into_iter()
        .map(|(category, projects)| ProjectGroup { category, projects })
        .collect();
    if let Some(projects) = uncategorized {
        groups.push(ProjectGroup {
            category: "Uncategorized".to_string(),
            projects,
        });
    }
    groups
}

/// Cycles the next project tag for an item: untagged → first project → ... → last project → untagged.
pub fn next_project_tag(current: Option<&str>, projects: &[String]) -> String {
    if projects.is_empty() {
        return String::new();
    }
    let Some(cur) = current.map(str::trim).filter(|s| !s.is_empty()) else {
        return projects[0].clone();
    };
    let pos = projects.iter().position(|p| p.eq_ignore_ascii_case(cur));
    match pos {
        Some(idx) if idx + 1 < projects.len() => projects[idx + 1].clone(),
        Some(_) => String::new(),
        None => projects[0].clone(),
    }
}

/// Filters closed history sessions against an active search query (instant local filtering on top
/// of `/api/sessions?status=closed&q=...`).
pub fn filter_history_sessions<'a>(
    state: &'a HistoryHubState,
    query_override: Option<&str>,
) -> Vec<&'a SessionSummary> {
    let q = query_override
        .unwrap_or(state.search.as_str())
        .trim();
    state
        .sessions
        .iter()
        .filter(|s| {
            q.is_empty()
                || contains_ci(&s.title, q)
                || contains_ci(&s.id, q)
                || contains_ci(&s.engine, q)
                || s.project.as_deref().is_some_and(|p| contains_ci(p, q))
                || s.model.as_deref().is_some_and(|m| contains_ci(m, q))
                || s.last.as_deref().is_some_and(|l| contains_ci(l, q))
        })
        .collect()
}

/// Event emitted when opening a session from History.
pub fn open_history_session_event(session_id: &str) -> ConsoleEvent {
    ConsoleEvent::TargetChanged(ConsoleTarget::Session(session_id.to_string()))
}

/// Duplicate detection key matching `dupKey` in `ui/components/drawer/docs.tsx`.
pub fn doc_dup_key(doc: &LibraryDocRow) -> String {
    format!("{}|{}", doc.name.to_ascii_lowercase(), doc.size)
}

/// Counts occurrences of each `(lowercase name, byte size)` key across library documents.
pub fn duplicate_doc_keys(docs: &[LibraryDocRow]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for d in docs {
        *counts.entry(doc_dup_key(d)).or_insert(0) += 1;
    }
    counts
}

/// Normalizes a user-supplied relative Library folder path and rejects traversal segments (`..`).
pub fn normalize_library_folder(raw: &str) -> Option<String> {
    let normalized = raw.trim().replace('\\', "/");
    let parts: Vec<&str> = normalized
        .split('/')
        .map(str::trim)
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.is_empty() || parts.iter().any(|p| *p == "..") {
        return None;
    }
    Some(parts.join("/"))
}

/// A folder node in the Library directory tree.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LibraryFolderNode {
    pub path: String,
    pub name: String,
    pub docs: Vec<LibraryDocRow>,
    pub children: Vec<LibraryFolderNode>,
    pub total_docs: usize,
}

/// Builds a deterministic sorted folder tree from `documents` and `folders` (preserving empty folders).
pub fn build_library_tree(docs: &[LibraryDocRow], folders: &[String]) -> LibraryFolderNode {
    #[derive(Default)]
    struct NodeBuilder {
        docs: Vec<LibraryDocRow>,
        dirs: BTreeMap<String, NodeBuilder>,
    }

    impl NodeBuilder {
        fn into_node(mut self, path: String, name: String) -> LibraryFolderNode {
            self.docs
                .sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
            let mut total = self.docs.len();
            let mut children = Vec::with_capacity(self.dirs.len());
            for (child_name, child_builder) in self.dirs {
                let child_path = if path.is_empty() {
                    child_name.clone()
                } else {
                    format!("{path}/{child_name}")
                };
                let child = child_builder.into_node(child_path, child_name);
                total += child.total_docs;
                children.push(child);
            }
            LibraryFolderNode {
                path,
                name,
                docs: self.docs,
                children,
                total_docs: total,
            }
        }
    }

    let mut root = NodeBuilder::default();
    for f in folders {
        if let Some(clean) = normalize_library_folder(f) {
            let mut node = &mut root;
            for seg in clean.split('/') {
                node = node.dirs.entry(seg.to_string()).or_default();
            }
        }
    }
    for d in docs {
        let mut node = &mut root;
        if let Some(clean_cat) = normalize_library_folder(&d.category) {
            for seg in clean_cat.split('/') {
                node = node.dirs.entry(seg.to_string()).or_default();
            }
        }
        node.docs.push(d.clone());
    }
    root.into_node(String::new(), "library".to_string())
}

/// Default number of files rendered at once inside an expanded Library folder (or root).
pub const LIBRARY_FOLDER_PAGE_SIZE: usize = 25;
/// Default number of FTS5 search hits rendered at once before "Show more".
pub const LIBRARY_SEARCH_PAGE_SIZE: usize = 40;

/// Borrowed folder node used during rendering so large libraries never clone every `LibraryDocRow`
/// (and its summary/snippet strings) on every frame.
struct LibraryFolderRef<'a> {
    path: String,
    name: String,
    docs: Vec<&'a LibraryDocRow>,
    children: Vec<LibraryFolderRef<'a>>,
    total_docs: usize,
}

fn build_library_tree_ref<'a>(
    docs: &'a [LibraryDocRow],
    folders: &[String],
) -> LibraryFolderRef<'a> {
    #[derive(Default)]
    struct NodeBuilder<'a> {
        docs: Vec<&'a LibraryDocRow>,
        dirs: BTreeMap<String, NodeBuilder<'a>>,
    }

    impl<'a> NodeBuilder<'a> {
        fn into_node(mut self, path: String, name: String) -> LibraryFolderRef<'a> {
            self.docs
                .sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
            let mut total = self.docs.len();
            let mut children = Vec::with_capacity(self.dirs.len());
            for (child_name, child_builder) in self.dirs {
                let child_path = if path.is_empty() {
                    child_name.clone()
                } else {
                    format!("{path}/{child_name}")
                };
                let child = child_builder.into_node(child_path, child_name);
                total += child.total_docs;
                children.push(child);
            }
            LibraryFolderRef {
                path,
                name,
                docs: self.docs,
                children,
                total_docs: total,
            }
        }
    }

    let mut root = NodeBuilder::default();
    for f in folders {
        if let Some(clean) = normalize_library_folder(f) {
            let mut node = &mut root;
            for seg in clean.split('/') {
                node = node.dirs.entry(seg.to_string()).or_default();
            }
        }
    }
    for d in docs {
        let mut node = &mut root;
        if let Some(clean_cat) = normalize_library_folder(&d.category) {
            for seg in clean_cat.split('/') {
                node = node.dirs.entry(seg.to_string()).or_default();
            }
        }
        node.docs.push(d);
    }
    root.into_node(String::new(), "library".to_string())
}

/// Library folders are collapsed by default so opening the drawer never lays out hundreds of rows.
pub fn is_library_folder_expanded(expanded: &HashSet<String>, path: &str) -> bool {
    expanded.contains(path)
}

/// Toggles a Library folder's expanded state. Collapsing a folder also collapses its expanded
/// descendants and resets their pagination limits so re-opening starts lightweight.
pub fn toggle_library_folder(
    expanded: &mut HashSet<String>,
    limits: &mut HashMap<String, usize>,
    path: &str,
) {
    if expanded.remove(path) {
        let prefix = format!("{path}/");
        expanded.retain(|p| !p.starts_with(&prefix));
        limits.remove(path);
        limits.retain(|k, _| !k.starts_with(&prefix));
    } else {
        expanded.insert(path.to_string());
    }
}

/// Computes how many items to render for a folder/search list given the current pagination limit.
pub fn library_visible_count(total: usize, limit: Option<usize>, page_size: usize) -> usize {
    total.min(limit.unwrap_or(page_size).max(page_size))
}

/// Returns FTS5 results when the server has answered the active query, otherwise falls back to
/// instant client-side filtering over `documents`.
pub fn effective_library_search<'a>(
    lib: &'a LibraryHubState,
    query: &str,
) -> Vec<&'a LibraryDocRow> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    if lib.search_query.trim().eq_ignore_ascii_case(q) && !lib.search_results.is_empty() {
        return lib.search_results.iter().collect();
    }
    lib.documents
        .iter()
        .filter(|d| {
            contains_ci(&d.name, q)
                || contains_ci(&d.path, q)
                || contains_ci(&d.category, q)
                || d.summary.as_deref().is_some_and(|s| contains_ci(s, q))
                || d.snippet.as_deref().is_some_and(|s| contains_ci(s, q))
        })
        .collect()
}

/// Formats byte sizes concisely (`0 B`, `512 B`, `14.2 KB`, `3.1 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.1} GB", b / GB)
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", b / MB)
    } else if bytes >= 1024 {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn library_tidy_prompt() -> String {
    "Tidy up library/ following the pdf-organize skill conventions: fix misfiled categories, merge near-duplicate folders, and move exact duplicates (same name and size) into trash/ instead of deleting anything. Keep summary .md files next to their PDF. Then lint every project wiki (the project-wiki skill): each README index covers its files and no gone ones, Key facts match the sources, log.md updated. Reply with a short list of every move.".to_string()
}

pub fn library_index_prompt(folder: &str, missing: usize) -> String {
    if missing > 0 {
        let verb = if missing == 1 { " isn't" } else { "s aren't" };
        format!(
            "Index library/{folder} following the project-wiki skill (Bulk index): {missing} file{verb} in its README.md index yet. Resume from what's already indexed."
        )
    } else {
        format!(
            "Lint the project wiki of library/{folder} following the project-wiki skill: index complete and current, Key facts match the sources, log.md updated."
        )
    }
}

pub fn library_new_folder_event(raw_path: &str) -> Option<ConsoleEvent> {
    let clean = normalize_library_folder(raw_path)?;
    Some(ConsoleEvent::CreateSession {
        prompt: format!(
            "Create the folder library/{clean} in the workspace (and initialize its README.md and log.md if it is a new top-level library folder per the project-wiki skill)."
        ),
        engine: None,
        project: None,
        goal_id: None,
    })
}

/// Connected MCP service alias displayed in Links hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedService {
    pub server: String,
    pub alias: String,
}

/// Collects connected services from `model.system.mcps.servers` and any session permission metadata.
pub fn collect_connected_services(model: &ConsoleModel) -> Vec<ConnectedService> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for s in &model.system.mcps.servers {
        let alias = if s.alias.trim().is_empty() {
            s.name.trim().to_string()
        } else {
            s.alias.trim().to_string()
        };
        let key = alias.to_ascii_lowercase();
        if !key.is_empty() && seen.insert(key) {
            out.push(ConnectedService {
                server: s.name.clone(),
                alias,
            });
        }
    }
    if let Some(perms) = model.session.as_ref().and_then(|s| s.permissions.as_ref()) {
        for sv in &perms.available_services {
            let alias = if sv.alias.trim().is_empty() {
                sv.server.trim().to_string()
            } else {
                sv.alias.trim().to_string()
            };
            let key = alias.to_ascii_lowercase();
            if !key.is_empty() && seen.insert(key) {
                out.push(ConnectedService {
                    server: sv.server.clone(),
                    alias,
                });
            }
        }
    }
    out.sort_by(|a, b| a.alias.to_ascii_lowercase().cmp(&b.alias.to_ascii_lowercase()));
    out
}

/// Links grouped by their tagged project (`"No project"` last).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkGroup {
    pub project: String,
    pub category: String,
    pub archived: bool,
    pub links: Vec<LinkRow>,
}

/// Resolves a link's project from `link.project` or `projects.items` (`kind == "link"`).
pub fn resolve_link_project(link: &LinkRow, projects: &ProjectsHubState) -> Option<String> {
    if let Some(p) = link.project.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(p.to_string());
    }
    projects
        .items
        .iter()
        .find(|it| it.kind.eq_ignore_ascii_case("link") && it.item_ref.eq_ignore_ascii_case(&link.name))
        .map(|it| it.project.clone())
        .filter(|p| !p.trim().is_empty())
}

/// Groups visible links by project and returns `(groups, archived_link_count)`.
pub fn group_links(
    model: &ConsoleModel,
    search: &str,
    show_archived: bool,
) -> (Vec<LinkGroup>, usize) {
    let q = search.trim();
    let projects = &model.work.projects;
    let mut meta_by_key: HashMap<String, (String, bool)> = HashMap::new();
    for m in &projects.meta {
        meta_by_key.insert(
            m.name.to_ascii_lowercase(),
            (m.category.clone(), m.archived),
        );
    }

    let is_proj_archived = |proj: Option<&str>| -> bool {
        let Some(p) = proj else { return false };
        projects.is_archived(p)
            || meta_by_key
                .get(&p.to_ascii_lowercase())
                .is_some_and(|(_, arch)| *arch)
    };
    let proj_category = |proj: Option<&str>| -> String {
        let Some(p) = proj else { return String::new() };
        meta_by_key
            .get(&p.to_ascii_lowercase())
            .map(|(cat, _)| cat.clone())
            .unwrap_or_default()
    };

    let mut archived_count = 0usize;
    let mut by_project: BTreeMap<String, Vec<LinkRow>> = BTreeMap::new();

    for l in &model.work.links.links {
        let proj = resolve_link_project(l, projects);
        let arch = is_proj_archived(proj.as_deref());
        if arch {
            archived_count += 1;
            if !show_archived {
                continue;
            }
        }
        let cat = proj_category(proj.as_deref());
        if !q.is_empty() {
            let hit = contains_ci(&l.name, q)
                || contains_ci(&l.path, q)
                || proj.as_deref().is_some_and(|p| contains_ci(p, q))
                || contains_ci(&cat, q);
            if !hit {
                continue;
            }
        }
        let bucket = proj.unwrap_or_else(|| "No project".to_string());
        by_project.entry(bucket).or_default().push(l.clone());
    }

    let no_project = by_project.remove("No project");
    let mut groups: Vec<LinkGroup> = by_project
        .into_iter()
        .map(|(project, mut links)| {
            links.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
            let category = proj_category(Some(&project));
            let archived = is_proj_archived(Some(&project));
            LinkGroup {
                project,
                category,
                archived,
                links,
            }
        })
        .collect();
    if let Some(mut links) = no_project {
        links.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
        groups.push(LinkGroup {
            project: "No project".to_string(),
            category: String::new(),
            archived: false,
            links,
        });
    }
    (groups, archived_count)
}

/// Extracts a clean default `@name` slug from a local folder path.
pub fn derive_link_name_from_path(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['\\', '/']);
    let leaf = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .trim();
    leaf.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

pub fn link_index_prompt(link_name: &str) -> String {
    format!(
        "@{link_name} Create or update an index of this linked folder following the project-wiki skill (Bulk index, linked folder: write INDEX.md and log.md at its root; leave any README alone). Resume from what INDEX.md already lists."
    )
}

pub fn link_architecture_prompt(link_name: &str) -> String {
    format!(
        "@{link_name} Write ARCHITECTURE.md at the root of this repo following the codemap skill (Write ARCHITECTURE.md), starting from its code map maps/{link_name}/CODEMAP.md."
    )
}

/// Extracts unique `{blank}` placeholder names from a shortcut template in order of appearance
/// (port of `blanks()` in `ui/lib/notify.ts`).
pub fn extract_blanks(template: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let bytes = template.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let start = i + 1;
            let mut j = start;
            let mut valid = false;
            while j < bytes.len() {
                if bytes[j] == b'{' {
                    break;
                }
                if bytes[j] == b'}' {
                    valid = j > start;
                    break;
                }
                j += 1;
            }
            if valid {
                let name = &template[start..j];
                if seen.insert(name.to_string()) {
                    out.push(name.to_string());
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Fills `{blank}` placeholders in a shortcut template with user values.
pub fn fill_template(template: &str, values: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('}') {
            let key = &after_open[..close];
            if !key.is_empty() && !key.contains('{') {
                if let Some(v) = values.get(key) {
                    out.push_str(v);
                }
                rest = &after_open[close + 1..];
                continue;
            }
        }
        out.push('{');
        rest = after_open;
    }
    out.push_str(rest);
    out
}

/// Filters Launchpad shortcuts by label, kind, or template value.
pub fn filter_shortcuts<'a>(
    state: &'a LaunchpadHubState,
    query_override: Option<&str>,
) -> Vec<&'a ShortcutRow> {
    let q = query_override
        .unwrap_or(state.search.as_str())
        .trim();
    state
        .shortcuts
        .iter()
        .filter(|sc| {
            let kind_str = match sc.kind {
                ShortcutKind::Url => "link url",
                ShortcutKind::Prompt => "agent prompt",
            };
            q.is_empty()
                || contains_ci(&sc.label, q)
                || contains_ci(&sc.value, q)
                || contains_ci(kind_str, q)
        })
        .collect()
}

/// Aggregated statistics across all Learn subjects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LearnSummaryStats {
    pub total_subjects: usize,
    pub total_cards: u32,
    pub total_learned: u32,
    pub total_due: u32,
    pub total_ready: u32,
    pub total_pending: usize,
}

pub fn summarize_learn(state: &LearnHubState) -> LearnSummaryStats {
    let mut stats = LearnSummaryStats {
        total_subjects: state.subjects.len(),
        ..Default::default()
    };
    for s in &state.subjects {
        stats.total_cards += s.cards;
        stats.total_learned += s.learned;
        stats.total_due += s.due;
        stats.total_ready += s.ready;
        stats.total_pending += s.pending.len();
    }
    stats
}

/// Relative library path for revealing a Learn subject folder in Explorer.
pub fn learn_reveal_path(subject: &str) -> String {
    let clean = subject.trim().trim_matches(['/', '\\']);
    if clean.is_empty() {
        "Learn".to_string()
    } else {
        format!("Learn/{clean}")
    }
}

pub fn learn_teach_prompt(topic: &str) -> String {
    format!(
        "Make study material following the study-cards skill: {}",
        topic.trim()
    )
}

pub fn learn_ingest_prompt(subject: &str, pending: &[String]) -> String {
    format!(
        "Ingest library/Learn/{} following the study-cards skill: make cards for {}.",
        subject.trim(),
        pending.join(", ")
    )
}

pub fn learn_note_event(subject: &str, title: &str, text: &str) -> Option<ConsoleEvent> {
    let subj = subject.trim();
    let body = text.trim();
    if subj.is_empty() || body.is_empty() {
        return None;
    }
    let heading = if title.trim().is_empty() {
        "Notes".to_string()
    } else {
        title.trim().to_string()
    };
    Some(ConsoleEvent::CreateSession {
        prompt: format!(
            "Add this study note to library/Learn/{subj}/sources/ titled \"{heading}\" and follow the study-cards skill to prepare cards:\n\n{body}"
        ),
        engine: None,
        project: None,
        goal_id: None,
    })
}

/// Estimates prompt injection size in characters for Memories (matches `estimatePromptChars`).
pub fn estimate_memory_prompt_chars(memories: &[MemoryRow]) -> usize {
    if memories.is_empty() {
        return 0;
    }
    let header = "Persistent memories (use the memory tool, save / delete, to keep current):";
    let mut total = header.len();
    for m in memories {
        let scope = m
            .project
            .as_deref()
            .filter(|p| !p.trim().is_empty())
            .map(|p| format!("|{p}"))
            .unwrap_or_default();
        let kind = if m.kind.trim().is_empty() {
            "memory"
        } else {
            m.kind.trim()
        };
        let key_part = if m.key.trim().is_empty() {
            m.id.as_str()
        } else {
            m.key.trim()
        };
        let clean_content: String = m.content.split_whitespace().collect::<Vec<_>>().join(" ");
        total += format!("\n- [{kind}{scope}] {key_part}: {clean_content}").len();
    }
    total
}

// ───────────────────────────── public render entrypoints ─────────────────────────────

/// Renders the currently active Work & Knowledge hub from `model.target`.
pub fn render(model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    let tab = model.target.tab().unwrap_or(ConsoleTab::Projects);
    render_work_hub(tab, model, sink)
}

/// Renders the specified work hub tab inside the Brain Console content pane.
pub fn render_work_hub(tab: ConsoleTab, model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    render_work_hub_with_preview(tab, model, sink, None)
}

/// Renders the specified work hub tab with an optional native file-preview callback (used by Library).
pub fn render_work_hub_with_preview(
    tab: ConsoleTab,
    model: &ConsoleModel,
    sink: &ConsoleSink,
    on_preview: Option<FilePreviewHandler>,
) -> AnyElement {
    let ui = read_ui();
    match tab {
        ConsoleTab::Projects => render_projects_hub(model, sink, &ui),
        ConsoleTab::History => render_history_hub(model, sink, &ui),
        ConsoleTab::Library => render_library_hub(model, sink, &ui, on_preview.as_ref()),
        ConsoleTab::Links => render_links_hub(model, sink, &ui),
        ConsoleTab::Launchpad => render_launchpad_hub(model, sink, &ui),
        ConsoleTab::Learn => render_learn_hub(model, sink, &ui),
        ConsoleTab::Jobs => render_jobs_hub(model, sink),
        ConsoleTab::Routines => render_routines_hub(model, sink, &ui),
        ConsoleTab::Memories => render_memories_hub(model, sink, &ui),
        ConsoleTab::Notes => super::notes::render(model, sink),
        other => render_fallback_hub(other, model, sink),
    }
}

// ───────────────────────────── shared UI primitives ─────────────────────────────

pub(crate) fn hub_shell(
    tab: ConsoleTab,
    subtitle: impl Into<SharedString>,
    count_label: impl Into<SharedString>,
    header_actions: Vec<AnyElement>,
    body_children: Vec<AnyElement>,
    sink: &ConsoleSink,
) -> AnyElement {
    let refresh_sink = sink.clone();
    let refresh_target = ConsoleTarget::Hub(tab);
    let scroll_id = SharedString::from(format!("hub-scroll-{}", tab.id()));

    let mut action_row = div().flex().items_center().gap(px(6.0));
    for el in header_actions {
        action_row = action_row.child(el);
    }
    action_row = action_row.child(
        action_btn(
            format!("hub-refresh-{}", tab.id()),
            "↻ Refresh",
            MUTED,
            false,
            move |_, _, _| {
                refresh_sink.emit(ConsoleEvent::RefreshRequested(refresh_target.clone()));
            },
        ),
    );

    div()
        .size_full()
        .flex()
        .flex_col()
        .min_h(px(0.0))
        .text_color(rgb(INK))
        .child(
            div()
                .flex_none()
                .px(px(18.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(alpha(BORDER_HEX, 0.14))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .min_w(px(0.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(15.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(INK_BRIGHT))
                                        .child(tab.label()),
                                )
                                .child(pill_badge(count_label.into(), AZURE)),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(rgb(MUTED))
                                .child(subtitle.into()),
                        ),
                )
                .child(action_row),
        )
        .child(
            div()
                .id(scroll_id)
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .children(body_children),
        )
        .into_any_element()
}

fn pill_badge(label: impl Into<SharedString>, color: u32) -> AnyElement {
    div()
        .flex_none()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(999.0))
        .bg(alpha(color, 0.13))
        .border_1()
        .border_color(alpha(color, 0.30))
        .font_family("Cascadia Mono")
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(label.into())
        .into_any_element()
}

pub(crate) fn action_btn(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    accent: u32,
    primary: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let bg = if primary {
        alpha(accent, 0.22)
    } else {
        alpha(SURFACE_ALT, 0.9)
    };
    let border = if primary {
        alpha(accent, 0.48)
    } else {
        alpha(BORDER_HEX, 0.20)
    };
    let fg = if primary { rgb(accent) } else { rgb(INK) };
    let hover_bg = alpha(accent, if primary { 0.32 } else { 0.14 });
    let hover_border = alpha(accent, 0.55);

    div()
        .id(id.into())
        .flex_none()
        .px(px(9.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

pub(crate) fn small_chip_btn(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    color: u32,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id.into())
        .flex_none()
        .px(px(7.0))
        .py(px(3.0))
        .rounded(px(7.0))
        .bg(if active {
            alpha(color, 0.20)
        } else {
            alpha(SURFACE_INPUT, 0.85)
        })
        .border_1()
        .border_color(if active {
            alpha(color, 0.48)
        } else {
            alpha(BORDER_HEX, 0.18)
        })
        .font_family("Cascadia Mono")
        .text_size(px(10.0))
        .text_color(if active { rgb(color) } else { rgb(MUTED) })
        .cursor_pointer()
        .hover(move |s| s.bg(alpha(color, 0.18)).border_color(alpha(color, 0.45)))
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

fn field_preview_row(
    id_prefix: &str,
    label: &str,
    value: &str,
    placeholder: &str,
    mono: bool,
    on_paste: impl Fn(String, &mut Window) + 'static,
    on_clear: impl Fn(&mut Window) + 'static,
) -> AnyElement {
    let empty = value.trim().is_empty();
    let (focused, buf) = ui_state()
        .lock()
        .map(|ui| {
            let is_focused = ui.active_field.as_deref() == Some(id_prefix);
            let buf = if is_focused {
                ui.cursor.buffer_for(value)
            } else {
                TextBuffer::new(value.to_string())
            };
            (is_focused, buf)
        })
        .unwrap_or_else(|_| (false, TextBuffer::new(value.to_string())));

    let display = render_text_buffer(
        &buf,
        placeholder,
        TextInputRenderStyle {
            focused,
            caret_visible: true,
            line_height: 15.0,
            text_color: INK_BRIGHT,
            placeholder_color: FAINT,
            caret_color: AZURE,
        },
    );

    let input_id = SharedString::from(format!("{id_prefix}-input"));
    let paste_id = SharedString::from(format!("{id_prefix}-paste"));
    let clear_id = SharedString::from(format!("{id_prefix}-clear"));
    let focus_key = id_prefix.to_string();
    let paste_focus_key = id_prefix.to_string();

    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .flex_none()
                .w(px(76.0))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(label.to_string()),
        )
        .child(
            div()
                .id(input_id)
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(26.0))
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .bg(rgb(SURFACE_INPUT))
                .border_1()
                .border_color(if focused {
                    alpha(AZURE, 0.72)
                } else {
                    alpha(BORDER_HEX, 0.22)
                })
                .when(mono, |d| d.font_family("Cascadia Mono"))
                .text_size(px(11.0))
                .cursor_text()
                .overflow_hidden()
                .on_click(move |_, window, _| {
                    let k = focus_key.clone();
                    update_ui(window, move |s| {
                        if s.active_field.as_deref() != Some(k.as_str()) {
                            s.active_field = Some(k);
                            s.cursor.reset();
                        }
                    });
                })
                .child(display),
        )
        .child(small_chip_btn(
            paste_id,
            "Paste",
            AZURE,
            false,
            move |_, window, cx| {
                if let Some(txt) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let clean = txt.trim().to_string();
                    if !clean.is_empty() {
                        let k = paste_focus_key.clone();
                        update_ui(window, move |s| {
                            s.active_field = Some(k);
                            s.cursor.reset();
                        });
                        on_paste(clean, window);
                    }
                }
            },
        ))
        .when(!empty, |d| {
            d.child(small_chip_btn(clear_id, "✕", MUTED, false, move |_, window, _| {
                on_clear(window);
            }))
        })
        .into_any_element()
}

pub(crate) fn card_box() -> gpui::Div {
    div()
        .w_full()
        .p(px(12.0))
        .rounded(px(12.0))
        .bg(rgb(SURFACE_CARD))
        .border_1()
        .border_color(alpha(BORDER_HEX, 0.16))
        .flex()
        .flex_col()
        .gap(px(8.0))
}

pub(crate) fn empty_state_card(message: impl Into<SharedString>) -> AnyElement {
    div()
        .w_full()
        .p(px(20.0))
        .rounded(px(12.0))
        .bg(alpha(SURFACE_CARD, 0.7))
        .border_1()
        .border_color(alpha(BORDER_HEX, 0.14))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.0))
        .text_color(rgb(FAINT))
        .child(message.into())
        .into_any_element()
}

// ───────────────────────────── 1. PROJECTS HUB ─────────────────────────────

fn render_projects_hub(model: &ConsoleModel, sink: &ConsoleSink, ui: &WorkHubUiState) -> AnyElement {
    let entries = build_project_entries(&model.work.projects);
    let active_count = entries.iter().filter(|p| !p.archived).count();
    let archived_count = entries.iter().filter(|p| p.archived).count();
    let all_count = entries.len();
    let active_names: Vec<String> = entries
        .iter()
        .filter(|p| !p.archived)
        .map(|p| p.name.clone())
        .collect();

    let effective_filter = ui
        .projects_filter_override
        .unwrap_or(model.work.projects.filter);
    let effective_search = ui
        .projects_search_draft
        .as_deref()
        .unwrap_or(model.work.projects.search.as_str());
    let groups = filter_and_group_projects(
        &entries,
        effective_filter,
        ui.projects_category_filter.as_deref(),
        effective_search,
    );

    let mut categories: Vec<String> = entries
        .iter()
        .map(|e| e.category.trim())
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    categories.sort();

    let mut body: Vec<AnyElement> = Vec::new();

    // Create / categorize project form (collapsible)
    if ui.projects_new_open {
        let draft_name = ui.projects_new_name.clone();
        let draft_cat = ui.projects_new_category.clone();
        let can_save = !clean_project_name(&draft_name).is_empty();
        let save_sink = sink.clone();

        let mut cat_chips = div().flex().flex_wrap().items_center().gap(px(5.0));
        for &preset in PROJECT_CATEGORIES {
            let selected = draft_cat.eq_ignore_ascii_case(preset);
            let p_str = preset.to_string();
            cat_chips = cat_chips.child(small_chip_btn(
                format!("proj-new-cat-{preset}"),
                preset,
                AZURE,
                selected,
                move |_, window, _| {
                    let val = p_str.clone();
                    update_ui(window, move |s| {
                        s.projects_new_category = if s.projects_new_category.eq_ignore_ascii_case(&val) {
                            String::new()
                        } else {
                            val
                        };
                    });
                },
            ));
        }

        body.push(
            card_box()
                .border_color(alpha(AZURE, 0.35))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(INK_BRIGHT))
                                .child("New or categorize project"),
                        )
                        .child(small_chip_btn(
                            "proj-new-close",
                            "Close",
                            MUTED,
                            false,
                            |_, window, _| {
                                update_ui(window, |s| s.projects_new_open = false);
                            },
                        )),
                )
                .child(field_preview_row(
                    "proj-new-name",
                    "Name",
                    &draft_name,
                    "Paste project name (e.g. MyApp)",
                    true,
                    |val, window| {
                        update_ui(window, move |s| {
                            s.projects_new_name = clean_project_name(&val);
                        });
                    },
                    |window| update_ui(window, |s| s.projects_new_name.clear()),
                ))
                .child(field_preview_row(
                    "proj-new-cat",
                    "Category",
                    &draft_cat,
                    "Pick a category chip or paste custom",
                    false,
                    |val, window| {
                        update_ui(window, move |s| s.projects_new_category = val);
                    },
                    |window| update_ui(window, |s| s.projects_new_category.clear()),
                ))
                .child(cat_chips)
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.0))
                        .child(action_btn(
                            "proj-new-submit",
                            if can_save {
                                "Save project"
                            } else {
                                "Paste a project name first"
                            },
                            AZURE,
                            can_save,
                            move |_, window, _| {
                                let name = clean_project_name(&draft_name);
                                if name.is_empty() {
                                    return;
                                }
                                save_sink.emit(ConsoleEvent::CreateProject {
                                    name,
                                    category: draft_cat.trim().to_string(),
                                });
                                update_ui(window, |s| {
                                    s.projects_new_name.clear();
                                    s.projects_new_category.clear();
                                    s.projects_new_open = false;
                                });
                            },
                        )),
                )
                .into_any_element(),
        );
    }

    // Active / Archived / All filter bar + Expand/Collapse all
    let all_collapsed = !groups.is_empty()
        && groups
            .iter()
            .all(|g| ui.projects_collapsed.contains(&g.category));
    let group_names: Vec<String> = groups.iter().map(|g| g.category.clone()).collect();

    body.push(
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(small_chip_btn(
                        "proj-tab-active",
                        format!("Active ({active_count})"),
                        AZURE,
                        effective_filter == ProjectFilter::Active,
                        |_, window, _| {
                            update_ui(window, |s| {
                                s.projects_filter_override = Some(ProjectFilter::Active);
                            });
                        },
                    ))
                    .child(small_chip_btn(
                        "proj-tab-archived",
                        format!("Archived ({archived_count})"),
                        SUN,
                        effective_filter == ProjectFilter::Archived,
                        |_, window, _| {
                            update_ui(window, |s| {
                                s.projects_filter_override = Some(ProjectFilter::Archived);
                            });
                        },
                    ))
                    .child(small_chip_btn(
                        "proj-tab-all",
                        format!("All ({all_count})"),
                        VIOLET,
                        effective_filter == ProjectFilter::All,
                        |_, window, _| {
                            update_ui(window, |s| {
                                s.projects_filter_override = Some(ProjectFilter::All);
                            });
                        },
                    )),
            )
            .when(groups.len() > 1, |d| {
                let cats = group_names.clone();
                d.child(small_chip_btn(
                    "proj-toggle-all",
                    if all_collapsed {
                        "Expand all"
                    } else {
                        "Collapse all"
                    },
                    MUTED,
                    false,
                    move |_, window, _| {
                        let cats = cats.clone();
                        update_ui(window, move |s| {
                            if all_collapsed {
                                s.projects_collapsed.clear();
                            } else {
                                for c in cats {
                                    s.projects_collapsed.insert(c);
                                }
                            }
                        });
                    },
                ))
            })
            .into_any_element(),
    );

    // Search + Category filter row
    body.push(field_preview_row(
        "proj-search",
        "Filter",
        effective_search,
        "Paste search term for projects, categories, or @links…",
        false,
        |val, window| {
            update_ui(window, move |s| s.projects_search_draft = Some(val));
        },
        |window| {
            update_ui(window, |s| s.projects_search_draft = Some(String::new()));
        },
    ));

    if !categories.is_empty() {
        let mut cat_bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(5.0))
            .child(small_chip_btn(
                "proj-cat-all",
                "All categories",
                AZURE,
                ui.projects_category_filter.is_none(),
                |_, window, _| {
                    update_ui(window, |s| s.projects_category_filter = None);
                },
            ));
        for cat in &categories {
            let active = ui
                .projects_category_filter
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case(cat));
            let c_val = cat.clone();
            cat_bar = cat_bar.child(small_chip_btn(
                format!("proj-cat-f-{cat}"),
                cat.clone(),
                AZURE,
                active,
                move |_, window, _| {
                    let c_val = c_val.clone();
                    update_ui(window, move |s| s.projects_category_filter = Some(c_val));
                },
            ));
        }
        body.push(cat_bar.into_any_element());
    }

    // Grouped project cards
    if groups.is_empty() {
        let empty_msg = if effective_filter == ProjectFilter::Archived {
            "No archived projects."
        } else if !effective_search.trim().is_empty() || ui.projects_category_filter.is_some() {
            "No projects match your filter."
        } else {
            "No projects yet. Click + New Project or tag a task with p:Name."
        };
        body.push(empty_state_card(empty_msg));
    } else {
        for group in &groups {
            let collapsed = ui.projects_collapsed.contains(&group.category)
                && effective_search.trim().is_empty();
            let cat_key = group.category.clone();

            let mut group_card = div()
                .w_full()
                .rounded(px(12.0))
                .bg(rgb(SURFACE_CARD))
                .border_1()
                .border_color(alpha(BORDER_HEX, 0.16))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(SharedString::from(format!("proj-grp-{}", group.category)))
                        .w_full()
                        .px(px(12.0))
                        .py(px(9.0))
                        .bg(alpha(SURFACE_ALT, 0.9))
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .hover(|s| s.bg(alpha(AZURE, 0.08)))
                        .on_click(move |_, window, _| {
                            let key = cat_key.clone();
                            update_ui(window, move |s| {
                                if !s.projects_collapsed.remove(&key) {
                                    s.projects_collapsed.insert(key);
                                }
                            });
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .font_family("Cascadia Mono")
                                        .text_size(px(10.5))
                                        .text_color(rgb(AZURE))
                                        .child(if collapsed { "▸" } else { "▾" }),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(INK_BRIGHT))
                                        .child(group.category.clone()),
                                )
                                .child(pill_badge(format!("{}", group.projects.len()), MUTED)),
                        ),
                );

            if !collapsed {
                let mut list_col = div().flex().flex_col();
                for proj in &group.projects {
                    list_col = list_col.child(render_project_row(
                        proj,
                        &active_names,
                        &model.work.links.links,
                        sink,
                        ui,
                    ));
                }
                group_card = group_card.child(list_col);
            }
            body.push(group_card.into_any_element());
        }
    }

    let header_actions = vec![action_btn(
        "proj-new-toggle",
        if ui.projects_new_open {
            "Cancel"
        } else {
            "+ New project"
        },
        AZURE,
        true,
        |_, window, _| {
            update_ui(window, |s| s.projects_new_open = !s.projects_new_open);
        },
    )];

    hub_shell(
        ConsoleTab::Projects,
        "Organize projects by category, archive inactive work, and tag links or library docs.",
        format!("{active_count} active · {archived_count} archived"),
        header_actions,
        body,
        sink,
    )
}

fn render_project_row(
    proj: &ProjectEntry,
    active_names: &[String],
    links: &[LinkRow],
    sink: &ConsoleSink,
    ui: &WorkHubUiState,
) -> AnyElement {
    let is_confirm_del = ui
        .projects_confirm_delete
        .as_deref()
        .is_some_and(|n| n.eq_ignore_ascii_case(&proj.name));
    let is_tag_open = ui
        .projects_tag_open_for
        .as_deref()
        .is_some_and(|n| n.eq_ignore_ascii_case(&proj.name));
    let expanded_items = ui.projects_expanded_items.contains(&proj.name);
    let visible_items = if expanded_items {
        proj.items.as_slice()
    } else {
        &proj.items[..proj.items.len().min(4)]
    };

    let task_sink = sink.clone();
    let task_name = proj.name.clone();
    let arch_sink = sink.clone();
    let arch_name = proj.name.clone();
    let arch_next = !proj.archived;
    let del_name_arm = proj.name.clone();
    let del_sink = sink.clone();
    let del_name_commit = proj.name.clone();
    let tag_toggle_name = proj.name.clone();

    let mut actions = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(5.0))
        .child(small_chip_btn(
            format!("proj-task-{}", proj.name),
            "+ Task",
            APRICOT,
            true,
            move |_, _, _| {
                task_sink.emit(ConsoleEvent::CreateSession {
                    prompt: format!("p:{} ", task_name),
                    engine: None,
                    project: Some(task_name.clone()),
                    goal_id: None,
                });
            },
        ))
        .child(small_chip_btn(
            format!("proj-tag-btn-{}", proj.name),
            "+ Tag",
            AZURE,
            is_tag_open,
            move |_, window, _| {
                let name = tag_toggle_name.clone();
                update_ui(window, move |s| {
                    if s.projects_tag_open_for.as_deref() == Some(name.as_str()) {
                        s.projects_tag_open_for = None;
                    } else {
                        s.active_field = Some(format!("proj-tag-ref-{name}"));
                        s.cursor.reset();
                        s.projects_tag_open_for = Some(name);
                        if s.projects_tag_kind.is_empty() {
                            s.projects_tag_kind = "link".to_string();
                        }
                    }
                });
            },
        ))
        .child(small_chip_btn(
            format!("proj-arch-{}", proj.name),
            if proj.archived {
                "Unarchive"
            } else {
                "Archive"
            },
            if proj.archived { AZURE } else { MUTED },
            proj.archived,
            move |_, _, _| {
                arch_sink.emit(ConsoleEvent::ArchiveProject {
                    name: arch_name.clone(),
                    archived: arch_next,
                });
            },
        ));

    if is_confirm_del {
        actions = actions
            .child(small_chip_btn(
                format!("proj-del-yes-{}", proj.name),
                "Delete?",
                RED,
                true,
                move |_, window, _| {
                    del_sink.emit(ConsoleEvent::DeleteProject {
                        name: del_name_commit.clone(),
                    });
                    update_ui(window, |s| s.projects_confirm_delete = None);
                },
            ))
            .child(small_chip_btn(
                format!("proj-del-no-{}", proj.name),
                "Cancel",
                MUTED,
                false,
                |_, window, _| {
                    update_ui(window, |s| s.projects_confirm_delete = None);
                },
            ));
    } else {
        actions = actions.child(small_chip_btn(
            format!("proj-del-arm-{}", proj.name),
            "Delete",
            RED,
            false,
            move |_, window, _| {
                let n = del_name_arm.clone();
                update_ui(window, move |s| s.projects_confirm_delete = Some(n));
            },
        ));
    }

    let mut row = div()
        .w_full()
        .px(px(12.0))
        .py(px(10.0))
        .border_t_1()
        .border_color(alpha(BORDER_HEX, 0.12))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(if proj.archived { rgb(MUTED) } else { rgb(INK_BRIGHT) })
                                .truncate()
                                .child(proj.name.clone()),
                        )
                        .when(proj.archived, |d| d.child(pill_badge("ARCHIVED", SUN))),
                )
                .child(actions),
        );

    // Attached items (`link`, `library`, `project`)
    if !proj.items.is_empty() {
        let mut items_wrap = div().flex().flex_wrap().items_center().gap(px(5.0));
        for (idx, it) in visible_items.iter().enumerate() {
            let label = match it.kind.as_str() {
                "link" => format!("@{}", it.item_ref),
                "project" => format!("ref:{}", it.item_ref),
                _ => format!("library/{}", it.item_ref),
            };
            let chip_color = if it.kind == "project" {
                VIOLET
            } else if it.kind == "link" {
                AZURE
            } else {
                EMERALD
            };
            let copy_text = format!("{label} ");
            let untag_sink = sink.clone();
            let untag_kind = it.kind.clone();
            let untag_ref = it.item_ref.clone();

            items_wrap = items_wrap.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .bg(alpha(chip_color, 0.10))
                    .border_1()
                    .border_color(alpha(chip_color, 0.28))
                    .child(
                        div()
                            .id(SharedString::from(format!("proj-it-{}-{idx}", proj.name)))
                            .font_family("Cascadia Mono")
                            .text_size(px(10.0))
                            .text_color(rgb(chip_color))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(INK_BRIGHT)))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                            })
                            .child(label),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "proj-it-rm-{}-{idx}",
                                proj.name
                            )))
                            .text_size(px(9.5))
                            .text_color(rgb(FAINT))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(RED)))
                            .on_click(move |_, _, _| {
                                untag_sink.emit(ConsoleEvent::TagProjectItem {
                                    kind: untag_kind.clone(),
                                    item_ref: untag_ref.clone(),
                                    project: String::new(),
                                });
                            })
                            .child("✕"),
                    ),
            );
        }

        if proj.items.len() > 4 {
            let expand_name = proj.name.clone();
            let rem = proj.items.len() - 4;
            items_wrap = items_wrap.child(small_chip_btn(
                format!("proj-more-{}", proj.name),
                if expanded_items {
                    "Show less".to_string()
                } else {
                    format!("+{rem} more")
                },
                AZURE,
                false,
                move |_, window, _| {
                    let n = expand_name.clone();
                    update_ui(window, move |s| {
                        if !s.projects_expanded_items.remove(&n) {
                            s.projects_expanded_items.insert(n);
                        }
                    });
                },
            ));
        }
        row = row.child(items_wrap);
    }

    // Inline Tag Item form (links, library folders, or reference projects)
    if is_tag_open {
        let cur_kind = if ui.projects_tag_kind.is_empty() {
            "link".to_string()
        } else {
            ui.projects_tag_kind.clone()
        };
        let cur_ref = ui.projects_tag_ref.clone();
        let can_tag = !cur_ref.trim().is_empty();
        let tag_sink = sink.clone();
        let target_proj = proj.name.clone();

        let mut kind_bar = div().flex().items_center().gap(px(4.0));
        for k in ["link", "library", "project"] {
            let ks = k.to_string();
            kind_bar = kind_bar.child(small_chip_btn(
                format!("proj-tag-kind-{}-{k}", proj.name),
                k,
                AZURE,
                cur_kind == k,
                move |_, window, _| {
                    let ks = ks.clone();
                    update_ui(window, move |s| s.projects_tag_kind = ks);
                },
            ));
        }

        // Quick-link chips for available @links or other projects
        let mut quick_tag_row = div().flex().flex_wrap().items_center().gap(px(4.0));
        if cur_kind == "link" {
            for lk in links
                .iter()
                .filter(|l| {
                    !proj.items.iter().any(|it| {
                        it.kind.eq_ignore_ascii_case("link")
                            && it.item_ref.eq_ignore_ascii_case(&l.name)
                    })
                })
                .take(8)
            {
                let l_ref = lk.name.clone();
                let l_sink = sink.clone();
                let p_name = proj.name.clone();
                quick_tag_row = quick_tag_row.child(small_chip_btn(
                    format!("proj-tag-quick-link-{}-{}", proj.name, lk.name),
                    format!("+ @{}", lk.name),
                    AZURE,
                    false,
                    move |_, window, _| {
                        l_sink.emit(ConsoleEvent::TagProjectItem {
                            kind: "link".to_string(),
                            item_ref: l_ref.clone(),
                            project: p_name.clone(),
                        });
                        update_ui(window, |s| s.projects_tag_open_for = None);
                    },
                ));
            }
        } else if cur_kind == "project" {
            for other in active_names
                .iter()
                .filter(|o| !o.eq_ignore_ascii_case(&proj.name))
                .take(6)
            {
                let o_ref = other.clone();
                let o_sink = sink.clone();
                let p_name = proj.name.clone();
                quick_tag_row = quick_tag_row.child(small_chip_btn(
                    format!("proj-tag-quick-{}-{other}", proj.name),
                    format!("+ {other}"),
                    VIOLET,
                    false,
                    move |_, window, _| {
                        o_sink.emit(ConsoleEvent::TagProjectItem {
                            kind: "project".to_string(),
                            item_ref: o_ref.clone(),
                            project: p_name.clone(),
                        });
                        update_ui(window, |s| s.projects_tag_open_for = None);
                    },
                ));
            }
        }

        row = row.child(
            div()
                .p(px(8.0))
                .rounded(px(8.0))
                .bg(alpha(SURFACE_INPUT, 0.9))
                .border_1()
                .border_color(alpha(AZURE, 0.25))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(AZURE))
                                .child(format!("Tag item under {}", proj.name)),
                        )
                        .child(kind_bar),
                )
                .child(field_preview_row(
                    &format!("proj-tag-ref-{}", proj.name),
                    "Ref",
                    &cur_ref,
                    "Paste @link name, library folder, or project name",
                    true,
                    |val, window| {
                        let clean = val.trim().trim_start_matches('@').to_string();
                        update_ui(window, move |s| s.projects_tag_ref = clean);
                    },
                    |window| update_ui(window, |s| s.projects_tag_ref.clear()),
                ))
                .when(cur_kind == "link" || cur_kind == "project", |d| d.child(quick_tag_row))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(5.0))
                        .child(action_btn(
                            format!("proj-tag-apply-{}", proj.name),
                            "Apply tag",
                            AZURE,
                            can_tag,
                            move |_, window, _| {
                                let clean = cur_ref.trim().trim_start_matches('@');
                                if clean.is_empty() {
                                    return;
                                }
                                tag_sink.emit(ConsoleEvent::TagProjectItem {
                                    kind: cur_kind.clone(),
                                    item_ref: clean.to_string(),
                                    project: target_proj.clone(),
                                });
                                update_ui(window, |s| {
                                    s.projects_tag_ref.clear();
                                    s.projects_tag_open_for = None;
                                });
                            },
                        )),
                ),
        );
    }

    // Tools chips + Context preview
    if !proj.tools.is_empty() {
        let mut tool_row = div().flex().flex_wrap().items_center().gap(px(4.0));
        for t in &proj.tools {
            tool_row = tool_row.child(pill_badge(format!("@{t}"), APRICOT));
        }
        row = row.child(tool_row);
    }
    if let Some(ctx) = &proj.context {
        let pending_steps = ctx.next.iter().filter(|s| !s.done).count();
        if !ctx.last_done.trim().is_empty() || pending_steps > 0 {
            let summary = if !ctx.last_done.trim().is_empty() {
                format!("Last: {} · {pending_steps} next step(s)", ctx.last_done.trim())
            } else {
                format!("{pending_steps} next step(s)")
            };
            row = row.child(
                div()
                    .text_size(px(10.5))
                    .text_color(rgb(FAINT))
                    .truncate()
                    .child(summary),
            );
        }
    }

    row.into_any_element()
}

// ───────────────────────────── 2. HISTORY HUB ─────────────────────────────

fn render_history_hub(model: &ConsoleModel, sink: &ConsoleSink, ui: &WorkHubUiState) -> AnyElement {
    let query = ui
        .history_search_draft
        .as_deref()
        .unwrap_or(model.work.history.search.as_str());
    let sessions = filter_history_sessions(&model.work.history, Some(query));

    let search_sink = sink.clone();
    let clear_sink = sink.clone();
    let run_sink = sink.clone();
    let run_query = query.to_string();

    let mut body: Vec<AnyElement> = Vec::new();
    body.push(
        card_box()
            .child(field_preview_row(
                "hist-search",
                "Search",
                query,
                "Paste query to search closed agents…",
                false,
                move |val, window| {
                    search_sink.emit(ConsoleEvent::SearchHistory { query: val.clone() });
                    update_ui(window, move |s| s.history_search_draft = Some(val));
                },
                move |window| {
                    clear_sink.emit(ConsoleEvent::SearchHistory {
                        query: String::new(),
                    });
                    update_ui(window, |s| s.history_search_draft = Some(String::new()));
                },
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(FAINT))
                            .child(format!(
                                "Showing {} of {} closed session(s)",
                                sessions.len(),
                                model.work.history.sessions.len()
                            )),
                    )
                    .child(action_btn(
                        "hist-run-search",
                        "Search server",
                        AZURE,
                        true,
                        move |_, _, _| {
                            run_sink.emit(ConsoleEvent::SearchHistory {
                                query: run_query.clone(),
                            });
                        },
                    )),
            )
            .into_any_element(),
    );

    if sessions.is_empty() {
        let msg = if query.trim().is_empty() {
            "Nothing closed yet."
        } else {
            "No closed sessions match your search."
        };
        body.push(empty_state_card(msg));
    } else {
        for (idx, sess) in sessions.iter().enumerate() {
            let open_sink = sink.clone();
            let sid = sess.id.clone();
            let title = if sess.title.trim().is_empty() {
                sess.id.clone()
            } else {
                sess.title.clone()
            };
            let meta_parts: Vec<String> = [
                Some(sess.engine.clone()),
                sess.model.clone(),
                (!sess.updated_at.trim().is_empty()).then(|| sess.updated_at.clone()),
            ]
            .into_iter()
            .flatten()
            .collect();

            body.push(
                div()
                    .id(SharedString::from(format!("hist-row-{idx}")))
                    .w_full()
                    .p(px(11.0))
                    .rounded(px(11.0))
                    .bg(rgb(SURFACE_CARD))
                    .border_1()
                    .border_color(alpha(BORDER_HEX, 0.16))
                    .cursor_pointer()
                    .hover(|s| s.bg(alpha(AZURE, 0.08)).border_color(alpha(AZURE, 0.40)))
                    .on_click(move |_, _, _| {
                        open_sink.emit(open_history_session_event(&sid));
                    })
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(INK_BRIGHT))
                                    .truncate()
                                    .child(title),
                            )
                            .child(pill_badge("Open ↗", AZURE)),
                    )
                    .when_some(
                        sess.last.as_ref().filter(|l| !l.trim().is_empty()),
                        |d, last| {
                            d.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(MUTED))
                                    .truncate()
                                    .child(last.clone()),
                            )
                        },
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .when_some(sess.project.as_ref(), |d, proj| {
                                d.child(pill_badge(proj.clone(), AZURE))
                            })
                            .child(
                                div()
                                    .font_family("Cascadia Mono")
                                    .text_size(px(10.0))
                                    .text_color(rgb(FAINT))
                                    .child(meta_parts.join(" · ")),
                            ),
                    )
                    .into_any_element(),
            );
        }
    }

    hub_shell(
        ConsoleTab::History,
        "Search closed agent transcripts and reopen any past conversation.",
        format!("{} closed", model.work.history.sessions.len()),
        Vec::new(),
        body,
        sink,
    )
}

// ───────────────────────────── 3. LIBRARY HUB ─────────────────────────────

fn render_library_hub(
    model: &ConsoleModel,
    sink: &ConsoleSink,
    ui: &WorkHubUiState,
    on_preview: Option<&FilePreviewHandler>,
) -> AnyElement {
    let lib = &model.work.library;
    let query = ui
        .library_search_draft
        .as_deref()
        .unwrap_or(lib.search_query.as_str());
    let dupes = duplicate_doc_keys(&lib.documents);
    let dupe_count = dupes.values().filter(|&&n| n > 1).count();
    let projects = &model.work.projects.projects;

    // Resolve library project tags (`kind == "library"`)
    let mut lib_tags: HashMap<String, String> = HashMap::new();
    for it in &model.work.projects.items {
        if it.kind.eq_ignore_ascii_case("library") && !it.project.trim().is_empty() {
            lib_tags.insert(it.item_ref.clone(), it.project.clone());
        }
    }

    let search_sink = sink.clone();
    let clear_sink = sink.clone();
    let run_sink = sink.clone();
    let run_query = query.to_string();
    let tidy_sink = sink.clone();
    let reveal_root_sink = sink.clone();

    let mut body: Vec<AnyElement> = Vec::new();

    // FTS5 search & primary actions bar
    body.push(
        card_box()
            .child(field_preview_row(
                "lib-search",
                "FTS5",
                query,
                &format!("Paste query to search inside {} documents…", lib.documents.len()),
                false,
                move |val, window| {
                    search_sink.emit(ConsoleEvent::SearchLibrary { query: val.clone() });
                    update_ui(window, move |s| {
                        s.library_search_draft = Some(val);
                        s.library_visible_limits.remove("__search__");
                    });
                },
                move |window| {
                    clear_sink.emit(ConsoleEvent::SearchLibrary {
                        query: String::new(),
                    });
                    update_ui(window, |s| {
                        s.library_search_draft = Some(String::new());
                        s.library_visible_limits.remove("__search__");
                    });
                },
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(action_btn(
                        "lib-fts-go",
                        "Search FTS5",
                        AZURE,
                        true,
                        move |_, _, _| {
                            run_sink.emit(ConsoleEvent::SearchLibrary {
                                query: run_query.clone(),
                            });
                        },
                    ))
                    .child(action_btn(
                        "lib-new-folder-btn",
                        if ui.library_new_folder_open {
                            "Cancel folder"
                        } else {
                            "+ New folder"
                        },
                        AZURE,
                        false,
                        |_, window, _| {
                            update_ui(window, |s| {
                                s.library_new_folder_open = !s.library_new_folder_open;
                            });
                        },
                    ))
                    .child(action_btn(
                        "lib-reveal-root",
                        "Open in Explorer",
                        EMERALD,
                        false,
                        move |_, _, _| {
                            reveal_root_sink.emit(ConsoleEvent::RevealLibraryPath {
                                path: String::new(),
                            });
                        },
                    ))
                    .child(action_btn(
                        "lib-tidy-up",
                        "✦ Tidy up",
                        APRICOT,
                        false,
                        move |_, _, _| {
                            tidy_sink.emit(ConsoleEvent::CreateSession {
                                prompt: library_tidy_prompt(),
                                engine: None,
                                project: None,
                                goal_id: None,
                            });
                        },
                    ))
                    .when(!ui.library_expanded_folders.is_empty(), |d| {
                        d.child(action_btn(
                            "lib-collapse-all",
                            "Collapse all",
                            MUTED,
                            false,
                            |_, window, _| {
                                update_ui(window, |s| {
                                    s.library_expanded_folders.clear();
                                    s.library_visible_limits.clear();
                                });
                            },
                        ))
                    }),
            )
            .into_any_element(),
    );

    // Inline New Folder form
    if ui.library_new_folder_open {
        let folder_draft = ui.library_new_folder_path.clone();
        let valid_folder = normalize_library_folder(&folder_draft);
        let create_sink = sink.clone();
        body.push(
            card_box()
                .border_color(alpha(AZURE, 0.35))
                .child(field_preview_row(
                    "lib-nf",
                    "Folder",
                    &folder_draft,
                    "Paste relative path, e.g. taxes/2025",
                    true,
                    |val, window| {
                        update_ui(window, move |s| s.library_new_folder_path = val);
                    },
                    |window| update_ui(window, |s| s.library_new_folder_path.clear()),
                ))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.0))
                        .child(action_btn(
                            "lib-nf-create",
                            if valid_folder.is_some() {
                                "Create folder"
                            } else {
                                "Paste a valid folder path"
                            },
                            SUN,
                            valid_folder.is_some(),
                            move |_, window, _| {
                                if let Some(ev) = library_new_folder_event(&folder_draft) {
                                    create_sink.emit(ev);
                                    update_ui(window, |s| {
                                        s.library_new_folder_path.clear();
                                        s.library_new_folder_open = false;
                                    });
                                }
                            },
                        )),
                )
                .into_any_element(),
        );
    }

    // Duplicate warning banner
    if dupe_count > 0 && query.trim().is_empty() {
        let noun = if dupe_count == 1 {
            "file is"
        } else {
            "files are"
        };
        body.push(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .bg(alpha(APRICOT, 0.12))
                .border_1()
                .border_color(alpha(APRICOT, 0.35))
                .text_size(px(11.0))
                .text_color(rgb(APRICOT))
                .child(format!(
                    "{dupe_count} {noun} filed more than once (marked ×N). Trash extra copies or click Tidy up."
                ))
                .into_any_element(),
        );
    }

    // FTS5 search results vs Folder tree
    if !query.trim().is_empty() {
        let hits = effective_library_search(lib, query);
        if hits.is_empty() {
            body.push(empty_state_card("No FTS5 matches for this query."));
        } else {
            let visible = library_visible_count(
                hits.len(),
                ui.library_visible_limits.get("__search__").copied(),
                LIBRARY_SEARCH_PAGE_SIZE,
            );
            for (idx, doc) in hits.iter().take(visible).enumerate() {
                body.push(render_library_doc_row(
                    doc,
                    &format!("fts-{idx}"),
                    &dupes,
                    sink,
                    ui,
                    true,
                    on_preview,
                ));
            }
            if hits.len() > visible {
                body.push(render_library_pagination_row(
                    "__search__",
                    visible,
                    hits.len(),
                    LIBRARY_SEARCH_PAGE_SIZE,
                ));
            }
        }
    } else if lib.documents.is_empty() && lib.folders.is_empty() {
        body.push(empty_state_card(
            "The library is empty. Open in Explorer to drop files, or ask Relie to organize a PDF.",
        ));
    } else {
        let tree = build_library_tree_ref(&lib.documents, &lib.folders);
        // Top-level & nested folders (all collapsed by default)
        for folder in &tree.children {
            body.push(render_library_folder_node(
                folder,
                0,
                &lib.gaps,
                &lib_tags,
                projects,
                &dupes,
                sink,
                ui,
                on_preview,
            ));
        }
        // Root-level documents (paginated so large roots stay responsive)
        if !tree.docs.is_empty() {
            let visible = library_visible_count(
                tree.docs.len(),
                ui.library_visible_limits.get("__root__").copied(),
                LIBRARY_FOLDER_PAGE_SIZE,
            );
            for (idx, doc) in tree.docs.iter().take(visible).enumerate() {
                body.push(render_library_doc_row(
                    doc,
                    &format!("root-{idx}"),
                    &dupes,
                    sink,
                    ui,
                    false,
                    on_preview,
                ));
            }
            if tree.docs.len() > visible {
                body.push(render_library_pagination_row(
                    "__root__",
                    visible,
                    tree.docs.len(),
                    LIBRARY_FOLDER_PAGE_SIZE,
                ));
            }
        }
    }

    hub_shell(
        ConsoleTab::Library,
        "Workspace knowledge library: folders, FTS5 full-text search, wiki indexing, reveal, and trash.",
        format!("{} docs · {} folders", lib.documents.len(), lib.folders.len()),
        Vec::new(),
        body,
        sink,
    )
}

fn render_library_pagination_row(
    key: &str,
    visible: usize,
    total: usize,
    step: usize,
) -> AnyElement {
    let remaining = total.saturating_sub(visible);
    let next_batch = remaining.min(step);
    let more_key = key.to_string();
    let all_key = key.to_string();
    let more_limit = visible.saturating_add(step);

    div()
        .w_full()
        .px(px(8.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .bg(alpha(SURFACE_ALT, 0.55))
        .border_1()
        .border_color(alpha(BORDER_HEX, 0.14))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            div()
                .font_family("Cascadia Mono")
                .text_size(px(10.0))
                .text_color(rgb(MUTED))
                .child(format!("Showing {visible} of {total} files")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(small_chip_btn(
                    format!("lib-more-{key}"),
                    format!("Show {next_batch} more"),
                    AZURE,
                    false,
                    move |_, window, _| {
                        let k = more_key.clone();
                        update_ui(window, move |s| {
                            s.library_visible_limits.insert(k, more_limit);
                        });
                    },
                ))
                .child(small_chip_btn(
                    format!("lib-all-{key}"),
                    format!("Show all ({total})"),
                    MUTED,
                    false,
                    move |_, window, _| {
                        let k = all_key.clone();
                        update_ui(window, move |s| {
                            s.library_visible_limits.insert(k, total);
                        });
                    },
                )),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_library_folder_node(
    node: &LibraryFolderRef<'_>,
    depth: usize,
    gaps: &HashMap<String, Vec<String>>,
    lib_tags: &HashMap<String, String>,
    projects: &[String],
    dupes: &HashMap<String, usize>,
    sink: &ConsoleSink,
    ui: &WorkHubUiState,
    on_preview: Option<&FilePreviewHandler>,
) -> AnyElement {
    let expanded = is_library_folder_expanded(&ui.library_expanded_folders, &node.path);
    let collapsed = !expanded;
    let missing = if depth == 0 {
        gaps.get(&node.name).map_or(0, Vec::len)
    } else {
        0
    };
    let current_proj = lib_tags.get(&node.path).map(String::as_str);

    let toggle_path = node.path.clone();
    let reveal_sink = sink.clone();
    let reveal_path = node.path.clone();
    let index_sink = sink.clone();
    let index_name = node.name.clone();
    let tag_sink = sink.clone();
    let tag_path = node.path.clone();
    let next_proj = next_project_tag(current_proj, projects);

    let count_badge = if node.children.is_empty() {
        format!("{}", node.total_docs)
    } else {
        format!("{} · {} sub", node.total_docs, node.children.len())
    };

    let mut header_right = div().flex().items_center().gap(px(5.0));
    if depth == 0 {
        if missing > 0 {
            header_right = header_right.child(pill_badge(format!("{missing} unindexed"), APRICOT));
        }
        header_right = header_right.child(small_chip_btn(
            format!("lib-idx-{}", node.path),
            if missing > 0 { "Index" } else { "Lint wiki" },
            APRICOT,
            missing > 0,
            move |_, _, _| {
                index_sink.emit(ConsoleEvent::CreateSession {
                    prompt: library_index_prompt(&index_name, missing),
                    engine: None,
                    project: None,
                    goal_id: None,
                });
            },
        ));
    }
    if !projects.is_empty() || current_proj.is_some() {
        header_right = header_right.child(small_chip_btn(
            format!("lib-ptag-{}", node.path),
            current_proj
                .map(|p| format!("p:{p}"))
                .unwrap_or_else(|| "+ project".to_string()),
            AZURE,
            current_proj.is_some(),
            move |_, _, _| {
                tag_sink.emit(ConsoleEvent::TagProjectItem {
                    kind: "library".to_string(),
                    item_ref: tag_path.clone(),
                    project: next_proj.clone(),
                });
            },
        ));
    }
    header_right = header_right.child(small_chip_btn(
        format!("lib-rev-{}", node.path),
        "Reveal",
        EMERALD,
        false,
        move |_, _, _| {
            reveal_sink.emit(ConsoleEvent::RevealLibraryPath {
                path: reveal_path.clone(),
            });
        },
    ));

    let mut container = div()
        .w_full()
        .pl(px((depth as f32) * 12.0))
        .child(
            div()
                .w_full()
                .rounded(px(10.0))
                .bg(rgb(SURFACE_CARD))
                .border_1()
                .border_color(alpha(BORDER_HEX, 0.16))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(7.0))
                        .bg(alpha(SURFACE_ALT, 0.85))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("lib-dir-{}", node.path)))
                                .px(px(4.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(alpha(AZURE, 0.08)))
                                .on_click(move |_, window, _| {
                                    let p = toggle_path.clone();
                                    update_ui(window, move |s| {
                                        toggle_library_folder(
                                            &mut s.library_expanded_folders,
                                            &mut s.library_visible_limits,
                                            &p,
                                        );
                                    });
                                })
                                .child(
                                    div()
                                        .font_family("Cascadia Mono")
                                        .text_size(px(10.5))
                                        .text_color(rgb(AZURE))
                                        .child(if collapsed { "▸" } else { "▾" }),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(INK_BRIGHT))
                                        .child(node.name.clone()),
                                )
                                .child(pill_badge(count_badge, MUTED)),
                        )
                        .child(header_right),
                )
                .when(expanded, |d| {
                    let mut inner = div()
                        .p(px(7.0))
                        .flex()
                        .flex_col()
                        .gap(px(5.0));
                    // Subfolders first (each collapsed by default for fast navigation)
                    for child in &node.children {
                        inner = inner.child(render_library_folder_node(
                            child,
                            depth + 1,
                            gaps,
                            lib_tags,
                            projects,
                            dupes,
                            sink,
                            ui,
                            on_preview,
                        ));
                    }
                    // Direct files paginated so huge folders never stall layout
                    let visible = library_visible_count(
                        node.docs.len(),
                        ui.library_visible_limits.get(&node.path).copied(),
                        LIBRARY_FOLDER_PAGE_SIZE,
                    );
                    for (idx, doc) in node.docs.iter().take(visible).enumerate() {
                        inner = inner.child(render_library_doc_row(
                            doc,
                            &format!("{}-d-{idx}", node.path),
                            dupes,
                            sink,
                            ui,
                            false,
                            on_preview,
                        ));
                    }
                    if node.docs.len() > visible {
                        inner = inner.child(render_library_pagination_row(
                            &node.path,
                            visible,
                            node.docs.len(),
                            LIBRARY_FOLDER_PAGE_SIZE,
                        ));
                    }
                    if node.docs.is_empty() && node.children.is_empty() {
                        inner = inner.child(
                            div()
                                .px(px(6.0))
                                .py(px(4.0))
                                .text_size(px(11.0))
                                .text_color(rgb(FAINT))
                                .child("Empty folder"),
                        );
                    }
                    d.child(inner)
                }),
        );

    // keep container strongly typed
    container = container.flex().flex_col();
    container.into_any_element()
}

fn render_library_doc_row(
    doc: &LibraryDocRow,
    id_suffix: &str,
    dupes: &HashMap<String, usize>,
    sink: &ConsoleSink,
    ui: &WorkHubUiState,
    show_category: bool,
    on_preview: Option<&FilePreviewHandler>,
) -> AnyElement {
    let dup_count = dupes.get(&doc_dup_key(doc)).copied().unwrap_or(1);
    let confirm_trash = ui
        .library_confirm_trash
        .as_deref()
        .is_some_and(|p| p == doc.path);

    let open_path = doc.path.clone();
    let title_open_path = doc.path.clone();
    let reveal_sink = sink.clone();
    let reveal_path = doc.path.clone();
    let ask_sink = sink.clone();
    let ask_path = doc.path.clone();
    let trash_arm_path = doc.path.clone();
    let trash_sink = sink.clone();
    let trash_path = doc.path.clone();

    let mut meta = format_bytes(doc.size);
    if let Some(pages) = doc.pages {
        meta = format!("{pages}p · {meta}");
    }
    if show_category {
        let cat = if doc.category.trim().is_empty() {
            "(root)"
        } else {
            doc.category.as_str()
        };
        meta = format!("{cat} · {meta}");
    }

    let mut row_actions = div().flex().items_center().gap(px(4.0));
    if let Some(cb) = on_preview {
        let cb_btn = Rc::clone(cb);
        row_actions = row_actions.child(small_chip_btn(
            format!("lib-open-{id_suffix}"),
            "Open",
            AZURE,
            true,
            move |_, window, cx| {
                cb_btn(&open_path, window, cx);
            },
        ));
    }
    row_actions = row_actions
        .child(small_chip_btn(
            format!("lib-ask-{id_suffix}"),
            "Ask",
            AZURE,
            false,
            move |_, _, _| {
                ask_sink.emit(ConsoleEvent::CreateSession {
                    prompt: format!("Summarize and analyze \"library/{ask_path}\""),
                    engine: None,
                    project: None,
                    goal_id: None,
                });
            },
        ))
        .child(small_chip_btn(
            format!("lib-rev-doc-{id_suffix}"),
            "Reveal",
            EMERALD,
            false,
            move |_, _, _| {
                reveal_sink.emit(ConsoleEvent::RevealLibraryPath {
                    path: reveal_path.clone(),
                });
            },
        ));

    if confirm_trash {
        row_actions = row_actions
            .child(small_chip_btn(
                format!("lib-tr-yes-{id_suffix}"),
                "Trash?",
                RED,
                true,
                move |_, window, _| {
                    trash_sink.emit(ConsoleEvent::TrashLibraryDoc {
                        path: trash_path.clone(),
                    });
                    update_ui(window, |s| s.library_confirm_trash = None);
                },
            ))
            .child(small_chip_btn(
                format!("lib-tr-no-{id_suffix}"),
                "Cancel",
                MUTED,
                false,
                |_, window, _| {
                    update_ui(window, |s| s.library_confirm_trash = None);
                },
            ));
    } else {
        row_actions = row_actions.child(small_chip_btn(
            format!("lib-tr-arm-{id_suffix}"),
            "Trash",
            RED,
            false,
            move |_, window, _| {
                let p = trash_arm_path.clone();
                update_ui(window, move |s| s.library_confirm_trash = Some(p));
            },
        ));
    }

    // Only render the extra preview line in FTS5 search results (where snippets explain the match);
    // folder browsing stays single-line and lightweight for fast scrolling.
    let preview = if show_category {
        doc.snippet
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| doc.summary.as_deref().filter(|s| !s.trim().is_empty()))
    } else {
        None
    };

    div()
        .w_full()
        .px(px(8.0))
        .py(px(if show_category { 7.0 } else { 5.0 }))
        .rounded(px(7.0))
        .bg(alpha(SURFACE_INPUT, 0.72))
        .border_1()
        .border_color(alpha(BORDER_HEX, 0.12))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child({
                            let mut title = div()
                                .id(SharedString::from(format!("lib-doc-name-{id_suffix}")))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(INK))
                                .truncate()
                                .child(doc.name.clone());
                            if let Some(cb) = on_preview {
                                let cb_title = Rc::clone(cb);
                                title = title
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(rgb(AZURE)))
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        cb_title(&title_open_path, window, cx);
                                    });
                            }
                            title
                        })
                        .when(dup_count > 1, |d| {
                            d.child(pill_badge(format!("×{dup_count}"), APRICOT))
                        })
                        .child(
                            div()
                                .font_family("Cascadia Mono")
                                .text_size(px(10.0))
                                .text_color(rgb(FAINT))
                                .child(meta),
                        ),
                )
                .child(row_actions),
        )
        .when_some(preview, |d, snippet| {
            d.child(
                div()
                    .text_size(px(10.5))
                    .text_color(rgb(MUTED))
                    .truncate()
                    .child(snippet.to_string()),
            )
        })
        .into_any_element()
}

// ───────────────────────────── 4. LINKS HUB ─────────────────────────────

fn render_links_hub(model: &ConsoleModel, sink: &ConsoleSink, ui: &WorkHubUiState) -> AnyElement {
    let search = ui
        .links_search_draft
        .as_deref()
        .unwrap_or(model.work.links.search.as_str());
    let show_archived = ui
        .links_show_archived_override
        .unwrap_or(model.work.links.show_archived);
    let (groups, archived_count) = group_links(model, search, show_archived);
    let services = collect_connected_services(model);
    let active_projects = &model.work.projects.projects;

    let mut body: Vec<AnyElement> = Vec::new();

    // Add Link form
    if ui.links_add_open {
        let each = ui.links_add_each;
        let path_val = ui.links_add_path.clone();
        let derived_name = if !path_val.trim().is_empty() {
            derive_link_name_from_path(&path_val)
        } else {
            String::new()
        };
        let name_val = if each {
            String::new()
        } else if ui.links_add_name.trim().is_empty() {
            derived_name.clone()
        } else {
            ui.links_add_name.clone()
        };
        let name_placeholder = if !derived_name.is_empty() {
            format!("Auto: {derived_name} (or type custom @name)")
        } else {
            "Auto-derived from path, or type alias (e.g. my-app)".to_string()
        };
        let can_add = !path_val.trim().is_empty() && (each || !name_val.trim().is_empty());
        let add_sink = sink.clone();

        body.push(
            card_box()
                .border_color(alpha(AZURE, 0.35))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(INK_BRIGHT))
                                .child("Link external repo or folder"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(small_chip_btn(
                                    "links-mode-single",
                                    "Single folder",
                                    AZURE,
                                    !each,
                                    |_, window, _| {
                                        update_ui(window, |s| s.links_add_each = false);
                                    },
                                ))
                                .child(small_chip_btn(
                                    "links-mode-each",
                                    "Each subfolder",
                                    APRICOT,
                                    each,
                                    |_, window, _| {
                                        update_ui(window, |s| s.links_add_each = true);
                                    },
                                )),
                        ),
                )
                .when(!each, |d| {
                    d.child(field_preview_row(
                        "links-add-name",
                        "@name",
                        &ui.links_add_name,
                        &name_placeholder,
                        true,
                        |val, window| {
                            let clean = val.trim().trim_start_matches('@').to_string();
                            update_ui(window, move |s| s.links_add_name = clean);
                        },
                        |window| update_ui(window, |s| s.links_add_name.clear()),
                    ))
                })
                .child(field_preview_row(
                    "links-add-path",
                    "Path",
                    &path_val,
                    if each {
                        "Type or paste parent folder, e.g. C:\\Users\\you\\source\\repos"
                    } else {
                        "Type or paste repo path, e.g. C:\\Users\\you\\source\\repos\\my-app"
                    },
                    true,
                    |val, window| {
                        update_ui(window, move |s| {
                            if s.links_add_name.trim().is_empty() {
                                s.links_add_name = derive_link_name_from_path(&val);
                            }
                            s.links_add_path = val;
                        });
                    },
                    |window| update_ui(window, |s| s.links_add_path.clear()),
                ))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.0))
                        .child(action_btn(
                            "links-add-submit",
                            if each {
                                "Link each subfolder"
                            } else {
                                "Link folder"
                            },
                            AZURE,
                            can_add,
                            move |_, window, _| {
                                if !can_add {
                                    return;
                                }
                                add_sink.emit(ConsoleEvent::AddLink {
                                    name: name_val.trim().trim_start_matches('@').to_string(),
                                    path: path_val.trim().to_string(),
                                    each,
                                });
                                update_ui(window, |s| {
                                    s.links_add_name.clear();
                                    s.links_add_path.clear();
                                    s.links_add_open = false;
                                    s.active_field = None;
                                    s.cursor.reset();
                                });
                            },
                        )),
                )
                .into_any_element(),
        );
    }

    // Search + Show archived toggle
    if !model.work.links.links.is_empty() {
        body.push(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div().flex_1().min_w(px(0.0)).child(field_preview_row(
                        "links-search",
                        "Filter",
                        search,
                        "Paste filter for @links, paths, or projects…",
                        false,
                        |val, window| {
                            update_ui(window, move |s| s.links_search_draft = Some(val));
                        },
                        |window| {
                            update_ui(window, |s| s.links_search_draft = Some(String::new()));
                        },
                    )),
                )
                .when(archived_count > 0, |d| {
                    d.child(small_chip_btn(
                        "links-toggle-arch",
                        format!("Archived ({archived_count})"),
                        SUN,
                        show_archived,
                        move |_, window, _| {
                            update_ui(window, move |s| {
                                s.links_show_archived_override = Some(!show_archived);
                            });
                        },
                    ))
                })
                .into_any_element(),
        );
    }

    // Grouped linked repos
    if model.work.links.links.is_empty() {
        body.push(empty_state_card(
            "No linked folders yet. Click + Link repo to give agents scoped access via @name.",
        ));
    } else if groups.is_empty() {
        body.push(empty_state_card("No linked folders match your filter."));
    } else {
        for group in &groups {
            let collapsed =
                ui.links_collapsed_groups.contains(&group.project) && search.trim().is_empty();
            let grp_key = group.project.clone();

            let mut grp_col = div().w_full().flex().flex_col().gap(px(6.0)).child(
                div()
                    .id(SharedString::from(format!("links-grp-{}", group.project)))
                    .px(px(4.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(alpha(0xFFFFFF, 0.05)))
                    .on_click(move |_, window, _| {
                        let k = grp_key.clone();
                        update_ui(window, move |s| {
                            if !s.links_collapsed_groups.remove(&k) {
                                s.links_collapsed_groups.insert(k);
                            }
                        });
                    })
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(10.0))
                            .text_color(rgb(MUTED))
                            .child(if collapsed { "▸" } else { "▾" }),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(MUTED))
                            .child(group.project.clone()),
                    )
                    .when(!group.category.trim().is_empty(), |d| {
                        d.child(pill_badge(group.category.clone(), APRICOT))
                    })
                    .when(group.archived, |d| d.child(pill_badge("archived", SUN)))
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(10.0))
                            .text_color(rgb(FAINT))
                            .child(format!("({})", group.links.len())),
                    ),
            );

            if !collapsed {
                for link in &group.links {
                    let current_proj = if group.project == "No project" {
                        None
                    } else {
                        Some(group.project.as_str())
                    };
                    grp_col = grp_col.child(render_link_row(
                        link,
                        current_proj,
                        active_projects,
                        sink,
                        ui,
                    ));
                }
            }
            body.push(grp_col.into_any_element());
        }
    }

    // Connected services (MCP mentions)
    let mut svc_wrap = div().flex().flex_wrap().items_center().gap(px(6.0));
    if services.is_empty() {
        svc_wrap = svc_wrap.child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(FAINT))
                .child("No connected services found (MCP servers appear shortly after startup)."),
        );
    } else {
        for sv in &services {
            let copied = ui
                .links_copied_service
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(&sv.alias));
            let mention = format!("@{} ", sv.alias);
            let alias_key = sv.alias.clone();
            svc_wrap = svc_wrap.child(small_chip_btn(
                format!("links-svc-{}", sv.alias),
                if copied {
                    format!("✓ @{} copied", sv.alias)
                } else {
                    format!("@{}", sv.alias)
                },
                if copied { EMERALD } else { AZURE },
                true,
                move |_, window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(mention.clone()));
                    let k = alias_key.clone();
                    update_ui(window, move |s| s.links_copied_service = Some(k));
                },
            ));
        }
    }

    body.push(
        card_box()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(INK_BRIGHT))
                            .child("Connected services"),
                    )
                    .child(pill_badge(format!("{} services", services.len()), AZURE)),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(MUTED))
                    .child("Mention @service in a prompt to grant scoped MCP access. Click any pill to copy its mention."),
            )
            .child(svc_wrap)
            .into_any_element(),
    );

    let header_actions = vec![action_btn(
        "links-add-toggle",
        if ui.links_add_open {
            "Cancel"
        } else {
            "+ Link repo"
        },
        AZURE,
        true,
        |_, window, _| {
            update_ui(window, |s| {
                s.links_add_open = !s.links_add_open;
                if s.links_add_open {
                    s.active_field = Some("links-add-path".to_string());
                    s.cursor.reset();
                } else if s
                    .active_field
                    .as_deref()
                    .is_some_and(|f| f == "links-add-path" || f == "links-add-name")
                {
                    s.active_field = None;
                    s.cursor.reset();
                }
            });
        },
    )];

    hub_shell(
        ConsoleTab::Links,
        "External repositories and folders granted on demand via @name, with automatic codemaps.",
        format!("{} links", model.work.links.links.len()),
        header_actions,
        body,
        sink,
    )
}

fn render_link_row(
    link: &LinkRow,
    current_proj: Option<&str>,
    active_projects: &[String],
    sink: &ConsoleSink,
    ui: &WorkHubUiState,
) -> AnyElement {
    let confirm_unlink = ui
        .links_confirm_unlink
        .as_deref()
        .is_some_and(|n| n.eq_ignore_ascii_case(&link.name));
    let next_proj = next_project_tag(current_proj, active_projects);

    let map_sink = sink.clone();
    let map_name = link.name.clone();
    let idx_sink = sink.clone();
    let idx_name = link.name.clone();
    let arch_sink = sink.clone();
    let arch_name = link.name.clone();
    let tag_sink = sink.clone();
    let tag_name = link.name.clone();
    let unlink_arm = link.name.clone();
    let unlink_sink = sink.clone();
    let unlink_name = link.name.clone();

    let mut actions = div().flex().flex_wrap().items_center().gap(px(4.0));

    if !active_projects.is_empty() || current_proj.is_some() {
        actions = actions.child(small_chip_btn(
            format!("link-ptag-{}", link.name),
            current_proj
                .map(|p| format!("p:{p}"))
                .unwrap_or_else(|| "+ project".to_string()),
            AZURE,
            current_proj.is_some(),
            move |_, _, _| {
                tag_sink.emit(ConsoleEvent::TagProjectItem {
                    kind: "link".to_string(),
                    item_ref: tag_name.clone(),
                    project: next_proj.clone(),
                });
            },
        ));
    }

    actions = actions
        .child(small_chip_btn(
            format!("link-map-{}", link.name),
            if link.mapped { "Remap" } else { "Map" },
            AZURE,
            link.mapped,
            move |_, _, _| {
                map_sink.emit(ConsoleEvent::BuildCodeMap {
                    link_name: map_name.clone(),
                });
            },
        ))
        .child(small_chip_btn(
            format!("link-idx-{}", link.name),
            "Index",
            APRICOT,
            false,
            move |_, _, _| {
                idx_sink.emit(ConsoleEvent::CreateSession {
                    prompt: link_index_prompt(&idx_name),
                    engine: None,
                    project: None,
                    goal_id: None,
                });
            },
        ));

    if link.mapped && !link.architecture {
        actions = actions.child(small_chip_btn(
            format!("link-arch-{}", link.name),
            "Architecture",
            SUN,
            false,
            move |_, _, _| {
                arch_sink.emit(ConsoleEvent::CreateSession {
                    prompt: link_architecture_prompt(&arch_name),
                    engine: None,
                    project: None,
                    goal_id: None,
                });
            },
        ));
    }

    if confirm_unlink {
        actions = actions
            .child(small_chip_btn(
                format!("link-un-yes-{}", link.name),
                "Unlink?",
                RED,
                true,
                move |_, window, _| {
                    unlink_sink.emit(ConsoleEvent::RemoveLink {
                        name: unlink_name.clone(),
                    });
                    update_ui(window, |s| s.links_confirm_unlink = None);
                },
            ))
            .child(small_chip_btn(
                format!("link-un-no-{}", link.name),
                "Cancel",
                MUTED,
                false,
                |_, window, _| {
                    update_ui(window, |s| s.links_confirm_unlink = None);
                },
            ));
    } else {
        actions = actions.child(small_chip_btn(
            format!("link-un-arm-{}", link.name),
            "Unlink",
            RED,
            false,
            move |_, window, _| {
                let n = unlink_arm.clone();
                update_ui(window, move |s| s.links_confirm_unlink = Some(n));
            },
        ));
    }

    let copy_mention = format!("@{} ", link.name);

    div()
        .w_full()
        .p(px(11.0))
        .rounded(px(11.0))
        .bg(rgb(SURFACE_CARD))
        .border_1()
        .border_color(alpha(BORDER_HEX, 0.16))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("link-copy-{}", link.name)))
                                .font_family("Cascadia Mono")
                                .text_size(px(12.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(AZURE))
                                .cursor_pointer()
                                .hover(|s| s.text_color(rgb(INK_BRIGHT)))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_mention.clone(),
                                    ));
                                })
                                .child(format!("@{}", link.name)),
                        )
                        .when(link.mapped, |d| d.child(pill_badge("CODEMAP", EMERALD)))
                        .when(link.architecture, |d| d.child(pill_badge("ARCH", VIOLET))),
                )
                .child(actions),
        )
        .child(
            div()
                .font_family("Cascadia Mono")
                .text_size(px(10.5))
                .text_color(rgb(FAINT))
                .truncate()
                .child(link.path.clone()),
        )
        .into_any_element()
}

// ───────────────────────────── 5. LAUNCHPAD HUB ─────────────────────────────

fn render_launchpad_hub(
    model: &ConsoleModel,
    sink: &ConsoleSink,
    ui: &WorkHubUiState,
) -> AnyElement {
    let search = ui
        .launchpad_search_draft
        .as_deref()
        .unwrap_or(model.work.launchpad.search.as_str());
    let shortcuts = filter_shortcuts(&model.work.launchpad, Some(search));

    let mut body: Vec<AnyElement> = Vec::new();

    // Filter bar when shortcuts exist
    if !model.work.launchpad.shortcuts.is_empty() {
        body.push(field_preview_row(
            "lp-search",
            "Filter",
            search,
            "Paste filter for shortcuts…",
            false,
            |val, window| update_ui(window, move |s| s.launchpad_search_draft = Some(val)),
            |window| update_ui(window, |s| s.launchpad_search_draft = Some(String::new())),
        ));
    }

    // Inline fill-{blanks} form if a template shortcut is active
    if let Some(fill_id) = ui.launchpad_filling_id {
        if let Some(sc) = model
            .work
            .launchpad
            .shortcuts
            .iter()
            .find(|s| s.id == fill_id)
        {
            let blanks = extract_blanks(&sc.value);
            let launch_sink = sink.clone();
            let values_snapshot = ui.launchpad_filling_values.clone();
            let preview = fill_template(&sc.value, &values_snapshot);
            let sc_id = sc.id;

            let mut fill_card = card_box()
                .border_color(alpha(APRICOT, 0.45))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(INK_BRIGHT))
                                .child(format!("Fill blanks · {}", sc.label)),
                        )
                        .child(small_chip_btn(
                            "lp-fill-cancel",
                            "Cancel",
                            MUTED,
                            false,
                            |_, window, _| {
                                update_ui(window, |s| {
                                    s.launchpad_filling_id = None;
                                    s.launchpad_filling_values.clear();
                                });
                            },
                        )),
                );

            for b in &blanks {
                let cur = ui
                    .launchpad_filling_values
                    .get(b)
                    .cloned()
                    .unwrap_or_default();
                let key_paste = b.clone();
                let key_clear = b.clone();
                fill_card = fill_card.child(field_preview_row(
                    &format!("lp-blank-{b}"),
                    b,
                    &cur,
                    &format!("Paste value for {{{b}}}"),
                    false,
                    move |val, window| {
                        let k = key_paste.clone();
                        update_ui(window, move |s| {
                            s.launchpad_filling_values.insert(k, val);
                        });
                    },
                    move |window| {
                        let k = key_clear.clone();
                        update_ui(window, move |s| {
                            s.launchpad_filling_values.remove(&k);
                        });
                    },
                ));
            }

            fill_card = fill_card
                .child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(10.0))
                        .text_color(rgb(FAINT))
                        .truncate()
                        .child(format!("Preview: {preview}")),
                )
                .child(
                    div().flex().justify_end().child(action_btn(
                        "lp-fill-go",
                        "Launch →",
                        SUN,
                        true,
                        move |_, window, _| {
                            launch_sink.emit(ConsoleEvent::RunShortcut {
                                shortcut_id: sc_id,
                                values: values_snapshot.clone(),
                            });
                            update_ui(window, |s| {
                                s.launchpad_filling_id = None;
                                s.launchpad_filling_values.clear();
                            });
                        },
                    )),
                );

            body.push(fill_card.into_any_element());
        }
    }

    // Shortcut cards
    if shortcuts.is_empty() {
        let msg = if model.work.launchpad.shortcuts.is_empty() {
            "No shortcuts yet. Add the URLs and agent prompts you launch every day."
        } else {
            "No shortcuts match your filter."
        };
        body.push(empty_state_card(msg));
    } else {
        let mut list = div().w_full().flex().flex_col().gap(px(8.0));
        for sc in shortcuts {
            list = list.child(render_shortcut_card(sc, sink));
        }
        body.push(list.into_any_element());
    }

    // New shortcut creation form
    if ui.launchpad_add_open {
        let kind = ui.launchpad_new_kind;
        let label_val = ui.launchpad_new_label.clone();
        let value_val = ui.launchpad_new_value.clone();
        let can_add = !label_val.trim().is_empty() && !value_val.trim().is_empty();
        let add_sink = sink.clone();

        body.push(
            card_box()
                .border_color(alpha(AZURE, 0.35))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(INK_BRIGHT))
                                .child("New shortcut"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(small_chip_btn(
                                    "lp-kind-url",
                                    "Open a link",
                                    AZURE,
                                    kind == ShortcutKind::Url,
                                    |_, window, _| {
                                        update_ui(window, |s| {
                                            s.launchpad_new_kind = ShortcutKind::Url;
                                        });
                                    },
                                ))
                                .child(small_chip_btn(
                                    "lp-kind-prompt",
                                    "Ask an agent",
                                    APRICOT,
                                    kind == ShortcutKind::Prompt,
                                    |_, window, _| {
                                        update_ui(window, |s| {
                                            s.launchpad_new_kind = ShortcutKind::Prompt;
                                        });
                                    },
                                )),
                        ),
                )
                .child(field_preview_row(
                    "lp-new-label",
                    "Label",
                    &label_val,
                    "Paste label, e.g. Airbnb search",
                    false,
                    |val, window| update_ui(window, move |s| s.launchpad_new_label = val),
                    |window| update_ui(window, |s| s.launchpad_new_label.clear()),
                ))
                .child(field_preview_row(
                    "lp-new-val",
                    if kind == ShortcutKind::Url {
                        "URL"
                    } else {
                        "Prompt"
                    },
                    &value_val,
                    if kind == ShortcutKind::Url {
                        "Paste URL (use {blanks}, e.g. https://…/{city})"
                    } else {
                        "Paste agent prompt (use {blanks} for variables)"
                    },
                    true,
                    |val, window| update_ui(window, move |s| s.launchpad_new_value = val),
                    |window| update_ui(window, |s| s.launchpad_new_value.clear()),
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(rgb(FAINT))
                                .child("Use {blanks} for parts filled each launch. Links support https, music://, mailto."),
                        )
                        .child(action_btn(
                            "lp-new-submit",
                            "Add shortcut",
                            AZURE,
                            can_add,
                            move |_, window, _| {
                                if !can_add {
                                    return;
                                }
                                add_sink.emit(ConsoleEvent::CreateShortcut {
                                    label: label_val.trim().to_string(),
                                    kind,
                                    value: value_val.trim().to_string(),
                                });
                                update_ui(window, |s| {
                                    s.launchpad_new_label.clear();
                                    s.launchpad_new_value.clear();
                                    s.launchpad_add_open = false;
                                });
                            },
                        )),
                )
                .into_any_element(),
        );
    }

    let header_actions = vec![action_btn(
        "lp-add-toggle",
        if ui.launchpad_add_open {
            "Cancel"
        } else {
            "+ New shortcut"
        },
        AZURE,
        true,
        |_, window, _| {
            update_ui(window, |s| s.launchpad_add_open = !s.launchpad_add_open);
        },
    )];

    hub_shell(
        ConsoleTab::Launchpad,
        "One-click URL launchers and agent prompt routines with {blank} template variables.",
        format!("{} shortcuts", model.work.launchpad.shortcuts.len()),
        header_actions,
        body,
        sink,
    )
}

fn render_shortcut_card(sc: &ShortcutRow, sink: &ConsoleSink) -> AnyElement {
    let accent = match sc.kind {
        ShortcutKind::Url => AZURE,
        ShortcutKind::Prompt => APRICOT,
    };
    let kind_label = match sc.kind {
        ShortcutKind::Url => "link",
        ShortcutKind::Prompt => "agent",
    };
    let blanks = extract_blanks(&sc.value);
    let has_blanks = !blanks.is_empty();
    let sc_id = sc.id;
    let run_sink = sink.clone();
    let del_sink = sink.clone();

    div()
        .w_full()
        .p(px(11.0))
        .rounded(px(11.0))
        .bg(rgb(SURFACE_CARD))
        .border_1()
        .border_color(alpha(accent, 0.28))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .id(SharedString::from(format!("lp-run-{sc_id}")))
                .flex_1()
                .min_w(px(0.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(alpha(accent, 0.07)))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .on_click(move |_, window, _| {
                    if has_blanks {
                        update_ui(window, move |s| {
                            s.launchpad_filling_id = Some(sc_id);
                            s.launchpad_filling_values.clear();
                        });
                    } else {
                        run_sink.emit(ConsoleEvent::RunShortcut {
                            shortcut_id: sc_id,
                            values: HashMap::new(),
                        });
                    }
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(pill_badge(kind_label, accent))
                        .when(has_blanks, |d| {
                            d.child(
                                div()
                                    .font_family("Cascadia Mono")
                                    .text_size(px(10.0))
                                    .text_color(rgb(SUN))
                                    .truncate()
                                    .child(format!("blanks: {}", blanks.join(", "))),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(INK_BRIGHT))
                        .truncate()
                        .child(sc.label.clone()),
                )
                .child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(10.5))
                        .text_color(rgb(FAINT))
                        .truncate()
                        .child(sc.value.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(small_chip_btn(
                    format!("lp-launch-btn-{sc_id}"),
                    if has_blanks { "Fill…" } else { "Run ↗" },
                    accent,
                    true,
                    {
                        let s2 = sink.clone();
                        move |_, window, _| {
                            if has_blanks {
                                update_ui(window, move |st| {
                                    st.launchpad_filling_id = Some(sc_id);
                                    st.launchpad_filling_values.clear();
                                });
                            } else {
                                s2.emit(ConsoleEvent::RunShortcut {
                                    shortcut_id: sc_id,
                                    values: HashMap::new(),
                                });
                            }
                        }
                    },
                ))
                .child(small_chip_btn(
                    format!("lp-del-{sc_id}"),
                    "✕",
                    RED,
                    false,
                    move |_, _, _| {
                        del_sink.emit(ConsoleEvent::DeleteShortcut { shortcut_id: sc_id });
                    },
                )),
        )
        .into_any_element()
}

// ───────────────────────────── 6. LEARN HUB ─────────────────────────────

fn render_learn_hub(model: &ConsoleModel, sink: &ConsoleSink, ui: &WorkHubUiState) -> AnyElement {
    let learn = &model.work.learn;
    let stats = summarize_learn(learn);

    let mut body: Vec<AnyElement> = Vec::new();

    // Summary stats bar
    if !learn.subjects.is_empty() {
        body.push(
            div()
                .w_full()
                .p(px(11.0))
                .rounded(px(11.0))
                .bg(rgb(SURFACE_CARD))
                .border_1()
                .border_color(alpha(BORDER_HEX, 0.16))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(pill_badge(format!("{} cards", stats.total_cards), AZURE))
                        .child(pill_badge(
                            format!("{} learned", stats.total_learned),
                            EMERALD,
                        ))
                        .child(pill_badge(format!("{} due", stats.total_due), SUN))
                        .when(stats.total_pending > 0, |d| {
                            d.child(pill_badge(
                                format!("{} pending ingest", stats.total_pending),
                                APRICOT,
                            ))
                        }),
                )
                .when(stats.total_ready > 0, |d| {
                    let study_all_sink = sink.clone();
                    d.child(action_btn(
                        "learn-study-all",
                        format!("Study all ({})", stats.total_ready),
                        SUN,
                        true,
                        move |_, _, _| {
                            study_all_sink.emit(ConsoleEvent::StartStudy { subject: None });
                        },
                    ))
                })
                .into_any_element(),
        );
    }

    // Inline "Teach me…" agent study-material generator
    if ui.learn_teach_open {
        let topic = ui.learn_teach_topic.clone();
        let can_go = !topic.trim().is_empty();
        let teach_sink = sink.clone();
        body.push(
            card_box()
                .border_color(alpha(SUN, 0.38))
                .child(field_preview_row(
                    "learn-teach",
                    "Teach me",
                    &topic,
                    "Paste topic, e.g. Italian A1 greetings, git rebase",
                    false,
                    |val, window| update_ui(window, move |s| s.learn_teach_topic = val),
                    |window| update_ui(window, |s| s.learn_teach_topic.clear()),
                ))
                .child(
                    div().flex().justify_end().child(action_btn(
                        "learn-teach-go",
                        "Create study material",
                        SUN,
                        can_go,
                        move |_, window, _| {
                            if !can_go {
                                return;
                            }
                            teach_sink.emit(ConsoleEvent::CreateSession {
                                prompt: learn_teach_prompt(&topic),
                                engine: None,
                                project: None,
                                goal_id: None,
                            });
                            update_ui(window, |s| {
                                s.learn_teach_topic.clear();
                                s.learn_teach_open = false;
                            });
                        },
                    )),
                )
                .into_any_element(),
        );
    }

    // Inline "New subject" form
    if ui.learn_new_subject_open {
        let name = ui.learn_new_subject_name.clone();
        let can_add = !name.trim().is_empty();
        let add_sink = sink.clone();
        body.push(
            card_box()
                .border_color(alpha(AZURE, 0.38))
                .child(field_preview_row(
                    "learn-subj",
                    "Subject",
                    &name,
                    "Paste subject name, e.g. Spanish B1",
                    false,
                    |val, window| update_ui(window, move |s| s.learn_new_subject_name = val),
                    |window| update_ui(window, |s| s.learn_new_subject_name.clear()),
                ))
                .child(
                    div().flex().justify_end().child(action_btn(
                        "learn-subj-add",
                        "Add subject",
                        AZURE,
                        can_add,
                        move |_, window, _| {
                            if !can_add {
                                return;
                            }
                            add_sink.emit(ConsoleEvent::CreateLearnSubject {
                                name: name.trim().to_string(),
                            });
                            update_ui(window, |s| {
                                s.learn_new_subject_name.clear();
                                s.learn_new_subject_open = false;
                            });
                        },
                    )),
                )
                .into_any_element(),
        );
    }

    // Problems warning banner
    for (idx, prob) in learn.problems.iter().enumerate() {
        body.push(
            div()
                .id(SharedString::from(format!("learn-prob-{idx}")))
                .w_full()
                .px(px(11.0))
                .py(px(7.0))
                .rounded(px(9.0))
                .bg(alpha(RED, 0.12))
                .border_1()
                .border_color(alpha(RED, 0.35))
                .text_size(px(11.0))
                .text_color(rgb(RED))
                .child(format!("⚠ {prob}"))
                .into_any_element(),
        );
    }

    // Subject cards
    if learn.subjects.is_empty() {
        body.push(empty_state_card(
            "No study subjects yet. Click + New subject or Teach me… to build spaced-repetition cards.",
        ));
    } else {
        for subject in &learn.subjects {
            body.push(render_learn_subject_card(subject, sink, ui));
        }
    }

    let reveal_learn_sink = sink.clone();
    let header_actions = vec![
        action_btn(
            "learn-teach-toggle",
            if ui.learn_teach_open {
                "Cancel teach"
            } else {
                "✦ Teach me…"
            },
            SUN,
            false,
            |_, window, _| {
                update_ui(window, |s| s.learn_teach_open = !s.learn_teach_open);
            },
        ),
        action_btn(
            "learn-new-toggle",
            if ui.learn_new_subject_open {
                "Cancel"
            } else {
                "+ New subject"
            },
            AZURE,
            true,
            |_, window, _| {
                update_ui(window, |s| {
                    s.learn_new_subject_open = !s.learn_new_subject_open;
                });
            },
        ),
        action_btn(
            "learn-reveal-root",
            "Reveal",
            EMERALD,
            false,
            move |_, _, _| {
                reveal_learn_sink.emit(ConsoleEvent::RevealLibraryPath {
                    path: "Learn".to_string(),
                });
            },
        ),
    ];

    hub_shell(
        ConsoleTab::Learn,
        "Spaced-repetition study subjects in library/Learn/. Add notes, ingest sources, and study during pauses.",
        format!("{} subjects · {} ready", stats.total_subjects, stats.total_ready),
        header_actions,
        body,
        sink,
    )
}

fn render_learn_subject_card(
    s: &LearnSubjectRow,
    sink: &ConsoleSink,
    ui: &WorkHubUiState,
) -> AnyElement {
    let note_open = ui
        .learn_note_subject
        .as_deref()
        .is_some_and(|n| n.eq_ignore_ascii_case(&s.name));
    let mastered_ratio = if s.cards == 0 {
        0.0
    } else {
        (s.learned as f32 / s.cards as f32).clamp(0.0, 1.0)
    };

    let study_sink = sink.clone();
    let study_name = s.name.clone();
    let ready = s.ready;
    let reveal_sink = sink.clone();
    let reveal_path = learn_reveal_path(&s.name);
    let note_toggle_name = s.name.clone();
    let ingest_sink = sink.clone();
    let ingest_prompt = learn_ingest_prompt(&s.name, &s.pending);

    let mut card = card_box()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .min_w(px(0.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(INK_BRIGHT))
                                .child(s.name.clone()),
                        )
                        .child(
                            div()
                                .font_family("Cascadia Mono")
                                .text_size(px(10.5))
                                .text_color(rgb(MUTED))
                                .child(format!(
                                    "{} cards · {} learned · {} due · {} unseen ({}/{} new today)",
                                    s.cards,
                                    s.learned,
                                    s.due,
                                    s.new_cards,
                                    s.new_today,
                                    s.new_per_day
                                )),
                        ),
                )
                .child(action_btn(
                    format!("learn-study-{}", s.name),
                    if ready > 0 {
                        format!("Study {ready}")
                    } else {
                        "Up to date".to_string()
                    },
                    if ready > 0 { SUN } else { MUTED },
                    ready > 0,
                    move |_, _, _| {
                        if ready > 0 {
                            study_sink.emit(ConsoleEvent::StartStudy {
                                subject: Some(study_name.clone()),
                            });
                        }
                    },
                )),
        )
        // Mastery progress bar
        .child(
            div()
                .w_full()
                .h(px(4.0))
                .rounded(px(999.0))
                .bg(alpha(BORDER_HEX, 0.14))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(mastered_ratio))
                        .bg(rgb(EMERALD)),
                ),
        )
        // Action row: Paste notes, Reveal, Pending Ingest
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(small_chip_btn(
                            format!("learn-note-btn-{}", s.name),
                            if note_open {
                                "Close notes"
                            } else {
                                "Paste notes"
                            },
                            AZURE,
                            note_open,
                            move |_, window, _| {
                                let name = note_toggle_name.clone();
                                update_ui(window, move |st| {
                                    if st.learn_note_subject.as_deref() == Some(name.as_str()) {
                                        st.learn_note_subject = None;
                                    } else {
                                        st.learn_note_subject = Some(name);
                                    }
                                });
                            },
                        ))
                        .child(small_chip_btn(
                            format!("learn-rev-{}", s.name),
                            "Reveal folder",
                            EMERALD,
                            false,
                            move |_, _, _| {
                                reveal_sink.emit(ConsoleEvent::RevealLibraryPath {
                                    path: reveal_path.clone(),
                                });
                            },
                        )),
                )
                .when(!s.pending.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(pill_badge(
                                format!("{} not ingested", s.pending.len()),
                                APRICOT,
                            ))
                            .child(small_chip_btn(
                                format!("learn-ingest-{}", s.name),
                                "Ingest ✦",
                                APRICOT,
                                true,
                                move |_, _, _| {
                                    ingest_sink.emit(ConsoleEvent::CreateSession {
                                        prompt: ingest_prompt.clone(),
                                        engine: None,
                                        project: None,
                                        goal_id: None,
                                    });
                                },
                            )),
                    )
                }),
        );

    // Inline Paste Notes form
    if note_open {
        let title_val = ui.learn_note_title.clone();
        let text_val = ui.learn_note_text.clone();
        let can_save = !text_val.trim().is_empty();
        let save_sink = sink.clone();
        let subj_name = s.name.clone();

        card = card.child(
            div()
                .p(px(9.0))
                .rounded(px(9.0))
                .bg(alpha(SURFACE_INPUT, 0.9))
                .border_1()
                .border_color(alpha(AZURE, 0.28))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(field_preview_row(
                    &format!("learn-nt-title-{}", s.name),
                    "Title",
                    &title_val,
                    "Paste unit title, e.g. Past tense",
                    false,
                    |val, window| update_ui(window, move |st| st.learn_note_title = val),
                    |window| update_ui(window, |st| st.learn_note_title.clear()),
                ))
                .child(field_preview_row(
                    &format!("learn-nt-body-{}", s.name),
                    "Notes",
                    &text_val,
                    "Paste study material from clipboard…",
                    false,
                    |val, window| update_ui(window, move |st| st.learn_note_text = val),
                    |window| update_ui(window, |st| st.learn_note_text.clear()),
                ))
                .child(
                    div().flex().justify_end().child(action_btn(
                        format!("learn-nt-save-{}", s.name),
                        "Add as a unit",
                        SUN,
                        can_save,
                        move |_, window, _| {
                            if let Some(ev) = learn_note_event(&subj_name, &title_val, &text_val) {
                                save_sink.emit(ev);
                                update_ui(window, |st| {
                                    st.learn_note_title.clear();
                                    st.learn_note_text.clear();
                                    st.learn_note_subject = None;
                                });
                            }
                        },
                    )),
                ),
        );
    }

    card.into_any_element()
}

// ───────────────────────────── 7-9. JOBS / ROUTINES / MEMORIES ─────────────────────────────

fn render_jobs_hub(model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    let jobs = &model.work.jobs.jobs;
    let mut body: Vec<AnyElement> = Vec::new();
    if jobs.is_empty() {
        body.push(empty_state_card(
            "No background jobs scheduled yet. Ask Relie to schedule a recurring plugin tool or agent job.",
        ));
    } else {
        for job in jobs {
            body.push(render_job_row(job, sink));
        }
    }

    hub_shell(
        ConsoleTab::Jobs,
        "Recurring script runs and agent schedules filed under projects.",
        format!("{} jobs", jobs.len()),
        Vec::new(),
        body,
        sink,
    )
}

fn render_job_row(job: &JobRow, sink: &ConsoleSink) -> AnyElement {
    let run_sink = sink.clone();
    let toggle_sink = sink.clone();
    let approve_sink = sink.clone();
    let del_sink = sink.clone();
    let jid = job.id;
    let next_enabled = !job.enabled;
    let kind_label = match job.kind {
        JobKind::Tool => "tool",
        JobKind::Agent => "agent",
    };
    let status_color = match job.last_status.as_deref() {
        Some("ok") => EMERALD,
        Some("error") => RED,
        Some("running") => AZURE,
        _ => MUTED,
    };

    card_box()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(INK_BRIGHT))
                                .child(job.name.clone()),
                        )
                        .child(pill_badge(kind_label, AZURE))
                        .child(pill_badge(format!("every {}m", job.every_min), MUTED))
                        .when_some(job.project.as_ref(), |d, p| d.child(pill_badge(p.clone(), VIOLET)))
                        .when(!job.approved, |d| d.child(pill_badge("NEEDS APPROVAL", SUN))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .when(!job.approved, |d| {
                            d.child(small_chip_btn(
                                format!("job-app-{jid}"),
                                "Approve",
                                SUN,
                                true,
                                move |_, _, _| {
                                    approve_sink.emit(ConsoleEvent::ApproveJob { job_id: jid });
                                },
                            ))
                        })
                        .child(small_chip_btn(
                            format!("job-run-{jid}"),
                            "Run now",
                            EMERALD,
                            false,
                            move |_, _, _| {
                                run_sink.emit(ConsoleEvent::RunJob { job_id: jid });
                            },
                        ))
                        .child(small_chip_btn(
                            format!("job-tog-{jid}"),
                            if job.enabled { "Pause" } else { "Enable" },
                            AZURE,
                            job.enabled,
                            move |_, _, _| {
                                toggle_sink.emit(ConsoleEvent::ToggleJob {
                                    job_id: jid,
                                    enabled: next_enabled,
                                });
                            },
                        ))
                        .child(small_chip_btn(
                            format!("job-del-{jid}"),
                            "Delete",
                            RED,
                            false,
                            move |_, _, _| {
                                del_sink.emit(ConsoleEvent::DeleteJob { job_id: jid });
                            },
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .font_family("Cascadia Mono")
                .text_size(px(10.5))
                .text_color(rgb(status_color))
                .child(format!(
                    "Status: {} · Last run: {}",
                    job.last_status.as_deref().unwrap_or("never"),
                    job.last_run_at.as_deref().unwrap_or("—")
                )),
        )
        .when_some(
            job.last_output.as_ref().filter(|o| !o.trim().is_empty()),
            |d, out| {
                d.child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(10.0))
                        .text_color(rgb(FAINT))
                        .truncate()
                        .child(out.clone()),
                )
            },
        )
        .into_any_element()
}

fn render_routines_hub(
    model: &ConsoleModel,
    sink: &ConsoleSink,
    ui: &WorkHubUiState,
) -> AnyElement {
    let routines = &model.work.routines.routines;
    let mut body: Vec<AnyElement> = Vec::new();
    if routines.is_empty() {
        body.push(empty_state_card(
            "No saved voice routines yet. Say \"save routine <name>\" in Talk mode to record a deterministic macro.",
        ));
    } else {
        for r in routines {
            body.push(render_routine_row(
                r,
                model.work.routines.running_name.as_deref() == Some(r.name.as_str()),
                ui.routines_expanded.contains(&r.name),
                sink,
            ));
        }
    }

    hub_shell(
        ConsoleTab::Routines,
        "Deterministic tool macros replayed with zero LLM cost.",
        format!("{} routines", routines.len()),
        Vec::new(),
        body,
        sink,
    )
}

fn render_routine_row(
    routine: &RoutineRow,
    running: bool,
    expanded: bool,
    sink: &ConsoleSink,
) -> AnyElement {
    let run_sink = sink.clone();
    let run_name = routine.name.clone();
    let del_sink = sink.clone();
    let del_name = routine.name.clone();
    let exp_name = routine.name.clone();

    let mut card = card_box().child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .id(SharedString::from(format!("rout-exp-{}", routine.name)))
                    .px(px(4.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(alpha(AZURE, 0.08)))
                    .on_click(move |_, window, _| {
                        let n = exp_name.clone();
                        update_ui(window, move |s| {
                            if !s.routines_expanded.remove(&n) {
                                s.routines_expanded.insert(n);
                            }
                        });
                    })
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(10.5))
                            .text_color(rgb(AZURE))
                            .child(if expanded { "▾" } else { "▸" }),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(INK_BRIGHT))
                            .child(routine.name.clone()),
                    )
                    .child(pill_badge(format!("{} steps", routine.steps.len()), MUTED))
                    .child(pill_badge(format!("{} runs", routine.run_count), SUN)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(small_chip_btn(
                        format!("rout-run-{}", routine.name),
                        if running { "Running…" } else { "▶ Run" },
                        EMERALD,
                        true,
                        move |_, _, _| {
                            run_sink.emit(ConsoleEvent::RunRoutine {
                                name: run_name.clone(),
                            });
                        },
                    ))
                    .child(small_chip_btn(
                        format!("rout-del-{}", routine.name),
                        "Delete",
                        RED,
                        false,
                        move |_, _, _| {
                            del_sink.emit(ConsoleEvent::DeleteRoutine {
                                name: del_name.clone(),
                            });
                        },
                    )),
            ),
    );

    if expanded {
        let mut steps_col = div()
            .pl(px(12.0))
            .flex()
            .flex_col()
            .gap(px(4.0));
        for (i, step) in routine.steps.iter().enumerate() {
            steps_col = steps_col.child(
                div()
                    .font_family("Cascadia Mono")
                    .text_size(px(10.5))
                    .text_color(rgb(MUTED))
                    .truncate()
                    .child(format!("#{} {} {}", i + 1, step.tool, step.args_json)),
            );
        }
        card = card.child(steps_col);
    }

    card.into_any_element()
}

fn render_memories_hub(
    model: &ConsoleModel,
    sink: &ConsoleSink,
    ui: &WorkHubUiState,
) -> AnyElement {
    let mems: &MemoriesHubState = &model.work.memories;
    let prompt_chars = estimate_memory_prompt_chars(&mems.memories);
    let budget_ratio = (prompt_chars as f32 / MEMORIES_MAX_CHARS as f32).clamp(0.0, 1.0);
    let budget_color = if prompt_chars > MEMORIES_MAX_CHARS {
        RED
    } else if prompt_chars >= (MEMORIES_MAX_CHARS * 85) / 100 {
        SUN
    } else {
        AZURE
    };

    let search = ui
        .memories_search_draft
        .as_deref()
        .unwrap_or(mems.search.as_str());
    let visible: Vec<&MemoryRow> = mems
        .memories
        .iter()
        .filter(|m| {
            let scope_ok = match ui.memories_scope_filter.as_deref() {
                None | Some("all") => true,
                Some("global") => m.project.is_none(),
                Some(p) => m
                    .project
                    .as_deref()
                    .is_some_and(|mp| mp.eq_ignore_ascii_case(p)),
            };
            let kind_ok = match ui.memories_kind_filter.as_deref() {
                None | Some("all") => true,
                Some(k) => m.kind.eq_ignore_ascii_case(k),
            };
            let q_ok = search.trim().is_empty()
                || contains_ci(&m.key, search)
                || contains_ci(&m.content, search)
                || contains_ci(&m.kind, search)
                || m.project.as_deref().is_some_and(|p| contains_ci(p, search));
            scope_ok && kind_ok && q_ok
        })
        .collect();

    let mut body: Vec<AnyElement> = Vec::new();

    // Prompt injection budget card
    body.push(
        card_box()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(MUTED))
                            .child("Prompt injection budget"),
                    )
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(budget_color))
                            .child(format!("{prompt_chars} / {MEMORIES_MAX_CHARS}")),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(5.0))
                    .rounded(px(999.0))
                    .bg(alpha(BORDER_HEX, 0.14))
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(relative(budget_ratio))
                            .bg(rgb(budget_color)),
                    ),
            )
            .into_any_element(),
    );

    // Inline + Remember form
    if ui.memories_add_open {
        let key_v = ui.memories_new_key.clone();
        let kind_v = if ui.memories_new_kind.is_empty() {
            "preference".to_string()
        } else {
            ui.memories_new_kind.clone()
        };
        let proj_v = ui.memories_new_project.clone();
        let content_v = ui.memories_new_content.clone();
        let can_save = !key_v.trim().is_empty() && !content_v.trim().is_empty();
        let save_sink = sink.clone();

        body.push(
            card_box()
                .border_color(alpha(AZURE, 0.35))
                .child(field_preview_row(
                    "mem-new-key",
                    "Key",
                    &key_v,
                    "Paste key, e.g. pkg-manager",
                    true,
                    |val, window| update_ui(window, move |s| s.memories_new_key = val),
                    |window| update_ui(window, |s| s.memories_new_key.clear()),
                ))
                .child(field_preview_row(
                    "mem-new-content",
                    "Fact",
                    &content_v,
                    "Paste crisp memory sentence…",
                    false,
                    |val, window| update_ui(window, move |s| s.memories_new_content = val),
                    |window| update_ui(window, |s| s.memories_new_content.clear()),
                ))
                .child(field_preview_row(
                    "mem-new-proj",
                    "Project",
                    &proj_v,
                    "Optional project scope (empty = Global)",
                    false,
                    |val, window| update_ui(window, move |s| s.memories_new_project = val),
                    |window| update_ui(window, |s| s.memories_new_project.clear()),
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .children(["preference", "fact", "gotcha", "user"].into_iter().map(
                                    |k| {
                                        let ks = k.to_string();
                                        small_chip_btn(
                                            format!("mem-nk-{k}"),
                                            k,
                                            AZURE,
                                            kind_v.eq_ignore_ascii_case(k),
                                            move |_, window, _| {
                                                let ks = ks.clone();
                                                update_ui(window, move |s| s.memories_new_kind = ks);
                                            },
                                        )
                                    },
                                )),
                        )
                        .child(action_btn(
                            "mem-new-save",
                            "Save memory",
                            SUN,
                            can_save,
                            move |_, window, _| {
                                if !can_save {
                                    return;
                                }
                                save_sink.emit(ConsoleEvent::SaveMemory {
                                    key: key_v.trim().to_string(),
                                    content: content_v.trim().to_string(),
                                    kind: kind_v.clone(),
                                    project: (!proj_v.trim().is_empty())
                                        .then(|| proj_v.trim().to_string()),
                                });
                                update_ui(window, |s| {
                                    s.memories_new_key.clear();
                                    s.memories_new_content.clear();
                                    s.memories_new_project.clear();
                                    s.memories_add_open = false;
                                });
                            },
                        )),
                )
                .into_any_element(),
        );
    }

    // Filter row
    body.push(field_preview_row(
        "mem-search",
        "Filter",
        search,
        "Paste search term for key, content, or project…",
        false,
        |val, window| update_ui(window, move |s| s.memories_search_draft = Some(val)),
        |window| update_ui(window, |s| s.memories_search_draft = Some(String::new())),
    ));

    if visible.is_empty() {
        body.push(empty_state_card("No memories match the current filter."));
    } else {
        for m in visible {
            let del_sink = sink.clone();
            let mid = m.id.clone();
            body.push(
                card_box()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .font_family("Cascadia Mono")
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(INK_BRIGHT))
                                            .child(m.key.clone()),
                                    )
                                    .child(pill_badge(m.kind.clone(), AZURE))
                                    .child(pill_badge(
                                        m.project.clone().unwrap_or_else(|| "Global".to_string()),
                                        MUTED,
                                    )),
                            )
                            .child(small_chip_btn(
                                format!("mem-del-{}", m.id),
                                "Delete",
                                RED,
                                false,
                                move |_, _, _| {
                                    del_sink.emit(ConsoleEvent::DeleteMemory { id: mid.clone() });
                                },
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(INK))
                            .child(m.content.clone()),
                    )
                    .into_any_element(),
            );
        }
    }

    let curate_sink = sink.clone();
    let header_actions = vec![
        action_btn(
            "mem-curate",
            "✦ Curate",
            APRICOT,
            false,
            move |_, _, _| {
                curate_sink.emit(ConsoleEvent::CreateSession {
                    prompt: "Review and consolidate persistent memories: remove duplicates, clarify stale facts, and keep total prompt size within 2,400 chars.".to_string(),
                    engine: None,
                    project: None,
                    goal_id: None,
                });
            },
        ),
        action_btn(
            "mem-add-toggle",
            if ui.memories_add_open {
                "Cancel"
            } else {
                "+ Remember"
            },
            SUN,
            true,
            |_, window, _| {
                update_ui(window, |s| s.memories_add_open = !s.memories_add_open);
            },
        ),
    ];

    hub_shell(
        ConsoleTab::Memories,
        "Persistent facts, preferences, and gotchas injected into future agent sessions.",
        format!("{} memories", mems.memories.len()),
        header_actions,
        body,
        sink,
    )
}

fn render_fallback_hub(tab: ConsoleTab, model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    let count = model.hub_count(tab).unwrap_or(0);
    hub_shell(
        tab,
        "Non-work hub tab routed to work hubs module.",
        format!("{count} items"),
        Vec::new(),
        vec![empty_state_card(format!(
            "{} is rendered by its dedicated hub panel.",
            tab.label()
        ))],
        sink,
    )
}

// ───────────────────────────── unit tests ─────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::model::{
        AvailableService, ConsoleCommand, McpServerRow, ProjectMetaRow, ProjectNextStep,
        SessionPermissions,
    };

    #[test]
    fn projects_entries_filter_group_and_tag_cycle() {
        let state = ProjectsHubState {
            projects: vec!["Relie".into(), "General".into(), "Finance".into()],
            archived: vec!["OldBlog".into()],
            meta: vec![
                ProjectMetaRow {
                    name: "Relie".into(),
                    category: "Software Development".into(),
                    archived: false,
                    tools: vec!["jira".into()],
                },
                ProjectMetaRow {
                    name: "OldBlog".into(),
                    category: "Personal".into(),
                    archived: true,
                    tools: vec![],
                },
            ],
            items: vec![
                ProjectItemRow {
                    kind: "link".into(),
                    item_ref: "relie".into(),
                    project: "Relie".into(),
                },
                ProjectItemRow {
                    kind: "library".into(),
                    item_ref: "Relie".into(),
                    project: "Relie".into(),
                },
            ],
            contexts: HashMap::from([(
                "relie".into(),
                ProjectContextRow {
                    last_done: "Migrated Omnibar".into(),
                    next: vec![ProjectNextStep {
                        index: 0,
                        text: "Finish Console".into(),
                        done: false,
                    }],
                    notes: String::new(),
                    raw: String::new(),
                },
            )]),
            ..Default::default()
        };

        let entries = build_project_entries(&state);
        // "General" is excluded; entries sorted alphabetically: Finance, OldBlog, Relie.
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Finance", "OldBlog", "Relie"]);
        assert_eq!(entries[2].items.len(), 2);
        assert!(entries[2].context.is_some());
        assert!(entries[1].archived);

        // Active filter puts "Software Development" before "Uncategorized".
        let active_groups = filter_and_group_projects(&entries, ProjectFilter::Active, None, "");
        assert_eq!(active_groups.len(), 2);
        assert_eq!(active_groups[0].category, "Software Development");
        assert_eq!(active_groups[1].category, "Uncategorized");

        // Archived filter shows only OldBlog.
        let archived_groups =
            filter_and_group_projects(&entries, ProjectFilter::Archived, None, "");
        assert_eq!(archived_groups.len(), 1);
        assert_eq!(archived_groups[0].projects[0].name, "OldBlog");

        // Search matches attached item refs too (`@relie` -> `relie`).
        let search_groups =
            filter_and_group_projects(&entries, ProjectFilter::All, None, "relie");
        assert_eq!(search_groups.len(), 1);
        assert_eq!(search_groups[0].projects[0].name, "Relie");

        // Project name sanitizer and tag cycling.
        assert_eq!(clean_project_name("  p:MyApp  "), "MyApp");
        assert_eq!(clean_project_name("project:Work"), "Work");
        let list = vec!["Alpha".to_string(), "Beta".to_string()];
        assert_eq!(next_project_tag(None, &list), "Alpha");
        assert_eq!(next_project_tag(Some("Alpha"), &list), "Beta");
        assert_eq!(next_project_tag(Some("Beta"), &list), "");
    }

    #[test]
    fn history_search_and_open_session_event() {
        let hist = HistoryHubState {
            sessions: vec![
                SessionSummary {
                    id: "sess-1".into(),
                    title: "Fix GPUI Omnibar model picker".into(),
                    engine: "claude".into(),
                    status: "closed".into(),
                    project: Some("Engineering".into()),
                    last: Some("Verified model persistence".into()),
                    ..Default::default()
                },
                SessionSummary {
                    id: "sess-2".into(),
                    title: "Prepare tax documents".into(),
                    engine: "agy".into(),
                    status: "closed".into(),
                    project: Some("Personal".into()),
                    ..Default::default()
                },
            ],
            search: String::new(),
        };

        assert_eq!(filter_history_sessions(&hist, None).len(), 2);
        let hits = filter_history_sessions(&hist, Some("omnibar"));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "sess-1");

        let by_engine = filter_history_sessions(&hist, Some("agy"));
        assert_eq!(by_engine.len(), 1);
        assert_eq!(by_engine[0].id, "sess-2");

        let (sink, rx) = ConsoleSink::channel();
        assert!(sink.emit(open_history_session_event("sess-1")));
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::TargetChanged(ConsoleTarget::Session("sess-1".into()))
        );
    }

    #[test]
    fn library_tree_duplicates_fts_search_and_new_folder_validation() {
        let docs = vec![
            LibraryDocRow {
                path: "Taxes/2025/w2.pdf".into(),
                name: "W2.pdf".into(),
                category: "Taxes/2025".into(),
                pages: Some(2),
                size: 4096,
                summary: Some("Annual wage statement".into()),
                snippet: None,
            },
            LibraryDocRow {
                path: "Inbox/w2.pdf".into(),
                name: "w2.pdf".into(),
                category: "Inbox".into(),
                pages: Some(2),
                size: 4096,
                summary: None,
                snippet: None,
            },
            LibraryDocRow {
                path: "notes.md".into(),
                name: "notes.md".into(),
                category: String::new(),
                pages: None,
                size: 512,
                summary: None,
                snippet: None,
            },
        ];
        let folders = vec!["EmptyFolder".into(), "Taxes/2025".into()];

        let tree = build_library_tree(&docs, &folders);
        assert_eq!(tree.docs.len(), 1);
        assert_eq!(tree.total_docs, 3);
        let child_names: Vec<&str> = tree.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(child_names, vec!["EmptyFolder", "Inbox", "Taxes"]);
        assert_eq!(tree.children[0].total_docs, 0);
        assert_eq!(tree.children[2].children[0].path, "Taxes/2025");

        let dupes = duplicate_doc_keys(&docs);
        assert_eq!(dupes.get("w2.pdf|4096"), Some(&2));
        assert_eq!(dupes.get("notes.md|512"), Some(&1));

        // FTS5 server results take precedence when query matches.
        let lib = LibraryHubState {
            documents: docs,
            folders,
            gaps: HashMap::from([("Taxes".into(), vec!["w2.pdf".into()])]),
            search_query: "wage".into(),
            search_results: vec![LibraryDocRow {
                path: "Taxes/2025/w2.pdf".into(),
                name: "W2.pdf".into(),
                category: "Taxes/2025".into(),
                size: 4096,
                snippet: Some("...Annual <b>wage</b> statement...".into()),
                ..Default::default()
            }],
            selected_path: None,
        };
        let fts = effective_library_search(&lib, "wage");
        assert_eq!(fts.len(), 1);
        assert!(fts[0].snippet.as_deref().unwrap().contains("wage"));

        // Local fallback when query differs from cached server FTS query.
        let fallback = effective_library_search(&lib, "notes");
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].name, "notes.md");

        // Folder path sanitization rejects traversal.
        assert_eq!(
            normalize_library_folder(r" taxes\2025/ "),
            Some("taxes/2025".into())
        );
        assert_eq!(normalize_library_folder("../secret"), None);
        assert_eq!(normalize_library_folder("   "), None);
        assert!(library_new_folder_event("taxes/2025").is_some());
        assert!(library_new_folder_event("../bad").is_none());

        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");
    }

    #[test]
    fn library_explorer_defaults_collapsed_and_paginates() {
        let mut expanded = HashSet::new();
        let mut limits = HashMap::new();

        // Collapsed by default.
        assert!(!is_library_folder_expanded(&expanded, "Taxes"));
        assert!(!is_library_folder_expanded(&expanded, "Taxes/2025"));

        // Expanding parent and child, plus bumping pagination limits.
        toggle_library_folder(&mut expanded, &mut limits, "Taxes");
        toggle_library_folder(&mut expanded, &mut limits, "Taxes/2025");
        limits.insert("Taxes".into(), 50);
        limits.insert("Taxes/2025".into(), 75);
        limits.insert("Other".into(), 50);
        assert!(is_library_folder_expanded(&expanded, "Taxes"));
        assert!(is_library_folder_expanded(&expanded, "Taxes/2025"));

        // Collapsing parent also collapses descendants and resets their limits, leaving siblings alone.
        toggle_library_folder(&mut expanded, &mut limits, "Taxes");
        assert!(!is_library_folder_expanded(&expanded, "Taxes"));
        assert!(!is_library_folder_expanded(&expanded, "Taxes/2025"));
        assert!(!limits.contains_key("Taxes"));
        assert!(!limits.contains_key("Taxes/2025"));
        assert_eq!(limits.get("Other"), Some(&50));

        // Pagination caps large folders to LIBRARY_FOLDER_PAGE_SIZE until expanded.
        assert_eq!(library_visible_count(10, None, LIBRARY_FOLDER_PAGE_SIZE), 10);
        assert_eq!(
            library_visible_count(180, None, LIBRARY_FOLDER_PAGE_SIZE),
            LIBRARY_FOLDER_PAGE_SIZE
        );
        assert_eq!(
            library_visible_count(180, Some(60), LIBRARY_FOLDER_PAGE_SIZE),
            60
        );
        assert_eq!(
            library_visible_count(180, Some(500), LIBRARY_FOLDER_PAGE_SIZE),
            180
        );
    }

    #[test]
    fn links_grouping_archived_toggle_codemap_and_services() {
        let mut model = ConsoleModel::new(true);
        model.apply(ConsoleCommand::SetProjects {
            projects: vec!["Engineering".into()],
            archived: vec!["Legacy".into()],
            meta: vec![
                ProjectMetaRow {
                    name: "Engineering".into(),
                    category: "Software Development".into(),
                    archived: false,
                    tools: vec![],
                },
                ProjectMetaRow {
                    name: "Legacy".into(),
                    category: "Personal".into(),
                    archived: true,
                    tools: vec![],
                },
            ],
            items: vec![ProjectItemRow {
                kind: "link".into(),
                item_ref: "old-site".into(),
                project: "Legacy".into(),
            }],
            contexts: HashMap::new(),
        });
        model.apply(ConsoleCommand::SetLinks(vec![
            LinkRow {
                name: "relie".into(),
                path: r"C:\repos\relie".into(),
                mapped: true,
                architecture: false,
                project: Some("Engineering".into()),
                ..Default::default()
            },
            LinkRow {
                name: "old-site".into(),
                path: r"C:\repos\old-site".into(),
                mapped: false,
                architecture: false,
                project: None,
                ..Default::default()
            },
            LinkRow {
                name: "scratch".into(),
                path: r"C:\repos\scratch".into(),
                ..Default::default()
            },
        ]));
        model.apply(ConsoleCommand::SetMcps(vec![
            McpServerRow {
                name: "atlassian".into(),
                alias: "jira".into(),
                ..Default::default()
            },
            McpServerRow {
                name: "drive".into(),
                alias: "".into(),
                ..Default::default()
            },
        ]));
        model.navigate(ConsoleTarget::Session("s1".into()));
        model.apply(ConsoleCommand::SetSessionPermissions {
            session_id: "s1".into(),
            permissions: SessionPermissions {
                session_id: "s1".into(),
                available_services: vec![
                    AvailableService {
                        server: "atlassian".into(),
                        alias: "jira".into(),
                    },
                    AvailableService {
                        server: "calendar".into(),
                        alias: "calendar".into(),
                    },
                ],
                ..Default::default()
            },
        });

        let (groups_hidden, arch_count) = group_links(&model, "", false);
        assert_eq!(arch_count, 1);
        assert_eq!(groups_hidden.len(), 2);
        assert_eq!(groups_hidden[0].project, "Engineering");
        assert_eq!(groups_hidden[1].project, "No project");

        let (groups_all, _) = group_links(&model, "", true);
        assert_eq!(groups_all.len(), 3);
        assert!(groups_all.iter().any(|g| g.project == "Legacy" && g.archived));

        assert_eq!(
            derive_link_name_from_path(r"C:\Users\jorge\source\repos\My App\"),
            "my-app"
        );

        let services = collect_connected_services(&model);
        let aliases: Vec<&str> = services.iter().map(|s| s.alias.as_str()).collect();
        assert_eq!(aliases, vec!["calendar", "drive", "jira"]);
    }

    #[test]
    fn launchpad_blanks_extraction_fill_and_filter() {
        let tpl = "https://www.airbnb.com/s/{city}/homes?adults={guests}&dest={city}";
        assert_eq!(extract_blanks(tpl), vec!["city", "guests"]);
        assert!(extract_blanks("https://example.com/static").is_empty());
        // Same as the web regex /{([^{}]+)}/g: empty braces are skipped, the innermost pair wins.
        assert_eq!(extract_blanks("broken {} and {nested{x}}"), vec!["x"]);

        let vals = HashMap::from([
            ("city".into(), "Bogota".into()),
            ("guests".into(), "2".into()),
        ]);
        assert_eq!(
            fill_template(tpl, &vals),
            "https://www.airbnb.com/s/Bogota/homes?adults=2&dest=Bogota"
        );

        let lp = LaunchpadHubState {
            shortcuts: vec![
                ShortcutRow {
                    id: 1,
                    label: "Airbnb".into(),
                    kind: ShortcutKind::Url,
                    value: tpl.into(),
                },
                ShortcutRow {
                    id: 2,
                    label: "Daily Brief".into(),
                    kind: ShortcutKind::Prompt,
                    value: "Summarize my Jira tickets".into(),
                },
            ],
            search: String::new(),
        };
        assert_eq!(filter_shortcuts(&lp, Some("agent")).len(), 1);
        assert_eq!(filter_shortcuts(&lp, Some("airbnb")).len(), 1);
    }

    #[test]
    fn learn_summary_reveal_path_and_note_event() {
        let learn = LearnHubState {
            subjects: vec![
                LearnSubjectRow {
                    name: "Rust".into(),
                    cards: 40,
                    new_cards: 10,
                    due: 5,
                    learned: 25,
                    new_today: 3,
                    new_per_day: 10,
                    pending: vec!["ch10-lifetimes.md".into()],
                    ready: 8,
                },
                LearnSubjectRow {
                    name: "Italian A1".into(),
                    cards: 20,
                    new_cards: 0,
                    due: 2,
                    learned: 18,
                    new_today: 0,
                    new_per_day: 10,
                    pending: vec![],
                    ready: 2,
                },
            ],
            problems: vec![],
            selected_subject: None,
        };

        let stats = summarize_learn(&learn);
        assert_eq!(stats.total_subjects, 2);
        assert_eq!(stats.total_cards, 60);
        assert_eq!(stats.total_learned, 43);
        assert_eq!(stats.total_due, 7);
        assert_eq!(stats.total_ready, 10);
        assert_eq!(stats.total_pending, 1);

        assert_eq!(learn_reveal_path("Italian A1"), "Learn/Italian A1");
        assert_eq!(learn_reveal_path("  "), "Learn");
        assert!(learn_ingest_prompt("Rust", &["ch10.md".into()]).contains("library/Learn/Rust"));

        assert!(learn_note_event("Rust", "Lifetimes", "   ").is_none());
        let ev = learn_note_event("Rust", "Lifetimes", "Borrow checker notes").unwrap();
        match ev {
            ConsoleEvent::CreateSession { prompt, .. } => {
                assert!(prompt.contains("library/Learn/Rust/sources/"));
                assert!(prompt.contains("Lifetimes"));
                assert!(prompt.contains("Borrow checker notes"));
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn memory_budget_estimator_counts_formatted_lines() {
        assert_eq!(estimate_memory_prompt_chars(&[]), 0);
        let chars = estimate_memory_prompt_chars(&[MemoryRow {
            id: "1".into(),
            key: "editor".into(),
            content: "Prefer native GPUI".into(),
            kind: "preference".into(),
            project: Some("Engineering".into()),
            ..Default::default()
        }]);
        assert!(chars > 70 && chars < MEMORIES_MAX_CHARS);
    }

    #[test]
    fn links_form_supports_typing_tab_enter_and_escape() {
        assert!(handles_tab(ConsoleTab::Links));
        assert!(!handles_tab(ConsoleTab::Jobs));

        let (sink, rx) = ConsoleSink::channel();

        let mut ui = WorkHubUiState {
            links_add_open: true,
            active_field: Some("links-add-path".to_string()),
            ..Default::default()
        };

        for ch in r"C:\repos\my-app".chars() {
            let s = ch.to_string();
            assert!(ui.handle_key(ConsoleTab::Links, &s, Some(&s), false, false, false, &sink));
        }
        assert_eq!(ui.links_add_path, r"C:\repos\my-app");

        // Tab switches to @name
        assert!(ui.handle_key(ConsoleTab::Links, "tab", None, false, false, false, &sink));
        assert_eq!(ui.active_field.as_deref(), Some("links-add-name"));

        // Typing custom @name
        for ch in "@custom".chars() {
            let s = ch.to_string();
            assert!(ui.handle_key(ConsoleTab::Links, &s, Some(&s), false, false, false, &sink));
        }
        assert_eq!(ui.links_add_name, "@custom");

        // Enter submits AddLink, clears draft, closes form
        assert!(ui.handle_key(ConsoleTab::Links, "enter", None, false, false, false, &sink));
        assert!(!ui.links_add_open);
        assert!(ui.links_add_path.is_empty());
        assert!(ui.links_add_name.is_empty());
        assert!(ui.active_field.is_none());

        let emitted = rx.try_recv().expect("expected AddLink event");
        match emitted {
            ConsoleEvent::AddLink { name, path, each } => {
                assert_eq!(name, "custom");
                assert_eq!(path, r"C:\repos\my-app");
                assert!(!each);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // Escape blurs active field
        ui.active_field = Some("links-search".to_string());
        assert!(ui.handle_key(ConsoleTab::Links, "escape", None, false, false, false, &sink));
        assert!(ui.active_field.is_none());
    }
}
