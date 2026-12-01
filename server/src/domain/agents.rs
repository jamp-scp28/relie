//! Agent rules: @mentions → services, the tool allowlist, the briefing prompt, and the CLIs' stream-json events.
use serde_json::Value;
use std::path::Path;

// Shell commands agents get; claude denies every other command in -p mode.
// File tools are deliberately NOT listed: a bare "Read"/"Edit" rule would allow every path on disk. Instead
// --permission-mode acceptEdits lets claude read and edit only inside its working folders (the workspace plus
// any --add-dir links), and it can't touch anything else.
// Claude on Windows may use either its Bash or PowerShell tool, so both spellings are allowed.
/// `mcp`: MCP servers this session may call (from `claude mcp list`); each gets a server-wide allow rule
/// ("mcp__<server>"), claude rejects a global "mcp__*" wildcard. `tools`: plugin tool commands this session may run.
/// `read`: folders outside the workspace the agent may read (built-in plugins' skills).
pub fn claude_tools(mcp: &[String], tools: &[String], read: &[String]) -> Vec<String> {
    // Web search and claude's own file/skill tools. No WebFetch: it can pull arbitrary URLs (exfiltration channel).
    // Claude in Chrome is only allowed when granted (it's in `mcp`).
    let mut t: Vec<String> = [
        "WebSearch",
        "Glob",
        "Grep",
        "TodoWrite",
        "Skill",
        "ToolSearch",
    ]
    .map(String::from)
    .to_vec();
    // your Claude skills live outside the workspace: readable, not editable
    t.push("Read(~/.claude/skills/**)".into());
    t.push("Read(~/.claude/plugins/**)".into());
    for dir in read {
        // claude's absolute-path rules: C:/x → //c/x
        let posix = match dir.split_once(":/") {
            Some((drive, rest)) => format!("//{}/{rest}", drive.to_ascii_lowercase()),
            None => dir.clone(),
        };
        t.push(format!("Read({}/**)", posix.trim_end_matches('/')));
    }
    for m in mcp {
        let entry = format!("mcp__{m}");
        if !t.contains(&entry) {
            t.push(entry);
        }
    }
    let mut commands: Vec<String> = Vec::new();
    for c in tools {
        commands.push(c.clone());
        if let Some(script) = c.strip_prefix("python ") {
            commands.push(format!("python -I {script}")); // isolated mode, same script
        }
    }
    // No arbitrary-path file commands (cp/mv/cat/grep/ls/Get-Content/Copy-Item…): a "Bash(cat:*)" rule takes any
    // path on disk, which would bypass the working-folder scoping above. Agents read, search and move files with
    // the path-scoped built-in tools (Read/Glob/Grep/Edit/Write) instead.
    commands.extend(
        [
            "mkdir", "pwd",
            // reports: compiling .typ to PDF
            "typst compile", "typst query",
        ]
        .map(String::from),
    );
    for c in commands {
        t.push(format!("Bash({c}:*)"));
        t.push(format!("PowerShell({c}:*)"));
    }
    t
}

/// The briefing an agent gets on its first turn. `plugins`: the skills and tools list (app::plugins::briefing).
/// `session` names the agent's own scratch folder (scratch/<session>/, deleted a week after it goes idle).
pub fn prompt_for(ws: &Path, session: &str, plugins: &str, user: &str) -> String {
    let d = |p: &str| ws.join(p).display().to_string();
    let scratch = format!("scratch/{session}");
    format!(
        // ponytail: `\n\` continuations so the indentation doesn't ship as spaces in every briefing
        "You are the Relie Autonomous Engine.\n\
         Workspace: \"{}\" (your working folder; run tools from here).\n\
         {plugins}\
         Downloads: \"{}\".\n\
         Scratch folder: \"{scratch}\" (yours for this session: logs, test output, dumps, one-off scripts. Relie deletes \
         it 7 days after the session goes idle, so nothing worth keeping belongs there).\n\
         Worktrees & Repos (FORBIDDEN inside Workspace): NEVER create git worktrees, clone repositories, or install \
         node_modules/build outputs inside the Relie workspace folder (including scratch/, library/, or the workspace root). \
         Always create git worktrees outside the workspace (e.g. in a sibling `.relie-worktrees/` folder next to the target \
         repo) so Relie's workspace scanners and indexers never traverse them. New repos and worktrees never go in \
         Documents, Desktop or OneDrive folders (protected/synced on work machines): use a folder like %USERPROFILE%\\source.\n\
         Shell & machine hygiene (CRITICAL, this machine may run an EDR such as SentinelOne or Defender that blames Relie for \
         what you run): never install, upgrade or uninstall software yourself (winget, choco, scoop, msiexec, installers, \
         npm/pnpm -g, pip --user, cargo install, Install-Module); if a tool is missing, stop and tell the user exactly what to \
         install and from where, so they install it from their company portal or the vendor. Never change system, security, \
         firewall, Defender or execution-policy settings, never create scheduled tasks, services or startup entries, never \
         pipe a download into a shell (irm|iex, curl|sh), and never use -EncodedCommand, -WindowStyle Hidden or \
         -ExecutionPolicy Bypass. Relie holds all of these for the user's approval anyway. Prefer running a program directly \
         (`git status`, `cargo test -q`, `node x.js`) over wrapping it in a multi-line PowerShell script; keep one command per \
         call, don't rewrite $env:Path, and use your built-in Read/Edit/Glob/Grep tools for files instead of shell commands. \
         Write temporary scripts to your scratch folder, never to %TEMP% or AppData.\n\
         Library: \"{}\". Every file worth keeping (reports, research, specs, summaries) goes in a library/ folder, never \
         in the workspace root. Each top-level library folder keeps its own wiki (the project-wiki skill): README.md = \
         brief + index of every file, log.md = history, wiki/ = pages you write. A library folder is not a project: \
         projects are tags that group folders, repos and sessions. When a task is about a folder, read its README.md \
         first and follow its index. If you file, move or trash a document in a folder as part of your task, add or fix \
         its Index line and a log.md entry while you're at it. Don't re-ingest or reindex a folder unless the user asks \
         (the Library's Index button does that).\n\
         Learning: library/Learn/<Subject>/ holds study material (sources/) and the spaced-repetition cards made from it \
         (cards/<source name>.md); to make, add or fix study material or cards, follow the study-cards skill exactly.\n\
         Tools & Access: all open capabilities in the Tool Catalog above are approved and available via `search` + `execute` (or directly in your shell for plugin scripts)—never ask the user to @mention an open capability. Calling `search` (on a locked skill) or `execute` (on a `[locked]` plugin) triggers a one-tap approval prompt in Relie automatically, so invoke it instead of asking for access in your reply; if denied, don't retry it. All project folders and linked repositories granted in this prompt (and via --add-dir) are already approved for you to read and edit directly. Never send the user to Claude Code permission settings.\n\
         Images: `[image: downloads/attachments/…]` in a message is a picture the user pasted (a screenshot, a mockup…); \
         open it with Read to see it before acting on it.\n\
         Questions mid-task: when you hit ambiguity or a decision gate while working, call AskUserQuestion with 2-3 \
         concise, concrete options (A, B, C) so the user can pick with a single tap in Relie.\n\
         Autonomous Turns & Background Execution (CRITICAL): in Relie, your execution lasts ONLY while this current turn is \
         actively calling tools. When you stop calling tools and output your final response, your ACP process shuts down and the \
         session becomes idle—there are NO asynchronous wakeups or background callbacks. Therefore, NEVER end your turn saying \
         'I will run X and notify you when finished', 'Te avisaré en cuanto finalice', 'voy a correr X...', or that a process is running in the background. \
         You MUST run all commands, tests, builds, and migrations synchronously to completion within this turn. If a command runs \
         longer than a few seconds or is moved to a background task by your CLI (e.g. by run_command after 10s), DO NOT end the turn; \
         keep the turn alive by checking manage_task status until it completes, inspect the exit code/output, and only write your \
         final response when the job is completely finished.\n\
         Output Discipline & Context Hygiene: keep the conversational context lean to avoid token runaway and rate limits. \
         Never run `cat` or print entire source files to stdout; use targeted tools (Read with line ranges, Grep, Glob). \
         Run test suites and builds quietly where possible (e.g. `cargo test -q`, `npm test --silent`). \
         If a command generates large output (e.g. build logs, full test runs, schema dumps), redirect stdout to a log file \
         in your scratch folder (e.g. `cmd > {scratch}/run.log 2>&1`), then Grep or Read (with an offset) the errors/summary into context. Only bring the relevant \
         error lines and status code into the conversation.\n\
         \n\
         User instruction:\n\
         {user}",
        ws.display(), d("downloads"), d("library"),
    )
}

