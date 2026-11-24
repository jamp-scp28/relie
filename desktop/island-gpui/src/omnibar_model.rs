//! The omnibar (task bar) as a pure Rust model, ready for a native GPUI view.
//!
//! It mirrors the web omnibar (`ui/components/bars/Omnibar.tsx`, `ui/lib/suggest.ts`, `ui/lib/remind.ts`):
//! - `p:Project` tag, `@link` / `@service` / library file, lazy `@link/file`, `/command` and `/skill` completions;
//! - `/remind tomorrow 9am call the bank` (English + basic Spanish) goes to the Priorities board, no agent;
//! - engine (Claude / Antigravity) and model picks;
//! - fuzzy search over goals and sessions so a typed phrase can jump to existing work instead of starting new.
//!
//! Like [`crate::IslandModel`], it never does I/O: the host feeds [`OmnibarCommand`]s in (sources, models, goals,
//! submit results) and turns [`OmnibarEvent`]s out into `/api/*` calls. The clock is passed in ([`LocalNow`]) so
//! reminder parsing is deterministic in tests.

use std::collections::HashSet;

/// Most completions shown at once (a bare `@` is the exception: it lists every link and service).
pub const MAX_SUGGESTIONS: usize = 8;
/// Most goal/session hits shown under the box.
pub const MAX_HITS: usize = 6;

// ───────────────────────────── engine / model ─────────────────────────────

/// Which CLI runs the prompt, same values as `Engine` in `CanvasDashboard.tsx`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Engine {
    #[default]
    Claude,
    Agy,
}

impl Engine {
    pub fn parse(s: &str) -> Self {
        if s.eq_ignore_ascii_case("agy") { Self::Agy } else { Self::Claude }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Agy => "agy",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Agy => "Antigravity (agy)",
        }
    }
    pub fn other(self) -> Self {
        match self {
            Self::Claude => Self::Agy,
            Self::Agy => Self::Claude,
        }
    }
}

/// One entry of a model menu (`GET /api/models`); `id: ""` is "Default (CLI)".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
}

impl ModelOption {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self { id: id.into(), label: label.into() }
    }
    fn default_cli() -> Self {
        Self::new("", "Default (CLI)")
    }
}

// ───────────────────────────── suggestions ─────────────────────────────

/// A completion for the word being typed: `insert` replaces that word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub label: String,
    pub hint: String,
    pub insert: String,
}

impl Suggestion {
    pub fn new(label: impl Into<String>, hint: impl Into<String>, insert: impl Into<String>) -> Self {
        Self { label: label.into(), hint: hint.into(), insert: insert.into() }
    }
    /// What the view draws next to it.
    pub fn kind(&self) -> SuggestionKind {
        if self.hint == "project" {
            SuggestionKind::Project
        } else if self.label.starts_with('/') {
            SuggestionKind::Command
        } else if self.label.starts_with('@') {
            SuggestionKind::Mention
        } else {
            SuggestionKind::File
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    Project,
    Command,
    Mention,
    File,
}

/// What `p:`, `@` and `/` can complete to.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sources {
    pub projects: Vec<String>,
    /// Linked folder names (lowercase, as the server returns them).
    pub links: Vec<String>,
    /// MCP / service aliases.
    pub services: Vec<String>,
    /// Library paths (relative to `library/`).
    pub files: Vec<String>,
    /// Files of a linked folder, loaded on demand (see [`Suggestions::need`]).
    pub link_files: std::collections::HashMap<String, Vec<String>>,
    /// Only offered as the first word (`/remind`, launchpad prompts).
    pub commands: Vec<Suggestion>,
    /// `/name` anywhere in the message: that skill is used for this message.
    pub skills: Vec<Suggestion>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Suggestions {
    /// Byte offset where the word being typed begins (it gets replaced).
    pub start: usize,
    pub items: Vec<Suggestion>,
    /// A link whose files aren't loaded yet: the host should fetch `/api/links/<link>/files`.
    pub need: Option<String>,
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    needle.is_empty() || hay.to_lowercase().contains(&needle.to_lowercase())
}

fn quote(s: &str) -> String {
    if s.chars().any(char::is_whitespace) { format!("\"{s}\"") } else { s.to_string() }
}

/// Byte offset of the trailing run of non-whitespace (the word being typed; empty after a space).
fn word_start(query: &str) -> usize {
    query.char_indices().rev().find(|(_, c)| c.is_whitespace()).map(|(i, c)| i + c.len_utf8()).unwrap_or(0)
}

/// Strips a leading `p:` / `project:` (any case) from a word.
fn strip_project_prefix(word: &str) -> Option<&str> {
    for pre in ["project:", "p:"] {
        if word.len() >= pre.len() && word.is_char_boundary(pre.len()) && word[..pre.len()].eq_ignore_ascii_case(pre) {
            return Some(&word[pre.len()..]);
        }
    }
    None
}

/// Completions for the last word of `query`, same rules as `suggest()` in `ui/lib/suggest.ts`.
pub fn suggest(query: &str, src: &Sources) -> Suggestions {
    let start = word_start(query);
    let word = &query[start..];
    let none = || Suggestions { start, ..Default::default() };

    if let Some(p) = strip_project_prefix(word) {
        let items = src
            .projects
            .iter()
            .filter(|x| contains_ci(x, p))
            .take(MAX_SUGGESTIONS)
            .map(|x| Suggestion::new(x.clone(), "project", format!("p:{x}")))
            .collect();
        return Suggestions { start, items, need: None };
    }

    if let Some(rest) = word.strip_prefix('/') {
        if !rest.contains('/') {
            let first = query[..start].trim().is_empty();
            let pool = (if first { src.commands.iter() } else { [].iter() }).chain(src.skills.iter());
            let items = pool.filter(|c| contains_ci(&c.label, rest)).take(MAX_SUGGESTIONS).cloned().collect();
            return Suggestions { start, items, need: None };
        }
    }

    let Some(q) = word.strip_prefix('@') else { return none() };
    if let Some(slash) = q.find('/').filter(|&i| i > 0) {
        // @link/path → a file inside that linked folder (the @link part still grants the folder).
        let link = q[..slash].to_lowercase();
        if !src.links.contains(&link) {
            return none();
        }
        let Some(files) = src.link_files.get(&link) else {
            return Suggestions { start, items: vec![], need: Some(link) };
        };
        let rest = &q[slash + 1..];
        let items = files
            .iter()
            .filter(|f| contains_ci(f, rest))
            .take(MAX_SUGGESTIONS)
            .map(|f| {
                let insert = if f.chars().any(char::is_whitespace) { format!("@{link} \"{f}\"") } else { format!("@{link}/{f}") };
                Suggestion::new(f.clone(), format!("@{link}"), insert)
            })
            .collect();
        return Suggestions { start, items, need: None };
    }

    let mut items: Vec<Suggestion> = src
        .links
        .iter()
        .filter(|l| contains_ci(l, q))
        .map(|l| Suggestion::new(format!("@{l}"), "linked folder", format!("@{l}")))
        .chain(src.services.iter().filter(|s| contains_ci(s, q)).map(|s| Suggestion::new(format!("@{s}"), "service", format!("@{s}"))))
        .collect();
    if !q.is_empty() {
        items.extend(src.files.iter().filter(|f| contains_ci(f, q)).map(|f| Suggestion::new(f.clone(), "library", quote(&format!("library/{f}")))));
        // A bare @ lists every link and service (no files): capping it hid most MCPs behind the links.
        items.truncate(MAX_SUGGESTIONS);
    }
    Suggestions { start, items, need: None }
}

/// The query with the word being typed replaced by the pick (and a trailing space).
pub fn apply_suggestion(query: &str, start: usize, s: &Suggestion) -> String {
    format!("{}{} ", &query[..start.min(query.len())], s.insert)
}

/// `GET /api/skills` entries → `/name` suggestions ("only you" marks skills the agent can't load itself).
pub fn skill_suggestions<'a>(skills: impl IntoIterator<Item = (&'a str, &'a str, bool)>) -> Vec<Suggestion> {
    skills
        .into_iter()
        .map(|(name, plugin, user_only)| {
            Suggestion::new(format!("/{name}"), format!("skill · {plugin}{}", if user_only { " · only you" } else { "" }), format!("/{name}"))
        })
        .collect()
}

// ───────────────────────────── p: tag ─────────────────────────────

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// A valid project name for a `p:` tag.
pub fn is_project_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_tag_char)
}

