//! Settings panel and Setup Wizard views for the native GPUI Brain Console.
//!
//! - **Settings** (`ConsoleTab::Settings`): six sub-tabs mirroring `SETTINGS_TABS` in
//!   `ui/components/settings/settingsRegistry.ts`:
//!   - `General`: workspace folder (path + pending restart notice) and work-clock timers.
//!   - `Agents`: default engine, Claude / AGY model, permission mode, idle limit, `Test claude`.
//!   - `Voice`: language, STT / TTS providers, speech rate, Talking Agent, voice API keys.
//!   - `Learn`: study card budgets.
//!   - `Integrations`: installed plugins (enable / disable) plus jumps to Plugins / MCPs hubs.
//!   - `Programs`: prerequisite program checks with install hints.
//! - **Setup Wizard** (`ConsoleTarget::Setup`): multi-step first-run flow
//!   (Welcome → Workspace → Programs → Agent → Voice → Finish).
//!
//! All values are read from [`ConsoleModel::settings`]. Edits go into a local draft (a
//! thread-local UI state, the same pattern as `hubs_system.rs`) and are sent out through the
//! [`ConsoleSink`] as [`ConsoleEvent`]s (`SaveSettings`, `SetWorkspace`, `SaveVoiceKey`,
//! `ClearVoiceKey`, `RefreshProgramChecks`, `TestClaude`, `TogglePlugin`, `CompleteSetup`); the
//! host answers with `ConsoleCommand::SetSettings` & co., which re-seed the draft.
//!
//! Text fields (workspace path, API keys, TTS voice) receive keystrokes through [`handle_key`],
//! which the root view should call while a Settings / Setup view is active.

use crate::console::model::{
    ClaudeTestState, ConsoleEngine, ConsoleEvent, ConsoleModel, ConsoleSink, ConsoleTab,
    ConsoleTarget, LocalModelStatus, LocalVoiceModel, ModelChoice, PermissionMode, SettingsState,
    SettingsTab, SettingsValues,
};
use crate::text_input::{
    clamp_scroll_y, render_text_buffer, ActiveCursor, TextInputRenderStyle, TextKeyAction,
    TextKeyConfig,
};
use gpui::{
    div, prelude::*, px, rgb, AnyElement, App, ClickEvent, FontWeight, Hsla, ScrollHandle,
    SharedString, Window,
};
use std::cell::RefCell;
use std::collections::HashMap;

// ───────────────────────────── palette ─────────────────────────────

const BG_CARD: u32 = 0x0F172A;
const BG_PANEL: u32 = 0x020617;
const BG_INPUT: u32 = 0x111C33;
const BORDER_SUBTLE: u32 = 0x94A3B8;
const TEXT_PRIMARY: u32 = 0xF8FAFC;
const TEXT_BODY: u32 = 0xE2E8F0;
const TEXT_MUTED: u32 = 0x94A3B8;
const TEXT_FAINT: u32 = 0x64748B;
const ACCENT_SKY: u32 = 0x38BDF8;
const ACCENT_AMBER: u32 = 0xFBBF24;
const ACCENT_EMERALD: u32 = 0x34D399;
const ACCENT_RED: u32 = 0xF87171;

fn alpha(hex: u32, a: f32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    c.a = a.clamp(0.0, 1.0);
    c
}

// ───────────────────────────── option catalogs ─────────────────────────────

/// Voice languages offered as pills (`voiceLang`).
const VOICE_LANGS: &[(&str, &str)] = &[("en", "English"), ("es", "Español")];
/// Speech-to-text providers (`SttProvider` in `ui/lib/voice.ts`).
const STT_PROVIDERS: &[(&str, &str)] = &[
    ("parakeet", "Parakeet (local)"),
    ("groq", "Groq"),
    ("gemini", "Gemini"),
    ("openai", "OpenAI"),
    ("auto", "Auto"),
];
/// Text-to-speech providers (`TtsProvider` in `ui/lib/voice.ts`).
const TTS_PROVIDERS: &[(&str, &str)] = &[
    ("kokoro", "Kokoro (local)"),
    ("gemini", "Gemini"),
    ("windows", "Windows"),
    ("openai", "OpenAI"),
];
/// Providers whose API keys can be stored (`VoiceKeyProvider`).
const VOICE_KEY_PROVIDERS: &[&str] = &["groq", "gemini", "openai", "anthropic"];
const PERMISSION_MODES: &[(PermissionMode, &str)] = &[
    (PermissionMode::AcceptEdits, "Safe: edits only, asks before commands"),
    (PermissionMode::Auto, "Auto: a classifier approves routine actions"),
    (PermissionMode::BypassPermissions, "Unrestricted: never asks"),
];
const ENGINES: &[ConsoleEngine] = &[ConsoleEngine::Claude, ConsoleEngine::Agy];

// ───────────────────────────── local UI state ─────────────────────────────

/// Which local text field currently receives keystrokes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SettingsField {
    #[default]
    None,
    Workspace,
    VoiceKey(String),
    TtsVoice,
}

/// Steps of the Setup Wizard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WizardStep {
    #[default]
    Welcome,
    Workspace,
    Programs,
    Agent,
    Voice,
    Finish,
}

impl WizardStep {
    pub const ALL: &'static [WizardStep] = &[
        Self::Welcome,
        Self::Workspace,
        Self::Programs,
        Self::Agent,
        Self::Voice,
        Self::Finish,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome",
            Self::Workspace => "Workspace",
            Self::Programs => "Programs",
            Self::Agent => "Agent",
            Self::Voice => "Voice",
            Self::Finish => "Finish",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    pub fn next(self) -> Self {
        Self::ALL
            .get(self.index() + 1)
            .copied()
            .unwrap_or(Self::Finish)
    }

    pub fn prev(self) -> Self {
        self.index()
            .checked_sub(1)
            .and_then(|i| Self::ALL.get(i).copied())
            .unwrap_or(Self::Welcome)
    }
}

/// Interactive state for the Settings panel and Setup Wizard that the pure model does not hold.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SettingsUiState {
    /// Sub-tab picked locally (falls back to `model.settings.tab`).
    pub tab: Option<SettingsTab>,
    /// Values last seen from the model; the draft is re-seeded when they change.
    pub base: Option<SettingsValues>,
    /// Edited values not yet saved.
    pub draft: Option<SettingsValues>,
    pub workspace_input: String,
    pub voice_key_inputs: Vec<(String, String)>,
    pub focused: SettingsField,
    pub cursor: ActiveCursor,
    pub pending_clipboard: Option<String>,
    pub open_model_dropdown: Option<ConsoleEngine>,
    pub wizard_step: WizardStep,
    pub wizard_finished: bool,
}

impl SettingsUiState {
    /// Re-seeds the draft whenever the host pushes new values (e.g. after a save).
    pub fn sync(&mut self, settings: &SettingsState) {
        if self.base.as_ref() != Some(&settings.values) || self.draft.is_none() {
            self.base = Some(settings.values.clone());
            self.draft = Some(settings.values.clone());
        }
    }

    pub fn draft(&self) -> SettingsValues {
        self.draft.clone().unwrap_or_default()
    }

    pub fn is_dirty(&self) -> bool {
        self.draft.is_some() && self.draft != self.base
    }

    pub fn edit(&mut self, f: impl FnOnce(&mut SettingsValues)) {
        let draft = self.draft.get_or_insert_with(SettingsValues::default);
        f(draft);
    }

    pub fn revert(&mut self) {
        self.draft = self.base.clone();
    }

    fn voice_key_mut(&mut self, provider: &str) -> &mut String {
        if let Some(i) = self.voice_key_inputs.iter().position(|(p, _)| p == provider) {
            &mut self.voice_key_inputs[i].1
        } else {
            self.voice_key_inputs
                .push((provider.to_string(), String::new()));
            &mut self.voice_key_inputs.last_mut().expect("just pushed").1
        }
    }

    pub fn voice_key(&self, provider: &str) -> &str {
        self.voice_key_inputs
            .iter()
            .find(|(p, _)| p == provider)
            .map(|(_, v)| v.as_str())
            .unwrap_or("")
    }

    fn submit_workspace(&mut self, sink: &ConsoleSink) -> bool {
        let path = self.workspace_input.trim().to_string();
        if path.is_empty() {
            return false;
        }
        sink.emit(ConsoleEvent::SetWorkspace { path });
        self.workspace_input.clear();
        self.focused = SettingsField::None;
        true
    }