/// Sent with every turn (not just the first): how to end it with continuation steps. These are what to do *after*
/// this turn, unlike AskUserQuestion, which is for blocking questions *during* it.
pub const NEXT_STEPS_RULE: &str = "

When you end this turn, you may close your reply with an optional <next-steps> block (0-2 steps):
- Only 0-2 high-impact moves, strictly relevant to what you just worked on (up to 4 only for genuinely distinct high-value tasks or critical findings). No generic side-quests, trivial chores, duplicates or speculative fluff.
- If nothing high-value is left (or for a pure question with no project work), omit the <next-steps> block or return:
<next-steps>
- [Done] nothing high-value left
</next-steps>
- Always include critical/high/medium bugs, regressions, unhandled exceptions or architectural hazards you uncovered, so they aren't lost.
- Prefix each with a category: [Immediate] blocker, critical/high finding or prerequisite; [Next] main continuation or medium finding; [Verify] test or validation check; [Optional] skippable polish or cleanup.
- At most one commit/push step, and none when one is already pending on the board.
- One per line, each a self-contained instruction for an autonomous agent:
<next-steps>
- [Immediate] Fix the restore crash when the backup folder is missing
- [Next] Implement session restore handler in engine
- [Optional] Add log telemetry for failed restores
</next-steps>
Relie shows them as \"Next up\"; an approved one starts a new agent with your reply and the brief. Follow-ups you'd offer in prose (\"Want me to commit?\") go in the block instead. Questions you need answered to finish go to AskUserQuestion while working, not here.\nOptional: end with `<spoken>1-2 plain sentences of what you did</spoken>` (under 240 chars, no markdown) for voice readout.";

/// A reply's `<next-steps>` block (what the agent could do next on its own, for the user to approve as Decisions):
/// (reply without the block, the steps). The last block counts; at most 10 steps of 2000 chars (a step is a self-contained prompt for the agent that runs it, so it is kept whole).
pub fn split_next_steps(reply: &str) -> (String, Vec<String>) {
    let (Some(start), Some(end)) = (reply.rfind("<next-steps>"), reply.rfind("</next-steps>")) else {
        return (reply.to_string(), Vec::new());
    };
    if end < start {
        return (reply.to_string(), Vec::new());
    }
    let steps = reply[start + "<next-steps>".len()..end]
        .lines()
        .map(|l| l.trim().trim_start_matches(['-', '*', '•']).trim())
        .map(|l| l.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches(['.', ')']).trim())
        .map(|l| {
            let t = l.trim();
            if let Some(rest) = t.strip_prefix("[ ]").or_else(|| t.strip_prefix("[x]")).or_else(|| t.strip_prefix("[X]")) {
                rest.trim()
            } else {
                t
            }
        })
        .filter(|l| !l.is_empty())
        .take(10)
        .map(|l| l.chars().take(2000).collect())
        .collect();
    let clean = format!("{}{}", &reply[..start], &reply[end + "</next-steps>".len()..]);
    (clean.trim().to_string(), steps)
}

/// A reply's `<parked>` block: ideas off the current goal (reply without it, the ideas). At most 5 of 300 chars.
pub fn split_parked(reply: &str) -> (String, Vec<String>) {
    let (Some(start), Some(end)) = (reply.rfind("<parked>"), reply.rfind("</parked>")) else {
        return (reply.to_string(), Vec::new());
    };
    if end < start {
        return (reply.to_string(), Vec::new());
    }
    let ideas = reply[start + "<parked>".len()..end]
        .lines()
        .map(|l| l.trim().trim_start_matches(['-', '*', '•']).trim())
        .filter(|l| !l.is_empty())
        .take(10)
        .map(|l| l.chars().take(500).collect())
        .collect();
    let clean = format!("{}{}", &reply[..start], &reply[end + "</parked>".len()..]);
    (clean.trim().to_string(), ideas)
}

/// The agent's word on its goal, from `<goal-status>`: the only statuses it may declare (Rust sets the rest).
#[derive(Debug, Clone, PartialEq)]
pub enum GoalStatus {
    /// DONE WHEN is met (still only a proposal: the user taps [Done]).
    Done(String),
    Blocked(String),
    /// A bug after done: the same goal comes back.
    Reopen(String),
}

/// The inside of a reply's last `<tag>...</tag>` block, and the reply without it.
fn split_tag(reply: &str, tag: &str) -> (String, Option<String>) {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let (Some(start), Some(end)) = (reply.rfind(&open), reply.rfind(&close)) else {
        return (reply.to_string(), None);
    };
    if end < start {
        return (reply.to_string(), None);
    }
    let inner = reply[start + open.len()..end].trim().to_string();
    let clean = format!("{}{}", &reply[..start], &reply[end + close.len()..]);
    (clean.trim().to_string(), Some(inner))
}

