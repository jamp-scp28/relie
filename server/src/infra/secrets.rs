//! The API's launch token: random per start, written with the port to workspace/secrets/api.json for the UI's proxy
//! and for tools run by hand. Agents and their tools get a separate, narrower agent token as RELIE_TOKEN (guard.rs).
use std::path::Path;

/// 24 random bytes, hex: a launch token (master or agent).
pub fn random_token() -> String {
    let mut b = [0u8; 24];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).expect("system RNG");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn write_api_access(ws: &Path, port: u16) -> std::io::Result<String> {
    let token = std::env::var("RELIE_TOKEN").ok().filter(|t| t.len() >= 16).unwrap_or_else(random_token);
    let dir = ws.join("secrets");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("api.json"), serde_json::json!({ "port": port, "token": token }).to_string())?;
    Ok(token)
}
