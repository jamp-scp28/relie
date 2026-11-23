//! Native island model: the state, actions and HTTP client behind the floating `island` pill,
//! with no dependency on any UI toolkit.
//!
//! Today the island is a WebView2 page (`ui/app/island/page.tsx`). This module copies that
//! page's behaviour into plain Rust so a native window (GPUI, raw Win32...) can render it
//! without re-deriving the rules:
//! - [`IslandState`] holds what the page keeps in React state (voice phase, DND, approvals,
//!   guide, Point & Ask).
//! - [`IslandAction`] lists everything that can change it: hotkey edges from `main.rs`, server
//!   events from `/api/events`, and the user's clicks.
//! - [`IslandState::apply`] is the reducer. It returns [`IslandEffect`]s (HTTP calls, resize)
//!   for the host to run, so the state logic is pure and unit-testable.
//! - [`IslandClient`] runs those effects against the local Relie API (`x-relie-token` auth).
//!
//! Nothing here is wired into the shell yet; the WebView island stays the live one.
#![allow(dead_code)]

use serde::Deserialize;
use serde_json::{json, Value};

/// Collapsed pill size in logical pixels (same as the web island).
pub const COLLAPSED_SIZE: (u32, u32) = (84, 80);
/// Width of the expanded island and the height range its content may take.
pub const EXPANDED_WIDTH: u32 = 280;
pub const EXPANDED_MIN_HEIGHT: u32 = 80;
pub const EXPANDED_MAX_HEIGHT: u32 = 440;
/// A `Ctrl+Alt+S` press held at least this long is push-to-talk; shorter is a tap (Point & Ask).
pub const PTT_HOLD_MS: u64 = 240;

/// Voice pipeline phase, as sent in `voice_state` events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VoicePhase {
    #[default]
    Idle,
    Listening,
    Thinking,
    Speaking,
    PointAsk,
}

impl VoicePhase {
    /// Unknown or missing states read as `Idle`, like the web island does.
    pub fn parse(s: &str) -> Self {
        match s {
            "listening" => Self::Listening,
            "thinking" => Self::Thinking,
            "speaking" => Self::Speaking,
            "point_ask" => Self::PointAsk,
            _ => Self::Idle,
        }
    }
}

/// The robot face's expression (`RobotFace.tsx` modes the island uses).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaceMode {
    Idle,
    Listening,
    Thinking,
    Speaking,
    Alert,
    Happy,
    Worried,
}

/// One pending tool approval from `GET /api/approvals`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApproval {
    pub id: String,
    #[serde(default, alias = "session")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
}

impl PendingApproval {
    /// The card's one-line label: summary, else prompt, else tool, else id.
    pub fn label(&self) -> &str {
        [&self.summary, &self.prompt, &self.tool]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .find(|s| !s.trim().is_empty())
            .unwrap_or(&self.id)
    }
}

/// The active walkthrough step from `GET /api/guide` or a `guide` event.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveGuide {
    #[serde(default)]
    pub step_key: String,
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub step: u32,
    #[serde(default)]
    pub total: u32,
    /// 0 = full beacon + Keep/Skip, 1 = subtle hint, 2 = solo (hidden unless forced).
    #[serde(default)]
    pub level: i64,
    #[serde(default)]
    pub force: bool,
}

impl ActiveGuide {
    pub fn visible(&self) -> bool {
        self.level < 2 || self.force
    }
}

/// A control seen near the cursor, from `relie_server::capture_screen_context()`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenControl {
    #[serde(default)]
    pub class_name: String,
    #[serde(default)]
    pub text: String,
}

/// What Point & Ask knows about the screen when it opened.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenContext {
    #[serde(default)]
    pub window_title: String,
    #[serde(default)]
    pub process_name: String,
    #[serde(default)]
    pub cursor_x: i32,
    #[serde(default)]
    pub cursor_y: i32,
    #[serde(default)]
    pub cursor_text: String,
    #[serde(default)]
    pub redacted: bool,
    #[serde(default)]
    pub controls: Vec<ScreenControl>,
}

impl ScreenContext {
    /// Reads `capture_screen_context()` output; anything unreadable becomes "no context".
    pub fn from_value(v: &Value) -> Option<Self> {
        serde_json::from_value(v.clone()).ok()
    }