/// `<goal-status>done: evidence</goal-status>`, `blocked: reason` or `reopen: reason` (reply without it, the status).
pub fn split_goal_status(reply: &str) -> (String, Option<GoalStatus>) {
    let (clean, inner) = split_tag(reply, "goal-status");
    let Some(inner) = inner else { return (clean, None) };
    let (word, rest) = match inner.split_once(':') {
        Some((w, r)) => (w.trim().to_ascii_lowercase(), r.trim().chars().take(300).collect::<String>()),
        None => (inner.trim().to_ascii_lowercase(), String::new()),
    };
    let status = match word.as_str() {
        "done" => Some(GoalStatus::Done(rest)),
        "blocked" => Some(GoalStatus::Blocked(rest)),
        "reopen" | "reopened" => Some(GoalStatus::Reopen(rest)),
        _ => None,
    };
    (clean, status)
}

/// `<lesson>...</lesson>`: what a reopened goal taught (one line, saved as a `lesson` event later briefs show).
pub fn split_lesson(reply: &str) -> (String, Option<String>) {
    let (clean, inner) = split_tag(reply, "lesson");
    (clean, inner.map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect()).filter(|l: &String| !l.is_empty()))
}

/// `<spoken>...</spoken>`: optional short spoken summary for voice narration (stripped from reply, capped at 240 chars).
pub fn split_spoken(reply: &str) -> (String, Option<String>) {
    let (clean, inner) = split_tag(reply, "spoken");
    (clean, inner.map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect()).filter(|s: &String| !s.is_empty()))
}

/// `[Done] <evidence>` among the steps: the agent says the goal's done-when is met.
pub fn done_step(steps: &[String]) -> Option<String> {
    steps.iter().find_map(|s| {
        let t = s.trim();
        let rest = t.strip_prefix("[Done]").or_else(|| t.strip_prefix("[done]")).or_else(|| t.strip_prefix("[DONE]"))?;
        Some(rest.trim().trim_start_matches([':', '-']).trim().to_string())
    })
}

/// A goal set from the prompt: a line `goal: <title>`, optionally followed by `done when: ...` and
/// `out of scope: ...` lines (any order, or on the goal's own line). The line may start with a bullet, bold markers
/// or `p:<project>` / `@link` tokens (`p:relie goal: X`, `- **Goal:** X`). (title, done_when, non_goals).
pub fn goal_spec(prompt: &str) -> Option<(String, String, String)> {
    const KEYS: [(&str, u8); 4] = [("goal:", 0), ("done when:", 1), ("out of scope:", 2), ("non-goals:", 2)];
    let mut fields: [Option<String>; 3] = [None, None, None];
    for line in prompt.lines() {
        // Drop bullets/quotes/headings, bold, then any leading p:project / @mention tokens.
        let mut t = line.trim().trim_start_matches(['-', '*', '>', '#', ' ']).replace("**", "");
        loop {
            let tl = t.trim_start();
            let first = tl.split_whitespace().next().unwrap_or("");
            let is_tag = (first.len() > 2 && first.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("p:"))) || (first.len() > 1 && first.starts_with('@'));
            if !is_tag {
                t = tl.to_string();
                break;
            }
            t = tl[first.len()..].to_string();
        }
        // ASCII-only lowercasing keeps byte offsets equal to `t`'s (accented titles stay intact).
        let lower = t.to_ascii_lowercase();
        // Split the line at every key it contains, wherever it starts (`goal: X done when: Y` sets both, and so does
        // `we need to keep improving this, goal: X`); text before the first key isn't part of any field.
        let mut marks: Vec<(usize, usize, u8)> = Vec::new();
        for (k, s) in KEYS {
            let mut from = 0;
            while let Some(i) = lower[from..].find(k) {
                let at = from + i;
                if at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace() || matches!(lower.as_bytes()[at - 1], b'.' | b',' | b';' | b'(') {
                    marks.push((at, at + k.len(), s));
                }
                from = at + k.len();
            }
        }
        if marks.is_empty() {
            continue;
        }
        marks.sort();
        for (i, &(_, end, s)) in marks.iter().enumerate() {
            let stop = marks.get(i + 1).map_or(t.len(), |m| m.0);
            let v = t[end..stop].trim().trim_end_matches([',', ';']).trim().to_string();
            if !v.is_empty() || fields[s as usize].is_none() {
                fields[s as usize] = Some(v);
            }
        }
    }
    let [title, done, non] = fields;
    title.filter(|t| !t.is_empty()).map(|t| (t.chars().take(200).collect(), done.unwrap_or_default(), non.unwrap_or_default()))
}

/// Replaces NEXT_STEPS_RULE when the session works toward a goal. `depth` = approved steps in this chain so far.
#[cfg(test)]
pub fn goal_rule(title: &str, done_when: &str, non_goals: &str, depth: i64, max_depth: i64, room: i64) -> String {
    goal_rule_with_cap(title, done_when, non_goals, depth, max_depth, room, 2)
}

/// Like [`goal_rule`], but allows specifying the max `<next-steps>` count shown in the prompt (e.g. `8` for `/batch-plan`).
pub fn goal_rule_with_cap(title: &str, done_when: &str, non_goals: &str, depth: i64, max_depth: i64, room: i64, step_cap: i64) -> String {
    let done_when = if done_when.trim().is_empty() { "(not written yet: judge from the goal title; say what you assumed)" } else { done_when };
    let non_goals = if non_goals.trim().is_empty() { "anything the goal doesn't need" } else { non_goals };
    let mut out = format!(
        "\n\nGOAL (the scope of this work; Relie enforces it): {title}\nDONE WHEN: {done_when}\nOUT OF SCOPE: {non_goals}\n\
         Chain: step {} of at most {max_depth} before the user reviews the goal.",
        depth + 1
    );
    if depth + 1 >= max_depth || room <= 0 {
        out += "\nThis chain is at its limit: do NOT propose next steps. Finish what you're doing, then end with \
                <next-steps>\n- [Done] <evidence>\n</next-steps> if DONE WHEN is met, or nothing at all (Relie asks the user to \
                continue, close or re-scope the goal).";
    } else {
        out += &format!(
            "\nWhen you end this turn, close your reply with a <next-steps> block of at most {} step(s) that move THIS goal \
             toward DONE WHEN, one per line, prefixed [Immediate] / [Next] / [Verify], each a self-contained instruction for an \
             autonomous agent. Critical/high bugs you found that block the goal count; polish, refactors and new features \
             don't. No commit / push / stage steps: Relie raises the goal's commit and push gates itself.\nIf DONE WHEN is met, the block holds exactly one line: `- [Done] <evidence: tests run, files, commit>`.",
            room.min(step_cap.max(1))
        );
    }
    out += "\nIdeas outside this goal (nice-to-haves, other features, cleanups) go in a <parked> block, one per line; the user \
            reviews them later and they never become steps:\n<parked>\n- Add telemetry for failed restores\n</parked>\n\
            Status: only if it applies, add one line `<goal-status>blocked: <reason></goal-status>` (you can't go on without \
            the user or something outside your reach) or `<goal-status>reopen: <reason></goal-status>` (a bug in work this goal \
            already finished). Relie sets every other status itself.\n\
            Questions you need answered to finish go to AskUserQuestion while working, not here.\n\
            Optional: end with `<spoken>1-2 plain sentences of what you did</spoken>` (under 240 chars, no markdown) for voice readout.";
    out
}