    fn submit_voice_key(&mut self, provider: &str, sink: &ConsoleSink) -> bool {
        let value = self.voice_key(provider).trim().to_string();
        if value.is_empty() {
            return false;
        }
        sink.emit(ConsoleEvent::SaveVoiceKey {
            provider: provider.to_string(),
            value,
        });
        self.voice_key_mut(provider).clear();
        self.focused = SettingsField::None;
        true
    }

    fn save(&mut self, sink: &ConsoleSink) -> bool {
        if !self.is_dirty() {
            return false;
        }
        sink.emit(ConsoleEvent::SaveSettings(self.draft()))
    }

    /// Applies a keystroke to the focused text field. Returns `true` when consumed.
    pub fn handle_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        shift: bool,
        sink: &ConsoleSink,
    ) -> bool {
        let key_lower = key.to_ascii_lowercase();
        if ctrl && !alt && !shift && key_lower == "s" {
            return self.save(sink);
        }
        if key_lower == "escape" && self.open_model_dropdown.take().is_some() {
            return true;
        }
        match self.focused.clone() {
            SettingsField::None => false,
            SettingsField::Workspace => {
                if key_lower == "escape" && !ctrl && !alt && !shift {
                    if self.cursor.edit(&mut self.workspace_input, |b| b.clear_selection()) {
                        return true;
                    }
                    self.focused = SettingsField::None;
                    self.cursor.reset();
                    return true;
                }
                let action = self.cursor.edit(&mut self.workspace_input, |b| {
                    b.handle_key(&key_lower, key_char, ctrl, alt, shift, TextKeyConfig::single_line())
                });
                match action {
                    TextKeyAction::Submit => {
                        self.submit_workspace(sink);
                        self.cursor.reset();
                        true
                    }
                    TextKeyAction::Edited => true,
                    TextKeyAction::Copy(s) | TextKeyAction::Cut(s) => {
                        self.pending_clipboard = Some(s);
                        true
                    }
                    TextKeyAction::Paste | TextKeyAction::Ignored => false,
                }
            }
            SettingsField::VoiceKey(provider) => {
                if key_lower == "escape" && !ctrl && !alt && !shift {
                    let mut cursor = self.cursor;
                    let cleared = cursor.edit(self.voice_key_mut(&provider), |b| b.clear_selection());
                    self.cursor = cursor;
                    if cleared {
                        return true;
                    }
                    self.focused = SettingsField::None;
                    self.cursor.reset();
                    return true;
                }
                let mut cursor = self.cursor;
                let action = cursor.edit(self.voice_key_mut(&provider), |b| {
                    b.handle_key(&key_lower, key_char, ctrl, alt, shift, TextKeyConfig::single_line())
                });
                self.cursor = cursor;
                match action {
                    TextKeyAction::Submit => {
                        self.submit_voice_key(&provider, sink);
                        self.cursor.reset();
                        true
                    }
                    TextKeyAction::Edited => true,
                    TextKeyAction::Copy(s) | TextKeyAction::Cut(s) => {
                        self.pending_clipboard = Some(s);
                        true
                    }
                    TextKeyAction::Paste | TextKeyAction::Ignored => false,
                }
            }
            SettingsField::TtsVoice => {
                let mut voice = self.draft().tts_voice;
                if key_lower == "escape" && !ctrl && !alt && !shift {
                    if self.cursor.edit(&mut voice, |b| b.clear_selection()) {
                        return true;
                    }
                    self.focused = SettingsField::None;
                    self.cursor.reset();
                    return true;
                }
                let action = self.cursor.edit(&mut voice, |b| {
                    b.handle_key(&key_lower, key_char, ctrl, alt, shift, TextKeyConfig::single_line())
                });
                match action {
                    TextKeyAction::Submit => {
                        self.focused = SettingsField::None;
                        self.cursor.reset();
                        true
                    }
                    TextKeyAction::Edited => {
                        self.edit(|d| d.tts_voice = voice);
                        true
                    }
                    TextKeyAction::Copy(s) => {
                        self.pending_clipboard = Some(s);
                        true
                    }
                    TextKeyAction::Cut(s) => {
                        self.edit(|d| d.tts_voice = voice);
                        self.pending_clipboard = Some(s);
                        true
                    }
                    TextKeyAction::Paste | TextKeyAction::Ignored => false,
                }
            }
        }
    }

    /// Pastes text into whichever Settings / Setup text field currently has focus.
    pub fn paste_text(&mut self, text: &str) -> bool {
        let clean: String = text
            .replace("\r\n", "\n")
            .chars()
            .filter(|c| *c != '\n' && *c != '\r' && !c.is_control())
            .collect();
        if clean.is_empty() {
            return false;
        }
        let cfg = TextKeyConfig::single_line();
        match self.focused.clone() {
            SettingsField::None => false,
            SettingsField::Workspace => {
                self.cursor.edit(&mut self.workspace_input, |b| b.insert_str(&clean, cfg))
            }
            SettingsField::VoiceKey(provider) => {
                let mut cursor = self.cursor;
                let ok = cursor.edit(self.voice_key_mut(&provider), |b| b.insert_str(&clean, cfg));
                self.cursor = cursor;
                ok
            }
            SettingsField::TtsVoice => {
                let mut voice = self.draft().tts_voice;
                let ok = self.cursor.edit(&mut voice, |b| b.insert_str(&clean, cfg));
                if ok {
                    self.edit(|d| d.tts_voice = voice);
                }
                ok
            }
        }
    }
}

thread_local! {
    static UI_STATE: RefCell<SettingsUiState> = RefCell::new(SettingsUiState::default());
}

/// Drains any clipboard text produced by `Ctrl+C`/`Ctrl+X` inside a Settings text field.
pub fn take_clipboard() -> Option<String> {
    UI_STATE.with(|cell| cell.borrow_mut().pending_clipboard.take())
}

fn with_ui<R>(f: impl FnOnce(&mut SettingsUiState) -> R) -> R {
    UI_STATE.with(|cell| f(&mut cell.borrow_mut()))
}

/// Clears local Settings / Setup UI state (window reset, tests).
pub fn reset_ui_state() {
    with_ui(|s| *s = SettingsUiState::default());
}

/// Routes a keystroke to the focused Settings / Setup text field. Returns `true` when consumed.
pub fn handle_key(
    key: &str,
    key_char: Option<&str>,
    ctrl: bool,
    alt: bool,
    shift: bool,
    model: &ConsoleModel,
    sink: &ConsoleSink,
) -> bool {
    with_ui(|s| {
        s.sync(&model.settings);
        s.handle_key(key, key_char, ctrl, alt, shift, sink)
    })
}

/// Pastes clipboard text into the focused Settings / Setup text field. Returns `true` when consumed.
pub fn paste_text(text: &str, model: &ConsoleModel) -> bool {
    with_ui(|s| {
        s.sync(&model.settings);
        s.paste_text(text)
    })
}

/// Returns `true` while a Settings / Setup text field has keyboard focus.
pub fn has_text_focus() -> bool {
    with_ui(|s| s.focused != SettingsField::None)
}

fn snapshot(model: &ConsoleModel) -> SettingsUiState {
    with_ui(|s| {
        s.sync(&model.settings);
        s.clone()
    })
}

/// Click handler that edits the draft and repaints.
fn edit_click(
    f: impl Fn(&mut SettingsValues) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |_, window, _| {
        with_ui(|s| s.edit(|d| f(d)));
        window.refresh();
    }
}

/// Click handler that mutates local UI state and repaints.
fn ui_click(
    f: impl Fn(&mut SettingsUiState) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |_, window, _| {
        with_ui(|s| f(s));
        window.refresh();
    }
}

/// Click handler that emits a single event.
fn emit_click(
    sink: &ConsoleSink,
    event: ConsoleEvent,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let sink = sink.clone();
    move |_, _, _| {
        sink.emit(event.clone());
    }
}

// ───────────────────────────── primitives ─────────────────────────────

fn card() -> gpui::Div {
    div()
        .w_full()
        .rounded(px(12.0))
        .bg(alpha(BG_CARD, 0.92))
        .border_1()
        .border_color(alpha(BORDER_SUBTLE, 0.16))
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
}

fn section(title: &str, description: &str) -> gpui::Div {
    card().child(
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(title.to_string()),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(TEXT_MUTED))
                    .child(description.to_string()),
            ),
    )
}

