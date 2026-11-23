//! A2UI v0.9 surfaces: small declarative UIs (cards, forms, pickers) an agent shows the user. The agent sends
//! server→client messages (`createSurface`, `updateComponents`, `updateDataModel`, `deleteSurface`); Relie keeps the
//! latest state of each surface here so a UI that (re)connects can rebuild it, and fans every message out on the
//! event stream as `{"type":"a2ui","session":..,"message":..}`. The user's clicks come back as A2UI `action`
//! messages: they are queued on the surface for its owner (a session, the talking agent) and announced as
//! `{"type":"a2ui_action",..}`. The UI side lives in ui/lib/a2ui/.
//!
//! The store is process-wide (like guide/talking state): one local user, a handful of live surfaces.
use super::{bad, emit, AppState, Error, Result};
use serde_json::{json, Map, Value};
use std::{
    collections::VecDeque,
    sync::{Mutex, OnceLock},
};

pub const VERSION: &str = "v0.9";
/// Relie's catalog id when the agent doesn't name one (basic catalog + Relie's own components).
pub const DEFAULT_CATALOG: &str = "relie";

const MAX_SURFACES: usize = 64;
const MAX_COMPONENTS: usize = 500;
const MAX_ACTIONS: usize = 50;
const MAX_ID: usize = 128;

#[derive(Debug, Clone)]
pub struct Surface {
    pub id: String,
    /// Who drives it: a session id, "talk" for the talking agent; None = nobody in particular.
    pub owner: Option<String>,
    pub catalog_id: String,
    pub theme: Option<Value>,
    pub send_data_model: bool,
    /// Flat adjacency list, in first-seen order; `updateComponents` upserts by `id`.
    pub components: Vec<Value>,
    pub data: Value,
    /// User actions not yet taken by the owner, oldest first.
    pub actions: VecDeque<Value>,
    /// Bumped on every change (UI can ignore stale snapshots).
    pub rev: u64,
}

impl Surface {
    fn new(id: &str, owner: Option<String>) -> Self {
        Surface {
            id: id.into(),
            owner,
            catalog_id: DEFAULT_CATALOG.into(),
            theme: None,
            send_data_model: false,
            components: Vec::new(),
            data: json!({}),
            actions: VecDeque::new(),
            rev: 0,
        }
    }

    /// The surface as JSON for the UI: its state plus the messages that rebuild it from nothing.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "owner": self.owner,
            "catalogId": self.catalog_id,
            "rev": self.rev,
            "pendingActions": self.actions.len(),
            "messages": self.replay(),
        })
    }

    /// createSurface + updateComponents + updateDataModel, ready to feed the UI's reducer.
    pub fn replay(&self) -> Vec<Value> {
        let mut create = json!({ "surfaceId": self.id, "catalogId": self.catalog_id });
        if let Some(t) = &self.theme {
            create["theme"] = t.clone();
        }
        if self.send_data_model {
            create["sendDataModel"] = json!(true);
        }
        let mut out = vec![json!({ "version": VERSION, "createSurface": create })];
        if !self.components.is_empty() {
            out.push(json!({ "version": VERSION, "updateComponents": { "surfaceId": self.id, "components": self.components } }));
        }
        if self.data.as_object().is_none_or(|m| !m.is_empty()) {
            out.push(json!({ "version": VERSION, "updateDataModel": { "surfaceId": self.id, "path": "/", "value": self.data } }));
        }
        out
    }
}

/// Every live surface, oldest first. Pure state, no I/O: the functions below wrap it with events.
#[derive(Default)]
pub struct Store {
    surfaces: Vec<Surface>,
}

/// What applying one server message did.
#[derive(Debug, PartialEq)]
pub enum Applied {
    Created(String),
    Updated(String),
    Deleted(String),
}

impl Store {
    pub fn get(&self, id: &str) -> Option<&Surface> {
        self.surfaces.iter().find(|x| x.id == id)
    }

