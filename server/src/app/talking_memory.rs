//! Conversation memory for the talking agent.
//!
//! Each spoken turn used to be stateless (fresh snapshot + latest sentence), so "stop that one" or "what did it
//! change?" had nothing to resolve against. This module keeps a bounded memory, so the prompt stays ~flat forever:
//!
//! - **Rolling window**: the last [`WINDOW`] turns (user, agent replies, narrated events) go to the model verbatim.
//! - **Autocompact**: turns that fall out of the window are folded into a running summary (≤ [`SUMMARY_MAX_CHARS`])
//!   by the cheap talking model, only when the window overflows. If the model fails, an extractive fallback is used.
//! - **Focus stack**: the last session(s) mentioned or narrated; the first one is what "it" / "that one" means.
//! - **Spoken aliases**: stable short numbers (`#1`, `#2`...) per session/approval id, since raw ids can't be said.
//! - **Idle reset**: after [`IDLE_RESET_MINS`] of silence the memory starts over (voice chats are short-lived).
//!
//! Wiring (in `talking.rs`): `note_user` before the model call and prepend `context_block()` to the user prompt;
//! `note_reply` after it; `note_event` where events are narrated; `alias_for(id)` when listing sessions/approvals in
//! the snapshot; `resolve_id` on action ids; then `compact_with(|sys, user| run_talking_turn(..))` after replying.
use chrono::{DateTime, Duration, Utc};
use std::{
    collections::VecDeque,
    future::Future,
    sync::{Mutex, OnceLock},
};

/// Turns kept verbatim in the prompt.
pub const WINDOW: usize = 8;
/// Running summary cap (~150 words).
pub const SUMMARY_MAX_CHARS: usize = 900;
/// Cap for the whole memory block (~1.5k tokens), on top of the live state snapshot.
pub const CONTEXT_MAX_CHARS: usize = 6000;
/// Per-turn clip so one long reply can't eat the budget.
pub const TURN_MAX_CHARS: usize = 400;
/// Silence after which the conversation starts over.
pub const IDLE_RESET_MINS: i64 = 30;
/// Sessions remembered as "recently in focus".
pub const FOCUS_MAX: usize = 3;
/// Aliases handed out before the table starts over.
const ALIAS_MAX: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Agent,
    Event,
}