fn field_label(text: &str) -> gpui::Div {
    div()
        .font_family("Consolas")
        .text_size(px(10.0))
        .text_color(rgb(TEXT_MUTED))
        .child(text.to_string())
}

fn hint(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(11.0))
        .text_color(rgb(TEXT_FAINT))
        .child(text.into())
}

fn badge(text: impl Into<SharedString>, color: u32) -> gpui::Div {
    div()
        .flex_none()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(alpha(color, 0.14))
        .border_1()
        .border_color(alpha(color, 0.34))
        .font_family("Consolas")
        .text_size(px(10.0))
        .text_color(rgb(color))
        .child(text.into())
}

fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    accent: Option<u32>,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let base = div()
        .id(id.into())
        .flex_none()
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .border_1()
        .child(label.into());
    let styled = match accent {
        Some(c) => base
            .bg(alpha(c, 0.2))
            .border_color(alpha(c, 0.48))
            .text_color(rgb(c)),
        None => base
            .bg(alpha(0xFFFFFF, 0.05))
            .border_color(alpha(BORDER_SUBTLE, 0.2))
            .text_color(rgb(TEXT_BODY)),
    };
    if disabled {
        styled.opacity(0.45)
    } else {
        styled
            .cursor_pointer()
            .hover(|s| s.bg(alpha(0xFFFFFF, 0.1)))
            .on_click(on_click)
    }
}

fn pill(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex_none()
        .px(px(9.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .border_1()
        .when(active, |d| {
            d.bg(alpha(ACCENT_SKY, 0.18))
                .border_color(alpha(ACCENT_SKY, 0.48))
                .text_color(rgb(ACCENT_SKY))
        })
        .when(!active, |d| {
            d.bg(alpha(0xFFFFFF, 0.04))
                .border_color(alpha(BORDER_SUBTLE, 0.16))
                .text_color(rgb(TEXT_MUTED))
                .hover(|s| s.bg(alpha(0xFFFFFF, 0.08)).text_color(rgb(TEXT_PRIMARY)))
        })
        .child(label.into())
        .on_click(on_click)
}

fn pill_row() -> gpui::Div {
    div().w_full().flex().flex_wrap().gap(px(6.0))
}

fn text_input(
    id: impl Into<SharedString>,
    value: &str,
    placeholder: &str,
    focused: bool,
    masked: bool,
    field: SettingsField,
) -> gpui::Stateful<gpui::Div> {
    let shown = if masked {
        "•".repeat(value.chars().count().min(32))
    } else {
        value.to_string()
    };
    let buf = if focused {
        UI_STATE.with(|cell| cell.borrow().cursor.buffer_for(&shown))
    } else {
        crate::text_input::TextBuffer::new(shown)
    };
    let display = render_text_buffer(
        &buf,
        placeholder,
        TextInputRenderStyle {
            focused,
            caret_visible: true,
            line_height: 16.0,
            text_color: TEXT_PRIMARY,
            placeholder_color: TEXT_FAINT,
            caret_color: ACCENT_SKY,
        },
    );
    div()
        .id(id.into())
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(30.0))
        .px(px(9.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(alpha(BG_INPUT, 0.92))
        .border_1()
        .border_color(if focused {
            alpha(ACCENT_SKY, 0.72)
        } else {
            alpha(BORDER_SUBTLE, 0.22)
        })
        .font_family("Consolas")
        .text_size(px(12.0))
        .cursor_text()
        .overflow_hidden()
        .child(display)
        .on_click(ui_click(move |s| {
            if s.focused != field {
                s.cursor.reset();
            }
            s.focused = field.clone();
        }))
}

/// `label  [−] value [+]` row for a bounded integer setting.
fn stepper(
    id: &str,
    label: &str,
    value: u32,
    unit: &str,
    step: u32,
    min: u32,
    max: u32,
    get: fn(&mut SettingsValues) -> &mut u32,
) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(TEXT_BODY))
                .child(label.to_string()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(button(
                    SharedString::from(format!("{id}-dec")),
                    "−",
                    None,
                    value <= min,
                    edit_click(move |d| {
                        let v = get(d);
                        *v = v.saturating_sub(step).max(min);
                    }),
                ))
                .child(
                    div()
                        .min_w(px(64.0))
                        .flex()
                        .justify_center()
                        .font_family("Consolas")
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT_PRIMARY))
                        .child(format!("{value} {unit}")),
                )
                .child(button(
                    SharedString::from(format!("{id}-inc")),
                    "+",
                    None,
                    value >= max,
                    edit_click(move |d| {
                        let v = get(d);
                        *v = (*v + step).min(max);
                    }),
                )),
        )
}

fn toggle(id: &str, label: &str, on: bool, f: fn(&mut SettingsValues, bool)) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(TEXT_BODY))
                .child(label.to_string()),
        )
        .child(pill(
            SharedString::from(id.to_string()),
            if on { "On" } else { "Off" },
            on,
            edit_click(move |d| f(d, !on)),
        ))
}

// ───────────────────────────── shared settings sections ─────────────────────────────

fn workspace_section(settings: &SettingsState, ui: &SettingsUiState, sink: &ConsoleSink) -> gpui::Div {
    let focused = ui.focused == SettingsField::Workspace;
    let input = ui.workspace_input.clone();
    let submit_sink = sink.clone();
    let mut sec = section(
        "Workspace folder",
        "Where documents, study material, database, secrets and private plugins live.",
    )
    .child(
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(field_label("CURRENT"))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .font_family("Consolas")
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_PRIMARY))
                    .overflow_hidden()
                    .child(if settings.workspace.is_empty() {
                        "(not set)".to_string()
                    } else {
                        settings.workspace.clone()
                    }),
            ),
    );
    if let Some(next) = settings.next_workspace.as_ref().filter(|n| **n != settings.workspace) {
        sec = sec.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(badge("RESTART PENDING", ACCENT_AMBER))
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(11.0))
                        .text_color(rgb(ACCENT_AMBER))
                        .child(format!("Switches to {next} on next launch")),
                ),
        );
    }
    sec.child(
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(text_input(
                "settings-workspace-input",
                &input,
                "New folder path, e.g. C:\\Users\\me\\relie-workspace",
                focused,
                false,
                SettingsField::Workspace,
            ))
            .child(button(
                "settings-workspace-apply",
                "Change folder",
                Some(ACCENT_SKY),
                input.trim().is_empty(),
                move |_, window, _| {
                    with_ui(|s| s.submit_workspace(&submit_sink));
                    window.refresh();
                },
            )),
    )
    .child(hint("Type a path and press Enter. Relie moves to it after a restart."))
}

thread_local! {
    static SETTINGS_MODEL_SCROLLS: RefCell<HashMap<String, ScrollHandle>> =
        RefCell::new(HashMap::new());
}

fn settings_model_scroll(key: &str) -> ScrollHandle {
    SETTINGS_MODEL_SCROLLS.with(|m| {
        m.borrow_mut()
            .entry(key.to_string())
            .or_insert_with(ScrollHandle::new)
            .clone()
    })
}