/// Normalizes a step or task string for duplicate comparison:
/// strips leading markdown bullets, numbering, checkboxes, category tags like [Immediate]/[Next], trailing punctuation, and normalizes case/whitespace.
pub fn normalize_step(s: &str) -> String {
    let mut t = s.trim();
    // Strip markdown bullet points and leading numbers
    t = t.trim_start_matches(['-', '*', '•', ' ']);
    t = t.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches(['.', ')', ' ']);
    if let Some(rest) = t.strip_prefix("[ ]").or_else(|| t.strip_prefix("[x]")).or_else(|| t.strip_prefix("[X]")) {
        t = rest.trim();
    }
    // Strip leading category tags in brackets: e.g. [Immediate], [Next], [Verify], [Optional], [Follow-up], etc.
    if t.starts_with('[') {
        if let Some(close_idx) = t.find(']') {
            let cat = t[1..close_idx].trim().to_ascii_lowercase();
            if matches!(
                cat.as_str(),
                "immediate"
                    | "next"
                    | "verify"
                    | "optional"
                    | "follow-up"
                    | "followup"
                    | "chore"
                    | "task"
                    | "priority"
                    | "high"
                    | "low"
                    | "medium"
                    | "critical"
                    | "finding"
                    | "findings"
                    | "fix"
                    | "bug"
                    | "test"
                    | "doc"
            ) {
                t = t[close_idx + 1..].trim().trim_start_matches([':', '-', ' ']);
            }
        }
    }
    let t = t.trim().trim_end_matches(['.', '!', ';']);
    t.to_ascii_lowercase()
}

/// Checks if `candidate` is a duplicate of any item in `existing`.
pub fn is_duplicate_step(candidate: &str, existing: &[String]) -> bool {
    let norm_candidate = normalize_step(candidate);
    if norm_candidate.is_empty() {
        return true;
    }
    existing.iter().any(|ex| {
        let norm_ex = normalize_step(ex);
        if norm_ex == norm_candidate {
            return true;
        }
        // Substring check for longer phrases (>= 15 chars) to catch rewordings
        if norm_candidate.len() >= 15 && norm_ex.len() >= 15 {
            if norm_candidate.contains(&norm_ex) || norm_ex.contains(&norm_candidate) {
                return true;
            }
        }
        same_words(&norm_candidate, &norm_ex)
    })
}

/// Rewordings of one step ("Add a hover x to Unsorted rows in CockpitRadarView" / "In CockpitRadarView add a hover x on
/// each Unsorted row"): at least 4 meaningful words each, and 60%+ of them shared.
fn same_words(a: &str, b: &str) -> bool {
    const STOP: &[&str] = &["the", "and", "for", "with", "that", "this", "into", "from", "each", "its", "via", "then"];
    let words = |s: &str| -> std::collections::HashSet<String> {
        s.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':' | '(' | ')' | '"' | '`'))
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
            .filter(|w| w.chars().count() >= 3 && !STOP.contains(&w.as_str()))
            .collect()
    };
    let (wa, wb) = (words(a), words(b));
    if wa.len() < 4 || wb.len() < 4 {
        return false;
    }
    let shared = wa.intersection(&wb).count() as f64;
    shared * 2.0 / (wa.len() + wb.len()) as f64 >= 0.6
}

/// True when a step is tagged with a wave prefix (`[Wave 1]`, `[W2]`, ...), e.g. from `/batch-plan`.
pub fn is_wave_step(step: &str) -> bool {
    let t = step.trim_start();
    if let (Some(rest), Some(end)) = (t.strip_prefix('['), t.find(']')) {
        let tag = rest[..end.saturating_sub(1)].trim().to_ascii_lowercase();
        let num = tag.strip_prefix("wave").map(str::trim).or_else(|| tag.strip_prefix('w'));
        return num.is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    }
    false
}

/// A commit / push / stage chore ("[Immediate] In relie, commit the goal #4 files...", "Push main"). Goal sessions get
/// commit and push gates from Relie, so these steps only repeat them.
pub fn is_vcs_step(step: &str) -> bool {
    let n = normalize_step(step);
    let mut t = n.as_str();
    // "in relie, commit ..." / "in relie: push ..."
    if let Some(rest) = t.strip_prefix("in ") {
        if let Some(i) = rest.find([',', ':']).filter(|&i| i < 40) {
            t = rest[i + 1..].trim_start();
        }
    }
    let t = t.strip_prefix("git ").unwrap_or(t);
    ["commit", "push", "stage", "amend", "squash"]
        .iter()
        .any(|v| t.strip_prefix(v).is_some_and(|rest| rest.chars().next().is_none_or(|c| !c.is_alphanumeric())))
}

/// The @name for an MCP server: "claude_ai_Google_Calendar" → "google-calendar", "jira" → "jira".
pub fn service_alias(server: &str) -> String {
    server.trim_start_matches("claude_ai_").replace('_', "-").to_ascii_lowercase()
}

/// MCP servers a set of @mentions asks for. "@calendar" also matches "google-calendar" (any dash-separated part).
pub fn services_mentioned(names: &[String], available: &[String]) -> Vec<String> {
    available
        .iter()
        .filter(|server| {
            let alias = service_alias(server);
            names.iter().any(|n| {
                alias == *n
                    || alias.split('-').any(|part| part == n)
                    // Atlassian's Rovo server serves Jira and Confluence: @jira / @rovo / @confluence load it too.
                    || (matches!(n.as_str(), "jira" | "rovo" | "confluence") && alias.contains("atlassian"))
            })
        })
        .cloned()
        .collect()
}