/// The first whole-word `p:Name` / `project:Name` (the server's `extract_project` rule).
/// Returns (byte start of the token, byte end of the token, name).
fn find_tag(q: &str) -> Option<(usize, usize, &str)> {
    let mut i = 0;
    for token in q.split(char::is_whitespace) {
        let start = i;
        i += token.len() + q[start + token.len()..].chars().next().map_or(0, char::len_utf8);
        if let Some(name) = strip_project_prefix(token) {
            if is_project_name(name) {
                return Some((start, start + token.len(), name));
            }
        }
    }
    None
}

/// The project named by the query's `p:` tag, if any.
pub fn detected_project(q: &str) -> Option<&str> {
    find_tag(q).map(|(_, _, n)| n)
}

/// Removes the tag and the one whitespace char before it, then left-trims
/// (like `query.replace(TAG, '').trimStart()`).
fn remove_tag(q: &str) -> String {
    match find_tag(q) {
        Some((s, e, _)) => {
            let cut = q[..s].char_indices().last().map_or(s, |(i, _)| i);
            format!("{}{}", &q[..cut], &q[e..]).trim_start().to_string()
        }
        None => q.to_string(),
    }
}

/// Replaces only the tag's name, keeping `p:` / `project:` as typed.
fn rename_tag(q: &str, name: &str) -> String {
    match find_tag(q) {
        Some((_, e, old)) => format!("{}{}{}", &q[..e - old.len()], name, &q[e..]),
        None => q.to_string(),
    }
}

// ───────────────────────────── reminders ─────────────────────────────

/// The wall clock in the user's time zone (the host converts; the model stays pure).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalNow {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

/// `/remind …` parsed: `due` is `YYYY-MM-DD`, `due_time` is `HH:MM` when one was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reminder {
    pub title: String,
    pub due: String,
    pub due_time: Option<String>,
}

/// Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y as i64 - 1 } else { y as i64 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = (yoe + era * 400 + if m <= 2 { 1 } else { 0 }) as i32;
    (y, m, d)
}

/// 0 = Sunday … 6 = Saturday.
fn weekday(days: i64) -> i64 {
    (days + 4).rem_euclid(7)
}

fn ymd(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn weekday_index(w: &str) -> Option<i64> {
    Some(match w {
        "sunday" | "sun" | "domingo" => 0,
        "monday" | "mon" | "lunes" => 1,
        "tuesday" | "tue" | "martes" => 2,
        "wednesday" | "wed" | "miercoles" | "miércoles" => 3,
        "thursday" | "thu" | "jueves" => 4,
        "friday" | "fri" | "viernes" => 5,
        "saturday" | "sat" | "sabado" | "sábado" => 6,
        _ => return None,
    })
}

/// Leading run of letters, lowercased, and its byte length.
fn leading_word(s: &str) -> (String, usize) {
    let end = s.char_indices().find(|(_, c)| !c.is_alphabetic()).map_or(s.len(), |(i, _)| i);
    (s[..end].to_lowercase(), end)
}

/// Leading ASCII digits and their byte length.
fn leading_digits(s: &str) -> (&str, usize) {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    (&s[..end], end)
}

/// After a token, the next char must not continue a word (JS `\b`).
fn at_boundary(s: &str) -> bool {
    s.chars().next().is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
}

/// Strips one of `prefixes` (any case) followed by at least one whitespace.
fn strip_word_ci<'a>(s: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    for p in prefixes {
        if s.len() > p.len() && s.is_char_boundary(p.len()) && s[..p.len()].eq_ignore_ascii_case(p) {
            let after = &s[p.len()..];
            if after.starts_with(char::is_whitespace) {
                return Some(after.trim_start());
            }
        }
    }
    None
}

/// `YYYY-MM-DD` at the start → (days, consumed bytes).
fn eat_iso_date(s: &str) -> Option<(i64, usize)> {
    let b = s.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r).filter(|x| x.bytes().all(|c| c.is_ascii_digit())).and_then(|x| x.parse::<u32>().ok());
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    if !at_boundary(&s[10..]) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((days_from_civil(y as i32, m, d), 10))
}

/// `in 20m` / `en 2 horas` → (minutes or days, is_days, consumed bytes).
fn eat_relative(s: &str) -> Option<(i64, bool, usize)> {
    let after = strip_word_ci(s, &["in", "en"])?;
    let (digits, n) = leading_digits(after);
    if n == 0 {
        return None;
    }
    let num: i64 = digits.parse().ok()?;
    let rest = after[n..].trim_start();
    let (unit, ulen) = leading_word(rest);
    let kind = match unit.as_str() {
        "m" | "min" | "mins" | "minute" | "minutes" | "minuto" | "minutos" => 'm',
        "h" | "hr" | "hrs" | "hour" | "hours" | "hora" | "horas" => 'h',
        "d" | "day" | "days" | "dia" | "dias" | "día" | "días" => 'd',
        _ => return None,
    };
    if !at_boundary(&rest[ulen..]) {
        return None;
    }
    let consumed = s.len() - rest.len() + ulen;
    Some(match kind {
        'm' => (num, false, consumed),
        'h' => (num * 60, false, consumed),
        _ => (num, true, consumed),
    })
}

