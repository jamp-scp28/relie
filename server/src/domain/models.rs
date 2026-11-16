//! The model menus for each engine: one list, kept in workspace/models.json (app::models), served to the UI and
//! Telegram. agy's list is refreshed from `agy models` so new models show up without a code change; the
//! built-in lists below only seed a fresh workspace or stand in while agy is unreachable.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Model {
    pub id: String,
    pub label: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ModelList {
    pub claude: Vec<Model>,
    pub agy: Vec<Model>,
    /// When agy's list was last read from `agy models` (unix seconds); 0 = never, built-in seed.
    #[serde(rename = "agyRefreshedAt")]
    pub agy_refreshed_at: i64,
}

fn list(items: &[(&str, &str)]) -> Vec<Model> {
    items.iter().map(|(id, label)| Model { id: (*id).into(), label: (*label).into() }).collect()
}

/// Claude Code takes aliases (`--model opus`), so this short list rarely changes.
const CLAUDE_SEED: &[(&str, &str)] = &[("opus", "Opus 5.5"), ("sonnet", "Sonnet 5.5"), ("haiku", "Haiku")];

/// What `agy models` listed when this was written; replaced by the live list as soon as agy answers.
const AGY_SEED: &[(&str, &str)] = &[
    ("gemini-4-hydrogen-xhigh", "Gemini 4 Hydrogen (XHigh)"),
    ("gemini-4-hydrogen-high", "Gemini 4 Hydrogen (High)"),
    ("gemini-4-hydrogen-medium", "Gemini 4 Hydrogen (Medium)"),
    ("gemini-4-hydrogen-low", "Gemini 4 Hydrogen (Low)"),
    ("gemini-4-argon-high", "Gemini 4 Argon (High)"),
    ("gemini-4-argon-medium", "Gemini 4 Argon (Medium)"),
    ("gemini-4-argon-low", "Gemini 4 Argon (Low)"),
    ("gemini-3.8-flash-high", "Gemini 3.8 Flash (High)"),
    ("gemini-3.8-flash-medium", "Gemini 3.8 Flash (Medium)"),
    ("gemini-3.8-flash-low", "Gemini 3.8 Flash (Low)"),
    ("claude-opus-5-5-high", "Claude Opus 5.5 (High)"),
    ("claude-opus-5-5-medium", "Claude Opus 5.5 (Medium)"),
    ("claude-opus-5-5-low", "Claude Opus 5.5 (Low)"),
    ("claude-sonnet-5-5-high", "Claude Sonnet 5.5 (High)"),
    ("claude-sonnet-5-5-medium", "Claude Sonnet 5.5 (Medium)"),
    ("claude-sonnet-5-5-low", "Claude Sonnet 5.5 (Low)"),
    ("gpt-oss-120b-medium", "GPT-OSS 120B (Medium)"),
];

impl Default for ModelList {
    fn default() -> Self {
        ModelList { claude: list(CLAUDE_SEED), agy: list(AGY_SEED), agy_refreshed_at: 0 }
    }
}

/// Rank of an effort suffix so each family reads XHigh → Low, like the CLI's pickers.
fn effort_rank(id: &str) -> u8 {
    match id.rsplit('-').next().unwrap_or("") {
        "xhigh" => 0,
        "high" => 1,
        "medium" => 2,
        "low" => 3,
        _ => 4,
    }
}

fn family(id: &str) -> &str {
    if effort_rank(id) < 4 { id.rsplit_once('-').map_or(id, |(f, _)| f) } else { id }
}

/// Parses `agy models` output (`<id>\t<label>` per line; progress lines like "Fetching..." have no tab).
/// Orchestrator/router entries aren't chat models, so they're left out. Families keep the CLI's order;
/// within a family, efforts go XHigh → Low.
pub fn parse_agy_models(stdout: &str) -> Vec<Model> {
    let mut out: Vec<Model> = Vec::new();
    for line in stdout.lines() {
        let Some((id, label)) = line.split_once('\t') else { continue };
        let (id, label) = (id.trim(), label.trim());
        if id.is_empty() || id.contains(char::is_whitespace) || id.contains("orchestrator") || out.iter().any(|m| m.id == id) {
            continue;
        }
        out.push(Model { id: id.into(), label: if label.is_empty() { id.into() } else { label.into() } });
    }
    let order: Vec<String> = out.iter().fold(Vec::new(), |mut acc, m| {
        let f = family(&m.id).to_string();
        if !acc.contains(&f) {
            acc.push(f);
        }
        acc
    });
    out.sort_by_key(|m| (order.iter().position(|f| f == family(&m.id)).unwrap_or(usize::MAX), effort_rank(&m.id)));
    out
}

