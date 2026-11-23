//! Serialize A2UI v0.9 surfaces (`Text`, `Card`, `Button`, `ChoicePicker`, and common layout/Relie
//! components) into Telegram Markdown + inline keyboard buttons.
//!
//! Pure domain logic (no I/O or Telegram API calls): `api::telegram` feeds the resulting Markdown
//! through `domain::markdown::to_telegram_html` and attaches the inline keyboard.

use serde_json::{json, Map, Value};
use std::collections::HashSet;

const MAX_DEPTH: usize = 32;
const LONG_OPTION_CHARS: usize = 20;

/// An inline keyboard button produced from an A2UI `Button`, `ChoicePicker` option, or `ApprovalBar`.
#[derive(Debug, Clone, PartialEq)]
pub struct TelegramButton {
    pub text: String,
    pub action: TelegramAction,
}

/// What tapping a serialized Telegram button should do on the A2UI surface.
#[derive(Debug, Clone, PartialEq)]
pub enum TelegramAction {
    /// Fire an A2UI `action` message on `surface_id`.
    Event {
        surface_id: String,
        source_component_id: String,
        name: String,
        context: Value,
    },
    /// Toggle/select a `ChoicePicker` option (updates `binding_path` if present and fires an action).
    Choice {
        surface_id: String,
        source_component_id: String,
        value: String,
        binding_path: Option<String>,
        multiple: bool,
    },
}

/// Telegram-ready representation of an A2UI surface.
#[derive(Debug, Clone, PartialEq)]
pub struct TelegramSurface {
    pub markdown: String,
    pub keyboard: Vec<Vec<TelegramButton>>,
}

/// Serializes an A2UI surface (`surface_id`, flat `components` list, `data` model) into Markdown
/// and inline keyboard rows.
pub fn serialize(surface_id: &str, components: &[Value], data: &Value) -> TelegramSurface {
    let root_id = if components.iter().any(|c| c["id"].as_str() == Some("root")) {
        "root"
    } else if let Some(first) = components.first().and_then(|c| c["id"].as_str()) {
        first
    } else {
        return TelegramSurface { markdown: String::new(), keyboard: Vec::new() };
    };

    let ctx = Ctx { surface_id, components, data };
    let mut visited = HashSet::new();
    let out = ctx.render(root_id, "/", false, 0, &mut visited);

    TelegramSurface { markdown: out.lines.join("\n").trim().to_string(), keyboard: out.keyboard }
}

struct Ctx<'a> {
    surface_id: &'a str,
    components: &'a [Value],
    data: &'a Value,
}

#[derive(Default)]
struct Rendered {
    lines: Vec<String>,
    keyboard: Vec<Vec<TelegramButton>>,
}