    /// The bracketed prefix the web island puts before a Point & Ask question.
    pub fn prompt_prefix(&self) -> String {
        if self.redacted {
            return "[Screen context redacted by privacy denylist]".into();
        }
        let controls: Vec<&str> = self.controls.iter().take(12).map(|c| c.text.as_str()).collect();
        format!(
            "[Point & Ask context: window={:?} ({}), cursor=({},{}), under_cursor={:?}, visible_controls={}]",
            self.window_title,
            self.process_name,
            self.cursor_x,
            self.cursor_y,
            self.cursor_text,
            serde_json::to_string(&controls).unwrap_or_else(|_| "[]".into()),
        )
    }
}

/// The Point & Ask card while it is open.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PointAsk {
    pub context: Option<ScreenContext>,
    pub question: String,
    pub answer: String,
    pub busy: bool,
}

/// Everything the island shows. Mirrors the React state of `ui/app/island/page.tsx`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct IslandState {
    pub phase: VoicePhase,
    /// Text-to-speech is playing (separate from `phase`, which the server drives).
    pub speaking: bool,
    pub dnd: bool,
    /// Spoken items held back while DND was on.
    pub missed: u32,
    pub approvals: Vec<PendingApproval>,
    pub guide: Option<ActiveGuide>,
    pub point_ask: Option<PointAsk>,
    /// Content height the renderer measured, used to size the expanded island.
    pub content_height: u32,
}

/// Everything that can change the island.
#[derive(Debug, Clone, PartialEq)]
pub enum IslandAction {
    // Hotkey edges (main.rs already dispatches these as `relie:ptt` / `relie:point-ask`).
    PttDown,
    PttUp,
    PttCancel,
    /// Quick tap: open Point & Ask with the captured screen context.
    OpenPointAsk(Option<ScreenContext>),
    ClosePointAsk,

    // Server data (refresh results and `/api/events` messages).
    ApprovalsLoaded(Vec<PendingApproval>),
    /// An `approvals` / `approval` event: the list must be refetched.
    ApprovalsChanged,
    GuideLoaded(Option<ActiveGuide>),
    VoiceStatusLoaded { dnd: bool, missed: u32 },
    /// A `talking` / `speak` / `settings` event: voice status must be refetched.
    VoiceStatusChanged,
    VoiceState(VoicePhase),
    SpeakingChanged(bool),

    // User input.
    AnswerApproval { id: String, allow: bool },
    GuideFeedback { keep: bool },
    DismissGuide,
    ToggleDnd,
    StopSpeaking,
    SetQuestion(String),
    SubmitQuestion,
    AnswerChunk(String),
    AnswerDone,
    AnswerFailed(String),

    // Renderer feedback.
    ContentMeasured(u32),
}

/// Side effects the host runs after [`IslandState::apply`] (usually through [`IslandClient`]).
#[derive(Debug, Clone, PartialEq)]
pub enum IslandEffect {
    RefreshApprovals,
    RefreshGuide,
    RefreshVoiceStatus,
    AnswerApproval { id: String, allow: bool },
    GuideFeedback { keep: bool },
    ClearGuide,
    SetDnd(bool),
    StartRecording,
    StopRecordingAndAsk,
    CancelRecording,
    StopSpeaking,
    /// Stream `POST /api/voice/ask/stream` with this prompt and speak the answer.
    AskStream(String),
    /// Resize the island window, keeping its bottom-right corner anchored.
    Resize { width: u32, height: u32 },
    FocusInput,
}

impl IslandState {
    pub fn top_approval(&self) -> Option<&PendingApproval> {
        self.approvals.first()
    }

    pub fn show_guide(&self) -> bool {
        self.guide.as_ref().is_some_and(ActiveGuide::visible)
    }

    pub fn expanded(&self) -> bool {
        self.top_approval().is_some() || self.show_guide() || self.point_ask.is_some()
    }

    /// Same priority order as the web island's `faceMode`.
    pub fn face_mode(&self) -> FaceMode {
        if self.phase == VoicePhase::Listening {
            FaceMode::Listening
        } else if self.speaking || self.phase == VoicePhase::Speaking {
            FaceMode::Speaking
        } else if self.phase == VoicePhase::Thinking {
            FaceMode::Thinking
        } else if self.top_approval().is_some() {
            FaceMode::Worried
        } else if self.guide.is_some() {
            FaceMode::Alert
        } else if self.point_ask.is_some() {
            FaceMode::Listening
        } else {
            FaceMode::Idle
        }
    }

