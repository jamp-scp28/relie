//! Linked folders (@name → a folder on disk).
use rusqlite::{params, Connection};
use serde_json::{json, Value};

// ---------- links ----------
pub fn list_links(c: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut st = c.prepare("SELECT name, path, created_at FROM links ORDER BY name")?;
    let rows = st.query_map([], |r| {
        Ok(json!({ "name": r.get::<_, String>(0)?, "path": r.get::<_, String>(1)?, "createdAt": r.get::<_, String>(2)? }))
    })?;
    rows.collect()
}

/// false when the name is taken.
pub fn add_link(c: &Connection, name: &str, path: &str, now: &str) -> rusqlite::Result<bool> {
    Ok(c.execute("INSERT OR IGNORE INTO links (name, path, created_at) VALUES (?1, ?2, ?3)", params![name, path, now])? == 1)
}

pub fn delete_link(c: &Connection, name: &str) -> rusqlite::Result<bool> {
    Ok(c.execute("DELETE FROM links WHERE name = ?1", [name])? == 1)
}

pub fn get_link(c: &Connection, name: &str) -> rusqlite::Result<Option<String>> {
    let mut st = c.prepare("SELECT path FROM links WHERE name = ?1")?;
    let mut rows = st.query_map([name], |r| r.get(0))?;
    rows.next().transpose()
}

/// {name: path} for the registered links among `paths` (a session's folders), for the RELIE_LINKS env var.
pub fn links_json_for(c: &Connection, paths: &[String]) -> rusqlite::Result<String> {
    let mut map = serde_json::Map::new();
    for l in list_links(c)? {
        if paths.iter().any(|p| Some(p.as_str()) == l["path"].as_str()) {
            map.insert(l["name"].as_str().unwrap_or_default().to_string(), l["path"].clone());
        }
    }
    Ok(Value::Object(map).to_string())
}

/// {name: path} for all registered links, for the RELIE_LINKS env var.
pub fn all_links_json(c: &Connection) -> rusqlite::Result<String> {
    let mut map = serde_json::Map::new();
    for l in list_links(c)? {
        map.insert(l["name"].as_str().unwrap_or_default().to_string(), l["path"].clone());
    }
    Ok(Value::Object(map).to_string())
}

/// (name, path) for the given names that are registered links; unknown names are skipped.
pub fn links_named(c: &Connection, names: &[String]) -> rusqlite::Result<Vec<(String, String)>> {
    let mut st = c.prepare("SELECT name, path FROM links WHERE name = ?1 COLLATE NOCASE")?;
    let mut out = Vec::new();
    for n in names {
        if let Some(row) = st.query_map([n], |r| Ok((r.get(0)?, r.get(1)?)))?.next() {
            out.push(row?);
        }
    }
    Ok(out)
}