fn model_choices(
    engine: ConsoleEngine,
    current: &str,
    models: &[ModelChoice],
) -> gpui::Div {
    let id_prefix = engine.as_str();
    let is_open = with_ui(|s| s.open_model_dropdown == Some(engine));
    let selected_label = if current.is_empty() {
        "Default (CLI)".to_string()
    } else {
        models
            .iter()
            .find(|m| m.id == current)
            .map(|m| {
                if m.label.is_empty() {
                    m.id.clone()
                } else {
                    m.label.clone()
                }
            })
            .unwrap_or_else(|| format!("{current} (custom)"))
    };

    let trigger = div()
        .id(SharedString::from(format!("model-dropdown-{id_prefix}")))
        .w_full()
        .max_w(px(380.0))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(alpha(BG_PANEL, 0.85))
        .border_1()
        .border_color(if is_open {
            alpha(ACCENT_SKY, 0.7)
        } else {
            alpha(BORDER_SUBTLE, 0.25)
        })
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .text_size(px(11.5))
        .text_color(rgb(TEXT_BODY))
        .cursor_pointer()
        .hover(|s| s.border_color(alpha(ACCENT_SKY, 0.5)))
        .on_click(ui_click(move |s| {
            s.open_model_dropdown = if s.open_model_dropdown == Some(engine) {
                None
            } else {
                Some(engine)
            };
        }))
        .child(div().flex_1().truncate().child(format!("◈ {selected_label}")))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(rgb(TEXT_MUTED))
                .child(if is_open { "▴" } else { "▾" }),
        );

    let mut box_col = div().w_full().flex().flex_col().gap(px(4.0)).child(trigger);

    if is_open {
        let pick_row = |id: SharedString,
                        label: String,
                        selected: bool,
                        model_id: String| {
            div()
                .id(id)
                .flex_none()
                .w_full()
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .text_size(px(11.5))
                .cursor_pointer()
                .when(selected, |d| {
                    d.bg(alpha(ACCENT_SKY, 0.16))
                        .text_color(rgb(ACCENT_SKY))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!selected, |d| {
                    d.text_color(rgb(TEXT_BODY))
                        .hover(|s| s.bg(alpha(0xFFFFFF, 0.06)))
                })
                .on_click(move |_, window, _| {
                    let id = model_id.clone();
                    with_ui(|s| {
                        s.edit(|d| set_model(d, engine, id.clone()));
                        s.open_model_dropdown = None;
                    });
                    window.refresh();
                })
                .child(div().flex_1().truncate().child(label))
                .when(selected, |d| d.child(div().text_size(px(10.5)).child("✓")))
        };

        let scroll_handle = settings_model_scroll(id_prefix);
        let wheel_handle = scroll_handle.clone();
        let mut menu = div()
            .id(SharedString::from(format!("model-menu-{id_prefix}")))
            .w_full()
            .max_w(px(380.0))
            .max_h(px(210.0))
            .overflow_y_scroll()
            .track_scroll(&scroll_handle)
            .on_scroll_wheel(move |_, window, cx| {
                let max = f32::from(wheel_handle.max_offset().height);
                if max > 0.5 {
                    let mut off = wheel_handle.offset();
                    off.y = px(clamp_scroll_y(f32::from(off.y), max));
                    wheel_handle.set_offset(off);
                }
                cx.stop_propagation();
                window.refresh();
            })
            .p(px(4.0))
            .rounded(px(9.0))
            .bg(alpha(BG_CARD, 0.98))
            .border_1()
            .border_color(alpha(ACCENT_SKY, 0.45))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(pick_row(
                SharedString::from(format!("model-{id_prefix}-default")),
                "Default (CLI)".to_string(),
                current.is_empty(),
                String::new(),
            ));

        for m in models {
            let label = if m.label.is_empty() {
                m.id.clone()
            } else {
                m.label.clone()
            };
            menu = menu.child(pick_row(
                SharedString::from(format!("model-{id_prefix}-{}", m.id)),
                label,
                current == m.id,
                m.id.clone(),
            ));
        }

        if !current.is_empty() && !models.iter().any(|m| m.id == current) {
            menu = menu.child(pick_row(
                SharedString::from(format!("model-{id_prefix}-custom")),
                format!("{current} (custom)"),
                true,
                current.to_string(),
            ));
        }

        box_col = box_col.child(menu);
    }

    box_col
}

fn set_model(d: &mut SettingsValues, engine: ConsoleEngine, id: String) {
    match engine {
        ConsoleEngine::Claude => d.claude_model = id,
        ConsoleEngine::Agy => d.agy_model = id,
    }
}

fn engine_section(settings: &SettingsState, draft: &SettingsValues) -> gpui::Div {
    let mut engines = pill_row();
    for &e in ENGINES {
        engines = engines.child(pill(
            SharedString::from(format!("engine-{}", e.as_str())),
            e.label(),
            draft.engine == e,
            edit_click(move |d| d.engine = e),
        ));
    }
    let claude_empty = settings.claude_models.is_empty();
    let agy_empty = settings.agy_models.is_empty();
    section("Agent engine & models", "Which CLI runs agents, and the default model for each.")
        .child(field_label("ENGINE"))
        .child(engines)
        .child(field_label("CLAUDE MODEL"))
        .child(model_choices(
            ConsoleEngine::Claude,
            &draft.claude_model,
            &settings.claude_models,
        ))
        .when(claude_empty, |d| d.child(hint("Model list not loaded yet.")))
        .child(field_label("AGY MODEL"))
        .child(model_choices(
            ConsoleEngine::Agy,
            &draft.agy_model,
            &settings.agy_models,
        ))
        .when(agy_empty, |d| d.child(hint("Model list not loaded yet.")))
}

fn permission_section(draft: &SettingsValues) -> gpui::Div {
    let mut col = div().w_full().flex().flex_col().gap(px(6.0));
    for &(mode, desc) in PERMISSION_MODES {
        let active = draft.permission_mode == mode;
        let color = match mode {
            PermissionMode::BypassPermissions => ACCENT_RED,
            PermissionMode::Auto => ACCENT_AMBER,
            PermissionMode::AcceptEdits => ACCENT_EMERALD,
        };
        col = col.child(
            div()
                .id(SharedString::from(format!("perm-{mode:?}")))
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(9.0))
                .cursor_pointer()
                .border_1()
                .border_color(if active {
                    alpha(color, 0.55)
                } else {
                    alpha(BORDER_SUBTLE, 0.14)
                })
                .bg(if active {
                    alpha(color, 0.12)
                } else {
                    alpha(BG_PANEL, 0.6)
                })
                .hover(|s| s.bg(alpha(0xFFFFFF, 0.06)))
                .on_click(edit_click(move |d| d.permission_mode = mode))
                .child(
                    div()
                        .flex_none()
                        .w(px(10.0))
                        .h(px(10.0))
                        .rounded(px(5.0))
                        .border_1()
                        .border_color(rgb(color))
                        .when(active, |d| d.bg(rgb(color))),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if active { color } else { TEXT_BODY }))
                        .child(mode.label()),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(TEXT_MUTED))
                        .child(desc),
                ),
        );
    }
    section(
        "Permission mode",
        "How much agents may do without asking. Sessions can override this.",
    )
    .child(col)
}

fn claude_test_section(settings: &SettingsState, sink: &ConsoleSink) -> gpui::Div {
    let running = settings.claude_test == ClaudeTestState::Running;
    let status = match &settings.claude_test {
        ClaudeTestState::Idle => hint("Not tested yet."),
        ClaudeTestState::Running => hint("Testing…"),
        ClaudeTestState::Ok(msg) => div()
            .flex()
            .gap(px(6.0))
            .items_center()
            .child(badge("OK", ACCENT_EMERALD))
            .child(hint(msg.clone())),
        ClaudeTestState::Failed(msg) => div()
            .flex()
            .gap(px(6.0))
            .items_center()
            .child(badge("FAILED", ACCENT_RED))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(ACCENT_RED))
                    .child(msg.clone()),
            ),
    };
    section("Test claude", "Runs a tiny prompt through the claude CLI to confirm it is signed in.")
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(button(
                    "settings-test-claude",
                    if running { "Testing…" } else { "Test" },
                    Some(ACCENT_SKY),
                    running,
                    emit_click(sink, ConsoleEvent::TestClaude),
                ))
                .child(status),
        )
}

fn programs_section(settings: &SettingsState, sink: &ConsoleSink) -> gpui::Div {
    let missing_required = settings
        .checks
        .iter()
        .filter(|c| c.required && c.found.is_none())
        .count();
    let mut sec = section(
        "Programs",
        "Programs Relie relies on. Required ones must be on PATH.",
    )
    .child(
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(button(
                "settings-refresh-checks",
                "Re-check",
                Some(ACCENT_SKY),
                false,
                emit_click(sink, ConsoleEvent::RefreshProgramChecks),
            ))
            .when(!settings.checks.is_empty(), |d| {
                d.child(if missing_required == 0 {
                    badge("ALL REQUIRED FOUND", ACCENT_EMERALD)
                } else {
                    badge(format!("{missing_required} REQUIRED MISSING"), ACCENT_RED)
                })
            }),
    );
    if settings.checks.is_empty() {
        return sec.child(hint("No checks loaded yet. Press Re-check."));
    }
    for c in &settings.checks {
        let (state, color) = match (&c.found, c.required) {
            (Some(_), _) => ("found", ACCENT_EMERALD),
            (None, true) => ("missing", ACCENT_RED),
            (None, false) => ("optional", ACCENT_AMBER),
        };
        sec = sec.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(9.0))
                .bg(alpha(BG_PANEL, 0.6))
                .border_1()
                .border_color(alpha(BORDER_SUBTLE, 0.12))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(c.name.clone()),
                        )
                        .child(badge(state, color))
                        .when(c.required, |d| d.child(badge("required", TEXT_MUTED)))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(11.0))
                                .text_color(rgb(TEXT_MUTED))
                                .overflow_hidden()
                                .child(c.found.clone().unwrap_or_default()),
                        ),
                )
                .when(!c.what.is_empty(), |d| d.child(hint(c.what.clone())))
                .when(c.found.is_none() && !c.install.is_empty(), |d| {
                    d.child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(11.0))
                            .text_color(rgb(ACCENT_AMBER))
                            .child(format!("install: {}", c.install)),
                    )
                }),
        );
    }
    sec
}