/// "@name" mentions in a prompt (lowercase letters, digits, dashes), in order, no repeats.
pub fn mentions(prompt: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, _) in prompt.match_indices('@') {
        // "ana@mail.com" is an email, not a mention.
        if prompt[..i].chars().last().is_some_and(|c| c.is_alphanumeric()) {
            continue;
        }
        let name: String = prompt[i + 1..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let name = name.trim_end_matches('-').to_ascii_lowercase();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Whether a prompt clearly asks for a real browser (so Claude in Chrome is worth its ~6k-token system-prompt block).
/// Deliberately narrow: bare URLs don't count (PDF links, docs), since WebSearch/tools cover those.
pub fn browser_intent(prompt: &str) -> bool {
    const CUES: [&str; 14] = [
        "navegador",
        "browser",
        "chrome",
        "página web",
        "pagina web",
        "sitio web",
        "website",
        "web page",
        "webpage",
        "captura de pantalla",
        "screenshot",
        "localhost",
        "127.0.0.1",
        "devtools",
    ];
    let p = prompt.to_lowercase();
    CUES.iter().any(|c| p.contains(c))
}

/// Extracts a project tag from prompt: "p:ProjectName", "P:ProjectName", or "project:ProjectName".
/// Returns (Option<project>, cleaned_prompt).
/// Only the first whole-word tag is taken out; the rest of the prompt (newlines, code) stays as typed.
pub fn extract_project(prompt: &str) -> (Option<String>, String) {
    let mut at = 0;
    for word in prompt.split_whitespace() {
        let start = at + prompt[at..].find(word).unwrap_or(0);
        at = start + word.len();
        let lower = word.to_ascii_lowercase();
        let Some(tag) = lower.strip_prefix("project:").or_else(|| lower.strip_prefix("p:")).map(|t| &word[word.len() - t.len()..]) else { continue };
        if !tag.is_empty() && tag.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
            let rest = format!("{}{}", &prompt[..start], prompt[at..].trim_start());
            let rest = rest.trim().to_string();
            return (Some(tag.to_string()), if rest.is_empty() { prompt.to_string() } else { rest });
        }
    }
    (None, prompt.to_string())
}


/// MCP server names as tool prefixes, from `claude mcp list` lines like
/// "claude.ai Google Calendar: https://... - ✔ Connected" → "claude_ai_Google_Calendar".
/// Each server's health too: `None` when "✔ Connected", else the status claude printed
/// ("Needs authentication", "Failed to connect — …"). A server that isn't connected has no tools to offer.
pub fn parse_mcp_health(out: &str) -> Vec<(String, Option<String>)> {
    out.lines()
        .filter_map(|l| {
            let (name, rest) = l.split_once(": ")?;
            // the first " - " ends the command/URL; error details after it may contain more dashes
            let (_, status) = rest.split_once(" - ")?;
            let name: String = name.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
            let status = status.trim();
            let ok = status.contains("Connected") && !status.contains("Failed");
            Some((name, (!ok).then(|| status.trim_start_matches(['!', '✘', '✗', ' ']).to_string())))
        })
        .collect()
}

pub fn short(v: &Value) -> String {
    v.to_string().chars().take(160).collect()
}

/// One checklist item parsed from the `## Next` section of `workspace/next/<Project>.md`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NextStep {
    pub index: usize,
    pub text: String,
    pub done: bool,
}

/// Structured Living Context parsed from `workspace/next/<Project>.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectContext {
    pub last_done: String,
    pub next: Vec<NextStep>,
    pub notes: String,
    pub raw: String,
}

/// Parses `workspace/next/<Project>.md` into `last_done`, `next` checklist items, and `notes`.
pub fn parse_handoff(md: &str) -> ProjectContext {
    let mut section = "";
    let mut last_done_lines: Vec<String> = Vec::new();
    let mut next: Vec<NextStep> = Vec::new();
    let mut notes_lines: Vec<String> = Vec::new();

    for line in md.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("## ") {
            let lower = heading.trim().to_ascii_lowercase();
            if lower.starts_with("last done") {
                section = "last_done";
            } else if lower.starts_with("next") {
                section = "next";
            } else if lower.starts_with("notes") || lower.starts_with("rules") {
                section = "notes";
            } else {
                section = "other";
            }
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        match section {
            "last_done" => {
                let clean = trimmed.strip_prefix("- ").unwrap_or(trimmed).trim();
                if !clean.is_empty() {
                    last_done_lines.push(clean.to_string());
                }
            }
            "next" => {
                let (done, text) = if let Some(rest) = trimmed.strip_prefix("- [x]").or_else(|| trimmed.strip_prefix("- [X]")) {
                    (true, rest.trim())
                } else if let Some(rest) = trimmed.strip_prefix("- [ ]") {
                    (false, rest.trim())
                } else if let Some(rest) = trimmed.strip_prefix("- ") {
                    (false, rest.trim())
                } else {
                    continue;
                };
                if !text.is_empty() {
                    let index = next.len();
                    next.push(NextStep { index, text: text.to_string(), done });
                }
            }
            "notes" => {
                let clean = trimmed.strip_prefix("- ").unwrap_or(trimmed).trim();
                if !clean.is_empty() {
                    notes_lines.push(clean.to_string());
                }
            }
            _ => {}
        }
    }

    ProjectContext {
        last_done: last_done_lines.join("\n"),
        next,
        notes: notes_lines.join("\n"),
        raw: md.to_string(),
    }
}