/// `9am`, `9:30 pm`, `21:00`, `at 9`, `a las 9` → Some(Ok((hh:mm, consumed))) / Some(Err) for a bare number.
fn eat_time(s: &str) -> Option<Result<(u32, u32, usize), ()>> {
    let (body, marker) = match strip_word_ci(s, &["at", "a las", "a la"]) {
        Some(b) => (b, true),
        None => (s, false),
    };
    let (h, hl) = leading_digits(body);
    if hl == 0 || hl > 2 {
        return None;
    }
    let mut h: u32 = h.parse().ok()?;
    let mut rest = &body[hl..];
    let mut min = 0;
    let mut has_min = false;
    if let Some(r) = rest.strip_prefix(':') {
        let (mm, ml) = leading_digits(r);
        if ml == 2 {
            min = mm.parse().ok()?;
            has_min = true;
            rest = &r[2..];
        }
    }
    let trimmed = rest.trim_start();
    let mut ap = None;
    for (tok, v) in [("a.m.", 'a'), ("p.m.", 'p'), ("am", 'a'), ("pm", 'p')] {
        if trimmed.len() >= tok.len() && trimmed.is_char_boundary(tok.len()) && trimmed[..tok.len()].eq_ignore_ascii_case(tok) {
            let after = &trimmed[tok.len()..];
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                ap = Some(v);
                rest = after;
            }
            break;
        }
    }
    if !(rest.is_empty() || rest.starts_with(char::is_whitespace)) {
        return None;
    }
    if !(has_min || ap.is_some() || marker) || h > 23 || min > 59 || (ap.is_some() && h > 12) {
        return Some(Err(())); // a bare number is part of the title ("3 things to buy")
    }
    if ap == Some('p') && h < 12 {
        h += 12;
    }
    if ap == Some('a') && h == 12 {
        h = 0;
    }
    Some(Ok((h, min, s.len() - rest.len())))
}

/// `"/remind tomorrow 9am call the bank"` → `{ title, due, due_time }`, same rules as `ui/lib/remind.ts`.
/// Recognized at the start: today/hoy, tomorrow/mañana, weekday names (EN/ES, optional "next"/"el"), YYYY-MM-DD,
/// "in 20m|2h|3d" / "en 20 min", and a time (9am, 9:30pm, 21:00, "at 9", "a las 9"). `None` when no title is left.
pub fn parse_reminder(input: &str, now: LocalNow) -> Option<Reminder> {
    let mut rest = input.trim();
    for cmd in ["/remind", "/recordar"] {
        if rest.len() >= cmd.len() && rest.is_char_boundary(cmd.len()) && rest[..cmd.len()].eq_ignore_ascii_case(cmd) && at_boundary(&rest[cmd.len()..])
        {
            rest = rest[cmd.len()..].trim_start();
            break;
        }
    }
    let today = days_from_civil(now.year, now.month, now.day);
    let now_min = now.hour as i64 * 60 + now.minute as i64;
    let mut date: Option<i64> = None;
    let mut time: Option<(u32, u32)> = None;

    // Up to two leading tokens (three tries): a day and/or a time, in either order.
    for _ in 0..3 {
        if date.is_none() {
            let (w, wl) = leading_word(rest);
            if !w.is_empty() && at_boundary(&rest[wl..]) {
                match w.as_str() {
                    "today" | "hoy" => {
                        date = Some(today);
                        rest = rest[wl..].trim_start();
                        continue;
                    }
                    "tomorrow" | "mañana" | "manana" => {
                        date = Some(today + 1);
                        rest = rest[wl..].trim_start();
                        continue;
                    }
                    _ => {}
                }
                // Weekday, optionally after "next" / "el": always the next one, never today.
                let (target, consumed) = match weekday_index(&w) {
                    Some(t) => (Some(t), wl),
                    None if w == "next" || w == "el" => {
                        let after = rest[wl..].trim_start();
                        let (w2, l2) = leading_word(after);
                        match weekday_index(&w2).filter(|_| at_boundary(&after[l2..]) && after.len() < rest.len() - wl) {
                            Some(t) => (Some(t), rest.len() - after.len() + l2),
                            None => (None, 0),
                        }
                    }
                    None => (None, 0),
                };
                if let Some(t) = target {
                    let ahead = match (t - weekday(today)).rem_euclid(7) {
                        0 => 7,
                        n => n,
                    };
                    date = Some(today + ahead);
                    rest = rest[consumed..].trim_start();
                    continue;
                }
            }
            if let Some((d, n)) = eat_iso_date(rest) {
                date = Some(d);
                rest = rest[n..].trim_start();
                continue;
            }
        }
        if time.is_none() && date.is_none() {
            if let Some((n, days, consumed)) = eat_relative(rest) {
                if days {
                    date = Some(today + n);
                } else {
                    let at = today * 1440 + now_min + n;
                    date = Some(at.div_euclid(1440));
                    let m = at.rem_euclid(1440);
                    time = Some(((m / 60) as u32, (m % 60) as u32));
                }
                rest = rest[consumed..].trim_start();
                continue;
            }
        }
        if time.is_none() {
            match eat_time(rest) {
                Some(Ok((h, m, n))) => {
                    time = Some((h, m));
                    rest = rest[n..].trim_start();
                    continue;
                }
                Some(Err(())) => break,
                None => {}
            }
        }
        break;
    }

    if let Some(r) = strip_word_ci(rest, &["to", "que", "de", ":", "-"]) {
        rest = r;
    }
    let title = rest.trim();
    if title.is_empty() {
        return None;
    }
    // A time with no day means today, or tomorrow if that time already passed.
    let date = date.unwrap_or_else(|| match time {
        Some((h, m)) if (h * 60 + m) as i64 <= now_min => today + 1,
        _ => today,
    });
    Some(Reminder { title: title.to_string(), due: ymd(date), due_time: time.map(|(h, m)| format!("{h:02}:{m:02}")) })
}

/// `/remind` or `/recordar` as the first word.
pub fn is_remind_command(text: &str) -> bool {
    let t = text.trim_start();
    ["/remind", "/recordar"]
        .iter()
        .any(|c| t.len() >= c.len() && t.is_char_boundary(c.len()) && t[..c.len()].eq_ignore_ascii_case(c) && at_boundary(&t[c.len()..]))
}