impl Role {
    fn label(self) -> &'static str {
        match self {
            Role::User => "you",
            Role::Agent => "relie",
            Role::Event => "event",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Turn {
    pub role: Role,
    pub text: String,
    pub session_id: Option<String>,
}

#[derive(Default)]
pub struct Memory {
    turns: VecDeque<Turn>,
    /// Turns that left the window and still have to be folded into `summary`.
    overflow: Vec<Turn>,
    summary: String,
    /// (id, title), most recent first.
    focus: VecDeque<(String, String)>,
    /// Index + 1 is the spoken alias.
    aliases: Vec<String>,
    last_at: Option<DateTime<Utc>>,
    compacting: bool,
    /// Bumped on reset so a compaction that was in flight doesn't write a stale summary back.
    generation: u64,
}

fn clip(text: &str, max: usize) -> String {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= max {
        return t;
    }
    let mut out: String = t.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Keeps the *end* of `text` (newest information) within `max` chars.
fn clip_tail(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    let tail: String = text.chars().skip(n - max.saturating_sub(1)).collect();
    format!("…{}", tail.trim_start())
}

impl Memory {
    fn expired(&self, now: DateTime<Utc>) -> bool {
        self.last_at.is_some_and(|t| now - t > Duration::minutes(IDLE_RESET_MINS))
    }

    pub fn reset(&mut self) {
        let generation = self.generation + 1;
        *self = Memory { generation, ..Memory::default() };
    }

    fn touch(&mut self, now: DateTime<Utc>) {
        if self.expired(now) {
            self.reset();
        }
        self.last_at = Some(now);
    }

    /// Stable 1-based alias for an id (`#n`).
    pub fn alias(&mut self, id: &str) -> usize {
        if let Some(i) = self.aliases.iter().position(|a| a == id) {
            return i + 1;
        }
        if self.aliases.len() >= ALIAS_MAX {
            // Start over but keep what's in focus so "it" keeps its number's meaning as far as possible.
            let keep: Vec<String> = self.focus.iter().map(|(id, _)| id.clone()).collect();
            self.aliases = keep;
            if let Some(i) = self.aliases.iter().position(|a| a == id) {
                return i + 1;
            }
        }
        self.aliases.push(id.to_string());
        self.aliases.len()
    }

    /// `#2`, `2` or a raw id → the real id (raw ids pass through).
    pub fn resolve(&self, token: &str) -> String {
        let t = token.trim();
        let num = t.strip_prefix('#').unwrap_or(t);
        if let Ok(n) = num.parse::<usize>() {
            if let Some(id) = n.checked_sub(1).and_then(|i| self.aliases.get(i)) {
                return id.clone();
            }
        }
        t.to_string()
    }

    pub fn focus(&mut self, id: &str, title: &str) {
        if id.is_empty() {
            return;
        }
        let title = if title.is_empty() {
            self.focus.iter().find(|(f, _)| f == id).map(|(_, t)| t.clone()).unwrap_or_default()
        } else {
            clip(title, 60)
        };
        self.focus.retain(|(f, _)| f != id);
        self.focus.push_front((id.to_string(), title));
        self.focus.truncate(FOCUS_MAX);
        self.alias(id);
    }

    pub fn push(&mut self, role: Role, text: &str, session: Option<(&str, &str)>, now: DateTime<Utc>) {
        let text = clip(text, TURN_MAX_CHARS);
        if text.is_empty() {
            return;
        }
        self.touch(now);
        if let Some((id, title)) = session {
            self.focus(id, title);
        }
        self.turns.push_back(Turn { role, text, session_id: session.map(|(id, _)| id.to_string()) });
        while self.turns.len() > WINDOW {
            if let Some(t) = self.turns.pop_front() {
                self.overflow.push(t);
            }
        }
    }

    pub fn needs_compaction(&self) -> bool {
        !self.overflow.is_empty() && !self.compacting
    }

    fn render_turn(&self, t: &Turn) -> String {
        match &t.session_id {
            Some(id) => match self.aliases.iter().position(|a| a == id) {
                Some(i) => format!("- {}: {} [#{} {id}]", t.role.label(), t.text, i + 1),
                None => format!("- {}: {} [{id}]", t.role.label(), t.text),
            },
            None => format!("- {}: {}", t.role.label(), t.text),
        }
    }

    /// Takes the overflow and returns (generation, system, user) prompts for the summarizer.
    pub fn begin_compaction(&mut self) -> Option<(u64, String, String)> {
        if !self.needs_compaction() {
            return None;
        }
        self.compacting = true;
        let leaving: Vec<String> = self.overflow.iter().map(|t| self.render_turn(t)).collect();
        let prev = if self.summary.is_empty() { "(none)" } else { self.summary.as_str() };
        let user = format!("Previous summary:\n{prev}\n\nTurns leaving the window (oldest first):\n{}", leaving.join("\n"));
        Some((self.generation, SYS_COMPACT.to_string(), user))
    }

    /// Applies the summarizer's result (or an extractive fallback when it failed / came back empty).
    pub fn finish_compaction(&mut self, generation: u64, result: std::result::Result<String, String>) {
        if generation != self.generation {
            return; // memory was reset meanwhile
        }
        self.compacting = false;
        let leaving = std::mem::take(&mut self.overflow);
        let summary = match result.map(|s| clip(&s, SUMMARY_MAX_CHARS)) {
            Ok(s) if !s.is_empty() => s,
            _ => {
                let mut acc = self.summary.clone();
                for t in &leaving {
                    if !acc.is_empty() {
                        acc.push_str(" · ");
                    }
                    acc.push_str(&format!("{}: {}", t.role.label(), clip(&t.text, 120)));
                }
                clip_tail(&acc, SUMMARY_MAX_CHARS)
            }
        };
        self.summary = summary;
    }

    /// The memory block to prepend to the talking prompt; empty when there's nothing (or it went stale).
    pub fn context_block(&self, now: DateTime<Utc>) -> String {
        if self.expired(now) || (self.turns.is_empty() && self.summary.is_empty() && self.focus.is_empty()) {
            return String::new();
        }
        let mut head = Vec::new();
        if !self.summary.is_empty() {
            head.push(format!("conversation_summary: {}", self.summary));
        }
        if !self.focus.is_empty() {
            let f: Vec<String> = self
                .focus
                .iter()
                .map(|(id, title)| {
                    let n = self.aliases.iter().position(|a| a == id).map(|i| format!("#{} ", i + 1)).unwrap_or_default();
                    if title.is_empty() { format!("{n}{id}") } else { format!("{n}{id} \"{title}\"") }
                })
                .collect();
            head.push(format!("focus (\"it\"/\"that one\" = first): {}", f.join("; ")));
        }
        let head_len: usize = head.iter().map(|l| l.len() + 1).sum();
        // Newest turns win the budget; drop from the oldest end.
        let mut recent: Vec<String> = Vec::new();
        let mut used = head_len + 40;
        for t in self.turns.iter().rev() {
            let line = self.render_turn(t);
            if used + line.len() + 1 > CONTEXT_MAX_CHARS {
                break;
            }
            used += line.len() + 1;
            recent.push(line);
        }
        recent.reverse();
        let mut out = head;
        if !recent.is_empty() {
            out.push("recent_turns (oldest first):".into());
            out.extend(recent);
        }
        out.join("\n")
    }

    pub fn summary(&self) -> &str {
        &self.summary
    }

    pub fn turn_count(&self) -> usize {
        self.turns.len()
    }
}

const SYS_COMPACT: &str = "You maintain the running memory of a voice conversation between the user and Relie's \
talking assistant. Merge the previous summary with the turns leaving the window into at most 120 words of plain text \
(no markdown). Keep open requests, decisions, what the user prefers, and which sessions/projects/approvals were \
discussed (keep their sess-/ap- ids and #aliases). Drop greetings and filler. Reply with the summary text only.";

/// Instruction lines to add to the talking agent's system prompt once memory is wired.
pub const SYS_MEMORY_HINT: &str = "You also get conversation memory: a summary, the recent turns, and a focus list. \
\"it\", \"that one\" or \"the last one\" mean the first focus entry unless the user says otherwise. Items have spoken \
aliases like #2: the user may say \"two\" or \"number two\"; in actions you may use the alias or the real id.";

static MEM: OnceLock<Mutex<Memory>> = OnceLock::new();

fn mem() -> &'static Mutex<Memory> {
    MEM.get_or_init(|| Mutex::new(Memory::default()))
}

pub fn note_user(text: &str) {
    mem().lock().unwrap().push(Role::User, text, None, Utc::now());
}

pub fn note_reply(text: &str, action_taken: Option<&str>) {
    let line = match action_taken {
        Some(a) if !a.is_empty() => format!("{text} (did: {a})"),
        _ => text.to_string(),
    };
    mem().lock().unwrap().push(Role::Agent, &line, None, Utc::now());
}

/// A narrated event (session finished, approval waiting...). It becomes the focus.
pub fn note_event(text: &str, session_id: Option<&str>, title: &str) {
    mem().lock().unwrap().push(Role::Event, text, session_id.map(|id| (id, title)), Utc::now());
}

/// Puts a session in focus without a turn (e.g. the user clicked/pinned it).
pub fn pin(id: &str, title: &str) {
    let mut g = mem().lock().unwrap();
    g.touch(Utc::now());
    g.focus(id, title);
}

pub fn alias_for(id: &str) -> usize {
    mem().lock().unwrap().alias(id)
}

pub fn resolve_id(token: &str) -> String {
    mem().lock().unwrap().resolve(token)
}

pub fn context_block() -> String {
    mem().lock().unwrap().context_block(Utc::now())
}

pub fn reset() {
    mem().lock().unwrap().reset();
}

/// `(turns in window, summary chars)` for the status endpoint.
pub fn stats() -> (usize, usize) {
    let g = mem().lock().unwrap();
    (g.turn_count(), g.summary().chars().count())
}

/// Folds overflowed turns into the summary using `run(system, user)` (the cheap talking model). No-op when the
/// window hasn't overflowed, so it's safe to call after every turn. The lock is not held across the model call.
pub async fn compact_with<F, Fut>(run: F)
where
    F: FnOnce(String, String) -> Fut,
    Fut: Future<Output = std::result::Result<String, String>>,
{
    let job = mem().lock().unwrap().begin_compaction();
    let Some((generation, system, user)) = job else { return };
    let res = run(system, user).await;
    mem().lock().unwrap().finish_compaction(generation, res);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t0() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-17T10:00:00Z").unwrap().with_timezone(&Utc)
    }

    #[test]
    fn window_overflows_into_compaction() {
        let mut m = Memory::default();
        for i in 0..WINDOW {
            m.push(Role::User, &format!("turn {i}"), None, t0());
        }
        assert!(!m.needs_compaction());
        m.push(Role::Agent, "one more", None, t0());
        m.push(Role::User, "and another", None, t0());
        assert_eq!(m.turn_count(), WINDOW);
        let (g, sys, user) = m.begin_compaction().expect("overflow should trigger compaction");
        assert!(sys.contains("120 words"));
        assert!(user.contains("turn 0") && user.contains("turn 1") && !user.contains("turn 2"));
        assert!(!m.needs_compaction(), "no double compaction while one is in flight");
        m.finish_compaction(g, Ok("User is fixing audio; asked about #1.".into()));
        assert_eq!(m.summary(), "User is fixing audio; asked about #1.");
        assert!(m.context_block(t0()).starts_with("conversation_summary: User is fixing audio"));
    }

    #[test]
    fn failed_compaction_falls_back_to_extractive_summary() {
        let mut m = Memory::default();
        for i in 0..WINDOW + 1 {
            m.push(Role::User, &format!("hello {i}"), None, t0());
        }
        let (g, _, _) = m.begin_compaction().unwrap();
        m.finish_compaction(g, Err("offline".into()));
        assert_eq!(m.summary(), "you: hello 0");
        assert!(!m.needs_compaction());
    }

    #[test]
    fn summary_stays_bounded() {
        let mut m = Memory::default();
        for round in 0..40 {
            m.push(Role::Agent, &"x".repeat(300), None, t0());
            if let Some((g, _, _)) = m.begin_compaction() {
                m.finish_compaction(g, Err(format!("fail {round}")));
            }
        }
        assert!(m.summary().chars().count() <= SUMMARY_MAX_CHARS);
        assert!(m.context_block(t0()).len() <= CONTEXT_MAX_CHARS + SUMMARY_MAX_CHARS * 4);
    }

    #[test]
    fn events_set_focus_and_aliases_are_stable() {
        let mut m = Memory::default();
        m.push(Role::Event, "Audio fix finished", Some(("sess-1", "audio fix")), t0());
        m.push(Role::Event, "Promo needs approval", Some(("sess-2", "RedHuellas promo")), t0());
        assert_eq!(m.alias("sess-1"), 1);
        assert_eq!(m.alias("sess-2"), 2);
        assert_eq!(m.resolve("#2"), "sess-2");
        assert_eq!(m.resolve("1"), "sess-1");
        assert_eq!(m.resolve("sess-9"), "sess-9");
        assert_eq!(m.resolve("#7"), "#7");
        let block = m.context_block(t0());
        assert!(block.contains("focus (\"it\"/\"that one\" = first): #2 sess-2 \"RedHuellas promo\"; #1 sess-1"), "{block}");
        assert!(block.contains("- event: Audio fix finished [#1 sess-1]"));
        // Mentioning #1 again brings it back to the front without changing its number.
        m.push(Role::Event, "Audio fix pushed", Some(("sess-1", "")), t0());
        assert!(m.context_block(t0()).contains("first): #1 sess-1 \"audio fix\"; #2"));
    }

    #[test]
    fn idle_silence_resets_and_stale_compaction_is_ignored() {
        let mut m = Memory::default();
        for i in 0..WINDOW + 2 {
            m.push(Role::User, &format!("old {i}"), Some(("sess-1", "a")), t0());
        }
        let (g, _, _) = m.begin_compaction().unwrap();
        let later = t0() + Duration::minutes(IDLE_RESET_MINS + 1);
        assert!(m.context_block(later).is_empty(), "stale memory isn't sent");
        m.push(Role::User, "new topic", None, later);
        m.finish_compaction(g, Ok("old stuff".into()));
        assert_eq!(m.summary(), "", "in-flight compaction from before the reset is dropped");
        assert_eq!(m.turn_count(), 1);
        assert_eq!(m.resolve("#1"), "#1");
    }

    #[test]
    fn long_turns_are_clipped() {
        let mut m = Memory::default();
        m.push(Role::User, &"word ".repeat(500), None, t0());
        let block = m.context_block(t0());
        assert!(block.lines().last().unwrap().chars().count() <= TURN_MAX_CHARS + 10);
    }
}