/// Toggles the `target_index`-th item in the `## Next` section of `md` between `- [ ]` and `- [x]`.
pub fn toggle_handoff_step(md: &str, target_index: usize) -> String {
    let mut section = "";
    let mut cur_index = 0usize;
    let mut out: Vec<String> = Vec::new();

    for line in md.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("## ") {
            let lower = heading.trim().to_ascii_lowercase();
            section = if lower.starts_with("next") { "next" } else { "other" };
            out.push(line.to_string());
            continue;
        }
        if section == "next" {
            let parsed = if let Some(rest) = trimmed.strip_prefix("- [x]").or_else(|| trimmed.strip_prefix("- [X]")) {
                Some((true, rest.trim()))
            } else if let Some(rest) = trimmed.strip_prefix("- [ ]") {
                Some((false, rest.trim()))
            } else if let Some(rest) = trimmed.strip_prefix("- ") {
                Some((false, rest.trim()))
            } else {
                None
            };
            if let Some((done, text)) = parsed {
                if !text.is_empty() {
                    if cur_index == target_index {
                        let mark = if done { " " } else { "x" };
                        out.push(format!("- [{mark}] {text}"));
                    } else {
                        out.push(line.to_string());
                    }
                    cur_index += 1;
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }
    let mut joined = out.join("\n");
    if md.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// Appends a new `- [ ] {step_text}` item under `## Next` in `md` (or creates a fresh handoff structure if missing).
/// If a duplicate step already exists under `## Next`, returns `md` unchanged to prevent clutter.
pub fn add_handoff_step(md: &str, step_text: &str) -> String {
    let clean = step_text.trim();
    if clean.is_empty() {
        return md.to_string();
    }
    let ctx = parse_handoff(md);
    if ctx.next.iter().any(|s| is_duplicate_step(&s.text, &[clean.to_string()])) {
        return md.to_string();
    }
    if md.trim().is_empty() {
        return format!("## Last done\n- Initialized project handoff.\n\n## Next\n- [ ] {clean}\n\n## Notes\n");
    }

    let mut out: Vec<String> = Vec::new();
    let mut in_next = false;
    let mut inserted = false;

    for line in md.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("## ") {
            if in_next && !inserted {
                out.push(format!("- [ ] {clean}"));
                out.push(String::new());
                inserted = true;
            }
            in_next = heading.trim().to_ascii_lowercase().starts_with("next");
        }
        out.push(line.to_string());
    }
    if in_next && !inserted {
        out.push(format!("- [ ] {clean}"));
        inserted = true;
    }
    if !inserted {
        if !out.last().is_some_and(|l| l.is_empty()) {
            out.push(String::new());
        }
        out.push("## Next".to_string());
        out.push(format!("- [ ] {clean}"));
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_intent_is_narrow() {
        assert!(browser_intent("abre el navegador y revisa el login"));
        assert!(browser_intent("Take a screenshot of http://localhost:5173"));
        assert!(browser_intent("revisa la Página Web del cliente"));
        assert!(!browser_intent("resume este PDF https://example.com/paper.pdf"));
        assert!(!browser_intent("refactoriza el módulo de pagos y corre cargo test"));
    }

    #[test]
    fn claude_tools_only_allows_chrome_when_granted() {
        assert!(!claude_tools(&[], &[], &[]).iter().any(|t| t.contains("claude-in-chrome")));
        let granted = claude_tools(&["claude-in-chrome".into()], &[], &[]);
        assert!(granted.contains(&"mcp__claude-in-chrome".to_string()));
    }

    #[test]
    fn claude_tools_omits_webfetch_and_unscoped_file_commands() {
        let t = claude_tools(&[], &["python plugins/x/run.py".into()], &[]);
        assert!(!t.iter().any(|x| x == "WebFetch"));
        for c in [
            "cp", "mv", "cat", "head", "tail", "grep", "find", "ls", "dir", "tree", "wc",
            "Copy-Item", "Move-Item", "Get-Content", "Get-ChildItem", "Get-Item", "Select-String",
            "New-Item", "Resolve-Path", "Test-Path", "Measure-Object",
        ] {
            for shell in ["Bash", "PowerShell"] {
                let rule = format!("{shell}({c}:*)");
                assert!(!t.contains(&rule), "{rule} must not be allowed");
            }
        }
        // still allowed: plugin commands, mkdir, typst, built-in path-scoped tools
        assert!(t.contains(&"Bash(python plugins/x/run.py:*)".to_string()));
        assert!(t.contains(&"PowerShell(mkdir:*)".to_string()));
        assert!(t.contains(&"Bash(typst compile:*)".to_string()));
        assert!(t.contains(&"Grep".to_string()) && t.contains(&"Glob".to_string()));
    }

    #[test]
    fn goal_blocks_parse() {
        let (clean, ideas) = split_parked("Did it.\n<parked>\n- Try worktrees\n* Add telemetry\n</parked>\n<next-steps>\n- [Done] tests pass\n</next-steps>");
        assert_eq!(ideas, vec!["Try worktrees", "Add telemetry"]);
        let (_, steps) = split_next_steps(&clean);
        assert_eq!(done_step(&steps).as_deref(), Some("tests pass"));
        assert_eq!(done_step(&["[Next] go on".into()]), None);
        let spec = goal_spec("p:relie fix it\nGoal: Ship goals\nDone when: tests pass\nOut of scope: worktrees").unwrap();
        assert_eq!(spec, ("Ship goals".into(), "tests pass".into(), "worktrees".into()));
        assert!(goal_spec("no goal here, goalkeeper: x").is_none());
        // Prefixes, bullets, bold and a same-line done-when.
        let spec = goal_spec("p:relie goal: Ship goals done when: tests pass").unwrap();
        assert_eq!(spec, ("Ship goals".into(), "tests pass".into(), String::new()));
        assert_eq!(goal_spec("- **Goal:** Arreglar acción").unwrap().0, "Arreglar acción");
        assert_eq!(goal_spec("@relie @drive goal: X\nout of scope: Y").unwrap(), ("X".into(), String::new(), "Y".into()));
        let spec = goal_spec("we need to keep improving this, goal: think of new ideas for the shelters done when: 20 ideas").unwrap();
        assert_eq!(spec, ("think of new ideas for the shelters".into(), "20 ideas".into(), String::new()));
        assert!(goal_spec("track each subgoal: one per line").is_none());
        assert!(goal_spec("goal:").is_none());
        let open = goal_rule("G", "", "", 0, 4, 3);
        assert!(open.contains("at most 2 step(s)") && open.contains("step 1 of at most 4"));
        assert!(goal_rule("G", "x", "y", 3, 4, 3).contains("do NOT propose"));
        assert!(goal_rule("G", "x", "y", 0, 4, 0).contains("do NOT propose"), "no room left under the goal's cap");
    }

    #[test]
    fn next_steps_leave_the_reply() {
        let reply = "Drafted the email in `output/email.md`.\n\n<next-steps>\n- Send the email to the shelter\n2. [ ] Build the reports page\n\n</next-steps>";
        let (clean, steps) = split_next_steps(reply);
        assert_eq!(clean, "Drafted the email in `output/email.md`.");
        assert_eq!(steps, ["Send the email to the shelter", "Build the reports page"]);
        assert_eq!(split_next_steps("No block here.").1.len(), 0);
        assert_eq!(split_next_steps("</next-steps> odd <next-steps>").0, "</next-steps> odd <next-steps>", "malformed stays as is");
        let long = format!("[Wave 1] {}", "Wire the parser into sessions.rs and verify. ".repeat(30));
        let (_, steps) = split_next_steps(&format!("<next-steps>\n- {long}\n</next-steps>"));
        assert_eq!(steps, [long.trim()], "a long batch-plan step reaches the worker whole");
    }

    #[test]
    fn next_steps_rule_allows_zero_steps_for_goalless_sessions() {
        assert!(NEXT_STEPS_RULE.contains("optional <next-steps> block (0-2 steps)"));
        assert!(NEXT_STEPS_RULE.contains("0-2 high-impact moves"));
        assert!(NEXT_STEPS_RULE.contains("omit the <next-steps> block"));
        assert!(NEXT_STEPS_RULE.contains("- [Done] nothing high-value left"));
        assert!(!NEXT_STEPS_RULE.contains("a project is never finished"));

        let (clean, steps) = split_next_steps("All set.\n\n<next-steps>\n- [Done] nothing high-value left\n</next-steps>");
        assert_eq!(clean, "All set.");
        assert_eq!(steps, ["- [Done] nothing high-value left"[2..].trim()]);
        assert_eq!(done_step(&steps).as_deref(), Some("nothing high-value left"));
    }

    #[test]
    fn briefing_has_no_indentation_runs() {
        let p = prompt_for(Path::new("C:/ws"), "s1", "Skills:\n- a\nTools:\n- b\n", "do it");
        assert!(!p.contains("  "), "{p}");
        assert!(p.contains("\"scratch/s1\"") && !p.contains("output/"), "{p}");
        assert!(p.contains("- b\nDownloads: ") && p.ends_with("User instruction:\ndo it"), "{p}");
        assert!(!NEXT_STEPS_RULE.contains("  "));
    }

    #[test]
    fn services_by_mention() {
        let available: Vec<String> = ["claude_ai_Google_Calendar", "claude_ai_Gmail", "jira", "meta-ads"].map(String::from).to_vec();
        assert_eq!(service_alias("claude_ai_Google_Calendar"), "google-calendar");
        let pick = |m: &[&str]| services_mentioned(&m.iter().map(|x| x.to_string()).collect::<Vec<_>>(), &available);
        assert_eq!(pick(&["calendar"]), vec!["claude_ai_Google_Calendar"]);
        assert_eq!(pick(&["gmail", "jira"]), vec!["claude_ai_Gmail", "jira"]);
        assert_eq!(pick(&["meta-ads"]), vec!["meta-ads"]);
        assert!(pick(&["google"]).contains(&"claude_ai_Google_Calendar".to_string())); // a shared part matches both Google ones
        assert!(pick(&["my-app"]).is_empty());
        let rovo: Vec<String> = ["atlassian", "meta-ads"].map(String::from).to_vec();
        for m in ["jira", "rovo", "confluence", "atlassian"] {
            assert_eq!(services_mentioned(&[m.to_string()], &rovo), vec!["atlassian"], "{m}");
        }
    }

    #[test]
    fn parses_mcp_health() {
        let out = "Checking MCP server health\u{2026}\n\n\
                   claude.ai Google Calendar: https://calendarmcp.googleapis.com/mcp/v1 - \u{2714} Connected\n\
                   meta-ads: https://mcp.facebook.com/ads (HTTP) - ! Needs authentication\n\
                   jira: https://mcp.atlassian.com/v1/sse (SSE) - \u{2714} Connected\n";
        let health = parse_mcp_health(out);
        let names: Vec<_> = health.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["claude_ai_Google_Calendar", "meta-ads", "jira"]);
        assert_eq!(health[0].1, None);
        assert_eq!(health[1].1.as_deref(), Some("Needs authentication"));
        assert_eq!(health[2].1, None);
        let failed = parse_mcp_health("magic: npx -y @21st-dev/magic@latest - \u{2718} Failed to connect \u{2014} -32001: Not authenticated - key\n");
        assert_eq!(failed[0].0, "magic");
        assert!(failed[0].1.as_deref().is_some_and(|s| s.starts_with("Failed to connect")));
    }

    #[test]
    fn finds_mentions() {
        assert_eq!(mentions("fix @MyApp and @relie-ui, then @relie-ui again."), vec!["myapp", "relie-ui"]);
        assert!(mentions("mail ana@example.com about it").is_empty());
        assert!(mentions("just @ alone").is_empty());
    }

    #[test]
    fn extracts_project_tags() {
        let (proj, clean) = extract_project("P:Frontend build the landing page");
        assert_eq!(proj.as_deref(), Some("Frontend"));
        assert_eq!(clean, "build the landing page");

        let (proj, clean) = extract_project("fix bug in auth p:backend-core");
        assert_eq!(proj.as_deref(), Some("backend-core"));
        assert_eq!(clean, "fix bug in auth");

        let (proj, clean) = extract_project("project:Marketing launch campaign");
        assert_eq!(proj.as_deref(), Some("Marketing"));
        assert_eq!(clean, "launch campaign");

        let (proj, clean) = extract_project("just a regular prompt without tags");
        assert_eq!(proj, None);
        assert_eq!(clean, "just a regular prompt without tags");

        // the prompt keeps its lines; only the tag goes
        let (proj, clean) = extract_project("p:Diseño fix this:\n```\nlet  x = 1;\n```");
        assert_eq!(proj.as_deref(), Some("Diseño"));
        assert_eq!(clean, "fix this:\n```\nlet  x = 1;\n```");
        assert_eq!(extract_project("line one\n\nline  two").1, "line one\n\nline  two");
        assert_eq!(extract_project("open P:\\docs\\a.txt").0, None);
        assert_eq!(extract_project("p:Solo"), (Some("Solo".into()), "p:Solo".into()));
    }

    #[test]
    fn parses_toggles_and_adds_handoff_steps() {
        let md = "## Last done (2026-11-05)\n- Deployed M1 allowlist\n\n## Next\n- [ ] Apply R2 rule\n- [x] Verify /health\n\n## Notes\n- Use PowerShell\n";
        let ctx = parse_handoff(md);
        assert_eq!(ctx.last_done, "Deployed M1 allowlist");
        assert_eq!(ctx.next.len(), 2);
        assert_eq!(ctx.next[0], NextStep { index: 0, text: "Apply R2 rule".into(), done: false });
        assert_eq!(ctx.next[1], NextStep { index: 1, text: "Verify /health".into(), done: true });
        assert_eq!(ctx.notes, "Use PowerShell");

        let toggled = toggle_handoff_step(md, 0);
        let ctx2 = parse_handoff(&toggled);
        assert!(ctx2.next[0].done);

        let added = add_handoff_step(&toggled, "Configure Helpets env");
        let ctx3 = parse_handoff(&added);
        assert_eq!(ctx3.next.len(), 3);
        assert_eq!(ctx3.next[2].text, "Configure Helpets env");
        assert!(!ctx3.next[2].done);

        // Duplicate step is rejected and does not append
        let dup = add_handoff_step(&added, "configure helpets env.");
        assert_eq!(dup, added);
    }

    #[test]
    fn duplicate_step_detection() {
        let existing = vec![
            "Commit deploy/restore.sh and push to main".to_string(),
            "Run cargo test -p relie-server".to_string(),
        ];
        assert!(is_duplicate_step("commit deploy/restore.sh and push to main", &existing));
        assert!(is_duplicate_step("- [ ] Commit deploy/restore.sh and push to main.", &existing));
        assert!(is_duplicate_step("[Immediate] Commit deploy/restore.sh and push to main", &existing));
        assert!(is_duplicate_step("[Next] Commit deploy/restore.sh and push to main", &existing));
        assert!(is_duplicate_step("[Critical] Commit deploy/restore.sh and push to main", &existing));
        assert!(is_duplicate_step("[Fix] Commit deploy/restore.sh and push to main", &existing));
        assert!(is_duplicate_step("1. Run cargo test -p relie-server", &existing));
        assert!(is_duplicate_step("[Verify]: Run cargo test -p relie-server.", &existing));
        assert!(is_duplicate_step("Run cargo test -p relie-server.", &existing));
        assert!(!is_duplicate_step("Create a new unit test for jobs", &existing));
        assert!(!is_duplicate_step("[Optional] Create a new unit test for jobs", &existing));
        let row = vec!["In CockpitRadarView.tsx add a hover dismiss button on each Unsorted row".to_string()];
        assert!(is_duplicate_step("[Next] Add a hover dismiss button to every Unsorted row in CockpitRadarView.tsx", &row));
        assert!(!is_duplicate_step("[Next] Add a Clear all button to the History list in CockpitRadarView.tsx", &row));
    }

    #[test]
    fn vcs_steps() {
        assert!(is_vcs_step("[Immediate] Commit deploy/restore.sh and push to main"));
        assert!(is_vcs_step("[Immediate] In relie, commit the goal #4 files: ui/a.tsx"));
        assert!(is_vcs_step("- Push relie: 8 commit(s) ahead of origin/main."));
        assert!(is_vcs_step("git commit the session's edits"));
        assert!(!is_vcs_step("[Next] Committed-state badge in the goal panel"));
        assert!(!is_vcs_step("[Next] Show the commit list in the goal panel"));
    }
}


// ---------- skills the user asks for with /name ----------
/// Slash words Relie handles itself, never skills.
const RESERVED: [&str; 3] = ["compact", "remind", "recordar"];

/// The `/name` words in a message that ask for a skill, in order, without repeats:
/// "fix it /lint then /docs:plan." → ["lint", "docs:plan"]. Paths like /api/x or C:/x don't count.
pub fn skill_refs(msg: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in msg.split_whitespace() {
        let w = w.trim_end_matches(['.', ',', ';', '!', '?', ')', ':']);
        let Some(name) = w.strip_prefix('/') else { continue };
        let ok = name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_:.".contains(c));
        if ok && !RESERVED.contains(&name.to_ascii_lowercase().as_str()) && !out.iter().any(|o| o == name) {
            out.push(name.to_string());
        }
    }
    out
}

/// Edit distance, for "did you mean".
#[cfg(test)]
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for j in 0..b.len() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != b[j])).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// The closest name, if it's plausibly a typo (at most a third of the letters off) or starts the same way.
#[cfg(test)]
pub fn closest<'a>(name: &str, names: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let name = name.to_ascii_lowercase();
    names
        .into_iter()
        .map(|n| (n, if n.to_ascii_lowercase().starts_with(&name) { 0 } else { distance(&name, &n.to_ascii_lowercase()) }))
        .filter(|(_, d)| *d <= name.len().max(3) / 3 + 1)
        .min_by_key(|(_, d)| *d)
        .map(|(n, _)| n)
}