// ───────────────────────────── goal / session search ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoalEntry {
    pub id: u64,
    pub title: String,
    pub project: Option<String>,
    /// `working`, `waiting`, `done`…
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEntry {
    pub id: String,
    pub title: String,
    pub project: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HitTarget {
    Goal(u64),
    Session(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub target: HitTarget,
    pub title: String,
    pub project: Option<String>,
    pub score: i32,
}

/// Fuzzy score of `needle` (lowercase, no whitespace) inside `hay`: a substring beats a scattered
/// subsequence; word starts and runs of consecutive letters score higher. `None` when it doesn't match.
pub fn fuzzy_score(needle: &str, hay: &str) -> Option<i32> {
    if needle.is_empty() {
        return Some(0);
    }
    let hay_l = hay.to_lowercase();
    let n: Vec<char> = needle.chars().collect();
    if let Some(pos) = hay_l.find(needle) {
        let word_start = hay_l[..pos].chars().last().is_none_or(|c| !c.is_alphanumeric());
        return Some(100 + 10 * n.len() as i32 + if pos == 0 { 30 } else if word_start { 20 } else { 0 } - (pos as i32).min(20));
    }
    let h: Vec<char> = hay_l.chars().collect();
    let (mut score, mut ni, mut prev): (i32, usize, Option<usize>) = (0, 0, None);
    for (hi, &c) in h.iter().enumerate() {
        if ni < n.len() && c == n[ni] {
            score += 1;
            if hi == 0 || !h[hi - 1].is_alphanumeric() {
                score += 8;
            }
            match prev {
                Some(p) if p + 1 == hi => score += 5,
                Some(p) => score -= ((hi - p - 1) as i32).min(5),
                None => {}
            }
            prev = Some(hi);
            ni += 1;
        }
    }
    (ni == n.len()).then_some(score)
}

/// Every whitespace token of `text` must match `title` or `project`; the score is their sum.
fn entry_score(tokens: &[String], title: &str, project: Option<&str>) -> Option<i32> {
    let mut total = 0;
    for t in tokens {
        let best = [fuzzy_score(t, title), project.and_then(|p| fuzzy_score(t, p).map(|s| s / 2))].into_iter().flatten().max()?;
        total += best;
    }
    Some(total)
}

/// Goals and sessions matching the free text of `query` (the `p:` tag filters by project; `@…` and `/…`
/// words are ignored). Needs at least 2 letters of free text. Best first, open goals before done ones.
pub fn search(query: &str, goals: &[GoalEntry], sessions: &[SessionEntry]) -> Vec<SearchHit> {
    let project = detected_project(query).map(str::to_lowercase);
    let tokens: Vec<String> = remove_tag(query)
        .split_whitespace()
        .filter(|w| !w.starts_with('@') && !w.starts_with('/'))
        .map(str::to_lowercase)
        .collect();
    if tokens.iter().map(|t| t.chars().count()).sum::<usize>() < 2 {
        return vec![];
    }
    let in_project = |p: &Option<String>| project.as_ref().is_none_or(|want| p.as_ref().is_some_and(|p| p.to_lowercase() == *want));
    let mut hits: Vec<SearchHit> = goals
        .iter()
        .filter(|g| in_project(&g.project))
        .filter_map(|g| {
            let s = entry_score(&tokens, &g.title, g.project.as_deref())?;
            let done = matches!(g.status.as_str(), "done" | "closed" | "dropped");
            Some(SearchHit { target: HitTarget::Goal(g.id), title: g.title.clone(), project: g.project.clone(), score: s + if done { -15 } else { 10 } })
        })
        .chain(sessions.iter().filter(|s| in_project(&s.project)).filter_map(|s| {
            let sc = entry_score(&tokens, &s.title, s.project.as_deref())?;
            Some(SearchHit { target: HitTarget::Session(s.id.clone()), title: s.title.clone(), project: s.project.clone(), score: sc })
        }))
        .collect();
    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.len().cmp(&b.title.len())));
    hits.truncate(MAX_HITS);
    hits
}

// ───────────────────────────── commands / events ─────────────────────────────

/// Host → omnibar.
#[derive(Debug, Clone, PartialEq)]
pub enum OmnibarCommand {
    /// Show the bar and take focus. A closed bar starts from the default project's `p:` tag plus `prefill`
    /// (which keeps its own `p:` tag if it has one); an open bar appends `prefill` like [`Self::AddText`].
    Open { prefill: Option<String> },
    Close,
    /// Text added from elsewhere (a file, a ref, a dictation result).
    AddText(String),
    /// Project of the open desk: a fresh bar starts with a removable `p:Name` tag.
    SetDefaultProject(Option<String>),
    SetProjects(Vec<String>),
    /// `/api/links`, `/api/services`, `/api/library`, `/api/shortcuts` + `/remind`, `/api/skills`.
    SetSources { links: Vec<String>, services: Vec<String>, files: Vec<String>, commands: Vec<Suggestion>, skills: Vec<Suggestion> },
    /// Answer to [`OmnibarEvent::NeedLinkFiles`].
    SetLinkFiles { link: String, files: Vec<String> },
    /// `GET /api/models`; "Default (CLI)" is added in front of each list.
    SetModels { claude: Vec<ModelOption>, agy: Vec<ModelOption> },
    SetEngine(Engine),
    SetModel(String),
    SetGoals(Vec<GoalEntry>),
    SetSessions(Vec<SessionEntry>),
    /// Result of the last [`OmnibarEvent::Submit`] / [`OmnibarEvent::Remind`].
    SubmitResult(Result<(), String>),
    /// Transient note (dictation hints…); the view clears it after a few seconds with `SetNote(None)`.
    SetNote(Option<String>),
}

/// Omnibar → host.
#[derive(Debug, Clone, PartialEq)]
pub enum OmnibarEvent {
    /// Bar opened: reload `@` / `/` sources and projects (all local, cheap).
    RefreshSources,
    /// `@link/…` typed and that folder's files aren't loaded: `GET /api/links/<link>/files`.
    NeedLinkFiles { link: String },
    /// Run a prompt (`model: ""` = the CLI's default).
    Submit { text: String, engine: Engine, model: String },
    /// `/remind …` → `POST /api/tasks` with priority 2, no agent.
    Remind(Reminder),
    EngineChanged(Engine),
    ModelChanged(String),
    OpenGoal(u64),
    FocusSession(String),
    Closed,
}

/// Keys the model handles; everything else is text editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmnibarKey {
    Up,
    Down,
    Tab,
    Enter,
    /// Shift+Enter / Ctrl+Enter: new line.
    NewLine,
    Escape,
}

// ───────────────────────────── model ─────────────────────────────

#[derive(Debug, Clone)]
pub struct OmnibarModel {
    open: bool,
    query: String,
    default_project: Option<String>,
    sources: Sources,
    requested_links: HashSet<String>,
    pick: usize,
    /// Query for which Escape hid the completions.
    dismissed: Option<String>,
    goals: Vec<GoalEntry>,
    sessions: Vec<SessionEntry>,
    /// Selected goal/session hit (None: Enter submits the prompt).
    hit_pick: Option<usize>,
    engine: Engine,
    model: String,
    claude_models: Vec<ModelOption>,
    agy_models: Vec<ModelOption>,
    sending: bool,
    error: Option<String>,
    note: Option<String>,
    /// Shown once the pending reminder is confirmed.
    pending_note: Option<String>,
}

impl Default for OmnibarModel {
    fn default() -> Self {
        Self::new(Engine::Claude, String::new())
    }
}

impl OmnibarModel {
    pub fn new(engine: Engine, model: String) -> Self {
        Self {
            open: false,
            query: String::new(),
            default_project: None,
            sources: Sources::default(),
            requested_links: HashSet::new(),
            pick: 0,
            dismissed: None,
            goals: vec![],
            sessions: vec![],
            hit_pick: None,
            engine,
            model,
            claude_models: vec![ModelOption::default_cli()],
            agy_models: vec![ModelOption::default_cli()],
            sending: false,
            error: None,
            note: None,
            pending_note: None,
        }
    }

    // ── read side (what the view draws) ──

    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn query(&self) -> &str {
        &self.query
    }
    pub fn engine(&self) -> Engine {
        self.engine
    }
    pub fn model(&self) -> &str {
        &self.model
    }
    pub fn sending(&self) -> bool {
        self.sending
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }
    pub fn projects(&self) -> &[String] {
        &self.sources.projects
    }
    pub fn pick(&self) -> usize {
        self.pick
    }
    pub fn hit_pick(&self) -> Option<usize> {
        self.hit_pick
    }
    pub fn detected_project(&self) -> Option<&str> {
        detected_project(&self.query)
    }

    /// The model menu for the current engine.
    pub fn model_list(&self) -> &[ModelOption] {
        match self.engine {
            Engine::Claude => &self.claude_models,
            Engine::Agy => &self.agy_models,
        }
    }

