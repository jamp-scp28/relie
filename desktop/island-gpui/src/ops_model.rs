//! Pure Rust operations map layout, camera, and hit-testing model (`OpsModel`).
//!
//! Ported from `ui/components/canvas/opsLayout.ts` and the camera/interaction state of
//! `ui/components/canvas/OpsRadar2D.tsx` so a native GPUI canvas view can render the
//! 2D operations radar without a WebView2 bundle.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;

// ───────────────────────────── colors & status ─────────────────────────────

pub const RUN_BLUE: u32 = 0x38BDF8;
pub const NEED_AMBER: u32 = 0xFB923C;
pub const DONE_GREEN: u32 = 0x34D399;
pub const WAVE_RUN: u32 = 0xF43F5E;
pub const WAVE_DONE: u32 = 0xC084FC;
pub const OPEN_SLATE: u32 = 0x94A3B8;
pub const ERROR_RED: u32 = 0xF87171;
pub const IDLE_BLUE: u32 = 0x93C5FD;
pub const EMPTY_SLATE: u32 = 0x64748B;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Run,
    Now,
    Done,
    Open,
    Error,
}

pub fn status_color(status: Status, is_wave: bool) -> u32 {
    if is_wave {
        match status {
            Status::Run => return WAVE_RUN,
            Status::Done => return WAVE_DONE,
            _ => {}
        }
    }
    match status {
        Status::Run => RUN_BLUE,
        Status::Now => NEED_AMBER,
        Status::Done => DONE_GREEN,
        Status::Open => OPEN_SLATE,
        Status::Error => ERROR_RED,
    }
}

pub fn status_of(b: &CosmicBody) -> Status {
    if b.ring == CosmicRing::Now {
        Status::Now
    } else if b.running {
        Status::Run
    } else if b.unseen > 0 {
        Status::Done
    } else if b.moons.iter().any(|m| m.error) {
        Status::Error
    } else {
        Status::Open
    }
}

/// Duration (ms) after which a waiting/inactive item is considered stalled (10 minutes).
pub const STALL_THRESHOLD_MS: u64 = 10 * 60 * 1_000;

/// Urgency-ordered triage classification for goals and sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Triage {
    NeedsAnswer,
    NeedsApprove,
    Failed,
    Stalled,
    Running,
    Done,
    NotStarted,
}

impl Triage {
    /// True when this state requires user attention.
    pub fn needs_you(self) -> bool {
        matches!(
            self,
            Triage::NeedsAnswer | Triage::NeedsApprove | Triage::Failed | Triage::Stalled
        )
    }
}

fn is_ask_user_question(tool: &str) -> bool {
    tool.eq_ignore_ascii_case("AskUserQuestion") || tool.eq_ignore_ascii_case("question")
}

fn is_done_status(status: &str) -> bool {
    matches!(
        status.to_ascii_lowercase().as_str(),
        "done" | "closed" | "completed" | "finished"
    )
}

fn is_error_status(status: &str) -> bool {
    matches!(status.to_ascii_lowercase().as_str(), "error" | "failed")
}

fn is_waiting_status(status: &str) -> bool {
    matches!(status.to_ascii_lowercase().as_str(), "waiting" | "blocked")
}

fn is_stalled_at(waiting_since: Option<u64>, now: u64) -> bool {
    waiting_since.is_some_and(|ws| now.saturating_sub(ws) >= STALL_THRESHOLD_MS)
}

/// Classifies a session (`CosmicMoon`) into a [`Triage`] state given pending approvals and `now` (epoch ms).
pub fn triage_session(moon: &CosmicMoon, approvals: &[CosmicApproval], now: u64) -> Triage {
    let mut has_approval = false;
    for a in approvals {
        if a.session == moon.id {
            if is_ask_user_question(&a.tool) {
                return Triage::NeedsAnswer;
            }
            has_approval = true;
        }
    }
    if has_approval {
        return Triage::NeedsApprove;
    }
    if moon.error || is_error_status(&moon.status) {
        return Triage::Failed;
    }
    if !is_done_status(&moon.status)
        && (moon.status.eq_ignore_ascii_case("stalled") || is_stalled_at(moon.waiting_since, now))
    {
        return Triage::Stalled;
    }
    if is_waiting_status(&moon.status) {
        return Triage::NeedsAnswer;
    }
    if moon.running || matches!(moon.status.to_ascii_lowercase().as_str(), "running" | "working") {
        return Triage::Running;
    }
    if moon.unseen || is_done_status(&moon.status) {
        return Triage::Done;
    }
    Triage::NotStarted
}

/// Classifies a goal/body (`CosmicBody`) into a [`Triage`] state at `now` (epoch ms).
pub fn triage_goal(body: &CosmicBody, now: u64) -> Triage {
    if body.approval_requests.iter().any(|a| is_ask_user_question(&a.tool)) {
        return Triage::NeedsAnswer;
    }
    let moon_triages: Vec<Triage> = body
        .moons
        .iter()
        .map(|m| triage_session(m, &body.approval_requests, now))
        .collect();
    if moon_triages.contains(&Triage::NeedsAnswer) {
        return Triage::NeedsAnswer;
    }
    if body.approvals > 0
        || !body.approval_requests.is_empty()
        || body.gates > 0
        || body.open_proposals > 0
        || !body.proposals.is_empty()
        || moon_triages.contains(&Triage::NeedsApprove)
    {
        return Triage::NeedsApprove;
    }
    if is_error_status(&body.status) || moon_triages.contains(&Triage::Failed) {
        return Triage::Failed;
    }
    if !is_done_status(&body.status)
        && (body.status.eq_ignore_ascii_case("stalled")
            || is_stalled_at(body.waiting_since, now)
            || moon_triages.contains(&Triage::Stalled))
    {
        return Triage::Stalled;
    }
    if body.ring == CosmicRing::Now || is_waiting_status(&body.status) {
        return Triage::NeedsAnswer;
    }
    if is_running_body(body) || moon_triages.contains(&Triage::Running) {
        return Triage::Running;
    }
    if body.unseen > 0
        || body.done_at.is_some()
        || is_done_status(&body.status)
        || moon_triages.contains(&Triage::Done)
    {
        return Triage::Done;
    }
    Triage::NotStarted
}

/// One entry in [`triage_queue`], pairing a body with its computed [`Triage`] and wait start.
#[derive(Debug, Clone, PartialEq)]
pub struct TriageItem<'a> {
    pub body: &'a CosmicBody,
    pub triage: Triage,
    pub waiting_since: Option<u64>,
}

fn body_waiting_since(body: &CosmicBody) -> Option<u64> {
    body.waiting_since
        .into_iter()
        .chain(body.moons.iter().filter_map(|m| m.waiting_since))
        .chain(body.proposals.iter().filter_map(|p| p.waiting_since))
        .min()
}

/// Orders bodies by urgency (`Triage` variant order), then oldest `waiting_since` first, then `id`.
///
/// When `scope` is `Some(sector)`, only bodies in that sector (case-insensitive) are included.
pub fn triage_queue<'a>(bodies: &'a [CosmicBody], scope: Option<&str>, now: u64) -> Vec<TriageItem<'a>> {
    let mut items: Vec<TriageItem<'a>> = bodies
        .iter()
        .filter(|b| scope.is_none_or(|s| b.sector.eq_ignore_ascii_case(s)))
        .map(|b| TriageItem {
            body: b,
            triage: triage_goal(b, now),
            waiting_since: body_waiting_since(b),
        })
        .collect();
    items.sort_by(|a, b| {
        a.triage
            .cmp(&b.triage)
            .then_with(|| a.waiting_since.unwrap_or(u64::MAX).cmp(&b.waiting_since.unwrap_or(u64::MAX)))
            .then_with(|| a.body.id.cmp(&b.body.id))
    });
    items
}

fn current_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `"now"`, `"4m"`, `"2h"`, `"3d"`: compact age for plates and tags.
pub fn ago(ms: u64, now: u64) -> String {
    let m = (now.saturating_sub(ms) as f64 / 60_000.0).round() as u64;
    if m < 1 {
        return "now".to_string();
    }
    if m < 60 {
        return format!("{m}m");
    }
    let h = (m as f64 / 60.0).round() as u64;
    if h < 24 {
        format!("{h}h")
    } else {
        format!("{}d", (h as f64 / 24.0).round() as u64)
    }
}

// ───────────────────────────── cosmic data types ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CosmicRing {
    Now,
    Run,
    #[default]
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InspectorMode {
    #[default]
    List,
    Detail,
}

/// Smart filter for the bodies of a focused sector (`A` running, `W` waiting, `I` idle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectorFilter {
    #[default]
    All,
    /// Goals with a running agent (the body itself or any of its sessions).
    Running,
    /// Goals waiting on the user: `Now` ring, waiting/blocked status, gates, proposals or approvals.
    Waiting,
    /// Idle goals (neither running nor waiting on the user).
    Idle,
}

impl SectorFilter {
    pub fn matches(self, b: &CosmicBody) -> bool {
        match self {
            SectorFilter::All => true,
            SectorFilter::Running => is_running_body(b),
            SectorFilter::Waiting => is_waiting_body(b),
            SectorFilter::Idle => is_idle_body(b),
        }
    }
}

/// True when the goal or any of its sessions has an agent running.
pub fn is_running_body(b: &CosmicBody) -> bool {
    b.running || b.ring == CosmicRing::Run || b.moons.iter().any(|m| m.running)
}

/// True when the goal is waiting on something from the user.
pub fn is_waiting_body(b: &CosmicBody) -> bool {
    b.ring == CosmicRing::Now
        || matches!(b.status.as_str(), "waiting" | "blocked")
        || b.gates > 0
        || b.open_proposals > 0
        || b.approvals > 0
        || !b.proposals.is_empty()
        || !b.approval_requests.is_empty()
}

/// True when the goal is idle (neither running nor waiting on the user).
pub fn is_idle_body(b: &CosmicBody) -> bool {
    !is_running_body(b) && !is_waiting_body(b)
}

/// Returns the most relevant session id for `body` (the body itself if it is a session,
/// otherwise its finished-unread, running, or most recent moon).
pub fn preferred_session_id(body: &CosmicBody) -> Option<&str> {
    if body.kind == "session" {
        return Some(body.id.as_str());
    }
    body.moons
        .iter()
        .find(|m| m.unseen && !m.running)
        .or_else(|| body.moons.iter().find(|m| m.running))
        .or_else(|| body.moons.first())
        .map(|m| m.id.as_str())
}

/// Per-filter body counts for the focused sector's filter buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SectorFilterCounts {
    pub all: usize,
    pub running: usize,
    pub waiting: usize,
    pub idle: usize,
}

impl SectorFilterCounts {
    pub fn get(&self, f: SectorFilter) -> usize {
        match f {
            SectorFilter::All => self.all,
            SectorFilter::Running => self.running,
            SectorFilter::Waiting => self.waiting,
            SectorFilter::Idle => self.idle,
        }
    }
}

/// Number of quick-jump slots in the focused-sector dock (keys `1`..`4`).
pub const DOCK_SLOTS: usize = 4;

/// One badge of the quick-jump dock shown at the bottom while a sector is focused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockSector {
    /// 1-based slot; pressing this digit jumps to the sector.
    pub slot: usize,
    pub name: String,
    pub tint: u32,
    /// True for the sector that is focused right now.
    pub current: bool,
    pub running: usize,
    pub waiting: usize,
}

/// Sectors with goals, most active first: running work, then waiting on the user, then the
/// latest event timestamp, then layout order.
pub fn rank_active_sectors(zones: &[Zone]) -> Vec<String> {
    let mut ranked: Vec<(usize, bool, bool, String, &str)> = zones
        .iter()
        .enumerate()
        .filter(|(_, z)| !z.bodies.is_empty())
        .map(|(i, z)| {
            let latest = z
                .bodies
                .iter()
                .filter_map(|b| b.last_event_at.clone())
                .max()
                .unwrap_or_default();
            (
                i,
                z.bodies.iter().any(is_running_body),
                z.bodies.iter().any(is_waiting_body),
                latest,
                z.name.as_str(),
            )
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| b.3.cmp(&a.3))
            .then_with(|| a.0.cmp(&b.0))
    });
    ranked.into_iter().map(|r| r.4.to_string()).collect()
}

/// An open proposal (suggested next step) on a goal, approvable from the inspector.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CosmicProposal {
    pub id: i64,
    #[serde(default)]
    pub title: String,
    /// Full untruncated title (falls back to `title` when `None`).
    #[serde(default)]
    pub full_title: Option<String>,
    /// Proposal kind/tag (e.g. `"immediate"`, `"next"`, `"verify"`).
    #[serde(default)]
    pub kind: String,
    /// Epoch milliseconds when this proposal started waiting on the user.
    #[serde(default)]
    pub waiting_since: Option<u64>,
}