/// A SKILL.md without its YAML frontmatter.
pub fn skill_body(md: &str) -> &str {
    md.strip_prefix("---")
        .and_then(|rest| rest.find("\n---").map(|i| rest[i + 4..].trim_start_matches(['-', '\r', '\n'])))
        .unwrap_or(md)
}

#[cfg(test)]
mod skill_tests {
    use super::*;

    #[test]
    fn goal_status_tag_declares_done_blocked_or_reopen() {
        let (clean, st) = split_goal_status("Fixed it.\n<goal-status>reopen: login breaks on refresh</goal-status>\nBye");
        assert_eq!(clean, "Fixed it.\n\nBye");
        assert_eq!(st, Some(GoalStatus::Reopen("login breaks on refresh".into())));
        assert_eq!(split_goal_status("<goal-status>Blocked: needs the VPN</goal-status>").1, Some(GoalStatus::Blocked("needs the VPN".into())));
        assert_eq!(split_goal_status("<goal-status>done: 92 tests pass</goal-status>").1, Some(GoalStatus::Done("92 tests pass".into())));
        assert_eq!(split_goal_status("<goal-status>working</goal-status>").1, None, "Rust's states can't be declared");
        assert_eq!(split_goal_status("no tag").1, None);
        let (clean, l) = split_lesson("x <lesson> zd tickets need\n the customer </lesson>");
        assert_eq!((clean.as_str(), l.as_deref()), ("x", Some("zd tickets need the customer")));
    }