fn voice_keys_section(settings: &SettingsState, ui: &SettingsUiState, sink: &ConsoleSink) -> gpui::Div {
    let mut sec = section(
        "Voice API keys",
        "Saved keys are stored in the workspace secrets; environment keys are read-only here.",
    );
    for &provider in VOICE_KEY_PROVIDERS {
        let status = settings.voice_keys.iter().find(|k| k.provider == provider);
        let configured = status.map(|s| s.configured).unwrap_or(false);
        let source = status.and_then(|s| s.source.clone());
        let input = ui.voice_key(provider).to_string();
        let focused = ui.focused == SettingsField::VoiceKey(provider.to_string());
        let save_sink = sink.clone();
        let p = provider.to_string();
        sec = sec.child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .w(px(80.0))
                        .flex_none()
                        .font_family("Consolas")
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT_PRIMARY))
                        .child(provider),
                )
                .child(if configured {
                    badge(
                        format!("set · {}", source.clone().unwrap_or_else(|| "saved".into())),
                        ACCENT_EMERALD,
                    )
                } else {
                    badge("not set", TEXT_FAINT)
                })
                .child(text_input(
                    SharedString::from(format!("voice-key-{provider}")),
                    &input,
                    "Paste key, Enter to save",
                    focused,
                    true,
                    SettingsField::VoiceKey(provider.to_string()),
                ))
                .child(button(
                    SharedString::from(format!("voice-key-save-{provider}")),
                    "Save",
                    Some(ACCENT_SKY),
                    input.trim().is_empty(),
                    move |_, window, _| {
                        with_ui(|s| s.submit_voice_key(&p, &save_sink));
                        window.refresh();
                    },
                ))
                .child(button(
                    SharedString::from(format!("voice-key-clear-{provider}")),
                    "Forget",
                    Some(ACCENT_RED),
                    !(configured && source.as_deref() == Some("saved")),
                    emit_click(
                        sink,
                        ConsoleEvent::ClearVoiceKey {
                            provider: provider.to_string(),
                        },
                    ),
                )),
        );
    }
    sec
}

fn voice_section(draft: &SettingsValues, ui: &SettingsUiState) -> gpui::Div {
    let mut langs = pill_row();
    for &(id, label) in VOICE_LANGS {
        langs = langs.child(pill(
            SharedString::from(format!("voice-lang-{id}")),
            label,
            draft.voice_lang == id,
            edit_click(move |d| d.voice_lang = id.to_string()),
        ));
    }
    let mut stt = pill_row();
    for &(id, label) in STT_PROVIDERS {
        stt = stt.child(pill(
            SharedString::from(format!("stt-{id}")),
            label,
            draft.stt_provider == id,
            edit_click(move |d| d.stt_provider = id.to_string()),
        ));
    }
    let mut tts = pill_row();
    for &(id, label) in TTS_PROVIDERS {
        tts = tts.child(pill(
            SharedString::from(format!("tts-{id}")),
            label,
            draft.tts_provider == id,
            edit_click(move |d| {
                d.tts_provider = id.to_string();
                if id != "off" {
                    d.tts_providers = vec![id.to_string()];
                }
            }),
        ));
    }
    let rate = draft.tts_rate;
    section("Voice", "Speech recognition and the voice that reads replies.")
        .child(field_label("LANGUAGE"))
        .child(langs)
        .child(field_label("SPEECH-TO-TEXT"))
        .child(stt)
        .child(field_label("TEXT-TO-SPEECH"))
        .child(tts)
        .child(field_label("VOICE"))
        .child(text_input(
            "settings-tts-voice",
            &draft.tts_voice,
            "Provider default",
            ui.focused == SettingsField::TtsVoice,
            false,
            SettingsField::TtsVoice,
        ))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT_BODY))
                        .child("Speech rate"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(button(
                            "tts-rate-dec",
                            "−",
                            None,
                            rate <= 0.5,
                            edit_click(|d| d.tts_rate = round_rate(d.tts_rate - 0.1).max(0.5)),
                        ))
                        .child(
                            div()
                                .min_w(px(48.0))
                                .flex()
                                .justify_center()
                                .font_family("Consolas")
                                .text_size(px(12.0))
                                .child(format!("{rate:.1}×")),
                        )
                        .child(button(
                            "tts-rate-inc",
                            "+",
                            None,
                            rate >= 2.0,
                            edit_click(|d| d.tts_rate = round_rate(d.tts_rate + 0.1).min(2.0)),
                        )),
                ),
        )
}

fn round_rate(r: f32) -> f32 {
    (r * 10.0).round() / 10.0
}

fn format_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

struct LocalModelSizeHints {
    fp32: &'static str,
    fp16: &'static str,
    int8: &'static str,
}

impl LocalModelSizeHints {
    fn for_variant(&self, v: &str) -> &'static str {
        match v {
            "fp32" => self.fp32,
            "fp16" => self.fp16,
            _ => self.int8,
        }
    }
}

fn local_model_card(
    model: LocalVoiceModel,
    title: &'static str,
    selected: Option<&str>,
    status: Option<&LocalModelStatus>,
    hints: LocalModelSizeHints,
    sink: &ConsoleSink,
    on_select: impl Fn(&mut SettingsValues, &str) + Clone + 'static,
) -> gpui::Div {
    let model_id = match model {
        LocalVoiceModel::Parakeet => "parakeet",
        LocalVoiceModel::Kokoro => "kokoro",
    };
    let selected = match selected.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v @ ("auto" | "int8" | "fp16" | "fp32")) => v,
        _ => "auto",
    };
    let recommended = status
        .and_then(|s| s.recommended_variant.as_deref())
        .filter(|s| matches!(*s, "int8" | "fp16" | "fp32"))
        .unwrap_or("int8");
    let effective = if selected == "auto" {
        status
            .and_then(|s| s.active_variant.as_deref())
            .filter(|s| matches!(*s, "int8" | "fp16" | "fp32"))
            .unwrap_or(recommended)
    } else {
        selected
    };
    let variant_installed = status
        .map(|st| match st.variants.as_ref() {
            Some(vs) => match effective {
                "fp32" => vs.fp32.as_ref().is_some_and(|v| v.installed),
                "fp16" => vs.fp16.as_ref().is_some_and(|v| v.installed),
                _ => vs.int8.as_ref().is_some_and(|v| v.installed),
            },
            None => st.installed,
        })
        .unwrap_or(false);
    let variant_loaded = status
        .map(|st| {
            st.loaded
                && st
                    .loaded_variant
                    .as_deref()
                    .map_or(true, |lv| lv == effective)
        })
        .unwrap_or(false);
    let is_downloading = status.is_some_and(|s| s.downloading);

    let hw_line = match status {
        Some(st) => {
            let hw = match st.gpu_name.as_deref() {
                Some(gpu) => format!("GPU: {gpu} ({} MB)", st.gpu_vram_mb.unwrap_or(0)),
                None => "No dedicated GPU (CPU · INT8 recommended)".to_string(),
            };
            let state = if variant_installed {
                if variant_loaded {
                    format!(
                        " · Ready ({} · {})",
                        effective.to_uppercase(),
                        st.execution_provider.as_deref().unwrap_or("CPU")
                    )
                } else {
                    format!(" · {} downloaded (loads on first use)", effective.to_uppercase())
                }
            } else {
                format!(
                    " · {} not downloaded ({})",
                    effective.to_uppercase(),
                    hints.for_variant(effective)
                )
            };
            format!("{hw}{state}")
        }
        None => "Checking hardware…".to_string(),
    };

    let auto_label = format!("Auto ({})", recommended.to_uppercase());
    let variant_choices: [(&str, String); 4] = [
        ("auto", auto_label),
        ("int8", "INT8".to_string()),
        ("fp16", "FP16".to_string()),
        ("fp32", "FP32".to_string()),
    ];
    let mut variant_pills = pill_row();
    for (id, label) in variant_choices {
        let on_select = on_select.clone();
        variant_pills = variant_pills.child(pill(
            SharedString::from(format!("local-model-{model_id}-var-{id}")),
            label,
            selected == id,
            edit_click(move |d| on_select(d, id)),
        ));
    }

    let mut card = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(10.0))
        .rounded(px(8.0))
        .bg(alpha(0xFFFFFF, 0.03))
        .border_1()
        .border_color(alpha(BORDER_SUBTLE, 0.14))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(title),
                        )
                        .child(hint(hw_line)),
                )
                .when(!variant_installed || is_downloading, |d| {
                    let label = if is_downloading {
                        "Downloading…".to_string()
                    } else {
                        format!("Download {}", effective.to_uppercase())
                    };
                    d.child(button(
                        SharedString::from(format!("local-model-{model_id}-download")),
                        label,
                        Some(ACCENT_SKY),
                        is_downloading,
                        emit_click(
                            sink,
                            ConsoleEvent::InstallLocalVoiceModel {
                                model,
                                variant: Some(effective.to_string()),
                            },
                        ),
                    ))
                }),
        )
        .child(variant_pills);

    if is_downloading {
        let prog = status.and_then(|s| s.progress.as_ref());
        let stage = prog
            .map(|p| p.stage.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Starting download…");
        let pct = prog.map(|p| p.percent.min(100)).unwrap_or(0);
        let bytes_label = match prog {
            Some(p) if p.bytes_total.is_some_and(|t| t > 0) => format!(
                "{} / {} · {pct}%",
                format_mb(p.bytes_done),
                format_mb(p.bytes_total.unwrap_or(0))
            ),
            _ => format!("{pct}%"),
        };
        card = card.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(10.5))
                        .text_color(rgb(TEXT_MUTED))
                        .child(stage.to_string())
                        .child(div().font_family("Consolas").child(bytes_label)),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(6.0))
                        .rounded_full()
                        .bg(rgb(BG_PANEL))
                        .border_1()
                        .border_color(alpha(BORDER_SUBTLE, 0.16))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative((pct.max(2) as f32) / 100.0))
                                .bg(rgb(ACCENT_SKY)),
                        ),
                ),
        );
    }

    if let Some(err) = status.and_then(|s| s.error.as_deref()).filter(|e| !e.is_empty()) {
        card = card.child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(ACCENT_RED))
                .child(err.to_string()),
        );
    }

    card
}

