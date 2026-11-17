//! Streaming Talking Agent turns on the LLM APIs (Gemini, OpenAI-compatible: Groq/OpenAI, Anthropic) with native
//! function calling. A `Convo` keeps the provider's own message history. The app layer drives the loop:
//! `step` streams one model reply (text goes to `on_delta`, tool calls come back), the caller runs them, and
//! `push_results` appends the results for the next `step`. Tool definitions arrive in MCP form
//! (`{name, description, inputSchema}`) and are translated here, so tools are defined only in `app::relie_tools`.
use super::voice::{extract_http_error, gemini_gen_cfg, gemini_post, http, CliReply, ANTHROPIC_MESSAGES_URL};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const MAX_TOKENS: u32 = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wire {
    Gemini,
    OpenAi,
    Anthropic,
}

#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: Value,
}

pub struct Convo {
    wire: Wire,
    /// Chat completions URL and display label for `Wire::OpenAi` (Groq or OpenAI).
    endpoint: String,
    label: String,
    system: String,
    tools: Vec<Value>,
    /// Tool calling is on until the model refuses tools (400) or the caller calls `final_round`.
    tools_on: bool,
    tools_supported: bool,
    msgs: Vec<Value>,
}

impl Convo {
    pub fn new(wire: Wire, endpoint: &str, label: &str, system: &str, user: &str, tools: Vec<Value>) -> Self {
        let first = match wire {
            Wire::Gemini => json!({ "role": "user", "parts": [{ "text": user }] }),
            Wire::OpenAi | Wire::Anthropic => json!({ "role": "user", "content": user }),
        };
        let tools_on = !tools.is_empty();
        Self {
            wire,
            endpoint: endpoint.to_string(),
            label: label.to_string(),
            system: system.to_string(),
            tools,
            tools_on,
            tools_supported: true,
            msgs: vec![first],
        }
    }

    /// The next step must answer in text: tools stay declared (the history refers to them) but can't be called.
    pub fn final_round(&mut self) {
        self.tools_on = false;
    }

    fn body(&self, model: &str) -> Value {
        let send_tools = self.tools_supported && !self.tools.is_empty();
        match self.wire {
            Wire::Gemini => {
                let mut b = json!({
                    "systemInstruction": { "parts": [{ "text": self.system }] },
                    "contents": self.msgs,
                    "generationConfig": gemini_gen_cfg(model, json!({ "temperature": 0.3, "maxOutputTokens": MAX_TOKENS })),
                });
                if send_tools {
                    let decls: Vec<Value> = self
                        .tools
                        .iter()
                        .map(|t| json!({ "name": t["name"], "description": t["description"], "parameters": gemini_schema(&t["inputSchema"]) }))
                        .collect();
                    b["tools"] = json!([{ "functionDeclarations": decls }]);
                    if !self.tools_on {
                        b["toolConfig"] = json!({ "functionCallingConfig": { "mode": "NONE" } });
                    }
                }
                b
            }
            Wire::OpenAi => {
                let mut msgs = vec![json!({ "role": "system", "content": self.system })];
                msgs.extend(self.msgs.iter().cloned());
                let mut b = json!({ "model": model, "temperature": 0.3, "max_tokens": MAX_TOKENS, "stream": true, "messages": msgs });
                if send_tools {
                    let defs: Vec<Value> = self
                        .tools
                        .iter()
                        .map(|t| json!({ "type": "function", "function": { "name": t["name"], "description": t["description"], "parameters": t["inputSchema"] } }))
                        .collect();
                    b["tools"] = Value::Array(defs);
                    b["tool_choice"] = json!(if self.tools_on { "auto" } else { "none" });
                }
                b
            }
            Wire::Anthropic => {
                let mut b = json!({
                    "model": model, "max_tokens": MAX_TOKENS, "temperature": 0.3, "stream": true,
                    "system": self.system, "messages": self.msgs,
                });
                if send_tools {
                    let defs: Vec<Value> = self
                        .tools
                        .iter()
                        .map(|t| json!({ "name": t["name"], "description": t["description"], "input_schema": t["inputSchema"] }))
                        .collect();
                    b["tools"] = Value::Array(defs);
                    b["tool_choice"] = json!({ "type": if self.tools_on { "auto" } else { "none" } });
                }
                b
            }
        }
    }