impl<'a> Ctx<'a> {
    fn find(&self, id: &str) -> Option<&'a Value> {
        self.components.iter().find(|c| c["id"].as_str() == Some(id))
    }

    fn render(
        &self,
        id: &str,
        scope: &str,
        in_card: bool,
        depth: usize,
        visited: &mut HashSet<(String, String)>,
    ) -> Rendered {
        if depth >= MAX_DEPTH || !visited.insert((id.to_string(), scope.to_string())) {
            return Rendered::default();
        }
        let Some(comp) = self.find(id) else {
            return Rendered::default();
        };
        let kind = comp["component"].as_str().unwrap_or("");
        let mut out = Rendered::default();

        match kind {
            "Text" => {
                let text = self.dyn_str(&comp["text"], scope);
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    let line = match comp["variant"].as_str() {
                        Some("h1") if !in_card => format!("# {trimmed}"),
                        Some("h2") if !in_card => format!("## {trimmed}"),
                        Some("h3") if !in_card => format!("### {trimmed}"),
                        Some("h1" | "h2" | "h3" | "h4" | "h5") => format!("**{trimmed}**"),
                        Some("caption") => format!("*{trimmed}*"),
                        _ => text,
                    };
                    out.lines.push(line);
                }
            }
            "Card" => {
                if let Some(child_id) = comp["child"].as_str() {
                    let child = self.render(child_id, scope, true, depth + 1, visited);
                    for line in child.lines {
                        if line.is_empty() {
                            out.lines.push(">".to_string());
                        } else {
                            for sub in line.lines() {
                                out.lines.push(format!("> {sub}"));
                            }
                        }
                    }
                    out.keyboard.extend(child.keyboard);
                }
            }
            "Button" => {
                let label = self.button_label(comp, scope, depth, visited);
                let (name, context) = self.resolve_action(&comp["action"], scope);
                out.keyboard.push(vec![TelegramButton {
                    text: label,
                    action: TelegramAction::Event {
                        surface_id: self.surface_id.to_string(),
                        source_component_id: id.to_string(),
                        name,
                        context,
                    },
                }]);
            }
            "ChoicePicker" => {
                let label = self.dyn_str(&comp["label"], scope);
                if !label.trim().is_empty() {
                    out.lines.push(format!("**{}**", label.trim()));
                }
                let selected = self.dyn_str_list(&comp["value"], scope);
                let binding_path = comp["value"]
                    .as_object()
                    .and_then(|o| (o.len() == 1).then(|| o.get("path")?.as_str()).flatten())
                    .map(|p| resolve_path(p, scope));
                let multiple = comp["variant"].as_str() == Some("multipleSelection");

                let mut btns = Vec::new();
                if let Some(opts) = comp["options"].as_array() {
                    for opt in opts {
                        let value = opt["value"].as_str().unwrap_or("").to_string();
                        let mut opt_label = self.dyn_str(&opt["label"], scope);
                        if opt_label.trim().is_empty() {
                            opt_label = value.clone();
                        }
                        let is_selected = selected.iter().any(|s| s == &value);
                        let text = if is_selected { format!("✓ {opt_label}") } else { opt_label };
                        btns.push(TelegramButton {
                            text,
                            action: TelegramAction::Choice {
                                surface_id: self.surface_id.to_string(),
                                source_component_id: id.to_string(),
                                value,
                                binding_path: binding_path.clone(),
                                multiple,
                            },
                        });
                    }
                }
                let per_row = if btns.iter().any(|b| b.text.chars().count() > LONG_OPTION_CHARS) { 1 } else { 2 };
                for chunk in btns.chunks(per_row) {
                    out.keyboard.push(chunk.to_vec());
                }
            }
            "Column" | "List" => {
                for (cid, child_scope) in self.expand_children(&comp["children"], scope) {
                    let child = self.render(&cid, &child_scope, in_card, depth + 1, visited);
                    out.lines.extend(child.lines);
                    out.keyboard.extend(child.keyboard);
                }
            }
            "Row" => {
                let mut row_texts = Vec::new();
                let mut row_buttons = Vec::new();
                for (cid, child_scope) in self.expand_children(&comp["children"], scope) {
                    let child = self.render(&cid, &child_scope, in_card, depth + 1, visited);
                    let joined = child.lines.join(" ").trim().to_string();
                    if !joined.is_empty() {
                        row_texts.push(joined);
                    }
                    for r in child.keyboard {
                        row_buttons.extend(r);
                    }
                }
                if !row_texts.is_empty() {
                    out.lines.push(row_texts.join(" · "));
                }
                if !row_buttons.is_empty() {
                    out.keyboard.push(row_buttons);
                }
            }
            "Tabs" => {
                if let Some(tabs) = comp["tabs"].as_array() {
                    for tab in tabs {
                        let title = self.dyn_str(&tab["title"], scope);
                        if !title.trim().is_empty() {
                            out.lines.push(format!("**{}**", title.trim()));
                        }
                        if let Some(cid) = tab["child"].as_str() {
                            let child = self.render(cid, scope, in_card, depth + 1, visited);
                            out.lines.extend(child.lines);
                            out.keyboard.extend(child.keyboard);
                        }
                    }
                }
            }
            "Modal" => {
                if let Some(cid) = comp["content"].as_str() {
                    let child = self.render(cid, scope, in_card, depth + 1, visited);
                    out.lines.extend(child.lines);
                    out.keyboard.extend(child.keyboard);
                }
            }
            "Divider" => {
                out.lines.push("---".to_string());
            }
            "TextField" => {
                let label = self.dyn_str(&comp["label"], scope);
                let val = self.dyn_str(&comp["value"], scope);
                let shown = if val.is_empty() {
                    "*(empty)*".to_string()
                } else if comp["variant"].as_str() == Some("obscured") {
                    "••••".to_string()
                } else {
                    val
                };
                if !label.trim().is_empty() {
                    out.lines.push(format!("**{}**: {shown}", label.trim()));
                } else {
                    out.lines.push(shown);
                }
            }
            "CheckBox" => {
                let label = self.dyn_str(&comp["label"], scope);
                let checked = self.dyn_bool(&comp["value"], scope);
                let box_icon = if checked { "☑" } else { "☐" };
                out.lines.push(format!("{box_icon} {}", label.trim()));
            }
            "Slider" | "DateTimeInput" => {
                let label = self.dyn_str(&comp["label"], scope);
                let val = self.dyn_str(&comp["value"], scope);
                if !label.trim().is_empty() {
                    out.lines.push(format!("**{}**: {val}", label.trim()));
                } else if !val.is_empty() {
                    out.lines.push(val);
                }
            }
            "Image" => {
                let url = self.dyn_str(&comp["url"], scope);
                if !url.is_empty() {
                    out.lines.push(format!("[image]({url})"));
                }
            }
            "FileLink" => {
                let path = self.dyn_str(&comp["path"], scope);
                let label = self.dyn_str(&comp["label"], scope);
                let line = self.dyn_val(&comp["line"], scope).and_then(|v| v.as_i64());
                let loc = match line {
                    Some(n) => format!("`{path}:{n}`"),
                    None => format!("`{path}`"),
                };
                if label.trim().is_empty() {
                    out.lines.push(loc);
                } else {
                    out.lines.push(format!("{} — {loc}", label.trim()));
                }
            }
            "GoalBadge" => {
                let label = self.dyn_str(&comp["label"], scope);
                let gid = self.dyn_val(&comp["goalId"], scope).and_then(|v| v.as_i64());
                match (gid, label.trim().is_empty()) {
                    (Some(id), false) => out.lines.push(format!("**Goal #{id}**: {}", label.trim())),
                    (Some(id), true) => out.lines.push(format!("**Goal #{id}**")),
                    (None, false) => out.lines.push(format!("**{}**", label.trim())),
                    (None, true) => {}
                }
            }
            "DiffSnippet" => {
                let diff = self.dyn_str(&comp["diff"], scope);
                let path = self.dyn_str(&comp["path"], scope);
                if !path.trim().is_empty() {
                    out.lines.push(format!("`{}`", path.trim()));
                }
                if !diff.is_empty() {
                    out.lines.push(format!("```diff\n{diff}\n```"));
                }
            }
            "ApprovalBar" => {
                let prompt = self.dyn_str(&comp["prompt"], scope);
                if !prompt.trim().is_empty() {
                    out.lines.push(prompt.trim().to_string());
                }
                let (name, base_ctx) = self.resolve_action(&comp["action"], scope);
                let mut choices = vec![("Allow", "allow"), ("Deny", "deny")];
                if comp["allowAsk"].as_bool() == Some(true) {
                    choices.push(("Ask", "ask"));
                }
                let row = choices
                    .into_iter()
                    .map(|(text, decision)| {
                        let mut ctx = base_ctx.as_object().cloned().unwrap_or_default();
                        ctx.insert("decision".to_string(), json!(decision));
                        TelegramButton {
                            text: text.to_string(),
                            action: TelegramAction::Event {
                                surface_id: self.surface_id.to_string(),
                                source_component_id: id.to_string(),
                                name: name.clone(),
                                context: Value::Object(ctx),
                            },
                        }
                    })
                    .collect();
                out.keyboard.push(row);
            }
            _ => {}
        }

        visited.remove(&(id.to_string(), scope.to_string()));
        out
    }

    fn button_label(&self, comp: &Value, scope: &str, depth: usize, visited: &mut HashSet<(String, String)>) -> String {
        if let Some(child_id) = comp["child"].as_str() {
            let child = self.render(child_id, scope, false, depth + 1, visited);
            let joined = child.lines.join(" ");
            let plain = joined.trim().trim_matches('*').trim();
            if !plain.is_empty() {
                return plain.to_string();
            }
        }
        comp["action"]["event"]["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("Button").to_string()
    }

    fn expand_children(&self, children: &Value, scope: &str) -> Vec<(String, String)> {
        if let Some(arr) = children.as_array() {
            return arr.iter().filter_map(|v| v.as_str()).map(|id| (id.to_string(), scope.to_string())).collect();
        }
        if let Some(obj) = children.as_object() {
            if let (Some(path), Some(cid)) = (obj.get("path").and_then(Value::as_str), obj.get("componentId").and_then(Value::as_str)) {
                let resolved = resolve_path(path, scope);
                match get_pointer(self.data, &resolved) {
                    Some(Value::Array(items)) => {
                        return (0..items.len()).map(|i| (cid.to_string(), join_pointer(&resolved, &i.to_string()))).collect();
                    }
                    Some(Value::Object(map)) => {
                        return map.keys().map(|k| (cid.to_string(), join_pointer(&resolved, k))).collect();
                    }
                    _ => {}
                }
            }
        }
        Vec::new()
    }

    fn resolve_action(&self, action: &Value, scope: &str) -> (String, Value) {
        if let Some(ev) = action.get("event").and_then(Value::as_object) {
            let name = ev.get("name").and_then(Value::as_str).unwrap_or("action").to_string();
            let mut ctx = Map::new();
            if let Some(raw_ctx) = ev.get("context").and_then(Value::as_object) {
                for (k, v) in raw_ctx {
                    let resolved = self.dyn_val(v, scope).cloned().unwrap_or(Value::Null);
                    ctx.insert(k.clone(), resolved);
                }
            }
            return (name, Value::Object(ctx));
        }
        if let Some(fc) = action.get("functionCall").and_then(Value::as_object) {
            let name = fc.get("call").and_then(Value::as_str).unwrap_or("action").to_string();
            return (name, json!({}));
        }
        ("action".to_string(), json!({}))
    }

    fn dyn_val<'b>(&'b self, v: &'b Value, scope: &str) -> Option<&'b Value> {
        if let Some(obj) = v.as_object() {
            if obj.len() == 1 {
                if let Some(path) = obj.get("path").and_then(Value::as_str) {
                    let resolved = resolve_path(path, scope);
                    return get_pointer(self.data, &resolved);
                }
            }
            if obj.contains_key("call") {
                return None;
            }
        }
        if v.is_null() { None } else { Some(v) }
    }

    fn dyn_str(&self, v: &Value, scope: &str) -> String {
        match self.dyn_val(v, scope) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            Some(Value::Array(arr)) => arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "),
            _ => String::new(),
        }
    }

    fn dyn_bool(&self, v: &Value, scope: &str) -> bool {
        match self.dyn_val(v, scope) {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s == "true",
            Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
            _ => false,
        }
    }

    fn dyn_str_list(&self, v: &Value, scope: &str) -> Vec<String> {
        match self.dyn_val(v, scope) {
            Some(Value::Array(arr)) => arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
            Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
            _ => Vec::new(),
        }
    }
}