    /// Logical window size for the current state.
    pub fn window_size(&self) -> (u32, u32) {
        if self.expanded() {
            let h = self.content_height.clamp(EXPANDED_MIN_HEIGHT, EXPANDED_MAX_HEIGHT);
            (EXPANDED_WIDTH, h)
        } else {
            COLLAPSED_SIZE
        }
    }

    /// Applies one action and returns the effects to run. A `Resize` is added whenever the
    /// window size changes.
    pub fn apply(&mut self, action: IslandAction) -> Vec<IslandEffect> {
        let before = self.window_size();
        let mut fx = self.reduce(action);
        let after = self.window_size();
        if after != before {
            fx.push(IslandEffect::Resize { width: after.0, height: after.1 });
        }
        fx
    }

    fn reduce(&mut self, action: IslandAction) -> Vec<IslandEffect> {
        use IslandAction as A;
        use IslandEffect as E;
        match action {
            A::PttDown => {
                self.phase = VoicePhase::Listening;
                vec![E::StartRecording]
            }
            A::PttUp => {
                if self.phase == VoicePhase::Listening {
                    self.phase = VoicePhase::Thinking;
                }
                vec![E::StopRecordingAndAsk]
            }
            A::PttCancel => {
                if self.phase == VoicePhase::Listening {
                    self.phase = VoicePhase::Idle;
                }
                vec![E::CancelRecording]
            }
            A::OpenPointAsk(context) => {
                self.point_ask = Some(PointAsk { context, ..Default::default() });
                vec![E::FocusInput]
            }
            A::ClosePointAsk => {
                self.point_ask = None;
                vec![]
            }
            A::ApprovalsLoaded(list) => {
                self.approvals = list;
                vec![]
            }
            A::ApprovalsChanged => vec![E::RefreshApprovals],
            A::GuideLoaded(guide) => {
                self.guide = guide;
                vec![]
            }
            A::VoiceStatusLoaded { dnd, missed } => {
                self.dnd = dnd;
                self.missed = missed;
                vec![]
            }
            A::VoiceStatusChanged => vec![E::RefreshVoiceStatus],
            A::VoiceState(phase) => {
                self.phase = phase;
                vec![]
            }
            A::SpeakingChanged(on) => {
                self.speaking = on;
                vec![]
            }
            A::AnswerApproval { id, allow } => {
                // Drop it now so the card closes at once; the refresh restores it if the POST failed.
                self.approvals.retain(|a| a.id != id);
                vec![E::AnswerApproval { id, allow }, E::RefreshApprovals]
            }
            A::GuideFeedback { keep } => {
                self.guide = None;
                vec![E::GuideFeedback { keep }]
            }
            A::DismissGuide => {
                self.guide = None;
                vec![E::ClearGuide]
            }
            A::ToggleDnd => vec![E::SetDnd(!self.dnd)],
            A::StopSpeaking => {
                self.speaking = false;
                if self.phase == VoicePhase::Speaking {
                    self.phase = VoicePhase::Idle;
                }
                vec![E::StopSpeaking]
            }
            A::SetQuestion(q) => {
                if let Some(pa) = self.point_ask.as_mut() {
                    pa.question = q;
                }
                vec![]
            }
            A::SubmitQuestion => {
                let Some(pa) = self.point_ask.as_mut() else { return vec![] };
                let q = pa.question.trim().to_string();
                if q.is_empty() || pa.busy {
                    return vec![];
                }
                pa.busy = true;
                pa.answer.clear();
                pa.question.clear();
                let prompt = match &pa.context {
                    Some(ctx) => format!("{}\n\nUser question: {q}", ctx.prompt_prefix()),
                    None => q,
                };
                self.phase = VoicePhase::Thinking;
                vec![E::AskStream(prompt)]
            }
            A::AnswerChunk(text) => {
                if let Some(pa) = self.point_ask.as_mut() {
                    pa.answer.push_str(&text);
                }
                vec![]
            }
            A::AnswerDone => {
                if let Some(pa) = self.point_ask.as_mut() {
                    pa.busy = false;
                }
                if self.phase == VoicePhase::Thinking {
                    self.phase = VoicePhase::Idle;
                }
                vec![]
            }
            A::AnswerFailed(err) => {
                if let Some(pa) = self.point_ask.as_mut() {
                    pa.busy = false;
                    pa.answer = err;
                }
                self.phase = VoicePhase::Idle;
                vec![]
            }
            A::ContentMeasured(h) => {
                self.content_height = h;
                vec![]
            }
        }
    }
}