    fn get_mut(&mut self, id: &str) -> Result<&mut Surface> {
        self.surfaces.iter_mut().find(|x| x.id == id).ok_or_else(|| Error::NotFound(format!("no surface {id}")))
    }

    pub fn list(&self, owner: Option<&str>) -> Vec<&Surface> {
        self.surfaces.iter().filter(|x| owner.is_none_or(|o| x.owner.as_deref() == Some(o))).collect()
    }

    /// Applies one A2UI server→client message. `owner` only matters for `createSurface`.
    pub fn apply(&mut self, owner: Option<&str>, msg: &Value) -> Result<Applied> {
        check_version(msg)?;
        let obj = msg.as_object().ok_or_else(|| bad("an A2UI message is a JSON object"))?;
        let kinds: Vec<&str> =
            ["createSurface", "updateComponents", "updateDataModel", "deleteSurface"].into_iter().filter(|k| obj.contains_key(*k)).collect();
        let [kind] = kinds[..] else {
            return Err(bad("an A2UI message holds exactly one of createSurface, updateComponents, updateDataModel, deleteSurface"));
        };
        let body = &msg[kind];
        let id = surface_id(body)?;
        match kind {
            "createSurface" => {
                let catalog = body.get("catalogId").and_then(Value::as_str).unwrap_or(DEFAULT_CATALOG).to_string();
                let theme = body.get("theme").filter(|t| t.is_object()).cloned();
                let send_data_model = body.get("sendDataModel").and_then(Value::as_bool).unwrap_or(false);
                // Re-creating an id resets it (A2UI: createSurface starts a fresh surface).
                let rev = self.get(&id).map_or(0, |x| x.rev + 1);
                self.surfaces.retain(|x| x.id != id);
                if self.surfaces.len() >= MAX_SURFACES {
                    // Drop the oldest: an abandoned card shouldn't block new ones.
                    self.surfaces.remove(0);
                }
                let mut sf = Surface::new(&id, owner.map(str::to_string));
                sf.catalog_id = catalog;
                sf.theme = theme;
                sf.send_data_model = send_data_model;
                sf.rev = rev;
                self.surfaces.push(sf);
                Ok(Applied::Created(id))
            }
            "updateComponents" => {
                let comps = body.get("components").and_then(Value::as_array).ok_or_else(|| bad("updateComponents.components must be an array"))?;
                for c in comps {
                    check_component(c)?;
                }
                let sf = self.get_mut(&id)?;
                for c in comps {
                    let cid = c["id"].as_str().unwrap_or_default();
                    match sf.components.iter_mut().find(|x| x["id"].as_str() == Some(cid)) {
                        Some(slot) => *slot = c.clone(),
                        None => sf.components.push(c.clone()),
                    }
                }
                if sf.components.len() > MAX_COMPONENTS {
                    return Err(Error::Unprocessable(format!("surface {id} has more than {MAX_COMPONENTS} components")));
                }
                sf.rev += 1;
                Ok(Applied::Updated(id))
            }
            "updateDataModel" => {
                let path = body.get("path").and_then(Value::as_str).unwrap_or("/").to_string();
                let tokens = parse_pointer(&path)?;
                let sf = self.get_mut(&id)?;
                match body.get("value") {
                    Some(v) => set_pointer(&mut sf.data, &tokens, v.clone())?,
                    None => delete_pointer(&mut sf.data, &tokens),
                }
                sf.rev += 1;
                Ok(Applied::Updated(id))
            }
            _ => {
                let n = self.surfaces.len();
                self.surfaces.retain(|x| x.id != id);
                if self.surfaces.len() == n {
                    return Err(Error::NotFound(format!("no surface {id}")));
                }
                Ok(Applied::Deleted(id))
            }
        }
    }