// ── RFC 6901 JSON Pointer helpers ────────────────────────────────────────────

fn resolve_path(path: &str, scope: &str) -> String {
    if path.starts_with('/') {
        return if path.is_empty() { "/".to_string() } else { path.to_string() };
    }
    if path.is_empty() || path == "." {
        return if scope.is_empty() { "/".to_string() } else { scope.to_string() };
    }
    let base = scope.trim_end_matches('/');
    format!("{base}/{}", path.trim_start_matches('/'))
}

fn join_pointer(base: &str, token: &str) -> String {
    let escaped = token.replace('~', "~0").replace('/', "~1");
    let b = base.trim_end_matches('/');
    format!("{b}/{escaped}")
}

fn get_pointer<'a>(doc: &'a Value, pointer: &str) -> Option<&'a Value> {
    if pointer.is_empty() || pointer == "/" {
        return Some(doc);
    }
    let rest = pointer.strip_prefix('/')?;
    let mut cur = doc;
    for raw in rest.split('/') {
        let token = raw.replace("~1", "/").replace("~0", "~");
        cur = match cur {
            Value::Object(m) => m.get(&token)?,
            Value::Array(a) => a.get(token.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::markdown::to_telegram_html;

    #[test]
    fn text_variants_and_data_binding() {
        let comps = vec![
            json!({ "id": "root", "component": "Column", "children": ["h1", "h2", "cap", "body"] }),
            json!({ "id": "h1", "component": "Text", "text": { "path": "/title" }, "variant": "h1" }),
            json!({ "id": "h2", "component": "Text", "text": "Details", "variant": "h2" }),
            json!({ "id": "cap", "component": "Text", "text": "Updated now", "variant": "caption" }),
            json!({ "id": "body", "component": "Text", "text": { "path": "/body" } }),
        ];
        let data = json!({ "title": "Deploy", "body": "All checks passed." });
        let res = serialize("s1", &comps, &data);
        assert_eq!(res.markdown, "# Deploy\n## Details\n*Updated now*\nAll checks passed.");
        assert!(res.keyboard.is_empty());

        let html = to_telegram_html(&res.markdown);
        assert!(html.contains("<b>Deploy</b>"));
        assert!(html.contains("<i>Updated now</i>"));
    }

    #[test]
    fn card_renders_as_blockquote_with_nested_buttons() {
        let comps = vec![
            json!({ "id": "root", "component": "Card", "child": "col" }),
            json!({ "id": "col", "component": "Column", "children": ["title", "desc", "row"] }),
            json!({ "id": "title", "component": "Text", "text": "PR #42", "variant": "h2" }),
            json!({ "id": "desc", "component": "Text", "text": "Ready to merge" }),
            json!({ "id": "row", "component": "Row", "children": ["ok_btn", "no_btn"] }),
            json!({
                "id": "ok_btn",
                "component": "Button",
                "child": "ok_lbl",
                "action": { "event": { "name": "merge", "context": { "pr": { "path": "/pr" } } } }
            }),
            json!({ "id": "ok_lbl", "component": "Text", "text": "Merge" }),
            json!({
                "id": "no_btn",
                "component": "Button",
                "child": "no_lbl",
                "action": { "event": { "name": "close" } }
            }),
            json!({ "id": "no_lbl", "component": "Text", "text": "Close" }),
        ];
        let data = json!({ "pr": 42 });
        let res = serialize("surf-1", &comps, &data);
        assert_eq!(res.markdown, "> **PR #42**\n> Ready to merge");
        assert_eq!(to_telegram_html(&res.markdown), "<blockquote><b>PR #42</b>\nReady to merge</blockquote>");

        assert_eq!(res.keyboard.len(), 1);
        assert_eq!(res.keyboard[0].len(), 2);
        assert_eq!(res.keyboard[0][0].text, "Merge");
        assert_eq!(
            res.keyboard[0][0].action,
            TelegramAction::Event {
                surface_id: "surf-1".into(),
                source_component_id: "ok_btn".into(),
                name: "merge".into(),
                context: json!({ "pr": 42 }),
            }
        );
        assert_eq!(res.keyboard[0][1].text, "Close");
    }

    #[test]
    fn choice_picker_marks_selected_and_chunks_rows() {
        let comps = vec![
            json!({
                "id": "root",
                "component": "ChoicePicker",
                "label": "Environment",
                "variant": "mutuallyExclusive",
                "value": { "path": "/env" },
                "options": [
                    { "label": "Dev", "value": "dev" },
                    { "label": "Staging", "value": "staging" },
                    { "label": "Prod", "value": "prod" },
                ]
            }),
        ];
        let data = json!({ "env": ["staging"] });
        let res = serialize("s-pick", &comps, &data);
        assert_eq!(res.markdown, "**Environment**");
        assert_eq!(res.keyboard.len(), 2);
        assert_eq!(res.keyboard[0][0].text, "Dev");
        assert_eq!(res.keyboard[0][1].text, "✓ Staging");
        assert_eq!(res.keyboard[1][0].text, "Prod");
        assert_eq!(
            res.keyboard[0][1].action,
            TelegramAction::Choice {
                surface_id: "s-pick".into(),
                source_component_id: "root".into(),
                value: "staging".into(),
                binding_path: Some("/env".into()),
                multiple: false,
            }
        );
    }

    #[test]
    fn template_children_resolve_relative_paths() {
        let comps = vec![
            json!({ "id": "root", "component": "List", "children": { "path": "/items", "componentId": "item" } }),
            json!({ "id": "item", "component": "Text", "text": { "path": "name" } }),
        ];
        let data = json!({ "items": [{ "name": "Alpha" }, { "name": "Beta" }] });
        let res = serialize("s-tpl", &comps, &data);
        assert_eq!(res.markdown, "Alpha\nBeta");
    }

    #[test]
    fn cycle_guard_prevents_infinite_recursion() {
        let comps = vec![
            json!({ "id": "root", "component": "Card", "child": "root" }),
        ];
        let res = serialize("s-cyc", &comps, &json!({}));
        assert_eq!(res.markdown, "");
    }
}