fn local_models_section(
    draft: &SettingsValues,
    settings: &SettingsState,
    sink: &ConsoleSink,
) -> gpui::Div {
    section(
        "Local voice models",
        "On-demand offline models. Auto uses the recommended precision for your hardware.",
    )
    .child(local_model_card(
        LocalVoiceModel::Parakeet,
        "Parakeet TDT 0.6B v3 (Local speech-to-text)",
        draft.stt_variant.as_deref(),
        settings.parakeet_status.as_ref(),
        LocalModelSizeHints {
            fp32: "~2.5 GB · ~2.7 GB VRAM",
            fp16: "~1.25 GB · ~1.4 GB VRAM",
            int8: "~640 MB · CPU / low-RAM",
        },
        sink,
        |d, v| d.stt_variant = Some(v.to_string()),
    ))
    .child(local_model_card(
        LocalVoiceModel::Kokoro,
        "Kokoro-82M (Local text-to-speech)",
        draft.tts_variant.as_deref(),
        settings.kokoro_status.as_ref(),
        LocalModelSizeHints {
            fp32: "~340 MB · GPU/CPU",
            fp16: "~170 MB · GPU/CPU",
            int8: "~115 MB · CPU / low-RAM",
        },
        sink,
        |d, v| d.tts_variant = Some(v.to_string()),
    ))
    .child(
        div().flex().child(button(
            "local-models-refresh",
            "Refresh hardware & model status",
            None,
            false,
            emit_click(sink, ConsoleEvent::RefreshLocalVoiceModels),
        )),
    )
}

fn talking_section(draft: &SettingsValues) -> gpui::Div {
    let engine = draft
        .talking_engine
        .as_deref()
        .map(ConsoleEngine::parse)
        .unwrap_or(ConsoleEngine::Claude);
    let mut engines = pill_row();
    for &e in ENGINES {
        engines = engines.child(pill(
            SharedString::from(format!("talking-engine-{}", e.as_str())),
            e.label(),
            draft.talking_enabled && engine == e,
            edit_click(move |d| {
                d.talking_enabled = true;
                d.talking_engine = Some(e.as_str().to_string());
            }),
        ));
    }
    section("Talking Agent", "Narrate events out loud, written by the chosen engine.")
        .child(toggle(
            "talking-enabled",
            "Auto-narrate events",
            draft.talking_enabled,
            |d, on| d.talking_enabled = on,
        ))
        .when(draft.talking_enabled, |d| {
            d.child(field_label("NARRATION ENGINE")).child(engines)
        })
}

fn plugins_section(model: &ConsoleModel, sink: &ConsoleSink) -> gpui::Div {
    let plugins = &model.system.plugins.plugins;
    let mut sec = section(
        "Plugins",
        "Installed plugins add skills and tools for agents. Disable one to hide it from prompts.",
    )
    .child(
        div()
            .flex()
            .gap(px(6.0))
            .child(button(
                "settings-open-plugins",
                "Manage plugins",
                Some(ACCENT_SKY),
                false,
                emit_click(
                    sink,
                    ConsoleEvent::TargetChanged(ConsoleTarget::Hub(ConsoleTab::Plugins)),
                ),
            ))
            .child(button(
                "settings-open-mcps",
                "MCP servers",
                None,
                false,
                emit_click(
                    sink,
                    ConsoleEvent::TargetChanged(ConsoleTarget::Hub(ConsoleTab::Mcps)),
                ),
            )),
    );
    if plugins.is_empty() {
        return sec.child(hint("No plugins loaded. Open Manage plugins to install or refresh."));
    }
    for p in plugins {
        let configured = p.configured;
        sec = sec.child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(9.0))
                .bg(alpha(BG_PANEL, 0.6))
                .border_1()
                .border_color(alpha(BORDER_SUBTLE, 0.12))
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
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .child(p.name.clone()),
                                )
                                .when_some(p.version.clone(), |d, v| d.child(badge(v, TEXT_MUTED)))
                                .when(p.private, |d| d.child(badge("private", ACCENT_AMBER)))
                                .when(configured == Some(false), |d| {
                                    d.child(badge("needs config", ACCENT_RED))
                                }),
                        )
                        .when_some(p.description.clone(), |d, desc| {
                            d.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(TEXT_MUTED))
                                    .overflow_hidden()
                                    .child(desc),
                            )
                        }),
                )
                .child(pill(
                    SharedString::from(format!("settings-plugin-{}", p.name)),
                    if p.enabled { "Enabled" } else { "Disabled" },
                    p.enabled,
                    emit_click(
                        sink,
                        ConsoleEvent::TogglePlugin {
                            name: p.name.clone(),
                            enabled: !p.enabled,
                        },
                    ),
                )),
        );
    }
    sec
}

fn save_bar(ui: &SettingsUiState, settings: &SettingsState, sink: &ConsoleSink) -> gpui::Div {
    let dirty = ui.is_dirty();
    let draft = ui.draft();
    let save_sink = sink.clone();
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .bg(alpha(if dirty { ACCENT_AMBER } else { BG_CARD }, if dirty { 0.1 } else { 0.8 }))
        .border_1()
        .border_color(alpha(
            if dirty { ACCENT_AMBER } else { BORDER_SUBTLE },
            if dirty { 0.4 } else { 0.14 },
        ))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(if dirty { ACCENT_AMBER } else { TEXT_MUTED }))
                .child(if settings.saving {
                    "Saving…"
                } else if dirty {
                    "Unsaved changes (Ctrl+S to save)"
                } else {
                    "All changes saved"
                }),
        )
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(button(
                    "settings-revert",
                    "Revert",
                    None,
                    !dirty,
                    ui_click(|s| s.revert()),
                ))
                .child(button(
                    "settings-save",
                    "Save",
                    Some(ACCENT_EMERALD),
                    !dirty || settings.saving,
                    move |_, window, _| {
                        save_sink.emit(ConsoleEvent::SaveSettings(draft.clone()));
                        window.refresh();
                    },
                )),
        )
}