    /// Queues a client→server `action` message on its surface. Returns the normalized action.
    pub fn action(&mut self, id: &str, msg: &Value) -> Result<Value> {
        check_version(msg)?;
        let a = msg.get("action").filter(|a| a.is_object()).ok_or_else(|| bad("missing action"))?;
        let name = a.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).ok_or_else(|| bad("action.name is required"))?;
        if let Some(sid) = a.get("surfaceId").and_then(Value::as_str) {
            if sid != id {
                return Err(bad(format!("action.surfaceId {sid} doesn't match surface {id}")));
            }
        }
        let sf = self.get_mut(id)?;
        let mut out = json!({
            "version": VERSION,
            "action": {
                "name": name,
                "surfaceId": id,
                "sourceComponentId": a.get("sourceComponentId").and_then(Value::as_str).unwrap_or(""),
                "timestamp": a.get("timestamp").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| chrono::Utc::now().to_rfc3339()),
                "context": a.get("context").filter(|c| c.is_object()).cloned().unwrap_or_else(|| json!({})),
            },
        });
        if sf.send_data_model {
            out["dataModel"] = msg.get("dataModel").cloned().unwrap_or_else(|| sf.data.clone());
        }
        if sf.actions.len() >= MAX_ACTIONS {
            sf.actions.pop_front();
        }
        sf.actions.push_back(out.clone());
        Ok(out)
    }

    /// Hands the owner its queued actions (all surfaces it owns, or one), oldest first, and clears them.
    pub fn take_actions(&mut self, owner: Option<&str>, surface: Option<&str>) -> Vec<Value> {
        self.surfaces
            .iter_mut()
            .filter(|x| owner.is_none_or(|o| x.owner.as_deref() == Some(o)) && surface.is_none_or(|id| x.id == id))
            .flat_map(|x| x.actions.drain(..).collect::<Vec<_>>())
            .collect()
    }

    /// Removes every surface an owner drove (its session ended). Returns their ids.
    pub fn drop_owner(&mut self, owner: &str) -> Vec<String> {
        let gone: Vec<String> = self.surfaces.iter().filter(|x| x.owner.as_deref() == Some(owner)).map(|x| x.id.clone()).collect();
        self.surfaces.retain(|x| x.owner.as_deref() != Some(owner));
        gone
    }
}

fn check_version(msg: &Value) -> Result<()> {
    match msg.get("version").and_then(Value::as_str) {
        Some(VERSION) | None => Ok(()),
        Some(v) => Err(bad(format!("unsupported A2UI version {v} (Relie speaks {VERSION})"))),
    }
}

fn check_id(what: &str, v: Option<&Value>) -> Result<String> {
    let id = v.and_then(Value::as_str).ok_or_else(|| bad(format!("{what} is required")))?;
    if id.is_empty() || id.len() > MAX_ID || id.chars().any(|c| c.is_control()) {
        return Err(bad(format!("{what} must be 1-{MAX_ID} printable characters")));
    }
    Ok(id.to_string())
}

fn surface_id(body: &Value) -> Result<String> {
    check_id("surfaceId", body.get("surfaceId"))
}

fn check_component(c: &Value) -> Result<()> {
    check_id("component id", c.get("id"))?;
    match c.get("component").and_then(Value::as_str) {
        Some(t) if !t.is_empty() => Ok(()),
        _ => Err(bad(format!("component {} needs a \"component\" type", c["id"]))),
    }
}

// ── JSON Pointer (RFC 6901), same rules as ui/lib/a2ui/pointer.ts ────────────

/// "/" and "" both mean the whole document.
pub fn parse_pointer(p: &str) -> Result<Vec<String>> {
    if p.is_empty() || p == "/" {
        return Ok(Vec::new());
    }
    let rest = p.strip_prefix('/').ok_or_else(|| bad(format!("JSON Pointer must start with '/': {p}")))?;
    Ok(rest.split('/').map(|t| t.replace("~1", "/").replace("~0", "~")).collect())
}

