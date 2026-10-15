//! Work clock rules: work blocks, the pause prompt, missed pauses. Pure: no clock reading, no storage.

pub const WORK_MIN: i64 = 50;

pub const PAUSE_MIN: i64 = 7;

pub const SNOOZE_MIN: i64 = 10;

/// How long a pause prompt waits before the pause counts as missed.
pub const GRACE_MIN: i64 = 10;

#[derive(Debug, Clone)]
pub struct Block {
    pub id: i64,
    pub kind: String,
    pub note: String,
    pub planned_min: i64,
    pub base_min: i64,
    pub started_at: i64,
    pub prompted_at: Option<i64>,
}

impl Block {
    pub fn ends_at(&self) -> i64 {
        self.started_at + self.planned_min * 60
    }
}

/// What the clock does by itself at `now`.
#[derive(Debug, PartialEq)]
pub enum Tick {
    Nothing,
    PromptPause,
    Missed,
    PauseOver,
}

pub fn tick_for(b: Option<&Block>, now: i64) -> Tick {
    match b {
        Some(b) if b.kind == "work" => match b.prompted_at {
            None if now >= b.ends_at() => Tick::PromptPause,
            Some(p) if now >= p + GRACE_MIN * 60 => Tick::Missed,
            _ => Tick::Nothing,
        },
        Some(b) if now >= b.ends_at() => Tick::PauseOver,
        _ => Tick::Nothing,
    }
}