/// A pending tool approval / agent question from one of the goal's sessions.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CosmicApproval {
    pub id: String,
    /// Session id that is asking.
    #[serde(default)]
    pub session: String,
    /// Tool name (e.g. `"Bash"`, `"AskUserQuestion"`).
    #[serde(default)]
    pub tool: String,
    /// One-line summary of what the agent wants to do.
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CosmicMoon {
    pub id: String,
    pub title: String,
    /// Full untruncated title (falls back to `title` when `None`).
    #[serde(default)]
    pub full_title: Option<String>,
    pub running: bool,
    pub error: bool,
    pub unseen: bool,
    /// True when this session belongs to a parallel wave/batch task.
    #[serde(default)]
    pub wave: bool,
    /// Agent engine name (e.g. `"claude"`, `"gemini"`, `"codex"`).
    #[serde(default)]
    pub engine: String,
    /// Raw session status string (`"running"`, `"idle"`, `"error"`, ...).
    #[serde(default)]
    pub status: String,
    /// Latest session activity or summary line.
    #[serde(default)]
    pub last: Option<String>,
    /// Last update timestamp (ISO-8601 or ms string).
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Epoch milliseconds when this session started waiting on the user.
    #[serde(default)]
    pub waiting_since: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CosmicBody {
    pub id: String,
    /// Short label under the planet (project name, or the title).
    #[serde(default)]
    pub label: String,
    /// Full title, shown on hover.
    pub title: String,
    /// Full untruncated title (falls back to `title` when `None`).
    #[serde(default)]
    pub full_title: Option<String>,
    pub ring: CosmicRing,
    /// Project sector the goal sits in (same name as in `sectors`).
    pub sector: String,
    #[serde(default)]
    pub angle: f64,
    #[serde(default)]
    pub radius: f64,
    #[serde(default)]
    pub color: String,
    pub running: bool,
    #[serde(default)]
    pub unseen: u32,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub queue_rank: Option<u32>,
    #[serde(default)]
    pub moons: Vec<CosmicMoon>,
    /// When its newest unseen chat finished (ms epoch).
    #[serde(default)]
    pub done_at: Option<u64>,
    /// True when this goal/node represents a parallel wave/batch run.
    #[serde(default)]
    pub wave: bool,
    /// Node kind (`"goal"` or `"session"`).
    #[serde(default)]
    pub kind: String,
    /// Raw status string (`"working"`, `"waiting"`, `"blocked"`, `"reopened"`, ...).
    #[serde(default)]
    pub status: String,
    /// Human-readable summary / latest activity for the inspector card.
    #[serde(default)]
    pub summary: Option<String>,
    /// Numeric goal id when this body represents a goal.
    #[serde(default)]
    pub goal_id: Option<i64>,
    /// Whether autopilot is enabled on this goal.
    #[serde(default)]
    pub autopilot: bool,
    /// Pending gate count.
    #[serde(default)]
    pub gates: u32,
    /// Open proposal count.
    #[serde(default)]
    pub open_proposals: u32,
    /// Task count.
    #[serde(default)]
    pub tasks: u32,
    /// Parked item count.
    #[serde(default)]
    pub parked: u32,
    /// Pending approval count.
    #[serde(default)]
    pub approvals: u32,
    /// Timestamp of the last event on this goal/session.
    #[serde(default)]
    pub last_event_at: Option<String>,
    /// Open proposals on this goal (actionable list behind `open_proposals`).
    #[serde(default)]
    pub proposals: Vec<CosmicProposal>,
    /// Pending approvals from this goal's sessions (actionable list behind `approvals`).
    #[serde(default)]
    pub approval_requests: Vec<CosmicApproval>,
    /// Epoch milliseconds when this goal/session started waiting on the user.
    #[serde(default)]
    pub waiting_since: Option<u64>,
}

// ───────────────────────────── zones & layout ─────────────────────────────

pub const TILE_SIZE: f64 = 3.2;
pub const GAP: f64 = 0.65;
pub const SCOPE_R_NOW: f64 = 0.35;
pub const SCOPE_R_RUN: f64 = 0.68;
pub const SCOPE_R_IDLE: f64 = 1.05;
pub const MAX_SESSIONS_PER_GOAL: usize = 3;

pub fn scope_r(ring: CosmicRing) -> f64 {
    match ring {
        CosmicRing::Now => SCOPE_R_NOW,
        CosmicRing::Run => SCOPE_R_RUN,
        CosmicRing::Idle => SCOPE_R_IDLE,
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Zone {
    pub name: String,
    pub cx: f64,
    pub cz: f64,
    pub bodies: Vec<CosmicBody>,
    pub working: usize,
    pub needs: usize,
    pub done: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ZoneLayout {
    pub zones: Vec<Zone>,
    pub w: f64,
    pub d: f64,
}

/// Dynamic column allocation that smoothly distributes 1 to 50+ projects into an expansive, balanced field.
pub fn columns_for(n: usize) -> usize {
    if n <= 1 {
        1
    } else if n <= 4 {
        2
    } else if n <= 9 {
        3
    } else if n <= 16 {
        4
    } else if n <= 25 {
        5
    } else if n <= 30 {
        6
    } else {
        ((n as f64 * 1.35).sqrt().ceil() as usize).max(4)
    }
}

pub fn layout_zones(sectors: &[String], bodies: &[CosmicBody]) -> ZoneLayout {
    let mut seen_lower = HashSet::new();
    let mut names: Vec<String> = Vec::new();
    for s in sectors {
        let k = s.to_lowercase();
        if seen_lower.insert(k) {
            names.push(s.clone());
        }
    }
    let known = seen_lower;
    if bodies.iter().any(|b| !known.contains(&b.sector.to_lowercase())) {
        names.push("Other".to_string());
    }

    let count = names.len();
    let cols = columns_for(count);
    let rows = if count == 0 { 1 } else { count.div_ceil(cols) };
    let w = cols as f64 * TILE_SIZE + (cols.saturating_sub(1)) as f64 * GAP;
    let d = rows as f64 * TILE_SIZE + (rows.saturating_sub(1)) as f64 * GAP;

    let zones = names
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let col = i % cols;
            let row = i / cols;
            let in_row = if row == rows - 1 { count - row * cols } else { cols };
            let row_w = in_row as f64 * TILE_SIZE + (in_row.saturating_sub(1)) as f64 * GAP;
            let cx = -row_w / 2.0 + TILE_SIZE / 2.0 + col as f64 * (TILE_SIZE + GAP);
            let cz = -d / 2.0 + TILE_SIZE / 2.0 + row as f64 * (TILE_SIZE + GAP);

            let is_fallback_other = name == "Other" && !known.contains("other");
            let name_lower = name.to_lowercase();
            let mine: Vec<CosmicBody> = bodies
                .iter()
                .filter(|b| {
                    if is_fallback_other {
                        !known.contains(&b.sector.to_lowercase())
                    } else {
                        b.sector.to_lowercase() == name_lower
                    }
                })
                .cloned()
                .collect();

            let working = mine.iter().filter(|b| status_of(b) == Status::Run).count();
            let needs = mine.iter().filter(|b| status_of(b) == Status::Now).count();
            let done = mine.iter().filter(|b| status_of(b) == Status::Done).count();

            Zone {
                name,
                cx,
                cz,
                bodies: mine,
                working,
                needs,
                done,
            }
        })
        .collect();

    ZoneLayout { zones, w, d }
}

/// Where each goal sits inside its zone's scope: centered concentrically per ring.
pub fn place_bodies(zone: &Zone) -> HashMap<String, [f64; 3]> {
    let mut out = HashMap::new();
    let rings = [
        (CosmicRing::Now, -90.0_f64),
        (CosmicRing::Run, -60.0_f64),
        (CosmicRing::Idle, -75.0_f64),
    ];
    for (ring, offset) in rings {
        let mut list: Vec<&CosmicBody> = zone.bodies.iter().filter(|b| b.ring == ring).collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        let n = list.len();
        for (i, b) in list.into_iter().enumerate() {
            let deg = if n == 1 && ring == CosmicRing::Now {
                0.0
            } else {
                offset + (360.0 / n as f64) * i as f64
            };
            let r = if n == 1 && ring == CosmicRing::Now { 0.0 } else { scope_r(ring) };
            let a = deg.to_radians();
            out.insert(b.id.clone(), [zone.cx + a.cos() * r, 0.02, zone.cz + a.sin() * r]);
        }
    }
    out
}

pub fn zone_tint(z: &Zone) -> u32 {
    if z.needs > 0 {
        return NEED_AMBER;
    }
    if z.working > 0 {
        return if z.bodies.iter().any(|b| status_of(b) == Status::Run && b.wave) {
            WAVE_RUN
        } else {
            RUN_BLUE
        };
    }
    if z.done > 0 {
        return if z.bodies.iter().any(|b| status_of(b) == Status::Done && b.wave) {
            WAVE_DONE
        } else {
            DONE_GREEN
        };
    }
    if z.bodies.is_empty() {
        EMPTY_SLATE
    } else {
        IDLE_BLUE
    }
}

// ───────────────────────────── sessions & side hubs ─────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct PlacedSession {
    pub moon: CosmicMoon,
    pub body: CosmicBody,
    pub goal_x: f64,
    pub goal_z: f64,
    pub x: f64,
    pub z: f64,
    pub cx: f64,
    pub cz: f64,
    pub angle: f64,
}

fn normalize_angle(a: f64) -> f64 {
    let mut x = (a + PI) % (PI * 2.0);
    if x < 0.0 {
        x += PI * 2.0;
    }
    x - PI
}

/// Places up to the latest 3 session nodes per goal for a focused sector on the outer perimeter around
/// the sector ring, near the side of their parent goal, with curved Bezier control points for dotted links.
/// `ring_angle` is the focused ring's current rotation: a goal parked at the sector centre has no
/// angle of its own, so its session fan rotates with the ring instead of staying fixed while the
/// other goals' sessions sweep through it (which reordered the fan and made nodes jump on F/D).
pub fn place_sessions(
    zone: &Zone,
    body_pos: &HashMap<String, [f64; 3]>,
    ring_angle: f64,
) -> Vec<PlacedSession> {
    struct Raw<'a> {
        moon: CosmicMoon,
        body: &'a CosmicBody,
        gx: f64,
        gz: f64,
        desired: f64,
    }

    let mut raw: Vec<Raw<'_>> = Vec::new();
    let mut sorted_bodies: Vec<&CosmicBody> = zone.bodies.iter().collect();
    sorted_bodies.sort_by(|a, b| a.id.cmp(&b.id));

    for body in sorted_bodies {
        let moons = &body.moons[..body.moons.len().min(MAX_SESSIONS_PER_GOAL)];
        if moons.is_empty() {
            continue;
        }
        let [gx, _, gz] = body_pos.get(&body.id).copied().unwrap_or([zone.cx, 0.02, zone.cz]);
        let dx = gx - zone.cx;
        let dz = gz - zone.cz;
        let base_angle = if dx.hypot(dz) < 0.02 { -PI / 6.0 + ring_angle } else { dz.atan2(dx) };
        let n = moons.len();
        for (idx, moon) in moons.iter().enumerate() {
            let spread = (idx as f64 - (n as f64 - 1.0) / 2.0) * 0.24;
            raw.push(Raw {
                moon: moon.clone(),
                body,
                gx,
                gz,
                desired: base_angle + spread,
            });
        }
    }

    if raw.is_empty() {
        return Vec::new();
    }

    raw.sort_by(|a, b| {
        normalize_angle(a.desired)
            .total_cmp(&normalize_angle(b.desired))
            .then_with(|| a.body.id.cmp(&b.body.id))
            .then_with(|| a.moon.id.cmp(&b.moon.id))
    });

    let n = raw.len();
    // Start the sweep right after the widest angular gap instead of at the fixed ±π seam, so the
    // order (and the min-gap push below) is invariant while the ring rotates: a node crossing
    // 9 o'clock no longer jumps from first to last and shoves its neighbours around.
    if n > 1 {
        let gap_after = |i: usize| -> f64 {
            let a = normalize_angle(raw[i].desired);
            let b = normalize_angle(raw[(i + 1) % n].desired);
            if i + 1 == n { b + PI * 2.0 - a } else { b - a }
        };
        let widest = (0..n)
            .max_by(|&i, &j| gap_after(i).total_cmp(&gap_after(j)).then(j.cmp(&i)))
            .unwrap_or(n - 1);
        raw.rotate_left((widest + 1) % n);
    }
    let min_gap = (0.32_f64).min((PI * 2.0) / n as f64);
    let mut angles: Vec<f64> = Vec::with_capacity(n);
    for r in &raw {
        let mut a = normalize_angle(r.desired);
        if let Some(&prev) = angles.last() {
            while a < prev {
                a += PI * 2.0;
            }
        }
        angles.push(a);
    }

    for i in 1..n {
        if angles[i] - angles[i - 1] < min_gap {
            angles[i] = angles[i - 1] + min_gap;
        }
    }
    if n > 1 && angles[n - 1] - angles[0] > PI * 2.0 - min_gap {
        let step = (PI * 2.0) / n as f64;
        let start = angles[0];
        for (i, angle) in angles.iter_mut().enumerate() {
            *angle = start + i as f64 * step;
        }
    }

    raw.into_iter()
        .enumerate()
        .map(|(i, item)| {
            let angle = angles[i];
            let r = if n > 14 {
                SCOPE_R_IDLE + if i % 2 == 0 { 0.44 } else { 0.72 }
            } else {
                SCOPE_R_IDLE + 0.46
            };
            let x = zone.cx + angle.cos() * r;
            let z = zone.cz + angle.sin() * r;
            let mx = (item.gx + x) / 2.0;
            let mz = (item.gz + z) / 2.0;
            let vx = x - item.gx;
            let vz = z - item.gz;
            let len = {
                let h = vx.hypot(vz);
                if h == 0.0 { 1.0 } else { h }
            };
            let px = -vz / len;
            let pz = vx / len;
            // Bulge away from the sector centre, but fade the bend to zero as the link becomes
            // radial. A hard sign flip here made single-session (goal-less) links, which sit exactly
            // radially outward from their body, snap side to side every frame while the ring rotates.
            let outward = px * (mx - zone.cx) + pz * (mz - zone.cz);
            let side = (outward / 0.12).clamp(-1.0, 1.0);
            let bend = (0.28_f64).min(len * 0.22) * side;
            PlacedSession {
                moon: item.moon,
                body: item.body.clone(),
                goal_x: item.gx,
                goal_z: item.gz,
                x,
                z,
                cx: mx + px * bend,
                cz: mz + pz * bend,
                angle,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SideHubGoals {
    pub left: Vec<CosmicBody>,
    pub right: Vec<CosmicBody>,
}

/// Splits a focused zone's goals into left and right side-hub lists, sorted top-to-bottom.
pub fn split_side_hub_goals(zone: &Zone, body_pos: &HashMap<String, [f64; 3]>) -> SideHubGoals {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut center = Vec::new();

    for b in &zone.bodies {
        let gx = body_pos.get(&b.id).map(|p| p[0]).unwrap_or(zone.cx);
        if gx < zone.cx - 0.02 {
            left.push(b.clone());
        } else if gx > zone.cx + 0.02 {
            right.push(b.clone());
        } else {
            center.push(b.clone());
        }
    }
    for b in center {
        if right.len() <= left.len() {
            right.push(b);
        } else {
            left.push(b);
        }
    }

    let by_z = |a: &CosmicBody, b: &CosmicBody| {
        let az = body_pos.get(&a.id).map(|p| p[2]).unwrap_or(zone.cz);
        let bz = body_pos.get(&b.id).map(|p| p[2]).unwrap_or(zone.cz);
        az.total_cmp(&bz).then_with(|| a.id.cmp(&b.id))
    };
    left.sort_by(by_z);
    right.sort_by(by_z);

    SideHubGoals { left, right }
}

/// World-space radius outside the focused sector's session ring where the side title hubs anchor.
pub fn focus_hub_radius(session_count: usize) -> f64 {
    if session_count == 0 {
        SCOPE_R_IDLE + 0.18
    } else {
        SCOPE_R_IDLE + if session_count > 14 { 0.84 } else { 0.58 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Clamps a side-hub container's screen-space `(x, y)` next to the focused sector ring, clear of edge HUDs.
pub fn place_side_hub_box(
    side: Side,
    ring_edge_x: f64,
    ring_center_y: f64,
    box_w: f64,
    box_h: f64,
    view_w: f64,
    view_h: f64,
) -> (f64, f64) {
    let pad_left: f64 = 18.0;
    let pad_right: f64 = 16.0;
    let gap: f64 = 10.0;
    let raw_x = match side {
        Side::Left => ring_edge_x - gap - box_w,
        Side::Right => ring_edge_x + gap,
    };
    let max_x = pad_left.max(view_w - box_w - pad_right);
    let x = raw_x.clamp(pad_left, max_x);

    let pad_top = 64.0;
    let pad_bottom = 76.0;
    let half_h = box_h / 2.0;
    let min_y = pad_top + half_h;
    let max_y = view_h - pad_bottom - half_h;
    let y = if min_y <= max_y {
        ring_center_y.clamp(min_y, max_y)
    } else {
        view_h / 2.0
    };

    (x, y)
}

// ───────────────────────────── camera, commands, events ─────────────────────────────

pub const GLIDE_RATE: f64 = 4.8;
pub const DRAG_PX: f64 = 4.0;
/// Multiplier applied to `focus_span` so the focused sector wheel shrinks by ~40% on screen and
/// acts as a compact left-side selector while the right-side details panel gets the main focus.
pub const FOCUS_SPAN_ZOOM_OUT: f64 = 1.65;
/// Fraction of `focus_span` to shift the focus camera right in world space so the compact focused
/// wheel sits on the left (~23% viewport X), leaving generous room for the right-side details panel.
pub const FOCUS_CAM_SHIFT_X: f64 = 0.27;
/// World-space clearance past `SCOPE_R_IDLE` that the focus card keeps from the sector centre
/// (covers the `>_` session nodes on the outer ring).
pub const FOCUS_CARD_RING_CLEARANCE: f64 = 0.62;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cam {
    pub x: f64,
    pub y: f64,
    /// Visible world width.
    pub span: f64,
}

impl Default for Cam {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0, span: 10.0 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum HitTarget {
    Session { id: String, body_id: String, sector: String },
    Body { id: String, sector: String },
    Intake,
    Zone(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum OpsCommand {
    SetData {
        bodies: Vec<CosmicBody>,
        sectors: Vec<String>,
        unsorted_count: u32,
        any_running: bool,
    },
    SetFocusSector(Option<String>),
    SetParked(bool),
    Resize {
        width: f64,
        height: f64,
    },
    ZoomIn,
    ZoomOut,
    ResetView,
    /// `F`: Focus hovered/first sector when in overview, or re-frame the focused sector.
    Focus,
    /// `D`: Toggle inspector between `List` and `Detail` mode.
    ToggleDetail,
    /// `V`: Return to overview (unfocus any active sector and reset view).
    Overview,
    SetInspectorMode(InspectorMode),
    SelectBody(Option<String>),
    NextBody,
    PrevBody,
    /// Jump to the next/previous item that needs user attention (across sectors if needed).
    NextNeedsYou,
    PrevNeedsYou,
    /// Set the focused sector's smart filter.
    SetFilter(SectorFilter),
    /// `A` / `W` / `I`: toggle a filter on (or back to `All` when it is already active).
    ToggleFilter(SectorFilter),
    /// `V` / `Enter`: open the selected body (session console, or goal console).
    OpenSelected,
    /// `S`: open the most recent/relevant session for the selected goal (or the selected session).
    OpenLastSession,
    /// `N`: quick chat with the selected goal's most relevant session (or the goal itself).
    QuickChat,
    /// `1`..`4`: jump to the sector in that dock slot (1-based).
    JumpDock(usize),
    /// `` ` ``: jump back to the previously focused sector.
    JumpBack,
    TickGlide(f64),
    Show,
    Hide,
    Toggle,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpsEvent {
    Ready { hwnd: isize },
    Failed(String),
    VisibilityChanged(bool),
    Exited,
    FocusSector(Option<String>),
    SelectGoal(String),
    OpenSession(String),
    /// Open the compact quick chat beside the focus card on a session id or goal body id.
    QuickChat(String),
    OpenDrawer,
    /// Open the Console on the Notes hub (`Ctrl+N`).
    OpenNotes,
    ClickIntake,
    /// Approve an open proposal on a goal.
    ApproveProposal { body_id: String, proposal_id: i64 },
    /// Answer a pending session approval (allow / deny).
    AnswerApproval { approval_id: String, allow: bool },
    /// Close (finish) a goal by body id.
    CloseGoal(String),
    /// Close a session by id.
    CloseSession(String),
    /// Rename a goal or session title.
    RenameTitle {
        kind: String,
        id: String,
        title: String,
    },
    HoverChanged {
        body_id: Option<String>,
        moon_id: Option<String>,
        sector: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct DragState {
    start_x: f64,
    start_y: f64,
    cam_x: f64,
    cam_y: f64,
    moved: bool,
}

#[derive(Debug, Clone)]
pub struct OpsModel {
    bodies: Vec<CosmicBody>,
    sectors: Vec<String>,
    focus_sector: Option<String>,
    unsorted_count: u32,
    any_running: bool,
    parked: bool,

    layout: ZoneLayout,
    base_body_pos: HashMap<String, [f64; 3]>,
    body_pos: HashMap<String, [f64; 3]>,
    focused_sessions: Vec<PlacedSession>,
    side_hub: SideHubGoals,
    intake_y: f64,
    ground_r: f64,

    inspector_mode: InspectorMode,
    sector_filter: SectorFilter,
    selected_body_id: Option<String>,
    ring_angle: f64,
    goal_ring_angle: f64,
    ring_gliding: bool,

    viewport: (f64, f64),
    cam: Cam,
    goal_cam: Cam,
    placed: bool,
    free: bool,
    arrived: bool,
    gliding: bool,
    drag: Option<DragState>,

    hover_body_id: Option<String>,
    hover_moon_id: Option<String>,
    hover_sector: Option<String>,
    hover_intake: bool,

    /// Quick-jump dock: up to [`DOCK_SLOTS`] sector names in stable slot order.
    dock: Vec<String>,
    /// Focused sectors, most recent first (for `JumpBack` and dock slot replacement).
    focus_history: Vec<String>,
}

impl Default for OpsModel {
    fn default() -> Self {
        let mut m = Self {
            bodies: Vec::new(),
            sectors: Vec::new(),
            focus_sector: None,
            unsorted_count: 0,
            any_running: false,
            parked: false,
            layout: ZoneLayout::default(),
            base_body_pos: HashMap::new(),
            body_pos: HashMap::new(),
            focused_sessions: Vec::new(),
            side_hub: SideHubGoals::default(),
            intake_y: 1.2,
            ground_r: 30.0,
            inspector_mode: InspectorMode::List,
            sector_filter: SectorFilter::All,
            selected_body_id: None,
            ring_angle: 0.0,
            goal_ring_angle: 0.0,
            ring_gliding: false,
            viewport: (1.0, 1.0),
            cam: Cam::default(),
            goal_cam: Cam::default(),
            placed: false,
            free: false,
            arrived: false,
            gliding: false,
            drag: None,
            hover_body_id: None,
            hover_moon_id: None,
            hover_sector: None,
            hover_intake: false,
            dock: Vec::new(),
            focus_history: Vec::new(),
        };
        m.rebuild_layout();
        m
    }
}

impl OpsModel {
    pub fn apply(&mut self, cmd: OpsCommand) -> Vec<OpsEvent> {
        match cmd {
            OpsCommand::SetData {
                bodies,
                sectors,
                unsorted_count,
                any_running,
            } => {
                let old_w = self.layout.w;
                let old_d = self.layout.d;
                self.bodies = bodies;
                self.sectors = sectors;
                self.unsorted_count = unsorted_count;
                self.any_running = any_running;
                self.rebuild_layout();
                let still_visible = self.selected_body_id.as_deref().is_some_and(|sel_id| {
                    self.filtered_bodies_ordered().iter().any(|b| b.id == sel_id)
                });
                if !still_visible {
                    let had_selection = self.selected_body_id.take().is_some();
                    self.auto_select_filtered();
                    if had_selection && self.selected_body_id.is_none() {
                        self.inspector_mode = InspectorMode::List;
                    }
                }
                if self.placed && !self.free && (self.layout.w != old_w || self.layout.d != old_d) {
                    self.retarget(false);
                }
                Vec::new()
            }
            OpsCommand::SetFocusSector(sector) => {
                let changed = self.focus_sector.as_deref().map(str::to_lowercase)
                    != sector.as_deref().map(str::to_lowercase);
                self.focus_sector = sector;
                self.note_focus();
                if changed {
                    self.reset_inspector_state();
                }
                self.rebuild_focus_derived();
                if changed {
                    self.auto_select_filtered();
                }
                self.free = false;
                self.retarget(!self.placed);
                Vec::new()
            }
            OpsCommand::SetParked(parked) => {
                self.parked = parked;
                if parked {
                    self.drag = None;
                    return self.clear_hover();
                }
                Vec::new()
            }
            OpsCommand::Resize { width, height } => {
                if width < 2.0 || height < 2.0 {
                    return Vec::new();
                }
                self.viewport = (width, height);
                if !self.placed {
                    self.placed = true;
                    self.retarget(true);
                } else if !self.free {
                    self.retarget(true);
                }
                Vec::new()
            }
            OpsCommand::ZoomIn => {
                if self.parked {
                    return Vec::new();
                }
                self.stop_glide();
                self.free = true;
                self.arrived = true;
                let (w, h) = self.viewport;
                self.zoom_at(1.0 / 1.4, w / 2.0, h / 2.0)
            }
            OpsCommand::ZoomOut => {
                if self.parked {
                    return Vec::new();
                }
                self.stop_glide();
                self.free = true;
                self.arrived = true;
                let (w, h) = self.viewport;
                self.zoom_at(1.4, w / 2.0, h / 2.0)
            }
            OpsCommand::ResetView => {
                if self.parked {
                    return Vec::new();
                }
                self.free = false;
                if self.focus_sector.is_some() {
                    self.set_focus_and_emit(None)
                } else {
                    self.retarget(false);
                    Vec::new()
                }
            }
            OpsCommand::Focus => {
                if self.parked {
                    return Vec::new();
                }
                if self.focus_sector.is_none() {
                    let target = self
                        .hover_sector
                        .clone()
                        .or_else(|| {
                            self.layout
                                .zones
                                .iter()
                                .find(|z| !z.bodies.is_empty())
                                .map(|z| z.name.clone())
                        })
                        .or_else(|| self.layout.zones.first().map(|z| z.name.clone()));
                    if let Some(name) = target {
                        return self.set_focus_and_emit(Some(name));
                    }
                    self.free = false;
                    self.retarget(false);
                    return Vec::new();
                }
                if let Some(hover) = self.hover_sector.clone() {
                    if self
                        .focus_sector
                        .as_deref()
                        .is_some_and(|f| !f.eq_ignore_ascii_case(&hover))
                    {
                        return self.set_focus_and_emit(Some(hover));
                    }
                }
                self.free = false;
                self.retarget(false);
                Vec::new()
            }
            OpsCommand::ToggleDetail => {
                if self.parked {
                    return Vec::new();
                }
                let next = match self.inspector_mode {
                    InspectorMode::List => InspectorMode::Detail,
                    InspectorMode::Detail => InspectorMode::List,
                };
                self.set_inspector_mode(next);
                Vec::new()
            }
            OpsCommand::Overview => {
                if self.parked {
                    return Vec::new();
                }
                self.free = false;
                if self.focus_sector.is_some() {
                    self.set_focus_and_emit(None)
                } else {
                    self.retarget(false);
                    Vec::new()
                }
            }
            OpsCommand::SetInspectorMode(mode) => {
                if self.parked {
                    return Vec::new();
                }
                self.set_inspector_mode(mode);
                Vec::new()
            }
            OpsCommand::SelectBody(id) => {
                if self.parked {
                    return Vec::new();
                }
                self.select_body(id);
                Vec::new()
            }
            OpsCommand::NextBody => {
                if self.parked {
                    return Vec::new();
                }
                self.step_selected_body(true);
                Vec::new()
            }
            OpsCommand::PrevBody => {
                if self.parked {
                    return Vec::new();
                }
                self.step_selected_body(false);
                Vec::new()
            }
            OpsCommand::NextNeedsYou => {
                if self.parked {
                    return Vec::new();
                }
                self.step_needs_you(true, current_epoch_ms())
            }
            OpsCommand::PrevNeedsYou => {
                if self.parked {
                    return Vec::new();
                }
                self.step_needs_you(false, current_epoch_ms())
            }
            OpsCommand::SetFilter(filter) => {
                if self.parked {
                    return Vec::new();
                }
                self.set_filter(filter);
                Vec::new()
            }
            OpsCommand::ToggleFilter(filter) => {
                if self.parked {
                    return Vec::new();
                }
                let next = if self.sector_filter == filter {
                    SectorFilter::All
                } else {
                    filter
                };
                self.set_filter(next);
                Vec::new()
            }
            OpsCommand::OpenSelected => {
                if self.parked {
                    return Vec::new();
                }
                match self.selected_body() {
                    Some(b) if b.kind == "session" => vec![OpsEvent::OpenSession(b.id.clone())],
                    Some(b) => vec![OpsEvent::SelectGoal(b.id.clone())],
                    None => Vec::new(),
                }
            }
            OpsCommand::OpenLastSession => {
                if self.parked {
                    return Vec::new();
                }
                match self.selected_body() {
                    Some(b) => match preferred_session_id(b) {
                        Some(sid) => vec![OpsEvent::OpenSession(sid.to_string())],
                        None => vec![OpsEvent::SelectGoal(b.id.clone())],
                    },
                    None => Vec::new(),
                }
            }
            OpsCommand::QuickChat => {
                if self.parked {
                    return Vec::new();
                }
                self.quick_chat_target()
                    .map(|id| vec![OpsEvent::QuickChat(id)])
                    .unwrap_or_default()
            }
            OpsCommand::JumpDock(slot) => {
                if self.parked || slot == 0 {
                    return Vec::new();
                }
                let Some(name) = self.dock.get(slot - 1).cloned() else {
                    return Vec::new();
                };
                if self.focus_sector.as_deref().is_some_and(|f| f.eq_ignore_ascii_case(&name)) {
                    self.free = false;
                    self.retarget(false);
                    return Vec::new();
                }
                self.set_focus_and_emit(Some(name))
            }
            OpsCommand::JumpBack => {
                if self.parked {
                    return Vec::new();
                }
                let skip = usize::from(self.focus_sector.is_some());
                let target = self
                    .focus_history
                    .iter()
                    .skip(skip)
                    .find(|h| self.zone_exists(h))
                    .cloned();
                match target {
                    Some(name) => self.set_focus_and_emit(Some(name)),
                    None => Vec::new(),
                }
            }
            OpsCommand::TickGlide(dt) => {
                self.tick_glide(dt);
                Vec::new()
            }
            OpsCommand::Show | OpsCommand::Hide | OpsCommand::Toggle | OpsCommand::Quit => Vec::new(),
        }
    }

    pub fn zones(&self) -> &[Zone] {
        &self.layout.zones
    }

    pub fn layout(&self) -> &ZoneLayout {
        &self.layout
    }

    pub fn body_positions(&self) -> &HashMap<String, [f64; 3]> {
        &self.body_pos
    }

    pub fn focused_zone(&self) -> Option<&Zone> {
        let focus = self.focus_sector.as_deref()?;
        self.layout
            .zones
            .iter()
            .find(|z| z.name.eq_ignore_ascii_case(focus) || z.name.to_lowercase() == focus.to_lowercase())
    }

    pub fn focused_sessions(&self) -> &[PlacedSession] {
        &self.focused_sessions
    }

    pub fn side_hub(&self) -> &SideHubGoals {
        &self.side_hub
    }

    pub fn focus_sector(&self) -> Option<&str> {
        self.focus_sector.as_deref()
    }

    pub fn cam(&self) -> Cam {
        self.cam
    }

    pub fn goal_cam(&self) -> Cam {
        self.goal_cam
    }

    pub fn is_gliding(&self) -> bool {
        self.gliding || self.ring_gliding
    }

    pub fn inspector_mode(&self) -> InspectorMode {
        self.inspector_mode
    }

    pub fn selected_body_id(&self) -> Option<&str> {
        self.selected_body_id.as_deref()
    }

    /// Quick chat target for the selection: a session node itself; for a goal, the session the
    /// user most likely wants to answer (finished-unread, then running, then first listed), else
    /// the goal body id (opens a new chat on it).
    pub fn quick_chat_target(&self) -> Option<String> {
        let body = self.selected_body()?;
        Some(
            preferred_session_id(body)
                .map(str::to_string)
                .unwrap_or_else(|| body.id.clone()),
        )
    }

    pub fn selected_body(&self) -> Option<&CosmicBody> {
        let id = self.selected_body_id.as_deref()?;
        self.focused_zone()
            .and_then(|z| z.bodies.iter().find(|b| b.id == id))
            .or_else(|| self.bodies.iter().find(|b| b.id == id))
    }

    pub fn ring_angle(&self) -> f64 {
        self.ring_angle
    }

    pub fn goal_ring_angle(&self) -> f64 {
        self.goal_ring_angle
    }

    pub fn is_ring_gliding(&self) -> bool {
        self.ring_gliding
    }

    /// Bodies in the currently focused zone in deterministic ring order (`Now`, `Run`, `Idle`, then `id`).
    pub fn focused_bodies_ordered(&self) -> Vec<&CosmicBody> {
        let Some(fz) = self.focused_zone() else {
            return Vec::new();
        };
        let rank = |r: CosmicRing| match r {
            CosmicRing::Now => 0u8,
            CosmicRing::Run => 1,
            CosmicRing::Idle => 2,
        };
        let mut out: Vec<&CosmicBody> = fz.bodies.iter().collect();
        out.sort_by(|a, b| rank(a.ring).cmp(&rank(b.ring)).then_with(|| a.id.cmp(&b.id)));
        out
    }

    pub fn sector_filter(&self) -> SectorFilter {
        self.sector_filter
    }

    /// [`Self::focused_bodies_ordered`] narrowed to the active [`SectorFilter`].
    pub fn filtered_bodies_ordered(&self) -> Vec<&CosmicBody> {
        let f = self.sector_filter;
        self.focused_bodies_ordered()
            .into_iter()
            .filter(|b| f.matches(b))
            .collect()
    }

    /// Triage queue for `scope` (`None` = all sectors, `Some(sector)` = that sector),
    /// ordered by urgency then oldest `waiting_since` first.
    pub fn triage_queue(&self, scope: Option<&str>, now: u64) -> Vec<TriageItem<'_>> {
        triage_queue(&self.bodies, scope, now)
    }

    /// Counts of the focused sector's bodies per filter (zeros when nothing is focused).
    pub fn sector_filter_counts(&self) -> SectorFilterCounts {
        let Some(fz) = self.focused_zone() else {
            return SectorFilterCounts::default();
        };
        SectorFilterCounts {
            all: fz.bodies.len(),
            running: fz.bodies.iter().filter(|b| is_running_body(b)).count(),
            waiting: fz.bodies.iter().filter(|b| is_waiting_body(b)).count(),
            idle: fz.bodies.iter().filter(|b| is_idle_body(b)).count(),
        }
    }

    /// Quick-jump dock badges in slot order (`1`..`4`).
    pub fn sector_dock(&self) -> Vec<DockSector> {
        let focus = self.focus_sector.as_deref();
        self.dock
            .iter()
            .enumerate()
            .filter_map(|(i, name)| {
                let z = self.layout.zones.iter().find(|z| z.name.eq_ignore_ascii_case(name))?;
                Some(DockSector {
                    slot: i + 1,
                    name: z.name.clone(),
                    tint: zone_tint(z),
                    current: focus.is_some_and(|f| f.eq_ignore_ascii_case(&z.name)),
                    running: z.bodies.iter().filter(|b| is_running_body(b)).count(),
                    waiting: z.bodies.iter().filter(|b| is_waiting_body(b)).count(),
                })
            })
            .collect()
    }

    fn zone_exists(&self, name: &str) -> bool {
        self.layout.zones.iter().any(|z| z.name.eq_ignore_ascii_case(name))
    }

    /// Records the focused sector in the history and gives it a dock slot when it has none:
    /// a free slot, else the slot of the least recently focused sector (other slots stay put).
    fn note_focus(&mut self) {
        let Some(focus) = self.focus_sector.clone() else {
            return;
        };
        self.focus_history.retain(|h| !h.eq_ignore_ascii_case(&focus));
        self.focus_history.insert(0, focus.clone());
        self.focus_history.truncate(16);
        if self.dock.iter().any(|d| d.eq_ignore_ascii_case(&focus)) {
            return;
        }
        if self.dock.len() < DOCK_SLOTS {
            self.dock.push(focus);
            return;
        }
        let age = |name: &str| {
            self.focus_history
                .iter()
                .position(|h| h.eq_ignore_ascii_case(name))
                .unwrap_or(usize::MAX)
        };
        let victim = (0..self.dock.len())
            .max_by(|&a, &b| age(&self.dock[a]).cmp(&age(&self.dock[b])).then(a.cmp(&b)))
            .unwrap_or(DOCK_SLOTS - 1);
        self.dock[victim] = focus;
    }

    /// Drops dock slots whose sector is gone and fills free slots with the most active sectors.
    fn refresh_dock(&mut self) {
        let zones = &self.layout.zones;
        self.dock.retain(|d| zones.iter().any(|z| z.name.eq_ignore_ascii_case(d)));
        if self.dock.len() >= DOCK_SLOTS {
            return;
        }
        for name in rank_active_sectors(zones) {
            if self.dock.len() >= DOCK_SLOTS {
                break;
            }
            if !self.dock.iter().any(|d| d.eq_ignore_ascii_case(&name)) {
                self.dock.push(name);
            }
        }
    }

    pub fn intake_y(&self) -> f64 {
        self.intake_y
    }

    pub fn ground_r(&self) -> f64 {
        self.ground_r
    }

    pub fn unsorted_count(&self) -> u32 {
        self.unsorted_count
    }

    pub fn any_running(&self) -> bool {
        self.any_running
    }

    pub fn parked(&self) -> bool {
        self.parked
    }

    pub fn viewport(&self) -> (f64, f64) {
        self.viewport
    }

    pub fn hover_body_id(&self) -> Option<&str> {
        self.hover_body_id.as_deref()
    }

    pub fn hover_moon_id(&self) -> Option<&str> {
        self.hover_moon_id.as_deref()
    }

    pub fn hover_sector(&self) -> Option<&str> {
        self.hover_sector.as_deref()
    }

    pub fn hover_intake(&self) -> bool {
        self.hover_intake
    }

    /// Returns `true` when the pointer is over a clickable target on the radar canvas.
    pub fn is_hover_clickable(&self) -> bool {
        !self.parked
            && (self.hover_moon_id.is_some()
                || self.hover_body_id.is_some()
                || self.hover_sector.is_some()
                || self.hover_intake)
    }

    pub fn focus_hub_ring(&self) -> Option<(f64, f64, f64)> {
        self.focused_zone()
            .map(|z| (z.cx, z.cz, focus_hub_radius(self.focused_sessions.len())))
    }

    pub fn is_dim(&self, sector: &str) -> bool {
        match self.focus_sector.as_deref() {
            Some(f) => f.to_lowercase() != sector.to_lowercase(),
            None => false,
        }
    }

    pub fn fit(&self, bw: f64, bh: f64) -> f64 {
        let aspect = self.viewport.0 / self.viewport.1.max(1.0);
        bw.max(bh * aspect)
    }

    pub fn overview_cam(&self) -> Cam {
        let top = -self.layout.d / 2.0 - 0.5;
        let bottom = self.intake_y + 0.7;
        Cam {
            x: 0.0,
            y: (top + bottom) / 2.0,
            span: self.fit((self.layout.w + 0.8) * 1.12, (bottom - top) * 1.12),
        }
    }

    pub fn focus_span(&self) -> f64 {
        self.fit((SCOPE_R_IDLE + 0.8) * 2.0, (SCOPE_R_IDLE + 0.95) * 2.0) * FOCUS_SPAN_ZOOM_OUT
    }

    /// Left-shifted focus camera: offsets `x` positively in world space so the focused ring
    /// sits left-of-center on screen, leaving room for the right-side inspector panel.
    pub fn focus_cam(&self, fz: &Zone) -> Cam {
        let span = self.focus_span();
        Cam {
            x: fz.cx + span * FOCUS_CAM_SHIFT_X,
            y: fz.cz,
            span,
        }
    }

    /// Top-left screen position of the focus card: docked just right of the focused sector's
    /// settled outermost session ring and vertically centred on the scope, clamped inside the
    /// viewport (leaving `bottom_reserve` px free for the zoom controls). Using the settled
    /// `focus_cam` prevents the card from sliding or resizing while the ring glides into place.
    /// `None` when no sector is focused.
    pub fn focus_card_origin(&self, card_w: f64, card_h: f64, bottom_reserve: f64) -> Option<(f64, f64)> {
        let fz = self.focused_zone()?;
        let cam = self.focus_cam(fz);
        let (w, h) = self.viewport;
        let margin = 16.0;
        let (cx, cy) = self.world_to_screen_cam(cam, fz.cx, fz.cz);
        let (edge_x, _) =
            self.world_to_screen_cam(cam, fz.cx + SCOPE_R_IDLE + FOCUS_CARD_RING_CLEARANCE, fz.cz);
        let left = (edge_x + 28.0).max(cx).min(w - card_w - margin).max(margin);
        let top = (cy - card_h / 2.0)
            .min(h - card_h - bottom_reserve)
            .max(margin);
        Some((left, top))
    }

    /// Projects world coordinates `(wx, wy)` to screen pixels using an explicit camera `cam`.
    pub fn world_to_screen_cam(&self, cam: Cam, wx: f64, wy: f64) -> (f64, f64) {
        let (w, h) = self.viewport;
        let vw = cam.span;
        let vh = (cam.span * h) / w.max(1.0);
        let x0 = cam.x - vw / 2.0;
        let y0 = cam.y - vh / 2.0;
        let k = w / vw;
        ((wx - x0) * k, (wy - y0) * k)
    }

    pub fn world_to_screen(&self, wx: f64, wy: f64) -> (f64, f64) {
        self.world_to_screen_cam(self.cam, wx, wy)
    }

    pub fn screen_to_world(&self, sx: f64, sy: f64) -> (f64, f64) {
        let (w, h) = self.viewport;
        let vw = self.cam.span;
        let vh = (self.cam.span * h) / w.max(1.0);
        let x0 = self.cam.x - vw / 2.0;
        let y0 = self.cam.y - vh / 2.0;
        (x0 + (sx / w.max(1.0)) * vw, y0 + (sy / h.max(1.0)) * vh)
    }

    pub fn tick_glide(&mut self, dt_secs: f64) -> bool {
        if !self.gliding && !self.ring_gliding {
            return false;
        }
        let dt = dt_secs.clamp(0.0, 0.05);
        let f = 1.0 - (-GLIDE_RATE * dt).exp();

        if self.gliding {
            let g = self.goal_cam;
            self.cam.x += (g.x - self.cam.x) * f;
            self.cam.y += (g.y - self.cam.y) * f;
            self.cam.span = (self.cam.span.ln() + (g.span.ln() - self.cam.span.ln()) * f).exp();

            let done = (g.x - self.cam.x).abs() < g.span * 0.002
                && (g.y - self.cam.y).abs() < g.span * 0.002
                && (g.span / self.cam.span - 1.0).abs() < 0.003;
            if done {
                self.cam = g;
                self.gliding = false;
                self.arrived = true;
            }
        }

        if self.ring_gliding {
            self.ring_angle += (self.goal_ring_angle - self.ring_angle) * f;
            if (self.goal_ring_angle - self.ring_angle).abs() < 0.002 {
                self.ring_angle = normalize_angle(self.goal_ring_angle);
                self.goal_ring_angle = self.ring_angle;
                self.ring_gliding = false;
            }
            self.rebuild_focus_derived();
        }

        self.is_gliding()
    }

    pub fn wheel(&mut self, delta_y: f64, sx: f64, sy: f64) -> Vec<OpsEvent> {
        if self.parked {
            return Vec::new();
        }
        self.stop_glide();
        self.free = true;
        self.arrived = true;
        self.zoom_at((delta_y * 0.0015).exp(), sx, sy)
    }

    pub fn zoom_at(&mut self, factor: f64, sx: f64, sy: f64) -> Vec<OpsEvent> {
        let (w, h) = self.viewport;
        let ov = self.overview_cam().span;
        let fs = self.focus_span();
        let exit_focus_span = (fs * 1.6).min((ov * 1.35).max(fs * 1.35));
        let max_span = (ov * 1.6).max(exit_focus_span * 1.1);
        let span = (self.cam.span * factor).clamp(fs * 0.45, max_span);
        let vh = (self.cam.span * h) / w.max(1.0);
        let wx = self.cam.x - self.cam.span / 2.0 + (sx / w.max(1.0)) * self.cam.span;
        let wy = self.cam.y - vh / 2.0 + (sy / h.max(1.0)) * vh;
        let r = span / self.cam.span;
        self.cam = Cam {
            x: wx - (wx - self.cam.x) * r,
            y: wy - (wy - self.cam.y) * r,
            span,
        };
        if self.focus_sector.is_some() && factor > 1.0 && self.arrived && span > exit_focus_span {
            return self.set_focus_and_emit(None);
        }
        Vec::new()
    }

    pub fn pointer_down(&mut self, sx: f64, sy: f64) {
        if self.parked {
            return;
        }
        self.drag = Some(DragState {
            start_x: sx,
            start_y: sy,
            cam_x: self.cam.x,
            cam_y: self.cam.y,
            moved: false,
        });
    }

    pub fn pointer_move(&mut self, sx: f64, sy: f64) -> Vec<OpsEvent> {
        if self.parked {
            return Vec::new();
        }
        if let Some(mut g) = self.drag {
            let dx = sx - g.start_x;
            let dy = sy - g.start_y;
            let mut events = Vec::new();
            if !g.moved {
                if dx.hypot(dy) < DRAG_PX {
                    return Vec::new();
                }
                g.moved = true;
                self.stop_glide();
                self.free = true;
                self.arrived = true;
                events.extend(self.clear_hover());
            }
            let k = self.cam.span / self.viewport.0.max(1.0);
            self.cam.x = g.cam_x - dx * k;
            self.cam.y = g.cam_y - dy * k;
            self.drag = Some(g);
            return events;
        }

        self.update_hover(sx, sy)
    }

    pub fn pointer_up(&mut self, sx: f64, sy: f64) -> Vec<OpsEvent> {
        let Some(g) = self.drag.take() else {
            return Vec::new();
        };
        if g.moved || self.parked {
            return Vec::new();
        }
        self.click_at(sx, sy)
    }

    /// Hit-tests screen coordinates `(sx, sy)` against sessions, goal bodies, the intake pad, and zones.
    pub fn hit_test(&self, sx: f64, sy: f64) -> Option<HitTarget> {
        let (wx, wz) = self.screen_to_world(sx, sy);

        // 1. Focused session nodes (highest priority, drawn on top)
        for s in &self.focused_sessions {
            if (wx - s.x).hypot(wz - s.z) <= 0.135 {
                return Some(HitTarget::Session {
                    id: s.moon.id.clone(),
                    body_id: s.body.id.clone(),
                    sector: s.body.sector.clone(),
                });
            }
        }

        // 2. Goal bodies
        let focus_name = self.focused_zone().map(|z| z.name.as_str());
        for z in &self.layout.zones {
            let in_focus = focus_name.is_some_and(|f| f == z.name);
            for b in &z.bodies {
                let Some(&[bx, _, bz]) = self.body_pos.get(&b.id) else {
                    continue;
                };
                let s = match status_of(b) {
                    Status::Now => 0.055,
                    Status::Open => 0.045,
                    _ => 0.05,
                };
                let hit_r = if in_focus { s * 2.1 } else { 0.19 };
                if (wx - bx).hypot(wz - bz) <= hit_r {
                    return Some(HitTarget::Body {
                        id: b.id.clone(),
                        sector: z.name.clone(),
                    });
                }
            }
        }

        // 3. Intake pad (only interactive when unsorted_count > 0)
        if self.unsorted_count > 0 && wx.hypot(wz - self.intake_y) <= 0.3 {
            return Some(HitTarget::Intake);
        }

        // 4. Sector zone floor circles
        let zone_r = SCOPE_R_IDLE + 0.35;
        for z in &self.layout.zones {
            if (wx - z.cx).hypot(wz - z.cz) <= zone_r {
                return Some(HitTarget::Zone(z.name.clone()));
            }
        }

        None
    }

    fn click_at(&mut self, sx: f64, sy: f64) -> Vec<OpsEvent> {
        let Some(hit) = self.hit_test(sx, sy) else {
            return Vec::new();
        };
        match hit {
            HitTarget::Session { id, .. } => vec![OpsEvent::OpenSession(id)],
            HitTarget::Body { id, sector } => {
                let in_focus = self
                    .focus_sector
                    .as_deref()
                    .is_some_and(|f| f.to_lowercase() == sector.to_lowercase());
                if in_focus {
                    self.select_body(Some(id.clone()));
                    vec![OpsEvent::SelectGoal(id)]
                } else {
                    self.set_focus_and_emit(Some(sector))
                }
            }
            HitTarget::Intake => vec![OpsEvent::ClickIntake],
            HitTarget::Zone(name) => {
                let focused = self
                    .focus_sector
                    .as_deref()
                    .is_some_and(|f| f.to_lowercase() == name.to_lowercase());
                if focused {
                    self.set_focus_and_emit(None)
                } else {
                    self.set_focus_and_emit(Some(name))
                }
            }
        }
    }

    fn update_hover(&mut self, sx: f64, sy: f64) -> Vec<OpsEvent> {
        let hit = self.hit_test(sx, sy);
        let (next_body, next_moon, next_sector, next_intake) = match hit {
            Some(HitTarget::Session { id, .. }) => (None, Some(id), None, false),
            Some(HitTarget::Body { id, sector }) => {
                let in_focus = self
                    .focus_sector
                    .as_deref()
                    .is_some_and(|f| f.to_lowercase() == sector.to_lowercase());
                if in_focus {
                    (Some(id), None, Some(sector), false)
                } else {
                    (None, None, Some(sector), false)
                }
            }
            Some(HitTarget::Zone(name)) => (None, None, Some(name), false),
            Some(HitTarget::Intake) => (None, None, None, true),
            None => (None, None, None, false),
        };

        if next_body != self.hover_body_id
            || next_moon != self.hover_moon_id
            || next_sector != self.hover_sector
            || next_intake != self.hover_intake
        {
            self.hover_body_id = next_body.clone();
            self.hover_moon_id = next_moon.clone();
            self.hover_sector = next_sector.clone();
            self.hover_intake = next_intake;
            vec![OpsEvent::HoverChanged {
                body_id: next_body,
                moon_id: next_moon,
                sector: next_sector,
            }]
        } else {
            Vec::new()
        }
    }

    fn clear_hover(&mut self) -> Vec<OpsEvent> {
        if self.hover_body_id.is_some()
            || self.hover_moon_id.is_some()
            || self.hover_sector.is_some()
            || self.hover_intake
        {
            self.hover_body_id = None;
            self.hover_moon_id = None;
            self.hover_sector = None;
            self.hover_intake = false;
            vec![OpsEvent::HoverChanged {
                body_id: None,
                moon_id: None,
                sector: None,
            }]
        } else {
            Vec::new()
        }
    }

    fn set_focus_and_emit(&mut self, sector: Option<String>) -> Vec<OpsEvent> {
        let changed = self.focus_sector.as_deref().map(str::to_lowercase)
            != sector.as_deref().map(str::to_lowercase);
        self.focus_sector = sector.clone();
        self.note_focus();
        if changed {
            self.reset_inspector_state();
        }
        self.rebuild_focus_derived();
        if changed {
            self.auto_select_filtered();
        }
        self.free = false;
        self.retarget(!self.placed);
        vec![OpsEvent::FocusSector(sector)]
    }

    fn set_filter(&mut self, filter: SectorFilter) {
        self.sector_filter = filter;
        let visible = self
            .selected_body_id
            .as_deref()
            .is_some_and(|id| self.filtered_bodies_ordered().iter().any(|b| b.id == id));
        if !visible {
            self.selected_body_id = None;
            self.auto_select_filtered();
        }
    }

    /// Selects the first body of the filtered focus list and glides it to 3 o'clock.
    fn auto_select_filtered(&mut self) {
        if let Some(first_id) = self.filtered_bodies_ordered().first().map(|b| b.id.clone()) {
            self.selected_body_id = Some(first_id.clone());
            self.glide_ring_to_body(&first_id);
        }
    }

    fn reset_inspector_state(&mut self) {
        self.sector_filter = SectorFilter::All;
        self.selected_body_id = None;
        self.inspector_mode = InspectorMode::List;
        self.ring_angle = 0.0;
        self.goal_ring_angle = 0.0;
        self.ring_gliding = false;
    }

    fn set_inspector_mode(&mut self, mode: InspectorMode) {
        self.inspector_mode = mode;
        if mode == InspectorMode::Detail {
            let valid = self.selected_body_id.as_deref().is_some_and(|id| {
                self.focused_zone()
                    .is_some_and(|fz| fz.bodies.iter().any(|b| b.id == id))
            });
            if !valid {
                self.auto_select_filtered();
            }
        }
    }

    fn select_body(&mut self, id: Option<String>) {
        let Some(id) = id else {
            self.selected_body_id = None;
            return;
        };
        let in_focus = self
            .focused_zone()
            .is_some_and(|fz| fz.bodies.iter().any(|b| b.id == id));
        if in_focus {
            self.selected_body_id = Some(id.clone());
            self.glide_ring_to_body(&id);
        }
    }

    fn step_selected_body(&mut self, forward: bool) {
        let ids: Vec<String> = self
            .filtered_bodies_ordered()
            .into_iter()
            .map(|b| b.id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        let len = ids.len();
        let next_idx = match self
            .selected_body_id
            .as_deref()
            .and_then(|sel| ids.iter().position(|id| id == sel))
        {
            Some(i) if forward => (i + 1) % len,
            Some(i) => (i + len - 1) % len,
            None if forward => 0,
            None => len - 1,
        };
        let next_id = ids[next_idx].clone();
        self.selected_body_id = Some(next_id.clone());
        self.glide_ring_to_body(&next_id);
    }

    fn step_needs_you(&mut self, forward: bool, now: u64) -> Vec<OpsEvent> {
        let targets: Vec<(String, String)> = triage_queue(&self.bodies, None, now)
            .into_iter()
            .filter(|item| item.triage.needs_you())
            .map(|item| (item.body.id.clone(), item.body.sector.clone()))
            .collect();
        if targets.is_empty() {
            return Vec::new();
        }
        let len = targets.len();
        let next_idx = match self
            .selected_body_id
            .as_deref()
            .and_then(|sel| targets.iter().position(|(id, _)| id == sel))
        {
            Some(i) if forward => (i + 1) % len,
            Some(i) => (i + len - 1) % len,
            None if forward => 0,
            None => len - 1,
        };
        let (next_id, next_sector) = targets[next_idx].clone();
        let same_sector = self
            .focus_sector
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case(&next_sector));
        let mut events = Vec::new();
        if !same_sector {
            events.extend(self.set_focus_and_emit(Some(next_sector)));
        }
        self.select_body(Some(next_id));
        events
    }

    fn glide_ring_to_body(&mut self, body_id: &str) {
        let Some(fz) = self.focused_zone() else {
            return;
        };
        let Some(&[bx, _, bz]) = self.base_body_pos.get(body_id) else {
            return;
        };
        let dx = bx - fz.cx;
        let dz = bz - fz.cz;
        if dx.hypot(dz) < 1e-6 {
            self.goal_ring_angle = self.ring_angle;
            self.ring_gliding = false;
            return;
        }
        let base_theta = dz.atan2(dx);
        let desired = -base_theta;
        let delta = normalize_angle(desired - self.ring_angle);
        if delta.abs() < 1e-6 {
            self.ring_angle = normalize_angle(desired);
            self.goal_ring_angle = self.ring_angle;
            self.ring_gliding = false;
            self.rebuild_focus_derived();
        } else {
            self.goal_ring_angle = self.ring_angle + delta;
            self.ring_gliding = true;
        }
    }

    fn rebuild_layout(&mut self) {
        self.layout = layout_zones(&self.sectors, &self.bodies);
        let mut positions = HashMap::new();
        for z in &self.layout.zones {
            positions.extend(place_bodies(z));
        }
        self.base_body_pos = positions.clone();
        self.body_pos = positions;
        self.intake_y = self.layout.d / 2.0 + 1.2;
        self.ground_r = 30.0_f64.max(self.layout.w.max(self.layout.d) * 1.6);
        self.refresh_dock();
        self.rebuild_focus_derived();
    }

    fn rebuild_focus_derived(&mut self) {
        self.body_pos = self.base_body_pos.clone();
        if let Some(fz) = self.focused_zone().cloned() {
            if self.ring_angle.abs() > 1e-9 {
                let (sin_a, cos_a) = self.ring_angle.sin_cos();
                for b in &fz.bodies {
                    if let Some(&[bx, by, bz]) = self.base_body_pos.get(&b.id) {
                        let dx = bx - fz.cx;
                        let dz = bz - fz.cz;
                        self.body_pos.insert(
                            b.id.clone(),
                            [
                                fz.cx + dx * cos_a - dz * sin_a,
                                by,
                                fz.cz + dx * sin_a + dz * cos_a,
                            ],
                        );
                    }
                }
            }
            self.focused_sessions = place_sessions(&fz, &self.body_pos, self.ring_angle);
            self.side_hub = split_side_hub_goals(&fz, &self.body_pos);
        } else {
            self.focused_sessions.clear();
            self.side_hub = SideHubGoals::default();
        }
    }

    fn stop_glide(&mut self) {
        self.gliding = false;
    }

    fn retarget(&mut self, snap: bool) {
        self.goal_cam = match self.focused_zone() {
            Some(fz) => self.focus_cam(fz),
            None => self.overview_cam(),
        };
        self.arrived = false;
        if snap {
            self.stop_glide();
            self.cam = self.goal_cam;
            self.arrived = true;
        } else {
            self.gliding = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moon(id: &str, running: bool, error: bool, unseen: bool, wave: bool) -> CosmicMoon {
        CosmicMoon {
            id: id.into(),
            title: id.into(),
            running,
            error,
            unseen,
            wave,
            ..Default::default()
        }
    }

    fn body(id: &str, sector: &str, ring: CosmicRing) -> CosmicBody {
        CosmicBody {
            id: id.into(),
            label: id.into(),
            title: id.into(),
            ring,
            sector: sector.into(),
            ..Default::default()
        }
    }

    #[test]
    fn status_and_colors_match_ts() {
        let mut b = body("g1", "Relie", CosmicRing::Now);
        b.running = true;
        assert_eq!(status_of(&b), Status::Now);
        assert_eq!(status_color(Status::Now, true), NEED_AMBER);

        b.ring = CosmicRing::Run;
        assert_eq!(status_of(&b), Status::Run);
        assert_eq!(status_color(Status::Run, false), RUN_BLUE);
        assert_eq!(status_color(Status::Run, true), WAVE_RUN);

        b.running = false;
        b.unseen = 2;
        assert_eq!(status_of(&b), Status::Done);
        assert_eq!(status_color(Status::Done, false), DONE_GREEN);
        assert_eq!(status_color(Status::Done, true), WAVE_DONE);

        b.unseen = 0;
        b.moons.push(moon("m1", false, true, false, false));
        assert_eq!(status_of(&b), Status::Error);
        assert_eq!(status_color(Status::Error, false), ERROR_RED);

        b.moons.clear();
        assert_eq!(status_of(&b), Status::Open);
        assert_eq!(status_color(Status::Open, false), OPEN_SLATE);
    }

    #[test]
    fn ago_formatting() {
        let now = 10_000_000_000;
        assert_eq!(ago(now, now), "now");
        assert_eq!(ago(now - 20_000, now), "now");
        assert_eq!(ago(now - 4 * 60_000, now), "4m");
        assert_eq!(ago(now - 2 * 3_600_000, now), "2h");
        assert_eq!(ago(now - 3 * 86_400_000, now), "3d");
    }

    #[test]
    fn columns_for_matches_breakpoints() {
        assert_eq!(columns_for(0), 1);
        assert_eq!(columns_for(1), 1);
        assert_eq!(columns_for(2), 2);
        assert_eq!(columns_for(4), 2);
        assert_eq!(columns_for(5), 3);
        assert_eq!(columns_for(9), 3);
        assert_eq!(columns_for(12), 4);
        assert_eq!(columns_for(20), 5);
        assert_eq!(columns_for(30), 6);
        assert_eq!(columns_for(36), 7);
    }

    #[test]
    fn layout_zones_dedups_and_centers_partial_last_row() {
        let sectors = vec!["Relie".into(), "relie".into(), "Lumigna".into(), "Flowmap".into()];
        let mut b1 = body("g1", "RELIE", CosmicRing::Run);
        b1.running = true;
        let mut b2 = body("g2", "UnknownSec", CosmicRing::Now);
        b2.unseen = 1;
        let b3 = body("g3", "Lumigna", CosmicRing::Idle);

        let l = layout_zones(&sectors, &[b1, b2, b3]);
        // 3 unique sectors + "Other" = 4 zones -> 2x2 grid
        assert_eq!(l.zones.len(), 4);
        assert_eq!(l.zones[0].name, "Relie");
        assert_eq!(l.zones[0].working, 1);
        assert_eq!(l.zones[3].name, "Other");
        assert_eq!(l.zones[3].needs, 1);
        assert!((l.w - (2.0 * TILE_SIZE + GAP)).abs() < 1e-9);
        assert!((l.d - (2.0 * TILE_SIZE + GAP)).abs() < 1e-9);

        // 3 zones -> 2 cols, 2 rows; last row has 1 item centered at cx = 0
        let l3 = layout_zones(&["A".into(), "B".into(), "C".into()], &[]);
        assert_eq!(l3.zones.len(), 3);
        assert!(l3.zones[2].cx.abs() < 1e-9);
    }

    #[test]
    fn place_bodies_centers_single_now_and_distributes_rings() {
        let mut z = Zone {
            name: "Relie".into(),
            cx: 1.5,
            cz: -2.0,
            ..Default::default()
        };
        z.bodies.push(body("b1", "Relie", CosmicRing::Now));
        z.bodies.push(body("b2", "Relie", CosmicRing::Idle));
        z.bodies.push(body("b3", "Relie", CosmicRing::Idle));

        let pos = place_bodies(&z);
        assert_eq!(pos["b1"], [1.5, 0.02, -2.0]);
        let p2 = pos["b2"];
        let p3 = pos["b3"];
        let d2 = (p2[0] - z.cx).hypot(p2[2] - z.cz);
        let d3 = (p3[0] - z.cx).hypot(p3[2] - z.cz);
        assert!((d2 - SCOPE_R_IDLE).abs() < 1e-9);
        assert!((d3 - SCOPE_R_IDLE).abs() < 1e-9);
        // Opposite sides of the idle ring
        assert!(((p2[0] - z.cx) + (p3[0] - z.cx)).abs() < 1e-9);
    }

    #[test]
    fn place_sessions_caps_at_three_and_separates_angles() {
        let mut b = body("g1", "Relie", CosmicRing::Idle);
        b.moons = (0..5).map(|i| moon(&format!("m{i}"), true, false, false, false)).collect();
        let z = Zone {
            name: "Relie".into(),
            cx: 0.0,
            cz: 0.0,
            bodies: vec![b],
            ..Default::default()
        };
        let pos = place_bodies(&z);
        let placed = place_sessions(&z, &pos, 0.0);
        assert_eq!(placed.len(), MAX_SESSIONS_PER_GOAL);
        for i in 1..placed.len() {
            assert!(placed[i].angle - placed[i - 1].angle >= 0.239);
        }
    }

    /// Rotating the ring must move session nodes and their link control points continuously:
    /// no side-flip of a radial (goal-less) link, no reorder jump when crossing the ±π seam.
    #[test]
    fn place_sessions_is_continuous_while_ring_rotates() {
        let mut solo = body("solo", "Relie", CosmicRing::Idle);
        solo.moons = vec![moon("s0", true, false, false, false)];
        let mut g = body("g", "Relie", CosmicRing::Idle);
        g.moons = (0..2).map(|i| moon(&format!("g{i}"), false, false, false, false)).collect();
        let z = Zone {
            name: "Relie".into(),
            cx: 0.0,
            cz: 0.0,
            bodies: vec![solo, g],
            ..Default::default()
        };
        let at = |theta: f64| {
            let mut pos = HashMap::new();
            pos.insert("solo".to_string(), [0.6 * theta.cos(), 0.02, 0.6 * theta.sin()]);
            let t2 = theta + 2.0;
            pos.insert("g".to_string(), [0.6 * t2.cos(), 0.02, 0.6 * t2.sin()]);
            let mut out: HashMap<String, (f64, f64, f64, f64)> = HashMap::new();
            for p in place_sessions(&z, &pos, 0.0) {
                out.insert(p.moon.id.clone(), (p.x, p.z, p.cx, p.cz));
            }
            out
        };
        let steps = 720;
        let mut prev = at(0.0);
        for k in 1..=steps {
            let cur = at(k as f64 * PI * 2.0 / steps as f64);
            for (id, &(x, z, cx, cz)) in &cur {
                let (px0, pz0, pcx, pcz) = prev[id];
                let node = (x - px0).hypot(z - pz0);
                let ctrl = (cx - pcx).hypot(cz - pcz);
                assert!(node < 0.05, "{id} node jumped {node} at step {k}");
                assert!(ctrl < 0.05, "{id} link control jumped {ctrl} at step {k}");
            }
            prev = cur;
        }
    }

    #[test]
    fn focus_card_docks_right_of_focused_ring() {
        let mut m = OpsModel::default();
        m.apply(OpsCommand::SetData {
            bodies: vec![body("a", "Relie", CosmicRing::Idle)],
            sectors: vec!["Relie".into()],
            unsorted_count: 0,
            any_running: false,
        });
        m.apply(OpsCommand::Resize {
            width: 1536.0,
            height: 800.0,
        });
        assert!(m.focus_card_origin(404.0, 400.0, 60.0).is_none());
        m.apply(OpsCommand::SetFocusSector(Some("Relie".into())));
        for _ in 0..400 {
            if !m.tick_glide(0.016) {
                break;
            }
        }
        let fz = m.focused_zone().unwrap().clone();
        let (left, top) = m.focus_card_origin(404.0, 400.0, 60.0).unwrap();
        let (cx, cy) = m.world_to_screen(fz.cx, fz.cz);
        let (ring_edge, _) =
            m.world_to_screen(fz.cx + SCOPE_R_IDLE + FOCUS_CARD_RING_CLEARANCE, fz.cz);
        assert!(left >= ring_edge, "card overlaps the ring: {left} < {ring_edge}");
        assert!(left - ring_edge < 80.0, "card too far from the ring: {left} vs {ring_edge}");
        assert!(left + 404.0 <= 1536.0 - 16.0);
        assert!(top >= 16.0 && top + 400.0 <= 800.0 - 60.0);
        assert!(((top + 200.0) - cy).abs() < 1.0, "card not centred on ring ({top}, {cy})");
        assert!(left > cx);
    }

    #[test]
    fn side_hubs_and_boxes() {
        let mut z = Zone {
            name: "Relie".into(),
            cx: 0.0,
            cz: 0.0,
            ..Default::default()
        };
        z.bodies.push(body("a", "Relie", CosmicRing::Now));
        z.bodies.push(body("b", "Relie", CosmicRing::Idle));
        z.bodies.push(body("c", "Relie", CosmicRing::Idle));
        let pos = place_bodies(&z);
        let hub = split_side_hub_goals(&z, &pos);
        assert_eq!(hub.left.len() + hub.right.len(), 3);
        assert!((focus_hub_radius(0) - (SCOPE_R_IDLE + 0.18)).abs() < 1e-9);
        assert!((focus_hub_radius(15) - (SCOPE_R_IDLE + 0.84)).abs() < 1e-9);

        let (x, y) = place_side_hub_box(Side::Left, 10.0, 10.0, 200.0, 100.0, 1280.0, 800.0);
        assert_eq!(x, 18.0);
        assert_eq!(y, 64.0 + 50.0);
    }

    #[test]
    fn camera_pan_zoom_glide_and_hit_testing() {
        let mut m = OpsModel::default();
        let mut g1 = body("g1", "Relie", CosmicRing::Now);
        g1.running = true;
        g1.moons.push(moon("s1", true, false, false, false));

        m.apply(OpsCommand::SetData {
            bodies: vec![g1],
            sectors: vec!["Relie".into(), "Lumigna".into()],
            unsorted_count: 1,
            any_running: true,
        });
        m.apply(OpsCommand::Resize {
            width: 1000.0,
            height: 800.0,
        });

        // World <-> screen round-trip
        let (sx, sy) = m.world_to_screen(0.5, -0.25);
        let (wx, wy) = m.screen_to_world(sx, sy);
        assert!((wx - 0.5).abs() < 1e-9 && (wy - (-0.25)).abs() < 1e-9);

        // Clicking an unfocused zone focuses it and starts gliding
        let z0 = m.zones()[0].clone();
        let (zx, zy) = m.world_to_screen(z0.cx, z0.cz);
        m.pointer_down(zx, zy);
        let ev = m.pointer_up(zx, zy);
        assert_eq!(ev, vec![OpsEvent::FocusSector(Some("Relie".into()))]);
        assert!(m.is_gliding());

        // Glide to completion (focus camera is left-shifted so zone sits left of center)
        for _ in 0..200 {
            if !m.tick_glide(0.016) {
                break;
            }
        }
        assert!(!m.is_gliding());
        assert!(m.cam().x > z0.cx);
        let (focused_sx, _) = m.world_to_screen(z0.cx, z0.cz);
        assert!(focused_sx < 500.0);

        // Focused body hit -> SelectGoal
        let &[bx, _, bz] = m.body_positions().get("g1").unwrap();
        let (bsx, bsy) = m.world_to_screen(bx, bz);
        m.pointer_down(bsx, bsy);
        assert_eq!(m.pointer_up(bsx, bsy), vec![OpsEvent::SelectGoal("g1".into())]);

        // Focused session hit -> OpenSession
        let sess = m.focused_sessions()[0].clone();
        let (ssx, ssy) = m.world_to_screen(sess.x, sess.z);
        m.pointer_down(ssx, ssy);
        assert_eq!(m.pointer_up(ssx, ssy), vec![OpsEvent::OpenSession("s1".into())]);

        // Dragging past DRAG_PX pans camera and does not click
        let before_x = m.cam().x;
        m.pointer_down(500.0, 400.0);
        m.pointer_move(550.0, 400.0);
        assert!(m.cam().x < before_x);
        assert!(m.pointer_up(550.0, 400.0).is_empty());

        // Zooming way out while focused resets focus
        let out_ev = m.wheel(2000.0, 500.0, 400.0);
        assert_eq!(out_ev, vec![OpsEvent::FocusSector(None)]);
    }

    #[test]
    fn hover_clickable_tracks_sessions_bodies_sectors_and_intake() {
        let mut m = OpsModel::default();
        let mut g1 = body("g1", "Relie", CosmicRing::Now);
        g1.running = true;
        g1.moons.push(moon("s1", true, false, false, false));

        m.apply(OpsCommand::SetData {
            bodies: vec![g1],
            sectors: vec!["Relie".into()],
            unsorted_count: 2,
            any_running: true,
        });
        m.apply(OpsCommand::Resize {
            width: 1000.0,
            height: 800.0,
        });

        // Empty corner is not clickable
        m.pointer_move(5.0, 5.0);
        assert!(!m.is_hover_clickable());
        assert!(!m.hover_intake());

        // Intake pad is clickable when unsorted_count > 0
        let (ix, iy) = m.world_to_screen(0.0, m.intake_y());
        let ev = m.pointer_move(ix, iy);
        assert!(!ev.is_empty());
        assert!(m.hover_intake());
        assert!(m.is_hover_clickable());

        // Focus sector -> body and session are clickable
        let z0 = m.zones()[0].clone();
        let (zx, zy) = m.world_to_screen(z0.cx, z0.cz);
        m.pointer_down(zx, zy);
        m.pointer_up(zx, zy);
        for _ in 0..200 {
            if !m.tick_glide(0.016) {
                break;
            }
        }

        let &[bx, _, bz] = m.body_positions().get("g1").unwrap();
        let (bsx, bsy) = m.world_to_screen(bx, bz);
        m.pointer_move(bsx, bsy);
        assert_eq!(m.hover_body_id(), Some("g1"));
        assert!(m.is_hover_clickable());

        let sess = m.focused_sessions()[0].clone();
        let (ssx, ssy) = m.world_to_screen(sess.x, sess.z);
        m.pointer_move(ssx, ssy);
        assert_eq!(m.hover_moon_id(), Some("s1"));
        assert!(m.is_hover_clickable());
    }

    #[test]
    fn serde_default_metadata_fields_on_body_and_moon() {
        let minimal_body = r#"{
            "id": "goal-1",
            "title": "Ship ops",
            "ring": "now",
            "sector": "Relie",
            "running": true,
            "moons": [{
                "id": "sess-1",
                "title": "Run tests",
                "running": true,
                "error": false,
                "unseen": false
            }]
        }"#;
        let b: CosmicBody = serde_json::from_str(minimal_body).unwrap();
        assert_eq!(b.id, "goal-1");
        assert_eq!(b.kind, "");
        assert_eq!(b.status, "");
        assert_eq!(b.summary, None);
        assert_eq!(b.goal_id, None);
        assert!(!b.autopilot);
        assert_eq!(b.gates, 0);
        assert_eq!(b.open_proposals, 0);
        assert_eq!(b.tasks, 0);
        assert_eq!(b.parked, 0);
        assert_eq!(b.approvals, 0);
        assert_eq!(b.last_event_at, None);
        assert_eq!(b.moons[0].engine, "");
        assert_eq!(b.moons[0].status, "");
        assert_eq!(b.moons[0].last, None);
        assert_eq!(b.moons[0].updated_at, None);

        let full_body = r#"{
            "id": "goal-2",
            "title": "Full",
            "ring": "run",
            "sector": "Relie",
            "running": false,
            "kind": "goal",
            "status": "waiting",
            "summary": "Awaiting review",
            "goal_id": 64,
            "autopilot": true,
            "gates": 1,
            "open_proposals": 2,
            "tasks": 3,
            "parked": 1,
            "approvals": 1,
            "last_event_at": "2026-11-24T20:00:00Z",
            "moons": [{
                "id": "sess-2",
                "title": "Worker",
                "running": false,
                "error": false,
                "unseen": true,
                "engine": "claude",
                "status": "idle",
                "last": "Done",
                "updated_at": "2026-11-24T20:00:00Z"
            }]
        }"#;
        let b2: CosmicBody = serde_json::from_str(full_body).unwrap();
        assert_eq!(b2.kind, "goal");
        assert_eq!(b2.status, "waiting");
        assert_eq!(b2.summary.as_deref(), Some("Awaiting review"));
        assert_eq!(b2.goal_id, Some(64));
        assert!(b2.autopilot);
        assert_eq!(b2.gates, 1);
        assert_eq!(b2.open_proposals, 2);
        assert_eq!(b2.tasks, 3);
        assert_eq!(b2.parked, 1);
        assert_eq!(b2.approvals, 1);
        assert_eq!(b2.moons[0].engine, "claude");
        assert_eq!(b2.moons[0].last.as_deref(), Some("Done"));
    }

    #[test]
    fn fdv_next_prev_commands_and_left_shifted_focus_camera() {
        let mut m = OpsModel::default();
        let g1 = body("g1", "Relie", CosmicRing::Run);
        let g2 = body("g2", "Relie", CosmicRing::Idle);
        let g3 = body("g3", "Relie", CosmicRing::Idle);
        m.apply(OpsCommand::SetData {
            bodies: vec![g1, g2, g3],
            sectors: vec!["Relie".into(), "Lumigna".into()],
            unsorted_count: 0,
            any_running: false,
        });
        m.apply(OpsCommand::Resize {
            width: 1200.0,
            height: 800.0,
        });

        assert_eq!(m.inspector_mode(), InspectorMode::List);
        assert_eq!(m.selected_body_id(), None);

        // `F` in overview focuses first non-empty sector and emits FocusSector
        let ev = m.apply(OpsCommand::Focus);
        assert_eq!(ev, vec![OpsEvent::FocusSector(Some("Relie".into()))]);
        assert_eq!(m.focus_sector(), Some("Relie"));

        for _ in 0..200 {
            if !m.tick_glide(0.016) {
                break;
            }
        }
        let fz = m.focused_zone().unwrap().clone();
        assert!(m.cam().x > fz.cx);
        let (sx, _) = m.world_to_screen(fz.cx, fz.cz);
        assert!(sx < 600.0);

        // `D` toggles to Detail and auto-selects first ordered body ("g1")
        m.apply(OpsCommand::ToggleDetail);
        assert_eq!(m.inspector_mode(), InspectorMode::Detail);
        assert_eq!(m.selected_body_id(), Some("g1"));

        // `NextBody` / `PrevBody` cycle with wraparound
        m.apply(OpsCommand::NextBody);
        assert_eq!(m.selected_body_id(), Some("g2"));
        m.apply(OpsCommand::NextBody);
        assert_eq!(m.selected_body_id(), Some("g3"));
        m.apply(OpsCommand::NextBody);
        assert_eq!(m.selected_body_id(), Some("g1"));
        m.apply(OpsCommand::PrevBody);
        assert_eq!(m.selected_body_id(), Some("g3"));

        // `D` toggles back to List
        m.apply(OpsCommand::ToggleDetail);
        assert_eq!(m.inspector_mode(), InspectorMode::List);

        // `V` returns to Overview and resets inspector state
        let ev_out = m.apply(OpsCommand::Overview);
        assert_eq!(ev_out, vec![OpsEvent::FocusSector(None)]);
        assert_eq!(m.focus_sector(), None);
        assert_eq!(m.selected_body_id(), None);
        assert_eq!(m.inspector_mode(), InspectorMode::List);
    }

    #[test]
    fn ring_angle_glides_shortest_path_cw_and_ccw_to_three_oclock() {
        let mut m = OpsModel::default();
        // Two Idle bodies sit opposite each other at -75 deg and +105 deg
        let a = body("a", "Relie", CosmicRing::Idle);
        let b = body("b", "Relie", CosmicRing::Idle);
        m.apply(OpsCommand::SetData {
            bodies: vec![a, b],
            sectors: vec!["Relie".into()],
            unsorted_count: 0,
            any_running: false,
        });
        m.apply(OpsCommand::Resize {
            width: 1000.0,
            height: 800.0,
        });
        m.apply(OpsCommand::SetFocusSector(Some("Relie".into())));
        let fz = m.focused_zone().unwrap().clone();

        // Select "a" (at -75 deg -> needs +75 deg CW to reach 3 o'clock / 0 deg)
        m.apply(OpsCommand::SelectBody(Some("a".into())));
        assert!(m.is_ring_gliding());
        let delta_a = m.goal_ring_angle() - m.ring_angle();
        assert!(delta_a > 0.0 && delta_a <= PI);
        for _ in 0..250 {
            if !m.tick_glide(0.016) {
                break;
            }
        }
        assert!(!m.is_ring_gliding());
        let pos_a = m.body_positions()["a"];
        assert!(pos_a[0] > fz.cx + 0.5);
        assert!((pos_a[2] - fz.cz).abs() < 5e-3);

        // Now select "b" (180 deg away; shortest path is <= PI)
        m.apply(OpsCommand::SelectBody(Some("b".into())));
        assert!(m.is_ring_gliding());
        let delta_b = m.goal_ring_angle() - m.ring_angle();
        assert!(delta_b.abs() <= PI + 1e-6);
        for _ in 0..250 {
            if !m.tick_glide(0.016) {
                break;
            }
        }
        assert!(!m.is_ring_gliding());
        let pos_b = m.body_positions()["b"];
        assert!(pos_b[0] > fz.cx + 0.5);
        assert!((pos_b[2] - fz.cz).abs() < 5e-3);

        // Verify CCW path when ring_angle starts at 0 and target is at +60 deg (base_theta = +60 deg -> -60 deg CCW)
        let mut m2 = OpsModel::default();
        let c = body("c", "Relie", CosmicRing::Run); // single Run body sits at -60 deg
        let d = body("d", "Relie", CosmicRing::Run); // second Run body sits at +120 deg
        m2.apply(OpsCommand::SetData {
            bodies: vec![c, d],
            sectors: vec!["Relie".into()],
            unsorted_count: 0,
            any_running: false,
        });
        m2.apply(OpsCommand::Resize {
            width: 1000.0,
            height: 800.0,
        });
        m2.apply(OpsCommand::SetFocusSector(Some("Relie".into())));
        // "d" is at +120 deg -> desired = -120 deg -> CCW (negative delta)
        m2.apply(OpsCommand::SelectBody(Some("d".into())));
        let delta_d = m2.goal_ring_angle() - m2.ring_angle();
        assert!(delta_d < 0.0 && delta_d >= -PI);
    }

    fn filter_fixture() -> OpsModel {
        let mut m = OpsModel::default();
        // r1: running goal; n1: Now ring (waiting); w1: idle but status waiting;
        // p1: idle with a pending proposal; i1: idle goal with a running session.
        let mut r1 = body("r1", "Relie", CosmicRing::Run);
        r1.running = true;
        let n1 = body("n1", "Relie", CosmicRing::Now);
        let mut w1 = body("w1", "Relie", CosmicRing::Idle);
        w1.status = "waiting".into();
        let mut p1 = body("p1", "Relie", CosmicRing::Idle);
        p1.proposals = vec![CosmicProposal {
            id: 7,
            title: "Ship it".into(),
            kind: "next".into(),
            ..Default::default()
        }];
        let mut i1 = body("i1", "Relie", CosmicRing::Idle);
        i1.moons = vec![moon("s1", true, false, false, false)];
        let other = body("x1", "Lumigna", CosmicRing::Idle);
        m.apply(OpsCommand::SetData {
            bodies: vec![r1, n1, w1, p1, i1, other],
            sectors: vec!["Relie".into(), "Lumigna".into()],
            unsorted_count: 0,
            any_running: true,
        });
        m.apply(OpsCommand::Resize {
            width: 1200.0,
            height: 800.0,
        });
        m
    }

    #[test]
    fn serde_default_proposals_and_approvals_on_body() {
        let b: CosmicBody =
            serde_json::from_str(r#"{"id":"g","title":"G","ring":"idle","sector":"S","running":false}"#).unwrap();
        assert!(b.proposals.is_empty());
        assert!(b.approval_requests.is_empty());
        let b2: CosmicBody = serde_json::from_str(
            r#"{"id":"g","title":"G","ring":"idle","sector":"S","running":false,
                "proposals":[{"id":3,"title":"Do X"}],
                "approval_requests":[{"id":"a1","session":"s1","tool":"Bash"}]}"#,
        )
        .unwrap();
        assert_eq!(b2.proposals[0].id, 3);
        assert_eq!(b2.proposals[0].kind, "");
        assert_eq!(b2.approval_requests[0].tool, "Bash");
        assert_eq!(b2.approval_requests[0].summary, "");
        assert!(is_waiting_body(&b2));
        assert_eq!(serde_json::to_string(&SectorFilter::Waiting).unwrap(), "\"waiting\"");
    }

    #[test]
    fn sector_filter_counts_and_filtered_order() {
        let mut m = filter_fixture();
        assert_eq!(m.sector_filter_counts(), SectorFilterCounts::default());
        assert!(m.filtered_bodies_ordered().is_empty());

        m.apply(OpsCommand::SetFocusSector(Some("Relie".into())));
        let c = m.sector_filter_counts();
        assert_eq!(
            c,
            SectorFilterCounts {
                all: 5,
                running: 2,
                waiting: 3,
                idle: 0,
            }
        );
        assert_eq!(c.get(SectorFilter::Running), 2);

        let ids = |m: &OpsModel| -> Vec<String> { m.filtered_bodies_ordered().iter().map(|b| b.id.clone()).collect() };
        assert_eq!(ids(&m), vec!["n1", "r1", "i1", "p1", "w1"]);
        m.apply(OpsCommand::SetFilter(SectorFilter::Running));
        assert_eq!(ids(&m), vec!["r1", "i1"]);
        m.apply(OpsCommand::SetFilter(SectorFilter::Waiting));
        assert_eq!(ids(&m), vec!["n1", "p1", "w1"]);
    }

    #[test]
    fn focus_and_filter_auto_select_and_glide_to_three_oclock() {
        let mut m = filter_fixture();
        assert_eq!(m.selected_body_id(), None);

        // Focusing auto-selects the first ordered body.
        m.apply(OpsCommand::SetFocusSector(Some("Relie".into())));
        assert_eq!(m.sector_filter(), SectorFilter::All);
        assert_eq!(m.selected_body_id(), Some("n1"));

        // Toggle to Running: selection moves to the first running body and glides to 3 o'clock.
        m.apply(OpsCommand::ToggleFilter(SectorFilter::Running));
        assert_eq!(m.sector_filter(), SectorFilter::Running);
        assert_eq!(m.selected_body_id(), Some("r1"));
        for _ in 0..400 {
            if !m.tick_glide(0.016) {
                break;
            }
        }
        assert!(!m.is_ring_gliding());
        let fz = m.focused_zone().unwrap().clone();
        let pos = m.body_positions()["r1"];
        assert!(pos[0] > fz.cx + 0.2, "r1 should sit at 3 o'clock: {pos:?}");
        assert!((pos[2] - fz.cz).abs() < 5e-3);

        // Next/Prev cycle within the filtered set only.
        m.apply(OpsCommand::NextBody);
        assert_eq!(m.selected_body_id(), Some("i1"));
        m.apply(OpsCommand::NextBody);
        assert_eq!(m.selected_body_id(), Some("r1"));

        // Toggling the active filter returns to All and keeps the (still visible) selection.
        m.apply(OpsCommand::ToggleFilter(SectorFilter::Running));
        assert_eq!(m.sector_filter(), SectorFilter::All);
        assert_eq!(m.selected_body_id(), Some("r1"));

        // Waiting hides r1, so the first waiting body is selected.
        m.apply(OpsCommand::ToggleFilter(SectorFilter::Waiting));
        assert_eq!(m.selected_body_id(), Some("n1"));

        // Changing sector resets the filter and auto-selects in the new sector.
        m.apply(OpsCommand::SetFocusSector(Some("Lumigna".into())));
        assert_eq!(m.sector_filter(), SectorFilter::All);
        assert_eq!(m.selected_body_id(), Some("x1"));

        // A filter with no matches clears the selection.
        m.apply(OpsCommand::SetFilter(SectorFilter::Running));
        assert_eq!(m.selected_body_id(), None);
        assert!(m.apply(OpsCommand::OpenSelected).is_empty());
    }

    #[test]
    fn open_selected_emits_goal_or_session_and_respects_parked() {
        let mut m = filter_fixture();
        m.apply(OpsCommand::SetFocusSector(Some("Relie".into())));
        assert_eq!(m.apply(OpsCommand::OpenSelected), vec![OpsEvent::SelectGoal("n1".into())]);

        let mut s = body("sess", "Relie", CosmicRing::Run);
        s.kind = "session".into();
        s.running = true;
        let mut m2 = OpsModel::default();
        m2.apply(OpsCommand::SetData {
            bodies: vec![s],
            sectors: vec!["Relie".into()],
            unsorted_count: 0,
            any_running: true,
        });
        m2.apply(OpsCommand::SetFocusSector(Some("Relie".into())));
        assert_eq!(m2.apply(OpsCommand::OpenSelected), vec![OpsEvent::OpenSession("sess".into())]);

        m.apply(OpsCommand::SetParked(true));
        assert!(m.apply(OpsCommand::OpenSelected).is_empty());
        m.apply(OpsCommand::ToggleFilter(SectorFilter::Running));
        assert_eq!(m.sector_filter(), SectorFilter::All);
    }

    #[test]
    fn set_data_reselects_when_selection_leaves_filter() {
        let mut m = filter_fixture();
        m.apply(OpsCommand::SetFocusSector(Some("Relie".into())));
        m.apply(OpsCommand::SetFilter(SectorFilter::Running));
        assert_eq!(m.selected_body_id(), Some("r1"));
        // r1 stops running and leaves the Running filter; i1 (running session) takes over.
        let mut r1 = body("r1", "Relie", CosmicRing::Idle);
        r1.running = false;
        let mut i1 = body("i1", "Relie", CosmicRing::Idle);
        i1.moons = vec![moon("s1", true, false, false, false)];
        m.apply(OpsCommand::SetData {
            bodies: vec![r1, i1],
            sectors: vec!["Relie".into()],
            unsorted_count: 0,
            any_running: true,
        });
        assert_eq!(m.sector_filter(), SectorFilter::Running);
        assert_eq!(m.selected_body_id(), Some("i1"));
    }

    fn dock_names(m: &OpsModel) -> Vec<String> {
        m.sector_dock().into_iter().map(|d| d.name).collect()
    }

    fn dock_model(sectors: &[&str]) -> OpsModel {
        let mut m = OpsModel::default();
        let bodies = sectors
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mut b = body(&format!("g{i}"), s, CosmicRing::Idle);
                b.last_event_at = Some(format!("2026-11-2{i}T10:00:00Z"));
                b
            })
            .collect();
        m.apply(OpsCommand::SetData {
            bodies,
            sectors: sectors.iter().map(|s| s.to_string()).collect(),
            unsorted_count: 0,
            any_running: false,
        });
        m
    }

    #[test]
    fn dock_fills_with_most_active_sectors_first() {
        let mut m = OpsModel::default();
        let mut run = body("r", "Run", CosmicRing::Run);
        run.running = true;
        let wait = body("w", "Wait", CosmicRing::Now);
        let mut old = body("o", "Old", CosmicRing::Idle);
        old.last_event_at = Some("2026-01-01T00:00:00Z".into());
        let mut new = body("n", "New", CosmicRing::Idle);
        new.last_event_at = Some("2026-11-01T00:00:00Z".into());
        let quiet = body("q", "Quiet", CosmicRing::Idle);
        m.apply(OpsCommand::SetData {
            bodies: vec![quiet, old, new, wait, run],
            sectors: vec!["Quiet".into(), "Old".into(), "New".into(), "Wait".into(), "Run".into(), "Empty".into()],
            unsorted_count: 0,
            any_running: true,
        });
        assert_eq!(dock_names(&m), vec!["Run", "Wait", "New", "Old"]);
        let dock = m.sector_dock();
        assert_eq!(dock[0].slot, 1);
        assert_eq!(dock[0].running, 1);
        assert_eq!(dock[1].waiting, 1);
        assert!(dock.iter().all(|d| !d.current));
    }

    #[test]
    fn jump_dock_focuses_slot_and_marks_current() {
        let mut m = dock_model(&["A", "B", "C"]);
        let slots = dock_names(&m);
        let evs = m.apply(OpsCommand::JumpDock(2));
        assert_eq!(evs, vec![OpsEvent::FocusSector(Some(slots[1].clone()))]);
        assert_eq!(m.focus_sector(), Some(slots[1].as_str()));
        assert!(m.sector_dock()[1].current);
        // Same slot again just re-frames; out-of-range slots do nothing.
        assert!(m.apply(OpsCommand::JumpDock(2)).is_empty());
        assert!(m.apply(OpsCommand::JumpDock(4)).is_empty());
        assert!(m.apply(OpsCommand::JumpDock(0)).is_empty());
        // Slots stay put when jumping between sectors already in the dock.
        m.apply(OpsCommand::JumpDock(1));
        assert_eq!(dock_names(&m), slots);
    }

    #[test]
    fn jump_back_toggles_between_last_two_sectors() {
        let mut m = dock_model(&["A", "B", "C"]);
        assert!(m.apply(OpsCommand::JumpBack).is_empty());
        m.apply(OpsCommand::SetFocusSector(Some("A".into())));
        m.apply(OpsCommand::SetFocusSector(Some("C".into())));
        m.apply(OpsCommand::JumpBack);
        assert_eq!(m.focus_sector(), Some("A"));
        m.apply(OpsCommand::JumpBack);
        assert_eq!(m.focus_sector(), Some("C"));
        // From the overview, back returns to the last focused sector.
        m.apply(OpsCommand::Overview);
        assert_eq!(m.focus_sector(), None);
        m.apply(OpsCommand::JumpBack);
        assert_eq!(m.focus_sector(), Some("C"));
    }

    #[test]
    fn focusing_outside_dock_replaces_least_recent_slot() {
        let mut m = dock_model(&["A", "B", "C", "D", "E", "F"]);
        assert_eq!(m.sector_dock().len(), DOCK_SLOTS);
        let before = dock_names(&m);
        assert!(!before.iter().any(|n| n == "A" || n == "B"));
        m.apply(OpsCommand::SetFocusSector(Some(before[0].clone())));
        m.apply(OpsCommand::SetFocusSector(Some(before[1].clone())));
        // A is not docked: it takes the last never-visited slot, visited ones keep their slots.
        m.apply(OpsCommand::SetFocusSector(Some("A".into())));
        let after = dock_names(&m);
        assert_eq!(after[0], before[0]);
        assert_eq!(after[1], before[1]);
        assert_eq!(after[2], before[2]);
        assert_eq!(after[3], "A");
        assert!(m.sector_dock()[3].current);
        // B then evicts the least recently focused visited slot once all are visited.
        m.apply(OpsCommand::SetFocusSector(Some(before[2].clone())));
        m.apply(OpsCommand::SetFocusSector(Some("B".into())));
        let after = dock_names(&m);
        assert_eq!(after[0], "B");
        assert_eq!(&after[1..], &[before[1].clone(), before[2].clone(), "A".to_string()]);
    }

    #[test]
    fn dock_drops_sectors_that_disappear() {
        let mut m = dock_model(&["A", "B"]);
        m.apply(OpsCommand::SetData {
            bodies: vec![body("x", "B", CosmicRing::Idle)],
            sectors: vec!["B".into()],
            unsorted_count: 0,
            any_running: false,
        });
        assert_eq!(dock_names(&m), vec!["B"]);
    }

    #[test]
    fn triage_session_table_driven_including_stall_edge() {
        let now: u64 = 10_000_000;
        let approval = |session: &str, tool: &str| CosmicApproval {
            id: "ap-1".into(),
            session: session.into(),
            tool: tool.into(),
            summary: "test".into(),
        };

        struct Case {
            name: &'static str,
            moon: CosmicMoon,
            approvals: Vec<CosmicApproval>,
            expected: Triage,
        }

        let cases = vec![
            Case {
                name: "ask_user_question_is_needs_answer",
                moon: CosmicMoon {
                    id: "s1".into(),
                    running: true,
                    error: true,
                    waiting_since: Some(now - STALL_THRESHOLD_MS - 1_000),
                    ..Default::default()
                },
                approvals: vec![approval("s1", "AskUserQuestion")],
                expected: Triage::NeedsAnswer,
            },
            Case {
                name: "other_tool_approval_is_needs_approve",
                moon: CosmicMoon {
                    id: "s2".into(),
                    running: true,
                    ..Default::default()
                },
                approvals: vec![approval("s2", "Bash")],
                expected: Triage::NeedsApprove,
            },
            Case {
                name: "approval_for_other_session_ignored",
                moon: CosmicMoon {
                    id: "s3".into(),
                    running: true,
                    ..Default::default()
                },
                approvals: vec![approval("other", "Bash")],
                expected: Triage::Running,
            },
            Case {
                name: "error_flag_is_failed",
                moon: CosmicMoon {
                    id: "s4".into(),
                    error: true,
                    ..Default::default()
                },
                approvals: vec![],
                expected: Triage::Failed,
            },
            Case {
                name: "error_status_is_failed",
                moon: CosmicMoon {
                    id: "s5".into(),
                    status: "failed".into(),
                    ..Default::default()
                },
                approvals: vec![],
                expected: Triage::Failed,
            },
            Case {
                name: "just_under_stall_threshold_waiting_is_needs_answer",
                moon: CosmicMoon {
                    id: "s6".into(),
                    status: "waiting".into(),
                    waiting_since: Some(now - (STALL_THRESHOLD_MS - 1)),
                    ..Default::default()
                },
                approvals: vec![],
                expected: Triage::NeedsAnswer,
            },
            Case {
                name: "at_exact_stall_threshold_waiting_is_stalled",
                moon: CosmicMoon {
                    id: "s7".into(),
                    status: "waiting".into(),
                    waiting_since: Some(now - STALL_THRESHOLD_MS),
                    ..Default::default()
                },
                approvals: vec![],
                expected: Triage::Stalled,
            },
            Case {
                name: "just_under_stall_threshold_running_is_running",
                moon: CosmicMoon {
                    id: "s8".into(),
                    running: true,
                    waiting_since: Some(now - (STALL_THRESHOLD_MS - 1)),
                    ..Default::default()
                },
                approvals: vec![],
                expected: Triage::Running,
            },
            Case {
                name: "at_exact_stall_threshold_running_is_stalled",
                moon: CosmicMoon {
                    id: "s9".into(),
                    running: true,
                    waiting_since: Some(now - STALL_THRESHOLD_MS),
                    ..Default::default()
                },
                approvals: vec![],
                expected: Triage::Stalled,
            },
            Case {
                name: "done_session_with_old_waiting_since_is_done_not_stalled",
                moon: CosmicMoon {
                    id: "s10".into(),
                    status: "done".into(),
                    waiting_since: Some(now - STALL_THRESHOLD_MS - 60_000),
                    ..Default::default()
                },
                approvals: vec![],
                expected: Triage::Done,
            },
            Case {
                name: "unseen_session_is_done",
                moon: CosmicMoon {
                    id: "s11".into(),
                    unseen: true,
                    ..Default::default()
                },
                approvals: vec![],
                expected: Triage::Done,
            },
            Case {
                name: "idle_unseen_false_is_not_started",
                moon: CosmicMoon {
                    id: "s12".into(),
                    status: "idle".into(),
                    ..Default::default()
                },
                approvals: vec![],
                expected: Triage::NotStarted,
            },
        ];

        for c in cases {
            assert_eq!(
                triage_session(&c.moon, &c.approvals, now),
                c.expected,
                "case {}",
                c.name
            );
        }
    }

    #[test]
    fn triage_goal_table_driven_including_stall_edge() {
        let now: u64 = 20_000_000;
        let cases: Vec<(&str, CosmicBody, Triage)> = vec![
            (
                "ask_user_question_on_goal",
                CosmicBody {
                    id: "g1".into(),
                    approval_requests: vec![CosmicApproval {
                        id: "a1".into(),
                        session: "s1".into(),
                        tool: "AskUserQuestion".into(),
                        summary: "Pick one".into(),
                    }],
                    ..Default::default()
                },
                Triage::NeedsAnswer,
            ),
            (
                "gates_need_approve",
                CosmicBody {
                    id: "g2".into(),
                    gates: 1,
                    ..Default::default()
                },
                Triage::NeedsApprove,
            ),
            (
                "open_proposals_need_approve",
                CosmicBody {
                    id: "g3".into(),
                    open_proposals: 1,
                    ..Default::default()
                },
                Triage::NeedsApprove,
            ),
            (
                "moon_error_is_failed",
                CosmicBody {
                    id: "g4".into(),
                    moons: vec![moon("m1", false, true, false, false)],
                    ..Default::default()
                },
                Triage::Failed,
            ),
            (
                "just_under_stall_threshold_now_ring_is_needs_answer",
                CosmicBody {
                    id: "g5".into(),
                    ring: CosmicRing::Now,
                    waiting_since: Some(now - (STALL_THRESHOLD_MS - 1)),
                    ..Default::default()
                },
                Triage::NeedsAnswer,
            ),
            (
                "at_exact_stall_threshold_now_ring_is_stalled",
                CosmicBody {
                    id: "g6".into(),
                    ring: CosmicRing::Now,
                    waiting_since: Some(now - STALL_THRESHOLD_MS),
                    ..Default::default()
                },
                Triage::Stalled,
            ),
            (
                "running_moon_makes_goal_running",
                CosmicBody {
                    id: "g7".into(),
                    moons: vec![moon("m1", true, false, false, false)],
                    ..Default::default()
                },
                Triage::Running,
            ),
            (
                "done_at_makes_goal_done",
                CosmicBody {
                    id: "g8".into(),
                    done_at: Some(now - 5_000),
                    ..Default::default()
                },
                Triage::Done,
            ),
            (
                "empty_idle_goal_is_not_started",
                CosmicBody {
                    id: "g9".into(),
                    ring: CosmicRing::Idle,
                    ..Default::default()
                },
                Triage::NotStarted,
            ),
        ];

        for (name, b, expected) in cases {
            assert_eq!(triage_goal(&b, now), expected, "case {name}");
        }
    }

    #[test]
    fn triage_queue_orders_by_urgency_then_oldest_wait_first() {
        let now: u64 = 50_000_000;
        let mut ans_new = body("ans-new", "Relie", CosmicRing::Now);
        ans_new.waiting_since = Some(now - 60_000);

        let mut ans_old = body("ans-old", "Relie", CosmicRing::Now);
        ans_old.waiting_since = Some(now - 120_000);

        let mut ans_none = body("ans-none", "Relie", CosmicRing::Now);
        ans_none.waiting_since = None;

        let mut app_old = body("app-old", "Lumigna", CosmicRing::Idle);
        app_old.gates = 1;
        app_old.waiting_since = Some(now - 300_000);

        let mut app_new = body("app-new", "Relie", CosmicRing::Idle);
        app_new.open_proposals = 1;
        app_new.waiting_since = Some(now - 30_000);

        let mut stalled = body("stalled", "Relie", CosmicRing::Idle);
        stalled.waiting_since = Some(now - STALL_THRESHOLD_MS);

        let mut run = body("run", "Relie", CosmicRing::Run);
        run.running = true;

        let idle = body("idle", "Relie", CosmicRing::Idle);

        let bodies = vec![idle, run, ans_none, app_new, ans_new, stalled, app_old, ans_old];

        let global_ids: Vec<&str> = triage_queue(&bodies, None, now)
            .into_iter()
            .map(|i| i.body.id.as_str())
            .collect();
        assert_eq!(
            global_ids,
            vec!["ans-old", "ans-new", "ans-none", "app-old", "app-new", "stalled", "run", "idle"]
        );

        let relie_ids: Vec<&str> = triage_queue(&bodies, Some("relie"), now)
            .into_iter()
            .map(|i| i.body.id.as_str())
            .collect();
        assert_eq!(
            relie_ids,
            vec!["ans-old", "ans-new", "ans-none", "app-new", "stalled", "run", "idle"]
        );
    }

    #[test]
    fn serde_defaults_full_title_and_waiting_since() {
        let b: CosmicBody =
            serde_json::from_str(r#"{"id":"g","title":"G","ring":"idle","sector":"S","running":false}"#).unwrap();
        assert_eq!(b.full_title, None);
        assert_eq!(b.waiting_since, None);

        let m: CosmicMoon =
            serde_json::from_str(r#"{"id":"m","title":"M","running":false,"error":false,"unseen":false}"#).unwrap();
        assert_eq!(m.full_title, None);
        assert_eq!(m.waiting_since, None);

        let p: CosmicProposal = serde_json::from_str(r#"{"id":1}"#).unwrap();
        assert_eq!(p.full_title, None);
        assert_eq!(p.waiting_since, None);
    }

    #[test]
    fn next_and_prev_needs_you_step_across_sectors() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(10_000_000);
        let mut m = OpsModel::default();
        let mut g1 = body("g1", "Alpha", CosmicRing::Now);
        g1.waiting_since = Some(now.saturating_sub(60_000));
        let mut g2 = body("g2", "Beta", CosmicRing::Idle);
        g2.gates = 1;
        g2.waiting_since = Some(now.saturating_sub(120_000));
        let g3 = body("g3", "Gamma", CosmicRing::Idle);

        m.apply(OpsCommand::SetData {
            bodies: vec![g3, g2, g1],
            sectors: vec!["Alpha".into(), "Beta".into(), "Gamma".into()],
            unsorted_count: 0,
            any_running: false,
        });
        m.apply(OpsCommand::Resize {
            width: 1200.0,
            height: 800.0,
        });

        // From overview, NextNeedsYou focuses Alpha and selects g1 (NeedsAnswer).
        let ev1 = m.apply(OpsCommand::NextNeedsYou);
        assert_eq!(ev1, vec![OpsEvent::FocusSector(Some("Alpha".into()))]);
        assert_eq!(m.selected_body_id(), Some("g1"));

        // NextNeedsYou steps to Beta/g2 (NeedsApprove).
        let ev2 = m.apply(OpsCommand::NextNeedsYou);
        assert_eq!(ev2, vec![OpsEvent::FocusSector(Some("Beta".into()))]);
        assert_eq!(m.selected_body_id(), Some("g2"));

        // NextNeedsYou wraps back to Alpha/g1, skipping Gamma/g3 (NotStarted).
        let ev3 = m.apply(OpsCommand::NextNeedsYou);
        assert_eq!(ev3, vec![OpsEvent::FocusSector(Some("Alpha".into()))]);
        assert_eq!(m.selected_body_id(), Some("g1"));

        // PrevNeedsYou wraps back to Beta/g2.
        let ev4 = m.apply(OpsCommand::PrevNeedsYou);
        assert_eq!(ev4, vec![OpsEvent::FocusSector(Some("Beta".into()))]);
        assert_eq!(m.selected_body_id(), Some("g2"));

        // RenameTitle event variant check.
        let rename = OpsEvent::RenameTitle {
            kind: "goal".into(),
            id: "g1".into(),
            title: "Renamed".into(),
        };
        assert!(matches!(rename, OpsEvent::RenameTitle { .. }));
    }

    /// F/D stepping spins the ring; every session node must glide continuously with it, including
    /// the sessions of a lone Now goal parked at the sector centre (which has no angle of its own).
    #[test]
    fn stepping_bodies_moves_sessions_continuously() {
        let mut now = body("n1", "Relie", CosmicRing::Now);
        now.moons = (0..2).map(|i| moon(&format!("n{i}"), true, false, false, false)).collect();
        let mut bodies = vec![now];
        for (id, ring) in [
            ("r1", CosmicRing::Run),
            ("r2", CosmicRing::Run),
            ("i1", CosmicRing::Idle),
            ("i2", CosmicRing::Idle),
            ("i3", CosmicRing::Idle),
        ] {
            let mut b = body(id, "Relie", ring);
            b.moons = (0..2).map(|i| moon(&format!("{id}m{i}"), false, false, false, false)).collect();
            bodies.push(b);
        }
        let mut m = OpsModel::default();
        m.apply(OpsCommand::SetData {
            bodies,
            sectors: vec!["Relie".into()],
            unsorted_count: 0,
            any_running: true,
        });
        m.apply(OpsCommand::Resize { width: 1200.0, height: 800.0 });
        m.apply(OpsCommand::SetFocusSector(Some("Relie".into())));
        let snap = |m: &OpsModel| -> HashMap<String, (f64, f64)> {
            m.focused_sessions().iter().map(|p| (p.moon.id.clone(), (p.x, p.z))).collect()
        };
        for step in 0..14 {
            m.apply(if step < 8 { OpsCommand::NextBody } else { OpsCommand::PrevBody });
            let mut prev = snap(&m);
            let mut prev_angle = m.ring_angle();
            for _ in 0..600 {
                let gliding = m.tick_glide(0.004);
                let cur = snap(&m);
                // A node riding the ring moves at most the ring's own arc this frame.
                let turned = normalize_angle(m.ring_angle() - prev_angle).abs();
                let allowed = turned * (SCOPE_R_IDLE + 0.72) + 0.005;
                for (id, &(x, z)) in &cur {
                    let (px0, pz0) = prev[id];
                    let d = (x - px0).hypot(z - pz0);
                    assert!(d <= allowed, "session {id} jumped {d:.3} (ring arc {allowed:.3}) on step {step}");
                }
                prev = cur;
                prev_angle = m.ring_angle();
                if !gliding {
                    break;
                }
            }
        }
    }
}