    async fn send(&self, api_key: &str, model: &str) -> Result<reqwest::Response, String> {
        let body = self.body(model);
        match self.wire {
            Wire::Gemini => {
                let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:streamGenerateContent?alt=sse");
                gemini_post(&url, api_key, &body, "talking", Duration::from_secs(25)).await
            }
            Wire::OpenAi => http()
                .post(&self.endpoint)
                .bearer_auth(api_key)
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("{} talking stream failed: {}", self.label, e.without_url())),
            Wire::Anthropic => http()
                .post(ANTHROPIC_MESSAGES_URL)
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01")
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("Anthropic talking stream failed: {}", e.without_url())),
        }
    }

    fn provider(&self) -> &str {
        match self.wire {
            Wire::Gemini => "Gemini",
            Wire::OpenAi => &self.label,
            Wire::Anthropic => "Anthropic",
        }
    }

    /// Streams one model reply. Its text goes to `on_delta`; the tool calls it asked for are returned and its
    /// message is appended to the history. A model that rejects tools (HTTP 400 about tools) is retried once
    /// without them, so a plain chat model still answers.
    pub async fn step<F: FnMut(&str)>(&mut self, api_key: &str, model: &str, on_delta: &mut F) -> Result<(CliReply, Vec<ToolCall>), String> {
        let started = Instant::now();
        let mut res = self.send(api_key, model).await?;
        if res.status() == reqwest::StatusCode::BAD_REQUEST && self.tools_supported && !self.tools.is_empty() {
            let raw = res.text().await.unwrap_or_default();
            let lower = raw.to_ascii_lowercase();
            if !(lower.contains("tool") || lower.contains("function")) {
                return Err(extract_http_error(self.provider(), reqwest::StatusCode::BAD_REQUEST, &raw));
            }
            eprintln!("[voice] {model} refused tools, answering without them: {}", raw.chars().take(200).collect::<String>());
            self.tools_supported = false;
            res = self.send(api_key, model).await?;
        }
        let status = res.status();
        if !status.is_success() {
            let raw = res.text().await.unwrap_or_default();
            return Err(extract_http_error(self.provider(), status, &raw));
        }
        let mut acc = Acc::default();
        let wire = self.wire;
        let label = self.provider().to_string();
        let mut buf = String::new();
        while let Some(chunk) = res.chunk().await.map_err(|e| format!("{label} stream read failed: {}", e.without_url()))? {
            buf.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(pos) = buf.find('\n') {
                let line = buf[..pos].trim().to_string();
                buf.drain(..=pos);
                let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
                if data.is_empty() || data == "[DONE]" {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
                match wire {
                    Wire::Gemini => acc.gemini(&v, on_delta),
                    Wire::OpenAi => acc.openai(&v, on_delta),
                    Wire::Anthropic => acc.anthropic(&v, on_delta)?,
                }
            }
        }
        let calls = acc.calls();
        self.msgs.push(acc.message(wire));
        let reply = CliReply {
            text: acc.text.trim().to_string(),
            cost_usd: None,
            input_tokens: acc.in_tok,
            output_tokens: acc.out_tok,
            cache_read_tokens: acc.cached_tok,
            duration_ms: started.elapsed().as_millis() as u64,
        };
        Ok((reply, calls))
    }

    /// Appends tool results (`(call, text, is_error)`) in the provider's format.
    pub fn push_results(&mut self, results: &[(ToolCall, String, bool)]) {
        match self.wire {
            Wire::Gemini => {
                let parts: Vec<Value> = results
                    .iter()
                    .map(|(c, text, err)| {
                        let key = if *err { "error" } else { "result" };
                        let mut fr = json!({ "name": c.name, "response": { key: text } });
                        if !c.id.is_empty() {
                            fr["id"] = json!(c.id);
                        }
                        json!({ "functionResponse": fr })
                    })
                    .collect();
                self.msgs.push(json!({ "role": "user", "parts": parts }));
            }
            Wire::OpenAi => {
                for (c, text, _) in results {
                    self.msgs.push(json!({ "role": "tool", "tool_call_id": c.id, "content": text }));
                }
            }
            Wire::Anthropic => {
                let blocks: Vec<Value> = results
                    .iter()
                    .map(|(c, text, err)| json!({ "type": "tool_result", "tool_use_id": c.id, "content": text, "is_error": err }))
                    .collect();
                self.msgs.push(json!({ "role": "user", "content": blocks }));
            }
        }
    }
}