/// Maps one `/api/events` message (the JSON in an SSE `data:` line, or a value from the server's
/// broadcast channel) to the action the island takes. Events the island ignores give `None`.
pub fn action_for_event(msg: &Value) -> Option<IslandAction> {
    match msg.get("type")?.as_str()? {
        "voice_state" => Some(IslandAction::VoiceState(VoicePhase::parse(
            msg.get("state").and_then(Value::as_str).unwrap_or("idle"),
        ))),
        "approvals" | "approval" => Some(IslandAction::ApprovalsChanged),
        "guide" => Some(IslandAction::GuideLoaded(parse_guide(msg.get("guide")))),
        "talking" | "speak" | "settings" => Some(IslandAction::VoiceStatusChanged),
        _ => None,
    }
}

fn parse_guide(v: Option<&Value>) -> Option<ActiveGuide> {
    v.filter(|g| !g.is_null()).and_then(|g| serde_json::from_value(g.clone()).ok())
}

/// Reads `GET /api/approvals`, which is a bare array (older builds wrapped it in `{approvals}`).
fn parse_approvals(v: &Value) -> Vec<PendingApproval> {
    let arr = v.get("approvals").unwrap_or(v);
    arr.as_array()
        .map(|a| a.iter().filter_map(|x| serde_json::from_value(x.clone()).ok()).collect())
        .unwrap_or_default()
}

fn parse_voice_status(v: &Value) -> (bool, u32) {
    let dnd = v.get("dnd").and_then(Value::as_bool).unwrap_or(false);
    let missed = v.get("missed").and_then(Value::as_u64).unwrap_or(0) as u32;
    (dnd, missed)
}

/// Header the Relie API checks on every request (see `server/src/api/http/guard.rs`).
const TOKEN_HEADER: &str = "x-relie-token";

/// HTTP client for the island's endpoints on the local Relie server.
#[derive(Clone)]
pub struct IslandClient {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl IslandClient {
    /// `port` and `token` are what `relie_server::start()` returns.
    pub fn new(port: u16, token: impl Into<String>) -> Self {
        Self::with_base(format!("http://127.0.0.1:{port}"), token)
    }

    pub fn with_base(base: impl Into<String>, token: impl Into<String>) -> Self {
        Self { http: reqwest::Client::new(), base: base.into().trim_end_matches('/').to_string(), token: token.into() }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api{path}", self.base)
    }

    async fn get(&self, path: &str) -> reqwest::Result<Value> {
        self.http.get(self.url(path)).header(TOKEN_HEADER, &self.token).send().await?.error_for_status()?.json().await
    }

    async fn post(&self, path: &str, body: Value) -> reqwest::Result<Value> {
        self.http
            .post(self.url(path))
            .header(TOKEN_HEADER, &self.token)
            .json(&body)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    }

    pub async fn approvals(&self) -> reqwest::Result<Vec<PendingApproval>> {
        Ok(parse_approvals(&self.get("/approvals").await?))
    }

    pub async fn answer_approval(&self, id: &str, allow: bool) -> reqwest::Result<()> {
        let path = format!("/approvals/{}", encode_path_segment(id));
        self.post(&path, json!({ "allow": allow })).await.map(|_| ())
    }

    pub async fn guide(&self) -> reqwest::Result<Option<ActiveGuide>> {
        Ok(parse_guide(self.get("/guide").await?.get("guide")))
    }

    /// Returns the step's next fading level, if the server recorded one.
    pub async fn guide_feedback(&self, keep: bool) -> reqwest::Result<Option<i64>> {
        Ok(self.post("/guide/feedback", json!({ "keep": keep })).await?.get("nextLevel").and_then(Value::as_i64))
    }

    pub async fn clear_guide(&self) -> reqwest::Result<()> {
        self.post("/guide/clear", json!({})).await.map(|_| ())
    }

    /// `(dnd, missed)`.
    pub async fn voice_status(&self) -> reqwest::Result<(bool, u32)> {
        Ok(parse_voice_status(&self.get("/voice/status").await?))
    }