    #[test]
    fn spoken_tag_strips_and_caps_at_240_chars() {
        assert_eq!(split_spoken("Plain reply."), ("Plain reply.".into(), None));
        let (clean, sp) = split_spoken("Done.\n<spoken>Fixed\n  the   leak.</spoken>");
        assert_eq!((clean.as_str(), sp.as_deref()), ("Done.", Some("Fixed the leak.")));
        assert_eq!(split_spoken("Done.\n<spoken>   </spoken>"), ("Done.".into(), None));
        let long = "a".repeat(300);
        let (_, sp) = split_spoken(&format!("<spoken>{long}</spoken>"));
        assert_eq!(sp.as_deref().map(|s| s.chars().count()), Some(240));
        assert!(NEXT_STEPS_RULE.contains("<spoken>"));
        assert!(goal_rule("G", "d", "n", 0, 4, 2).contains("<spoken>"));
    }

    #[test]
    fn finds_slash_words_not_paths() {
        assert_eq!(skill_refs("/lint fix it, then /docs:plan. and /lint again"), ["lint", "docs:plan"]);
        assert!(skill_refs("see /api/sessions and C:/Users and a/b").is_empty());
        assert!(skill_refs("/compact").is_empty());
        assert!(skill_refs("/remind tomorrow").is_empty());
        assert!(skill_refs("a / b").is_empty());
    }

    #[test]
    fn suggests_typos_only() {
        let names = ["ponytail", "ponytail-review", "frontend-design", "apa"];
        assert_eq!(closest("ponytial", names), Some("ponytail"));
        assert_eq!(closest("frontend", names), Some("frontend-design"));
        assert_eq!(closest("xyzzyqq", names), None);
    }

    #[test]
    fn strips_frontmatter() {
        assert_eq!(skill_body("---\nname: x\n---\n# Body\ntext"), "# Body\ntext");
        assert_eq!(skill_body("# No frontmatter"), "# No frontmatter");
    }
}