    /// Label of the selected model (its id when it isn't in the menu).
    pub fn active_model_label(&self) -> &str {
        self.model_list().iter().find(|m| m.id == self.model).map_or(self.model.as_str(), |m| m.label.as_str())
    }

    /// Completions for the word being typed (empty after Escape until the text changes).
    pub fn suggestions(&self) -> Suggestions {
        let s = suggest(&self.query, &self.sources);
        if self.dismissed.as_deref() == Some(self.query.as_str()) {
            Suggestions { items: vec![], ..s }
        } else {
            s
        }
    }

    /// Goals and sessions matching what's typed (hidden while completions are showing or for commands).
    pub fn search_hits(&self) -> Vec<SearchHit> {
        if self.query.trim_start().starts_with('/') || !self.suggestions().items.is_empty() {
            return vec![];
        }
        search(&self.query, &self.goals, &self.sessions)
    }

    // ── write side ──

    pub fn apply(&mut self, cmd: OmnibarCommand) -> Vec<OmnibarEvent> {
        use OmnibarCommand as C;
        match cmd {
            C::Open { prefill } => {
                if self.open {
                    return prefill.map(|t| self.add_text(&t)).unwrap_or_default();
                }
                self.open = true;
                self.error = None;
                self.dismissed = None;
                self.hit_pick = None;
                self.pick = 0;
                let tag = self.default_project.as_deref().filter(|p| is_project_name(p)).map(|p| format!("p:{p} ")).unwrap_or_default();
                self.query = match prefill.filter(|t| !t.trim().is_empty()) {
                    Some(t) if find_tag(&t).is_some() => format!("{t} "),
                    Some(t) => format!("{tag}{t} "),
                    None => tag,
                };
                let mut ev = vec![OmnibarEvent::RefreshSources];
                ev.extend(self.need_event());
                ev
            }
            C::Close => {
                if !self.open {
                    return vec![];
                }
                self.open = false;
                vec![OmnibarEvent::Closed]
            }
            C::AddText(t) => self.add_text(&t),
            C::SetDefaultProject(p) => {
                self.default_project = p;
                vec![]
            }
            C::SetProjects(p) => {
                self.sources.projects = p;
                vec![]
            }
            C::SetSources { links, services, files, commands, skills } => {
                self.sources.links = links.into_iter().map(|l| l.to_lowercase()).collect();
                self.sources.services = services;
                self.sources.files = files;
                self.sources.commands = commands;
                self.sources.skills = skills;
                // Folder contents may have changed since: reload on demand.
                self.sources.link_files.clear();
                self.requested_links.clear();
                self.need_event().into_iter().collect()
            }
            C::SetLinkFiles { link, files } => {
                self.sources.link_files.insert(link.to_lowercase(), files);
                self.clamp_pick();
                vec![]
            }
            C::SetModels { claude, agy } => {
                self.claude_models = std::iter::once(ModelOption::default_cli()).chain(claude.into_iter().filter(|m| !m.id.is_empty())).collect();
                self.agy_models = std::iter::once(ModelOption::default_cli()).chain(agy.into_iter().filter(|m| !m.id.is_empty())).collect();
                vec![]
            }
            C::SetEngine(e) => self.set_engine(e),
            C::SetModel(m) => self.set_model(m),
            C::SetGoals(g) => {
                self.goals = g;
                self.hit_pick = None;
                vec![]
            }
            C::SetSessions(s) => {
                self.sessions = s;
                self.hit_pick = None;
                vec![]
            }
            C::SubmitResult(r) => {
                self.sending = false;
                match r {
                    Ok(()) => {
                        self.set_query_inner(String::new());
                        self.note = self.pending_note.take();
                        self.error = None;
                    }
                    Err(e) => {
                        self.pending_note = None;
                        self.error = Some(e);
                    }
                }
                vec![]
            }
            C::SetNote(n) => {
                self.note = n;
                vec![]
            }
        }
    }

    /// Replaces the whole text (typing in the view).
    pub fn set_query(&mut self, q: impl Into<String>) -> Vec<OmnibarEvent> {
        self.set_query_inner(q.into());
        self.need_event().into_iter().collect()
    }

    /// Types text at the end.
    pub fn insert(&mut self, s: &str) -> Vec<OmnibarEvent> {
        let q = format!("{}{s}", self.query);
        self.set_query(q)
    }

    /// Deletes the last character.
    pub fn backspace(&mut self) -> Vec<OmnibarEvent> {
        let mut q = self.query.clone();
        q.pop();
        self.set_query(q)
    }

    /// Clicks / Tab / Enter on completion `i`.
    pub fn choose(&mut self, i: usize) -> Vec<OmnibarEvent> {
        let s = self.suggestions();
        let Some(it) = s.items.get(i) else { return vec![] };
        let q = apply_suggestion(&self.query, s.start, it);
        self.set_query(q)
    }

    /// The `p:` tag's ✕.
    pub fn remove_project(&mut self) -> Vec<OmnibarEvent> {
        let q = remove_tag(&self.query);
        self.set_query(q)
    }

    /// Project picker: replaces the tag or adds one in front.
    pub fn pick_project(&mut self, project: &str) -> Vec<OmnibarEvent> {
        let q = if find_tag(&self.query).is_some() {
            rename_tag(&self.query, project)
        } else {
            format!("p:{project} {}", self.query.trim_start())
        };
        self.set_query(q)
    }

    pub fn set_engine(&mut self, e: Engine) -> Vec<OmnibarEvent> {
        if e == self.engine {
            return vec![];
        }
        self.engine = e;
        let mut ev = vec![OmnibarEvent::EngineChanged(e)];
        // A model id from the other CLI makes no sense here: fall back to its default.
        if !self.model.is_empty() && !self.model_list().iter().any(|m| m.id == self.model) {
            self.model.clear();
            ev.push(OmnibarEvent::ModelChanged(String::new()));
        }
        ev
    }

    pub fn toggle_engine(&mut self) -> Vec<OmnibarEvent> {
        self.set_engine(self.engine.other())
    }

    pub fn set_model(&mut self, m: String) -> Vec<OmnibarEvent> {
        if m == self.model {
            return vec![];
        }
        self.model = m.clone();
        vec![OmnibarEvent::ModelChanged(m)]
    }

    /// Opens goal/session hit `i`.
    pub fn open_hit(&mut self, i: usize) -> Vec<OmnibarEvent> {
        let Some(hit) = self.search_hits().into_iter().nth(i) else { return vec![] };
        self.hit_pick = None;
        vec![match hit.target {
            HitTarget::Goal(id) => OmnibarEvent::OpenGoal(id),
            HitTarget::Session(id) => OmnibarEvent::FocusSession(id),
        }]
    }