    /// Turns DND on or off; returns the new `(dnd, missed)`.
    pub async fn set_dnd(&self, on: bool) -> reqwest::Result<(bool, u32)> {
        Ok(parse_voice_status(&self.post("/voice/dnd", json!({ "on": on })).await?))
    }

    /// Runs one effect that is a plain API call and returns the action that feeds its result
    /// back into the state. Effects that need the host (audio, resize, focus, streaming) give
    /// `Ok(None)` and are left to the caller.
    pub async fn run(&self, effect: &IslandEffect) -> reqwest::Result<Option<IslandAction>> {
        use IslandEffect as E;
        Ok(match effect {
            E::RefreshApprovals => Some(IslandAction::ApprovalsLoaded(self.approvals().await?)),
            E::RefreshGuide => Some(IslandAction::GuideLoaded(self.guide().await?)),
            E::RefreshVoiceStatus => {
                let (dnd, missed) = self.voice_status().await?;
                Some(IslandAction::VoiceStatusLoaded { dnd, missed })
            }
            E::AnswerApproval { id, allow } => {
                self.answer_approval(id, *allow).await?;
                None
            }
            E::GuideFeedback { keep } => {
                self.guide_feedback(*keep).await?;
                None
            }
            E::ClearGuide => {
                self.clear_guide().await?;
                None
            }
            E::SetDnd(on) => {
                let (dnd, missed) = self.set_dnd(*on).await?;
                Some(IslandAction::VoiceStatusLoaded { dnd, missed })
            }
            _ => None,
        })
    }

    /// The first load: approvals, guide and voice status, as actions to apply.
    pub async fn initial_actions(&self) -> Vec<IslandAction> {
        let mut out = Vec::new();
        for fx in [IslandEffect::RefreshApprovals, IslandEffect::RefreshGuide, IslandEffect::RefreshVoiceStatus] {
            if let Ok(Some(a)) = self.run(&fx).await {
                out.push(a);
            }
        }
        out
    }
}

/// Percent-encodes everything but unreserved characters (approval ids are `ap-<n>`, but be safe).
fn encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approval(id: &str) -> PendingApproval {
        PendingApproval { id: id.into(), session_id: None, tool: Some("Bash".into()), summary: None, prompt: None, project: None }
    }

    #[test]
    fn collapsed_by_default_and_expands_with_resize() {
        let mut s = IslandState::default();
        assert_eq!(s.window_size(), COLLAPSED_SIZE);
        s.apply(IslandAction::ContentMeasured(200));
        let fx = s.apply(IslandAction::ApprovalsLoaded(vec![approval("ap-1")]));
        assert_eq!(fx, vec![IslandEffect::Resize { width: EXPANDED_WIDTH, height: 200 }]);
        assert_eq!(s.face_mode(), FaceMode::Worried);
    }

    #[test]
    fn expanded_height_is_clamped() {
        let mut s = IslandState::default();
        s.apply(IslandAction::OpenPointAsk(None));
        s.apply(IslandAction::ContentMeasured(10_000));
        assert_eq!(s.window_size(), (EXPANDED_WIDTH, EXPANDED_MAX_HEIGHT));
        s.apply(IslandAction::ContentMeasured(5));
        assert_eq!(s.window_size(), (EXPANDED_WIDTH, EXPANDED_MIN_HEIGHT));
    }

    #[test]
    fn answering_an_approval_closes_its_card_and_posts() {
        let mut s = IslandState::default();
        s.apply(IslandAction::ApprovalsLoaded(vec![approval("ap-1"), approval("ap-2")]));
        let fx = s.apply(IslandAction::AnswerApproval { id: "ap-1".into(), allow: true });
        assert_eq!(s.top_approval().map(|a| a.id.as_str()), Some("ap-2"));
        assert!(fx.contains(&IslandEffect::AnswerApproval { id: "ap-1".into(), allow: true }));
        assert!(fx.contains(&IslandEffect::RefreshApprovals));
    }

    #[test]
    fn solo_guide_stays_hidden_unless_forced() {
        let g = ActiveGuide { step_key: "k".into(), caption: "c".into(), detail: String::new(), step: 1, total: 3, level: 2, force: false };
        let mut s = IslandState::default();
        s.apply(IslandAction::GuideLoaded(Some(g.clone())));
        assert!(!s.expanded());
        s.apply(IslandAction::GuideLoaded(Some(ActiveGuide { force: true, ..g })));
        assert!(s.expanded());
        let fx = s.apply(IslandAction::GuideFeedback { keep: false });
        assert!(s.guide.is_none());
        assert_eq!(fx[0], IslandEffect::GuideFeedback { keep: false });
    }