/// Gemini takes an OpenAPI subset: no `additionalProperties`/`$schema`, and an object needs properties.
fn gemini_schema(s: &Value) -> Value {
    match s {
        Value::Object(m) => {
            let mut out = serde_json::Map::new();
            for (k, v) in m {
                if matches!(k.as_str(), "additionalProperties" | "$schema" | "default" | "examples") {
                    continue;
                }
                let v = if k == "properties" {
                    match v {
                        Value::Object(props) => Value::Object(props.iter().map(|(pk, pv)| (pk.clone(), gemini_schema(pv))).collect()),
                        other => other.clone(),
                    }
                } else {
                    gemini_schema(v)
                };
                out.insert(k.clone(), v);
            }
            if out.get("type").and_then(Value::as_str) == Some("object") && out.get("properties").is_none_or(|p| p.as_object().is_some_and(|o| o.is_empty())) {
                out.remove("properties");
                out.remove("required");
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(gemini_schema).collect()),
        other => other.clone(),
    }
}

/// What one streamed reply amounts to: its text, tool calls and token usage.
#[derive(Default)]
struct Acc {
    text: String,
    /// Gemini: functionCall parts verbatim (they may carry the `thoughtSignature` the next request must echo).
    gemini_parts: Vec<Value>,
    /// OpenAI: by index; Anthropic: by content block index. (id, name, args json text)
    pending: std::collections::BTreeMap<u64, (String, String, String)>,
    in_tok: u64,
    out_tok: u64,
    cached_tok: u64,
}

impl Acc {
    fn emit<F: FnMut(&str)>(&mut self, d: &str, on_delta: &mut F) {
        if !d.is_empty() {
            self.text.push_str(d);
            on_delta(d);
        }
    }

    fn gemini<F: FnMut(&str)>(&mut self, v: &Value, on_delta: &mut F) {
        for p in v["candidates"][0]["content"]["parts"].as_array().into_iter().flatten() {
            if p.get("functionCall").is_some() {
                self.gemini_parts.push(p.clone());
            } else if p["thought"].as_bool() != Some(true) {
                if let Some(t) = p["text"].as_str() {
                    self.emit(t, on_delta);
                }
            }
        }
        let u = &v["usageMetadata"];
        if let Some(n) = u["promptTokenCount"].as_u64() { self.in_tok = n; }
        if let Some(n) = u["candidatesTokenCount"].as_u64() { self.out_tok = n; }
        if let Some(n) = u["cachedContentTokenCount"].as_u64() { self.cached_tok = n; }
    }

    fn openai<F: FnMut(&str)>(&mut self, v: &Value, on_delta: &mut F) {
        let delta = &v["choices"][0]["delta"];
        if let Some(d) = delta["content"].as_str() {
            self.emit(d, on_delta);
        }
        for tc in delta["tool_calls"].as_array().into_iter().flatten() {
            let idx = tc["index"].as_u64().unwrap_or(0);
            let e = self.pending.entry(idx).or_default();
            if let Some(id) = tc["id"].as_str() { e.0.push_str(id); }
            if let Some(n) = tc["function"]["name"].as_str() { e.1.push_str(n); }
            if let Some(a) = tc["function"]["arguments"].as_str() { e.2.push_str(a); }
        }
        let u = if v["usage"].is_object() { &v["usage"] } else { &v["x_groq"]["usage"] };
        if let Some(n) = u["prompt_tokens"].as_u64() { self.in_tok = n; }
        if let Some(n) = u["completion_tokens"].as_u64() { self.out_tok = n; }
        if let Some(n) = u["prompt_tokens_details"]["cached_tokens"].as_u64() { self.cached_tok = n; }
    }

    fn anthropic<F: FnMut(&str)>(&mut self, v: &Value, on_delta: &mut F) -> Result<(), String> {
        match v["type"].as_str() {
            Some("message_start") => {
                let u = &v["message"]["usage"];
                if let Some(n) = u["input_tokens"].as_u64() { self.in_tok = n; }
                if let Some(n) = u["cache_read_input_tokens"].as_u64() { self.cached_tok = n; }
            }
            Some("content_block_start") if v["content_block"]["type"] == "tool_use" => {
                let b = &v["content_block"];
                let idx = v["index"].as_u64().unwrap_or(0);
                self.pending.insert(idx, (b["id"].as_str().unwrap_or("").into(), b["name"].as_str().unwrap_or("").into(), String::new()));
            }
            Some("content_block_delta") => match v["delta"]["type"].as_str() {
                Some("text_delta") => self.emit(v["delta"]["text"].as_str().unwrap_or(""), on_delta),
                Some("input_json_delta") => {
                    let idx = v["index"].as_u64().unwrap_or(0);
                    if let Some(e) = self.pending.get_mut(&idx) {
                        e.2.push_str(v["delta"]["partial_json"].as_str().unwrap_or(""));
                    }
                }
                _ => {}
            },
            Some("message_delta") => {
                if let Some(n) = v["usage"]["output_tokens"].as_u64() { self.out_tok = n; }
            }
            Some("error") => return Err(format!("Anthropic: {}", v["error"]["message"].as_str().unwrap_or("stream error"))),
            _ => {}
        }
        Ok(())
    }

    fn calls(&self) -> Vec<ToolCall> {
        if !self.gemini_parts.is_empty() {
            return self
                .gemini_parts
                .iter()
                .map(|p| {
                    let f = &p["functionCall"];
                    ToolCall { id: f["id"].as_str().unwrap_or("").into(), name: f["name"].as_str().unwrap_or("").into(), args: f["args"].clone() }
                })
                .collect();
        }
        self.pending
            .values()
            .filter(|(_, name, _)| !name.is_empty())
            .map(|(id, name, args)| ToolCall {
                id: id.clone(),
                name: name.clone(),
                args: if args.trim().is_empty() { json!({}) } else { serde_json::from_str(args).unwrap_or(json!({})) },
            })
            .collect()
    }

    /// The assistant message as the provider wants it back in the history.
    fn message(&self, wire: Wire) -> Value {
        let calls = self.calls();
        match wire {
            Wire::Gemini => {
                let mut parts = Vec::new();
                if !self.text.is_empty() {
                    parts.push(json!({ "text": self.text }));
                }
                parts.extend(self.gemini_parts.iter().cloned());
                if parts.is_empty() {
                    parts.push(json!({ "text": "" }));
                }
                json!({ "role": "model", "parts": parts })
            }
            Wire::OpenAi => {
                let mut m = json!({ "role": "assistant", "content": if self.text.is_empty() { Value::Null } else { json!(self.text) } });
                if !calls.is_empty() {
                    m["tool_calls"] = calls
                        .iter()
                        .map(|c| json!({ "id": c.id, "type": "function", "function": { "name": c.name, "arguments": c.args.to_string() } }))
                        .collect();
                }
                m
            }
            Wire::Anthropic => {
                let mut blocks = Vec::new();
                if !self.text.is_empty() {
                    blocks.push(json!({ "type": "text", "text": self.text }));
                }
                blocks.extend(calls.iter().map(|c| json!({ "type": "tool_use", "id": c.id, "name": c.name, "input": c.args })));
                if blocks.is_empty() {
                    blocks.push(json!({ "type": "text", "text": "…" }));
                }
                json!({ "role": "assistant", "content": blocks })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> Vec<Value> {
        vec![json!({ "name": "plugin_music", "description": "Music", "inputSchema": {
            "type": "object", "additionalProperties": false,
            "properties": { "args": { "type": "array", "items": { "type": "string" } } } } })]
    }

    #[test]
    fn tools_are_translated_per_provider() {
        let g = Convo::new(Wire::Gemini, "", "", "sys", "hi", tools()).body("gemini-3.5-flash");
        let decl = &g["tools"][0]["functionDeclarations"][0];
        assert_eq!(decl["name"], "plugin_music");
        assert!(decl["parameters"].get("additionalProperties").is_none());
        let o = Convo::new(Wire::OpenAi, "u", "Groq", "sys", "hi", tools()).body("m");
        assert_eq!(o["tools"][0]["function"]["parameters"]["type"], "object");
        assert_eq!(o["messages"][0]["role"], "system");
        let mut a = Convo::new(Wire::Anthropic, "", "", "sys", "hi", tools());
        a.final_round();
        let a = a.body("m");
        assert_eq!(a["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(a["tool_choice"]["type"], "none");
        assert!(Convo::new(Wire::OpenAi, "u", "Groq", "sys", "hi", vec![]).body("m").get("tools").is_none());
    }

    #[test]
    fn streamed_tool_calls_are_collected_and_echoed() {
        let mut sink = |_: &str| {};
        // OpenAI/Groq: arguments arrive in pieces.
        let mut acc = Acc::default();
        acc.openai(&json!({ "choices": [{ "delta": { "content": "Okay." } }] }), &mut sink);
        acc.openai(&json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": "c1", "function": { "name": "plugin_music", "arguments": "{\"args\":" } }] } }] }), &mut sink);
        acc.openai(&json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "function": { "arguments": "[\"play\"]}" } }] } }] }), &mut sink);
        let calls = acc.calls();
        assert_eq!(calls[0].args["args"][0], "play");
        assert_eq!(acc.message(Wire::OpenAi)["tool_calls"][0]["id"], "c1");
        // Anthropic: tool_use block + input_json_delta.
        let mut acc = Acc::default();
        acc.anthropic(&json!({ "type": "content_block_start", "index": 1, "content_block": { "type": "tool_use", "id": "tu1", "name": "clock_action", "input": {} } }), &mut sink).unwrap();
        acc.anthropic(&json!({ "type": "content_block_delta", "index": 1, "delta": { "type": "input_json_delta", "partial_json": "{\"action\":\"in\"}" } }), &mut sink).unwrap();
        assert_eq!(acc.calls()[0].args["action"], "in");
        assert_eq!(acc.message(Wire::Anthropic)["content"][0]["type"], "tool_use");
        // Gemini: functionCall part kept verbatim with its thought signature.
        let mut acc = Acc::default();
        acc.gemini(&json!({ "candidates": [{ "content": { "parts": [{ "functionCall": { "name": "list_sessions", "args": {} }, "thoughtSignature": "sig" }] } }] }), &mut sink);
        assert_eq!(acc.calls()[0].name, "list_sessions");
        assert_eq!(acc.message(Wire::Gemini)["parts"][0]["thoughtSignature"], "sig");
    }

    /// Live round trip (needs a stored key): RELIE_WS=<workspace> cargo test live_tool_round_trip -- --ignored
    #[tokio::test]
    #[ignore]
    async fn live_tool_round_trip() {
        let ws = std::path::PathBuf::from(std::env::var("RELIE_WS").expect("RELIE_WS"));
        let model = std::env::var("RELIE_TALK_MODEL").unwrap_or_else(|_| "gemini-3.5-flash".into());
        let (key, _) = super::super::voice::resolve_api_key(&ws, "gemini").expect("gemini key");
        let tools = vec![json!({ "name": "plugin_music", "description": "Relie plugin tool music.ps1. Usage: music.ps1 status | play <query> | pause",
            "inputSchema": { "type": "object", "properties": { "args": { "type": "array", "items": { "type": "string" } } } } })];
        let mut c = Convo::new(Wire::Gemini, "", "", "You are a voice assistant. Use tools to act. Reply in one short sentence.", "What's playing right now?", tools);
        let mut said = String::new();
        let t = std::time::Instant::now();
        let (_, calls) = c.step(&key, &model, &mut |d: &str| said.push_str(d)).await.unwrap();
        eprintln!("step1 {:?}", t.elapsed());
        assert_eq!(calls.first().map(|c| c.name.as_str()), Some("plugin_music"), "said: {said}");
        eprintln!("call args: {}", calls[0].args);
        let res: Vec<_> = calls.into_iter().map(|c| (c, "exit 0. Now playing: Blue in Green by Miles Davis".to_string(), false)).collect();
        c.push_results(&res);
        let (r, calls2) = c.step(&key, &model, &mut |d: &str| said.push_str(d)).await.unwrap();
        eprintln!("reply: {} | tokens in {} out {}", r.text, r.input_tokens, r.output_tokens);
        assert!(calls2.is_empty() && r.text.to_lowercase().contains("blue"), "{}", r.text);
    }
}