    /// Keyboard, same precedence as the web bar: completions first, then goal/session hits, then submit/close.
    pub fn key(&mut self, key: OmnibarKey, now: LocalNow) -> Vec<OmnibarEvent> {
        let n = self.suggestions().items.len();
        if key == OmnibarKey::NewLine {
            return self.insert("\n");
        }
        if n > 0 {
            match key {
                OmnibarKey::Down => {
                    self.pick = (self.pick + 1) % n;
                    return vec![];
                }
                OmnibarKey::Up => {
                    self.pick = (self.pick + n - 1) % n;
                    return vec![];
                }
                OmnibarKey::Tab | OmnibarKey::Enter => return self.choose(self.pick.min(n - 1)),
                OmnibarKey::Escape => {
                    self.dismissed = Some(self.query.clone());
                    return vec![];
                }
                OmnibarKey::NewLine => unreachable!(),
            }
        }
        let hits = self.search_hits().len();
        match key {
            OmnibarKey::Down if hits > 0 => {
                self.hit_pick = Some(self.hit_pick.map_or(0, |i| (i + 1) % hits));
                vec![]
            }
            OmnibarKey::Up if hits > 0 => {
                self.hit_pick = match self.hit_pick {
                    None | Some(0) => None,
                    Some(i) => Some(i - 1),
                };
                vec![]
            }
            OmnibarKey::Enter => match self.hit_pick.filter(|&i| i < hits) {
                Some(i) => self.open_hit(i),
                None => self.submit(now),
            },
            OmnibarKey::Escape if self.hit_pick.is_some() => {
                self.hit_pick = None;
                vec![]
            }
            OmnibarKey::Escape => self.apply(OmnibarCommand::Close),
            _ => vec![],
        }
    }

    /// Enter / send button: a reminder or a prompt. The host answers with [`OmnibarCommand::SubmitResult`].
    pub fn submit(&mut self, now: LocalNow) -> Vec<OmnibarEvent> {
        let text = self.query.trim().to_string();
        if text.is_empty() || self.sending {
            return vec![];
        }
        self.error = None;
        if is_remind_command(&text) {
            let Some(r) = parse_reminder(&text, now) else {
                self.error = Some("Say what to remind you about, e.g. /remind tomorrow 9am call the bank".into());
                return vec![];
            };
            self.pending_note = Some(format!("Reminder set: \"{}\" · {}{}", r.title, r.due, r.due_time.as_ref().map(|t| format!(" {t}")).unwrap_or_default()));
            self.sending = true;
            return vec![OmnibarEvent::Remind(r)];
        }
        self.sending = true;
        vec![OmnibarEvent::Submit { text, engine: self.engine, model: self.model.clone() }]
    }

    // ── internals ──

    fn set_query_inner(&mut self, q: String) {
        if q != self.query {
            self.query = q;
            self.pick = 0;
            self.hit_pick = None;
        }
    }

    fn clamp_pick(&mut self) {
        let n = self.suggestions().items.len();
        if self.pick >= n {
            self.pick = 0;
        }
    }

    /// Asks for a link's files once per sources load.
    fn need_event(&mut self) -> Option<OmnibarEvent> {
        let link = suggest(&self.query, &self.sources).need?;
        self.requested_links.insert(link.clone()).then_some(OmnibarEvent::NeedLinkFiles { link })
    }