    #[test]
    fn ptt_flow() {
        let mut s = IslandState::default();
        assert_eq!(s.apply(IslandAction::PttDown), vec![IslandEffect::StartRecording]);
        assert_eq!(s.face_mode(), FaceMode::Listening);
        s.apply(IslandAction::PttUp);
        assert_eq!(s.phase, VoicePhase::Thinking);
        s.apply(IslandAction::VoiceState(VoicePhase::Speaking));
        assert_eq!(s.face_mode(), FaceMode::Speaking);
        s.apply(IslandAction::StopSpeaking);
        assert_eq!(s.face_mode(), FaceMode::Idle);
    }

    #[test]
    fn point_ask_submits_with_context_prefix() {
        let ctx = ScreenContext { window_title: "Doc".into(), process_name: "code.exe".into(), cursor_text: "Save".into(), ..Default::default() };
        let mut s = IslandState::default();
        s.apply(IslandAction::OpenPointAsk(Some(ctx)));
        s.apply(IslandAction::SetQuestion("  what is this?  ".into()));
        let fx = s.apply(IslandAction::SubmitQuestion);
        let IslandEffect::AskStream(prompt) = &fx[0] else { panic!("expected AskStream, got {fx:?}") };
        assert!(prompt.starts_with("[Point & Ask context: window=\"Doc\" (code.exe)"));
        assert!(prompt.ends_with("\n\nUser question: what is this?"));
        // Busy: a second submit does nothing.
        s.apply(IslandAction::SetQuestion("again".into()));
        assert!(s.apply(IslandAction::SubmitQuestion).is_empty());
        s.apply(IslandAction::AnswerChunk("It's ".into()));
        s.apply(IslandAction::AnswerChunk("a button.".into()));
        s.apply(IslandAction::AnswerDone);
        let pa = s.point_ask.as_ref().unwrap();
        assert_eq!(pa.answer, "It's a button.");
        assert!(!pa.busy);
    }

    #[test]
    fn redacted_context_hides_details() {
        let ctx = ScreenContext { redacted: true, window_title: "Bank".into(), ..Default::default() };
        assert_eq!(ctx.prompt_prefix(), "[Screen context redacted by privacy denylist]");
    }

    #[test]
    fn maps_server_events() {
        assert_eq!(
            action_for_event(&json!({ "type": "voice_state", "state": "thinking" })),
            Some(IslandAction::VoiceState(VoicePhase::Thinking))
        );
        assert_eq!(action_for_event(&json!({ "type": "approvals", "approvals": [] })), Some(IslandAction::ApprovalsChanged));
        assert_eq!(action_for_event(&json!({ "type": "guide", "guide": null })), Some(IslandAction::GuideLoaded(None)));
        assert_eq!(action_for_event(&json!({ "type": "settings" })), Some(IslandAction::VoiceStatusChanged));
        assert_eq!(action_for_event(&json!({ "type": "goal" })), None);
        let ev = json!({ "type": "guide", "guide": { "stepKey": "a", "caption": "Click", "detail": "", "step": 2, "total": 4, "level": 0, "force": false, "rect": {} } });
        let Some(IslandAction::GuideLoaded(Some(g))) = action_for_event(&ev) else { panic!() };
        assert_eq!((g.step, g.total, g.caption.as_str()), (2, 4, "Click"));
    }

    #[test]
    fn parses_api_payloads() {
        let list = json!([{ "id": "ap-3", "session": "sess-1", "tool": "Write", "input": {}, "project": null, "archived": false }]);
        let a = parse_approvals(&list);
        assert_eq!(a[0].session_id.as_deref(), Some("sess-1"));
        assert_eq!(a[0].label(), "Write");
        assert_eq!(parse_approvals(&json!({ "approvals": list })).len(), 1);
        assert_eq!(parse_voice_status(&json!({ "dnd": true, "missed": 4 })), (true, 4));
        assert_eq!(encode_path_segment("ap-1/x y"), "ap-1%2Fx%20y");
    }
}