/// Writes `v` at the pointer, creating objects on the way (arrays take an index or "-" to append).
pub fn set_pointer(doc: &mut Value, tokens: &[String], v: Value) -> Result<()> {
    let Some((last, parents)) = tokens.split_last() else {
        *doc = v;
        return Ok(());
    };
    let mut cur = doc;
    for t in parents {
        if !cur.is_object() && !cur.is_array() {
            *cur = Value::Object(Map::new());
        }
        cur = match cur {
            Value::Array(a) => {
                let i = array_index(t, a.len())?;
                if i == a.len() {
                    a.push(Value::Object(Map::new()));
                }
                &mut a[i]
            }
            Value::Object(m) => m.entry(t.clone()).or_insert_with(|| Value::Object(Map::new())),
            _ => unreachable!(),
        };
    }
    match cur {
        Value::Array(a) => {
            let i = array_index(last, a.len())?;
            if i == a.len() {
                a.push(v);
            } else {
                a[i] = v;
            }
        }
        Value::Object(m) => {
            m.insert(last.clone(), v);
        }
        other => {
            let mut m = Map::new();
            m.insert(last.clone(), v);
            *other = Value::Object(m);
        }
    }
    Ok(())
}

/// Removes the value at the pointer; a missing path is a no-op. The root resets to `{}`.
pub fn delete_pointer(doc: &mut Value, tokens: &[String]) {
    let Some((last, parents)) = tokens.split_last() else {
        *doc = json!({});
        return;
    };
    let mut cur = doc;
    for t in parents {
        let next = match cur {
            Value::Object(m) => m.get_mut(t),
            Value::Array(a) => t.parse::<usize>().ok().and_then(|i| a.get_mut(i)),
            _ => None,
        };
        let Some(n) = next else { return };
        cur = n;
    }
    match cur {
        Value::Object(m) => {
            m.remove(last);
        }
        Value::Array(a) => {
            if let Some(i) = last.parse::<usize>().ok().filter(|i| *i < a.len()) {
                a.remove(i);
            }
        }
        _ => {}
    }
}

fn array_index(t: &str, len: usize) -> Result<usize> {
    if t == "-" {
        return Ok(len);
    }
    match t.parse::<usize>() {
        Ok(i) if i <= len && (t == "0" || !t.starts_with('0')) => Ok(i),
        _ => Err(bad(format!("bad array index {t} (length {len})"))),
    }
}

// ── Use cases (store + events) ───────────────────────────────────────────────

fn store() -> &'static Mutex<Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Live surfaces for the UI (optionally only one owner's).
pub fn list(owner: Option<&str>) -> Value {
    json!(store().lock().unwrap().list(owner).into_iter().map(Surface::to_json).collect::<Vec<_>>())
}

pub fn get(id: &str) -> Result<Value> {
    store().lock().unwrap().get(id).map(Surface::to_json).ok_or_else(|| Error::NotFound(format!("no surface {id}")))
}

/// Snapshot of `(components, data, rev)` for a live surface, used by Telegram serialization.
pub fn snapshot(id: &str) -> Option<(Vec<Value>, Value, u64)> {
    store().lock().unwrap().get(id).map(|sf| (sf.components.clone(), sf.data.clone(), sf.rev))
}

/// Applies the agent's messages in order and streams each to the UI. Stops at the first bad one
/// (earlier ones stay applied, as they already reached the UI).
pub fn apply(s: &AppState, owner: Option<&str>, messages: &[Value]) -> Result<Value> {
    if messages.is_empty() {
        return Err(bad("no A2UI messages"));
    }
    let mut touched = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        let done = store().lock().unwrap().apply(owner, m).map_err(|e| match e {
            Error::Bad(x) => bad(format!("message {i}: {x}")),
            other => other,
        })?;
        // The owner recorded on the surface is the one that counts (an update may come without it).
        let id = match &done {
            Applied::Created(id) | Applied::Updated(id) | Applied::Deleted(id) => id.clone(),
        };
        let surface_owner = match &done {
            Applied::Deleted(_) => owner.map(str::to_string),
            _ => store().lock().unwrap().get(&id).and_then(|x| x.owner.clone()),
        };
        let mut m = m.clone();
        m["version"] = json!(VERSION);
        emit(s, json!({ "type": "a2ui", "session": surface_owner, "message": m }));
        if !touched.contains(&id) {
            touched.push(id);
        }
    }
    Ok(json!({ "ok": true, "surfaces": touched }))
}