    /// Text from elsewhere: a `p:` tag in it replaces the box's tag instead of doubling up.
    fn add_text(&mut self, text: &str) -> Vec<OmnibarEvent> {
        let q = &self.query;
        let next = match (find_tag(text), find_tag(q)) {
            (Some((_, _, name)), Some(_)) => {
                let rest = remove_tag(text);
                let rest = rest.trim();
                let renamed = rename_tag(q, name);
                if rest.is_empty() { renamed } else { format!("{} {rest} ", renamed.trim_end()) }
            }
            _ if q.trim().is_empty() => format!("{text} "),
            _ => format!("{} {text} ", q.trim_end()),
        };
        self.dismissed = None;
        self.set_query(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use OmnibarCommand as C;
    use OmnibarEvent as E;

    // 2026-11-24 is a Tuesday.
    const NOW: LocalNow = LocalNow { year: 2026, month: 11, day: 24, hour: 10, minute: 30 };

    fn src() -> Sources {
        Sources {
            projects: vec!["Engineering".into(), "RedHuellas".into(), "Relie".into()],
            links: vec!["relie".into(), "flowmap".into()],
            services: vec!["jira".into(), "drive".into()],
            files: vec!["Relie/spec.md".into(), "RedHuellas/My notes.md".into()],
            commands: vec![Suggestion::new("/remind", "reminder, no agent", "/remind"), Suggestion::new("/standup", "launchpad", "write my standup")],
            skills: vec![Suggestion::new("/brief", "skill · brief", "/brief")],
            ..Default::default()
        }
    }

    fn labels(s: &Suggestions) -> Vec<&str> {
        s.items.iter().map(|i| i.label.as_str()).collect()
    }

    fn rem(s: &str) -> Option<(String, String, Option<String>)> {
        parse_reminder(s, NOW).map(|r| (r.title, r.due, r.due_time))
    }

    fn r(title: &str, due: &str, t: Option<&str>) -> Option<(String, String, Option<String>)> {
        Some((title.into(), due.into(), t.map(Into::into)))
    }

    #[test]
    fn suggest_project_tag() {
        let s = suggest("fix the p:re", &src());
        assert_eq!(s.start, 8);
        assert_eq!(labels(&s), ["RedHuellas", "Relie"]);
        assert_eq!(s.items[0].insert, "p:RedHuellas");
        assert_eq!(s.items[0].kind(), SuggestionKind::Project);
        assert_eq!(labels(&suggest("Project:eng", &src())), ["Engineering"]);
    }

    #[test]
    fn suggest_commands_first_word_only_skills_anywhere() {
        assert_eq!(labels(&suggest("/", &src())), ["/remind", "/standup", "/brief"]);
        assert_eq!(labels(&suggest("do it /", &src())), ["/brief"]);
        assert!(suggest("/a/b", &src()).items.is_empty());
        assert_eq!(suggest("/st", &src()).items[0].insert, "write my standup");
    }

    #[test]
    fn suggest_mentions() {
        // bare @: every link and service, no files
        assert_eq!(labels(&suggest("@", &src())), ["@relie", "@flowmap", "@jira", "@drive"]);
        let s = suggest("see @not", &src());
        assert_eq!(labels(&s), ["RedHuellas/My notes.md"]);
        assert_eq!(s.items[0].insert, "\"library/RedHuellas/My notes.md\"");
        assert_eq!(s.items[0].kind(), SuggestionKind::File);
        assert!(suggest("hello", &src()).items.is_empty());
        assert!(suggest("hello ", &src()).items.is_empty());
    }

    #[test]
    fn suggest_lazy_link_files() {
        let mut sources = src();
        let s = suggest("@Relie/main", &sources);
        assert_eq!(s.need.as_deref(), Some("relie"));
        assert!(s.items.is_empty());
        assert!(suggest("@nope/x", &sources).need.is_none());
        sources.link_files.insert("relie".into(), vec!["src/main.rs".into(), "docs/my main.md".into(), "README.md".into()]);
        let s = suggest("@relie/main", &sources);
        assert_eq!(labels(&s), ["src/main.rs", "docs/my main.md"]);
        assert_eq!(s.items[0].insert, "@relie/src/main.rs");
        assert_eq!(s.items[1].insert, "@relie \"docs/my main.md\"");
        assert_eq!(apply_suggestion("open @relie/main", 5, &s.items[0]), "open @relie/src/main.rs ");
    }

    #[test]
    fn suggest_caps_and_utf8() {
        let mut sources = src();
        sources.projects = (0..20).map(|i| format!("Proj{i}")).collect();
        assert_eq!(suggest("p:", &sources).items.len(), MAX_SUGGESTIONS);
        let s = suggest("mañana p:pr", &sources);
        assert_eq!(&"mañana p:pr"[s.start..], "p:pr");
    }

    #[test]
    fn skill_suggestion_hints() {
        let s = skill_suggestions([("brief", "brief", false), ("unad", "unad", true)]);
        assert_eq!(s[1], Suggestion::new("/unad", "skill · unad · only you", "/unad"));
    }

    #[test]
    fn tag_detection_and_edits() {
        assert_eq!(detected_project("fix p:Relie now"), Some("Relie"));
        assert_eq!(detected_project("project:Red-Huellas"), Some("Red-Huellas"));
        assert_eq!(detected_project("http://x p:"), None);
        assert_eq!(detected_project("ap:Relie"), None);
        assert_eq!(remove_tag("p:Relie fix it"), "fix it");
        assert_eq!(remove_tag("fix p:Relie it"), "fix it");
        assert_eq!(rename_tag("fix P:Relie it", "Lumigna"), "fix P:Lumigna it");
    }

    #[test]
    fn reminders_english() {
        assert_eq!(rem("/remind tomorrow 9am call the bank"), r("call the bank", "2026-11-25", Some("09:00")));
        assert_eq!(rem("/remind 9:30pm today to stretch"), r("stretch", "2026-11-24", Some("21:30")));
        assert_eq!(rem("/remind at 9 standup"), r("standup", "2026-11-25", None).map(|(a, b, _)| (a, b, Some("09:00".into()))));
        assert_eq!(rem("/remind 21:00 pay rent"), r("pay rent", "2026-11-24", Some("21:00")));
        assert_eq!(rem("/remind in 20m tea"), r("tea", "2026-11-24", Some("10:50")));
        assert_eq!(rem("/remind in 14 hours sleep"), r("sleep", "2026-11-25", Some("00:30")));
        assert_eq!(rem("/remind in 3d renew"), r("renew", "2026-11-27", None));
        assert_eq!(rem("/remind 2026-12-31 party"), r("party", "2026-12-31", None));
        assert_eq!(rem("/remind 3 things to buy"), r("3 things to buy", "2026-11-24", None));
        assert_eq!(rem("/remind 12am reset"), r("reset", "2026-11-25", Some("00:00")));
        assert_eq!(rem("/remind 13pm x"), r("13pm x", "2026-11-24", None));
        assert_eq!(rem("/remind tomorrow"), None);
        assert_eq!(rem("/remind"), None);
    }

    #[test]
    fn reminders_weekdays_are_always_next() {
        assert_eq!(rem("/remind tuesday gym"), r("gym", "2026-12-01", None), "same weekday → next week");
        assert_eq!(rem("/remind next friday 5pm demo"), r("demo", "2026-11-27", Some("17:00")));
        assert_eq!(rem("/remind wed review"), r("review", "2026-11-25", None));
        assert_eq!(rem("/remind monitor the build"), r("monitor the build", "2026-11-24", None), "not a weekday: word stays");
        assert_eq!(rem("/remind next week plan"), r("next week plan", "2026-11-24", None));
    }

    #[test]
    fn reminders_spanish() {
        assert_eq!(rem("/recordar mañana a las 8 que llame al banco"), r("llame al banco", "2026-11-25", Some("08:00")));
        assert_eq!(rem("/recordar hoy 6pm de comprar pan"), r("comprar pan", "2026-11-24", Some("18:00")));
        assert_eq!(rem("/recordar el viernes pagar"), r("pagar", "2026-11-27", None));
        assert_eq!(rem("/recordar sábado lavar"), r("lavar", "2026-11-28", None));
        assert_eq!(rem("/recordar miércoles cita"), r("cita", "2026-11-25", None));
        assert_eq!(rem("/recordar en 2 horas salir"), r("salir", "2026-11-24", Some("12:30")));
        assert_eq!(rem("/recordar en 5 días renovar"), r("renovar", "2026-11-29", None));
        assert_eq!(rem("/recordar manana 7:15 correr"), r("correr", "2026-11-25", Some("07:15")));
    }

    #[test]
    fn reminder_month_and_year_rollover() {
        let eoy = LocalNow { year: 2026, month: 12, day: 31, hour: 23, minute: 50 };
        let p = parse_reminder("/remind in 30 min call", eoy).unwrap();
        assert_eq!((p.due.as_str(), p.due_time.as_deref()), ("2027-01-01", Some("00:20")));
        assert_eq!(parse_reminder("/remind tomorrow x", eoy).unwrap().due, "2027-01-01");
        assert_eq!(weekday(days_from_civil(2026, 11, 24)), 2);
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        assert!(is_remind_command("  /Remind x") && is_remind_command("/recordar") && !is_remind_command("/reminders"));
    }

    fn goals() -> Vec<GoalEntry> {
        vec![
            GoalEntry { id: 53, title: "relie performance improvements".into(), project: Some("Engineering".into()), status: "waiting".into() },
            GoalEntry { id: 52, title: "fixes ui/ux black screen on boot".into(), project: Some("Engineering".into()), status: "working".into() },
            GoalEntry { id: 10, title: "old performance audit".into(), project: Some("Relie".into()), status: "done".into() },
        ]
    }

    fn sessions() -> Vec<SessionEntry> {
        vec![SessionEntry { id: "sess-1".into(), title: "check hardware impact of relie".into(), project: None }]
    }

    #[test]
    fn fuzzy_scoring() {
        assert!(fuzzy_score("perf", "relie performance").is_some());
        assert!(fuzzy_score("rlprf", "relie performance").is_some());
        assert!(fuzzy_score("xyz", "relie performance").is_none());
        assert!(fuzzy_score("perf", "performance").unwrap() > fuzzy_score("perf", "superformance").unwrap(), "prefix beats middle");
        assert!(fuzzy_score("perf", "a performance").unwrap() > fuzzy_score("prf", "a performance").unwrap(), "substring beats subsequence");
    }

    #[test]
    fn search_goals_and_sessions() {
        let hits = search("perf", &goals(), &sessions());
        assert_eq!(hits.iter().map(|h| h.target.clone()).collect::<Vec<_>>(), [HitTarget::Goal(53), HitTarget::Goal(10)], "open goals first");
        let hits = search("hardware relie", &goals(), &sessions());
        assert_eq!(hits[0].target, HitTarget::Session("sess-1".into()));
        assert_eq!(search("p:Relie perf", &goals(), &sessions()).len(), 1, "p: filters by project");
        assert!(search("p:Relie", &goals(), &sessions()).is_empty(), "needs free text");
        assert!(search("@relie /brief x", &goals(), &sessions()).is_empty());
        assert_eq!(search("blk scrn", &goals(), &sessions())[0].target, HitTarget::Goal(52));
    }

    fn opened() -> OmnibarModel {
        let mut m = OmnibarModel::default();
        m.apply(C::SetDefaultProject(Some("Engineering".into())));
        m.apply(C::Open { prefill: None });
        let s = src();
        m.apply(C::SetSources { links: s.links, services: s.services, files: s.files, commands: s.commands, skills: s.skills });
        m.apply(C::SetProjects(s.projects));
        m
    }

    #[test]
    fn open_prefill_and_default_tag() {
        let mut m = OmnibarModel::default();
        m.apply(C::SetDefaultProject(Some("Engineering".into())));
        assert_eq!(m.apply(C::Open { prefill: Some("look at @relie".into()) }), [E::RefreshSources]);
        assert_eq!(m.query(), "p:Engineering look at @relie ");
        assert_eq!(m.detected_project(), Some("Engineering"));
        m.apply(C::Close);
        m.apply(C::Open { prefill: Some("p:Relie review".into()) });
        assert_eq!(m.query(), "p:Relie review ", "prefill keeps its own tag");
        // Open while open appends; a tag in the new text replaces the box's tag.
        m.apply(C::Open { prefill: Some("p:Lumigna and this".into()) });
        assert_eq!(m.query(), "p:Lumigna review and this ");
        m.apply(C::AddText("more".into()));
        assert_eq!(m.query(), "p:Lumigna review and this more ");
        m.apply(C::SetDefaultProject(Some("has space".into())));
        m.apply(C::Close);
        m.apply(C::Open { prefill: None });
        assert_eq!(m.query(), "", "invalid project names get no tag");
    }

    #[test]
    fn typing_picks_and_dismiss() {
        let mut m = opened();
        m.set_query("p:Engineering do @");
        assert_eq!(m.suggestions().items.len(), 4);
        let now = NOW;
        m.key(OmnibarKey::Down, now);
        m.key(OmnibarKey::Down, now);
        assert_eq!(m.pick(), 2);
        m.key(OmnibarKey::Up, now);
        assert_eq!(m.key(OmnibarKey::Tab, now), []);
        assert_eq!(m.query(), "p:Engineering do @flowmap ");
        m.insert("/");
        m.backspace();
        m.insert("@j");
        assert_eq!(m.suggestions().items.len(), 1);
        m.key(OmnibarKey::Escape, now);
        assert!(m.suggestions().items.is_empty(), "Escape hides completions");
        assert!(m.is_open());
        m.insert("i");
        assert_eq!(m.suggestions().items.len(), 1, "typing brings them back");
    }

    #[test]
    fn lazy_link_files_requested_once() {
        let mut m = opened();
        assert_eq!(m.set_query("@relie/ma"), [E::NeedLinkFiles { link: "relie".into() }]);
        assert_eq!(m.insert("i"), [], "asked once");
        m.apply(C::SetLinkFiles { link: "relie".into(), files: vec!["src/main.rs".into()] });
        assert_eq!(m.suggestions().items[0].insert, "@relie/src/main.rs");
        m.key(OmnibarKey::Enter, NOW);
        assert_eq!(m.query(), "@relie/src/main.rs ");
    }

    #[test]
    fn submit_prompt_and_result() {
        let mut m = opened();
        m.set_model("opus".into());
        m.set_query("p:Engineering speed up boot");
        let ev = m.key(OmnibarKey::Enter, NOW);
        assert_eq!(ev, [E::Submit { text: "p:Engineering speed up boot".into(), engine: Engine::Claude, model: "opus".into() }]);
        assert!(m.sending());
        assert_eq!(m.submit(NOW), [], "no double send");
        m.apply(C::SubmitResult(Err("server down".into())));
        assert_eq!(m.error(), Some("server down"));
        assert_eq!(m.query(), "p:Engineering speed up boot", "text kept on failure");
        m.submit(NOW);
        m.apply(C::SubmitResult(Ok(())));
        assert_eq!(m.query(), "");
        assert!(m.error().is_none());
        m.key(OmnibarKey::NewLine, NOW);
        assert_eq!(m.query(), "\n");
        assert_eq!(m.key(OmnibarKey::Enter, NOW), [], "blank text never submits");
    }

    #[test]
    fn submit_reminder() {
        let mut m = opened();
        m.set_query("/remind tomorrow 9am call the bank");
        // The /remind completion shows only while the first word is being typed.
        assert!(m.suggestions().items.is_empty());
        let ev = m.key(OmnibarKey::Enter, NOW);
        assert_eq!(ev, [E::Remind(Reminder { title: "call the bank".into(), due: "2026-11-25".into(), due_time: Some("09:00".into()) })]);
        m.apply(C::SubmitResult(Ok(())));
        assert_eq!(m.note(), Some("Reminder set: \"call the bank\" · 2026-11-25 09:00"));
        m.set_query("/remind tomorrow");
        assert_eq!(m.submit(NOW), []);
        assert!(m.error().unwrap().contains("remind you about"));
        assert!(!m.sending());
    }

    #[test]
    fn engine_and_models() {
        let mut m = opened();
        m.apply(C::SetModels { claude: vec![ModelOption::new("opus", "Opus")], agy: vec![ModelOption::new("gemini", "Gemini")] });
        assert_eq!(m.model_list().len(), 2);
        assert_eq!(m.active_model_label(), "Default (CLI)");
        assert_eq!(m.apply(C::SetModel("opus".into())), [E::ModelChanged("opus".into())]);
        assert_eq!(m.active_model_label(), "Opus");
        assert_eq!(m.toggle_engine(), [E::EngineChanged(Engine::Agy), E::ModelChanged(String::new())]);
        assert_eq!(m.model_list()[1].label, "Gemini");
        m.set_model("custom-x".into());
        assert_eq!(m.active_model_label(), "custom-x");
        assert_eq!(m.set_engine(Engine::Agy), []);
        assert_eq!(Engine::parse("AGY"), Engine::Agy);
        assert_eq!(Engine::parse("x").as_str(), "claude");
    }

    #[test]
    fn project_picker_and_remove() {
        let mut m = opened();
        m.set_query("p:Engineering fix it");
        m.pick_project("Relie");
        assert_eq!(m.query(), "p:Relie fix it");
        m.remove_project();
        assert_eq!(m.query(), "fix it");
        m.pick_project("Relie");
        assert_eq!(m.query(), "p:Relie fix it");
    }

    #[test]
    fn hits_navigation_and_open() {
        let mut m = opened();
        m.apply(C::SetGoals(goals()));
        m.apply(C::SetSessions(sessions()));
        m.set_query("perf");
        assert_eq!(m.search_hits().len(), 2);
        assert_eq!(m.hit_pick(), None);
        m.key(OmnibarKey::Down, NOW);
        m.key(OmnibarKey::Down, NOW);
        assert_eq!(m.hit_pick(), Some(1));
        m.key(OmnibarKey::Up, NOW);
        assert_eq!(m.key(OmnibarKey::Enter, NOW), [E::OpenGoal(53)]);
        m.set_query("hardware");
        assert_eq!(m.open_hit(0), [E::FocusSession("sess-1".into())]);
        m.key(OmnibarKey::Down, NOW);
        assert_eq!(m.key(OmnibarKey::Escape, NOW), [], "Escape leaves the hit list first");
        assert!(m.is_open());
        assert_eq!(m.key(OmnibarKey::Escape, NOW), [E::Closed]);
        assert!(!m.is_open());
        m.apply(C::Open { prefill: None });
        m.set_query("/brief perf");
        assert!(m.search_hits().is_empty(), "commands don't search");
    }
}