// ───────────────────────────── Settings panel ─────────────────────────────

fn tab_body(
    tab: SettingsTab,
    model: &ConsoleModel,
    sink: &ConsoleSink,
    ui: &SettingsUiState,
) -> gpui::Div {
    let settings = &model.settings;
    let d = ui.draft();
    let col = div().w_full().flex().flex_col().gap(px(12.0));
    match tab {
        SettingsTab::General => col
            .child(workspace_section(settings, ui, sink))
            .child(
                section("Work clock", "Focus blocks, breaks and how long pause prompts wait.")
                    .child(stepper("work-min", "Work block", d.work_min, "min", 5, 5, 180, |v| &mut v.work_min))
                    .child(stepper("pause-min", "Pause", d.pause_min, "min", 1, 1, 60, |v| &mut v.pause_min))
                    .child(stepper("snooze-min", "Snooze", d.snooze_min, "min", 1, 1, 60, |v| &mut v.snooze_min))
                    .child(stepper("grace-min", "Prompt waits", d.grace_min, "min", 1, 1, 30, |v| &mut v.grace_min)),
            ),
        SettingsTab::Agents => col
            .child(engine_section(settings, &d))
            .child(permission_section(&d))
            .child(
                section("Agent idle limit", "Minutes without output before an agent is stopped.")
                    .child(stepper(
                        "agent-timeout",
                        "Idle limit",
                        d.agent_timeout_min,
                        "min",
                        5,
                        5,
                        240,
                        |v| &mut v.agent_timeout_min,
                    )),
            )
            .child(claude_test_section(settings, sink)),
        SettingsTab::Voice => col
            .child(voice_section(&d, ui))
            .child(local_models_section(&d, settings, sink))
            .child(talking_section(&d))
            .child(voice_keys_section(settings, ui, sink)),
        SettingsTab::Learn => col.child(
            section("Study cards", "Spaced-repetition budgets for study sessions.")
                .child(stepper("new-per-day", "New cards per day", d.new_per_day, "", 1, 0, 200, |v| &mut v.new_per_day))
                .child(stepper("new-per-session", "New cards per session", d.new_per_session, "", 1, 0, 50, |v| &mut v.new_per_session))
                .child(stepper("session-cards", "Cards per session", d.session_cards, "", 1, 1, 100, |v| &mut v.session_cards)),
        ),
        SettingsTab::Integrations => col
            .child(plugins_section(model, sink))
            .child(
                section(
                    "Connected services",
                    "Jira, Google Drive and Telegram are configured from their plugin's settings.",
                ),
            ),
        SettingsTab::Programs => col.child(programs_section(settings, sink)).child(
            section("First-run setup", "Walk through the setup wizard again.").child(
                div().flex().child(button(
                    "settings-open-setup",
                    "Open Setup Wizard",
                    Some(ACCENT_SKY),
                    false,
                    {
                        let sink = sink.clone();
                        move |_, window, _| {
                            with_ui(|s| {
                                s.wizard_step = WizardStep::Welcome;
                                s.wizard_finished = false;
                            });
                            sink.emit(ConsoleEvent::TargetChanged(ConsoleTarget::Setup));
                            window.refresh();
                        }
                    },
                )),
            ),
        ),
    }
}

/// Renders the multi-tab Settings panel (`General`, `Agents`, `Voice`, `Learn`, `Integrations`, `Programs`).
pub fn render_settings_panel(model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    let ui = snapshot(model);
    let active = ui.tab.unwrap_or(model.settings.tab);

    let mut tabs = div()
        .w_full()
        .flex()
        .flex_wrap()
        .gap(px(6.0))
        .pb(px(10.0))
        .border_b_1()
        .border_color(alpha(BORDER_SUBTLE, 0.16));
    for &t in SettingsTab::ALL {
        tabs = tabs.child(pill(
            SharedString::from(format!("settings-tab-{}", t.id())),
            t.label(),
            t == active,
            ui_click(move |s| {
                s.tab = Some(t);
                s.focused = SettingsField::None;
            }),
        ));
    }

    let header = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_PRIMARY))
                        .child("Settings"),
                )
                .child(hint(format!("Workspace: {}", model.settings.workspace))),
        )
        .when(model.settings.first_run, |d| d.child(badge("FIRST RUN", ACCENT_AMBER)));

    div()
        .size_full()
        .flex()
        .flex_col()
        .text_color(rgb(TEXT_BODY))
        .child(
            div()
                .flex_none()
                .px(px(16.0))
                .pt(px(16.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(header)
                .child(tabs),
        )
        .child(
            div()
                .id(SharedString::from(format!("settings-scroll-{}", active.id())))
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .p(px(16.0))
                .child(tab_body(active, model, sink, &ui)),
        )
        .child(
            div()
                .flex_none()
                .px(px(16.0))
                .pb(px(14.0))
                .child(save_bar(&ui, &model.settings, sink)),
        )
        .into_any_element()
}

// ───────────────────────────── Setup Wizard ─────────────────────────────

fn wizard_progress(step: WizardStep) -> gpui::Div {
    let mut row = div().w_full().flex().items_center().gap(px(6.0));
    for (i, &s) in WizardStep::ALL.iter().enumerate() {
        let done = i < step.index();
        let current = s == step;
        let color = if current {
            ACCENT_SKY
        } else if done {
            ACCENT_EMERALD
        } else {
            TEXT_FAINT
        };
        row = row.child(
            div()
                .id(SharedString::from(format!("wizard-step-{i}")))
                .flex()
                .items_center()
                .gap(px(5.0))
                .when(done, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .on_click(ui_click(move |u| u.wizard_step = s))
                })
                .child(
                    div()
                        .w(px(18.0))
                        .h(px(18.0))
                        .rounded(px(9.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_color(rgb(color))
                        .when(current || done, |d| d.bg(alpha(color, 0.2)))
                        .text_size(px(10.0))
                        .text_color(rgb(color))
                        .child(if done { "✓".to_string() } else { (i + 1).to_string() }),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(if current { TEXT_PRIMARY } else { TEXT_MUTED }))
                        .child(s.label()),
                ),
        );
        if i + 1 < WizardStep::ALL.len() {
            row = row.child(div().flex_1().h(px(1.0)).bg(alpha(BORDER_SUBTLE, 0.2)));
        }
    }
    row
}

fn summary_row(label: &str, value: impl Into<SharedString>) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .gap(px(10.0))
        .child(
            div()
                .w(px(140.0))
                .flex_none()
                .text_size(px(11.0))
                .text_color(rgb(TEXT_MUTED))
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .font_family("Consolas")
                .text_size(px(12.0))
                .text_color(rgb(TEXT_PRIMARY))
                .overflow_hidden()
                .child(value.into()),
        )
}