/// Turns what the user typed (`hydrogen`, `argon-low`, `flash med`, a full id...) into a model id from `models`.
/// "" / "default" means the CLI's default (Some("")). Unknown words return None.
/// Without an effort, High is picked (the family's usual choice), else the family's first entry.
pub fn resolve(models: &[Model], raw: &str) -> Option<String> {
    let m = raw.trim().to_ascii_lowercase();
    if matches!(m.as_str(), "" | "default" | "auto" | "none" | "reset") {
        return Some(String::new());
    }
    if let Some(hit) = models.iter().find(|x| x.id.eq_ignore_ascii_case(&m)) {
        return Some(hit.id.clone());
    }
    let words: Vec<String> = m
        .split(|c: char| c == '-' || c == ' ' || c == '_')
        .filter(|w| !w.is_empty())
        .map(|w| match w {
            "med" => "medium".to_string(),
            "x-high" | "xh" => "xhigh".to_string(),
            w => w.to_string(),
        })
        .collect();
    if words.is_empty() {
        return None;
    }
    let parts = |id: &str| id.to_ascii_lowercase().split('-').map(String::from).collect::<Vec<_>>();
    let hits: Vec<&Model> = models
        .iter()
        .filter(|x| {
            let p = parts(&x.id);
            // Each word matches a part of the id ("opus" in claude-opus-5-5-high), or "5.5" matches "5-5".
            words.iter().all(|w| p.contains(w) || x.id.contains(&w.replace('.', "-")))
        })
        .collect();
    let gave_effort = words.iter().any(|w| matches!(w.as_str(), "xhigh" | "high" | "medium" | "low"));
    let pick = if gave_effort { hits.first() } else { hits.iter().find(|x| x.id.ends_with("-high")).or(hits.first()) };
    pick.map(|x| x.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGY_OUT: &str = "Fetching available models...\n\
gemini-4-argon-medium\tGemini 4 Argon (Medium)\n\
gemini-4-argon-high\tGemini 4 Argon (High)\n\
gemini-4-argon-low\tGemini 4 Argon (Low)\n\
gemini-4-hydrogen-high\tGemini 4 Hydrogen (High)\n\
gemini-4-hydrogen-xhigh\tGemini 4 Hydrogen (XHigh)\n\
gemini-pro-orchestrator-g1-pro\tOrchestrator (Argon)\n\
claude-opus-5-5-low\tClaude Opus 5.5 (Low)\n\
claude-opus-5-5-high\tClaude Opus 5.5 (High)\n\
gpt-oss-120b-medium\tGPT-OSS 120B (Medium)\n";

    #[test]
    fn parses_agy_models_and_orders_efforts() {
        let ids: Vec<String> = parse_agy_models(AGY_OUT).into_iter().map(|m| m.id).collect();
        assert_eq!(
            ids,
            [
                "gemini-4-argon-high",
                "gemini-4-argon-medium",
                "gemini-4-argon-low",
                "gemini-4-hydrogen-xhigh",
                "gemini-4-hydrogen-high",
                "claude-opus-5-5-high",
                "claude-opus-5-5-low",
                "gpt-oss-120b-medium",
            ]
        );
    }

    #[test]
    fn noise_only_output_parses_to_nothing() {
        assert!(parse_agy_models("Fetching available models...\nError: not logged in\n").is_empty());
    }

    #[test]
    fn resolves_shorthands_against_the_list() {
        let agy = ModelList::default().agy;
        let r = |s: &str| resolve(&agy, s);
        assert_eq!(r("hydrogen").as_deref(), Some("gemini-4-hydrogen-high"));
        assert_eq!(r("hydrogen-xhigh").as_deref(), Some("gemini-4-hydrogen-xhigh"));
        assert_eq!(r("hydrogen med").as_deref(), Some("gemini-4-hydrogen-medium"));
        assert_eq!(r("argon-low").as_deref(), Some("gemini-4-argon-low"));
        assert_eq!(r("flash").as_deref(), Some("gemini-3.8-flash-high"));
        assert_eq!(r("opus").as_deref(), Some("claude-opus-5-5-high"));
        assert_eq!(r("sonnet-5.5").as_deref(), Some("claude-sonnet-5-5-high"));
        assert_eq!(r("gpt-oss").as_deref(), Some("gpt-oss-120b-medium"));
        assert_eq!(r("GEMINI-4-ARGON-MEDIUM").as_deref(), Some("gemini-4-argon-medium"));
        assert_eq!(r("default").as_deref(), Some(""));
        assert_eq!(r("nonsense"), None);
        let claude = ModelList::default().claude;
        assert_eq!(resolve(&claude, "opus").as_deref(), Some("opus"));
    }
}