/// The user acted on a surface (button, form submit): queue it for the owner and announce it.
pub fn action(s: &AppState, id: &str, msg: &Value) -> Result<Value> {
    let (action, owner) = {
        let mut st = store().lock().unwrap();
        let a = st.action(id, msg)?;
        (a, st.get(id).and_then(|x| x.owner.clone()))
    };
    emit(s, json!({ "type": "a2ui_action", "session": owner, "surfaceId": id, "message": action }));
    Ok(json!({ "ok": true, "owner": owner, "action": action }))
}

/// The owner collects what the user did since last time.
pub fn take_actions(owner: Option<&str>, surface: Option<&str>) -> Vec<Value> {
    store().lock().unwrap().take_actions(owner, surface)
}

/// Deletes one surface (the user dismissed it) and tells the UI.
pub fn delete(s: &AppState, id: &str) -> Result<Value> {
    apply(s, None, &[json!({ "version": VERSION, "deleteSurface": { "surfaceId": id } })])
}

/// A session ended: its surfaces go with it.
pub fn drop_owner(s: &AppState, owner: &str) {
    let gone = store().lock().unwrap().drop_owner(owner);
    for id in gone {
        emit(s, json!({ "type": "a2ui", "session": owner, "message": { "version": VERSION, "deleteSurface": { "surfaceId": id } } }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create(id: &str) -> Value {
        json!({ "version": "v0.9", "createSurface": { "surfaceId": id, "catalogId": "relie", "sendDataModel": true } })
    }

    #[test]
    fn create_update_replay_delete() {
        let mut st = Store::default();
        assert_eq!(st.apply(Some("sess-1"), &create("s1")).unwrap(), Applied::Created("s1".into()));
        st.apply(None, &json!({ "version": "v0.9", "updateComponents": { "surfaceId": "s1", "components": [
            { "id": "root", "component": "Column", "children": ["t"] },
            { "id": "t", "component": "Text", "text": "hi" },
        ]}}))
        .unwrap();
        // upsert keeps order, replaces in place
        st.apply(None, &json!({ "updateComponents": { "surfaceId": "s1", "components": [{ "id": "t", "component": "Text", "text": "bye" }] }}))
            .unwrap();
        st.apply(None, &json!({ "updateDataModel": { "surfaceId": "s1", "path": "/form/email", "value": "a@b.c" }})).unwrap();
        let sf = st.get("s1").unwrap();
        assert_eq!(sf.owner.as_deref(), Some("sess-1"));
        assert_eq!(sf.components.len(), 2);
        assert_eq!(sf.components[1]["text"], "bye");
        assert_eq!(sf.data, json!({ "form": { "email": "a@b.c" } }));
        assert_eq!(sf.rev, 3);
        let r = sf.replay();
        assert_eq!(r.len(), 3);
        assert!(r[0]["createSurface"]["sendDataModel"].as_bool().unwrap());
        assert_eq!(st.list(Some("sess-1")).len(), 1);
        assert_eq!(st.list(Some("other")).len(), 0);
        assert_eq!(st.apply(None, &json!({ "deleteSurface": { "surfaceId": "s1" } })).unwrap(), Applied::Deleted("s1".into()));
        assert!(st.get("s1").is_none());
    }

    #[test]
    fn rejects_bad_messages() {
        let mut st = Store::default();
        assert!(matches!(st.apply(None, &json!({ "version": "v0.8", "createSurface": { "surfaceId": "x" } })), Err(Error::Bad(_))));
        assert!(matches!(st.apply(None, &json!({ "createSurface": {} })), Err(Error::Bad(_))));
        assert!(matches!(st.apply(None, &json!({ "foo": 1 })), Err(Error::Bad(_))));
        assert!(matches!(
            st.apply(None, &json!({ "createSurface": { "surfaceId": "a" }, "deleteSurface": { "surfaceId": "a" } })),
            Err(Error::Bad(_))
        ));
        assert!(matches!(st.apply(None, &json!({ "updateDataModel": { "surfaceId": "nope", "value": 1 } })), Err(Error::NotFound(_))));
        st.apply(None, &create("a")).unwrap();
        assert!(matches!(
            st.apply(None, &json!({ "updateComponents": { "surfaceId": "a", "components": [{ "id": "x" }] } })),
            Err(Error::Bad(_))
        ));
    }

    #[test]
    fn data_model_pointer_ops() {
        let mut d = json!({});
        set_pointer(&mut d, &parse_pointer("/a~1b/c~0d").unwrap(), json!(1)).unwrap();
        assert_eq!(d, json!({ "a/b": { "c~d": 1 } }));
        set_pointer(&mut d, &parse_pointer("/list").unwrap(), json!([])).unwrap();
        set_pointer(&mut d, &parse_pointer("/list/-").unwrap(), json!("x")).unwrap();
        set_pointer(&mut d, &parse_pointer("/list/0").unwrap(), json!("y")).unwrap();
        assert_eq!(d["list"], json!(["y"]));
        assert!(set_pointer(&mut d, &parse_pointer("/list/5").unwrap(), json!(0)).is_err());
        delete_pointer(&mut d, &parse_pointer("/list/0").unwrap());
        delete_pointer(&mut d, &parse_pointer("/missing/deep").unwrap());
        assert_eq!(d["list"], json!([]));
        set_pointer(&mut d, &parse_pointer("/").unwrap(), json!({ "z": 2 })).unwrap();
        assert_eq!(d, json!({ "z": 2 }));
        delete_pointer(&mut d, &[]);
        assert_eq!(d, json!({}));
        assert!(parse_pointer("nope").is_err());
    }

    #[test]
    fn actions_queue_and_take() {
        let mut st = Store::default();
        st.apply(Some("talk"), &create("s")).unwrap();
        st.apply(None, &json!({ "updateDataModel": { "surfaceId": "s", "value": { "pick": "b" } } })).unwrap();
        assert!(st.action("s", &json!({ "action": { "surfaceId": "other", "name": "go" } })).is_err());
        assert!(st.action("s", &json!({ "action": { "surfaceId": "s" } })).is_err());
        assert!(matches!(st.action("nope", &json!({ "action": { "name": "go" } })), Err(Error::NotFound(_))));
        let a = st.action("s", &json!({ "version": "v0.9", "action": { "name": "submit", "surfaceId": "s", "sourceComponentId": "btn", "context": { "k": 1 } } })).unwrap();
        assert_eq!(a["action"]["name"], "submit");
        assert_eq!(a["dataModel"], json!({ "pick": "b" }), "sendDataModel falls back to the server's copy");
        assert!(a["action"]["timestamp"].as_str().is_some());
        assert_eq!(st.take_actions(Some("someone-else"), None).len(), 0);
        assert_eq!(st.take_actions(Some("talk"), None).len(), 1);
        assert_eq!(st.take_actions(Some("talk"), None).len(), 0);
        assert_eq!(st.drop_owner("talk"), vec!["s".to_string()]);
        assert!(st.get("s").is_none());
    }

    #[test]
    fn recreate_resets_and_cap_drops_oldest() {
        let mut st = Store::default();
        st.apply(None, &create("s")).unwrap();
        st.apply(None, &json!({ "updateDataModel": { "surfaceId": "s", "value": { "a": 1 } } })).unwrap();
        st.apply(None, &create("s")).unwrap();
        assert_eq!(st.get("s").unwrap().data, json!({}));
        assert_eq!(st.get("s").unwrap().rev, 2);
        for i in 0..MAX_SURFACES {
            st.apply(None, &create(&format!("n{i}"))).unwrap();
        }
        assert_eq!(st.surfaces.len(), MAX_SURFACES);
        assert!(st.get("s").is_none());
    }
}