fn wizard_body(step: WizardStep, model: &ConsoleModel, sink: &ConsoleSink, ui: &SettingsUiState) -> gpui::Div {
    let settings = &model.settings;
    let d = ui.draft();
    let col = div().w_full().flex().flex_col().gap(px(12.0));
    match step {
        WizardStep::Welcome => col.child(
            section(
                "Welcome to Relie",
                "A few quick steps: pick a workspace folder, check the programs Relie needs, choose \
                 how agents run, and optionally set up voice. Everything can be changed later in \
                 Settings.",
            )
            .child(summary_row(
                "Workspace",
                if settings.workspace.is_empty() {
                    "(not set)".to_string()
                } else {
                    settings.workspace.clone()
                },
            ))
            .child(summary_row("Mode", if settings.first_run { "First run" } else { "Re-running setup" })),
        ),
        WizardStep::Workspace => col.child(workspace_section(settings, ui, sink)),
        WizardStep::Programs => col.child(programs_section(settings, sink)),
        WizardStep::Agent => col
            .child(engine_section(settings, &d))
            .child(permission_section(&d))
            .child(claude_test_section(settings, sink)),
        WizardStep::Voice => col
            .child(hint("Optional. Local providers (Parakeet / Kokoro) need no keys."))
            .child(voice_section(&d, ui))
            .child(voice_keys_section(settings, ui, sink)),
        WizardStep::Finish => {
            let missing = settings
                .checks
                .iter()
                .filter(|c| c.required && c.found.is_none())
                .map(|c| c.name.clone())
                .collect::<Vec<_>>();
            let claude = match &settings.claude_test {
                ClaudeTestState::Ok(_) => "OK".to_string(),
                ClaudeTestState::Failed(m) => format!("failed: {m}"),
                ClaudeTestState::Running => "testing…".to_string(),
                ClaudeTestState::Idle => "not tested".to_string(),
            };
            let model_id = match d.engine {
                ConsoleEngine::Claude => d.claude_model.clone(),
                ConsoleEngine::Agy => d.agy_model.clone(),
            };
            let mut sec = section("Ready", "Review your choices, then finish setup.")
                .child(summary_row(
                    "Workspace",
                    settings
                        .next_workspace
                        .clone()
                        .unwrap_or_else(|| settings.workspace.clone()),
                ))
                .child(summary_row("Engine", d.engine.label()))
                .child(summary_row(
                    "Model",
                    if model_id.is_empty() { "default".to_string() } else { model_id },
                ))
                .child(summary_row("Permission mode", d.permission_mode.label()))
                .child(summary_row("Claude test", claude))
                .child(summary_row(
                    "Voice",
                    format!("{} · STT {} · TTS {}", d.voice_lang, d.stt_provider, d.tts_provider),
                ));
            if !missing.is_empty() {
                sec = sec.child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(badge("MISSING", ACCENT_RED))
                        .child(hint(format!(
                            "Required programs not found: {}. You can finish now and install them later.",
                            missing.join(", ")
                        ))),
                );
            }
            if ui.wizard_finished {
                sec = sec.child(badge("SETUP COMPLETE", ACCENT_EMERALD));
            }
            col.child(sec)
        }
    }
}

/// Renders the first-run / manual Setup Wizard view.
pub fn render_setup_wizard(model: &ConsoleModel, sink: &ConsoleSink) -> AnyElement {
    let ui = snapshot(model);
    let step = ui.wizard_step;
    let total = WizardStep::ALL.len();
    let claude_ok = matches!(model.settings.claude_test, ClaudeTestState::Ok(_));

    let finish_sink = sink.clone();
    let skip_sink = sink.clone();
    let primary = if step == WizardStep::Finish {
        button(
            "wizard-finish",
            if ui.wizard_finished { "Open Settings" } else { "Finish setup" },
            Some(ACCENT_EMERALD),
            model.settings.saving,
            move |_, window, _| {
                let finished = with_ui(|s| {
                    let was = s.wizard_finished;
                    if !was {
                        s.save(&finish_sink);
                        s.wizard_finished = true;
                    }
                    was
                });
                if finished {
                    finish_sink.emit(ConsoleEvent::TargetChanged(ConsoleTarget::Hub(
                        ConsoleTab::Settings,
                    )));
                } else {
                    finish_sink.emit(ConsoleEvent::CompleteSetup);
                }
                window.refresh();
            },
        )
    } else {
        button(
            "wizard-next",
            if step == WizardStep::Welcome { "Get started" } else { "Next" },
            Some(ACCENT_SKY),
            false,
            ui_click(|s| {
                s.focused = SettingsField::None;
                s.wizard_step = s.wizard_step.next();
            }),
        )
    };

    let mut nav_left = div().flex().items_center().gap(px(8.0));
    if step != WizardStep::Welcome {
        nav_left = nav_left.child(button(
            "wizard-back",
            "Back",
            None,
            false,
            ui_click(|s| {
                s.focused = SettingsField::None;
                s.wizard_step = s.wizard_step.prev();
            }),
        ));
    }
    if step == WizardStep::Agent && !claude_ok {
        nav_left = nav_left.child(hint("Press Test to confirm claude works, or continue and set it up later."));
    }

    let header = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_PRIMARY))
                        .child("Relie Setup"),
                )
                .child(hint(format!(
                    "Step {} of {total}: {}",
                    step.index() + 1,
                    step.label()
                ))),
        )
        .when(!ui.wizard_finished, |d| {
            d.child(button(
                "wizard-skip",
                "Skip setup",
                None,
                false,
                move |_, window, _| {
                    skip_sink.emit(ConsoleEvent::CompleteSetup);
                    skip_sink.emit(ConsoleEvent::TargetChanged(ConsoleTarget::Hub(
                        ConsoleTab::Settings,
                    )));
                    with_ui(|s| s.wizard_finished = true);
                    window.refresh();
                },
            ))
        });

    div()
        .size_full()
        .flex()
        .flex_col()
        .text_color(rgb(TEXT_BODY))
        .child(
            div()
                .flex_none()
                .px(px(20.0))
                .pt(px(18.0))
                .pb(px(12.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .border_b_1()
                .border_color(alpha(BORDER_SUBTLE, 0.16))
                .child(header)
                .child(wizard_progress(step)),
        )
        .child(
            div()
                .id(SharedString::from(format!("wizard-scroll-{}", step.index())))
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .px(px(20.0))
                .py(px(16.0))
                .child(wizard_body(step, model, sink, &ui)),
        )
        .child(
            div()
                .flex_none()
                .px(px(20.0))
                .py(px(12.0))
                .border_t_1()
                .border_color(alpha(BORDER_SUBTLE, 0.16))
                .flex()
                .items_center()
                .justify_between()
                .child(nav_left)
                .child(primary),
        )
        .into_any_element()
}

// ───────────────────────────── tests ─────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wizard_steps_walk_forward_and_back() {
        assert_eq!(WizardStep::Welcome.next(), WizardStep::Workspace);
        assert_eq!(WizardStep::Finish.next(), WizardStep::Finish);
        assert_eq!(WizardStep::Welcome.prev(), WizardStep::Welcome);
        assert_eq!(WizardStep::Finish.prev(), WizardStep::Voice);
    }

    #[test]
    fn draft_syncs_edits_and_saves_through_sink() {
        let (sink, rx) = ConsoleSink::channel();
        let mut settings = SettingsState::default();
        let mut ui = SettingsUiState::default();
        ui.sync(&settings);
        assert!(!ui.is_dirty());

        ui.edit(|d| d.engine = ConsoleEngine::Agy);
        assert!(ui.is_dirty());
        assert!(ui.handle_key("s", Some("s"), true, false, false, &sink));
        match rx.try_recv().unwrap() {
            ConsoleEvent::SaveSettings(v) => assert_eq!(v.engine, ConsoleEngine::Agy),
            other => panic!("unexpected {other:?}"),
        }

        // Host echoes the saved values back: draft re-seeds and is clean.
        settings.values.engine = ConsoleEngine::Agy;
        ui.sync(&settings);
        assert!(!ui.is_dirty());
    }

    #[test]
    fn workspace_and_voice_key_inputs_emit_events() {
        let (sink, rx) = ConsoleSink::channel();
        let mut ui = SettingsUiState::default();
        ui.focused = SettingsField::Workspace;
        for c in ["C", ":", "/", "w"] {
            assert!(ui.handle_key(c, Some(c), false, false, false, &sink));
        }
        assert!(ui.handle_key("enter", None, false, false, false, &sink));
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::SetWorkspace { path: "C:/w".into() }
        );
        assert_eq!(ui.focused, SettingsField::None);

        ui.focused = SettingsField::VoiceKey("groq".into());
        assert!(ui.handle_key("k", Some("k"), false, false, false, &sink));
        assert!(ui.handle_key("enter", None, false, false, false, &sink));
        assert_eq!(
            rx.try_recv().unwrap(),
            ConsoleEvent::SaveVoiceKey {
                provider: "groq".into(),
                value: "k".into()
            }
        );
        assert_eq!(ui.voice_key("groq"), "");
    }

    #[test]
    fn settings_paste_and_dropdown_escape() {
        let (sink, _rx) = ConsoleSink::channel();
        let mut ui = SettingsUiState::default();
        ui.open_model_dropdown = Some(ConsoleEngine::Agy);
        assert!(ui.handle_key("escape", None, false, false, false, &sink));
        assert_eq!(ui.open_model_dropdown, None);

        ui.focused = SettingsField::Workspace;
        assert!(ui.paste_text("C:\\Users\\jorge\\ws\n"));
        assert_eq!(ui.workspace_input, "C:\\Users\\jorge\\ws");

        ui.focused = SettingsField::VoiceKey("openai".into());
        assert!(ui.paste_text("sk-123"));
        assert_eq!(ui.voice_key("openai"), "sk-123");
    }
}
