//! Launchpad shortcut rules: which links may be opened, and filling {blanks}.
use std::collections::HashMap;

/// Only these get opened. No file paths or executables: a shortcut can't be turned into "run this program".
pub const OPENABLE: &[&str] = &["https://", "http://", "music://", "musics://", "itmss://", "mailto:"];

pub fn openable(target: &str) -> bool {
    let t = target.trim().to_ascii_lowercase();
    OPENABLE.iter().any(|p| t.starts_with(p)) && !t.contains(['\n', '\r', '"'])
}

/// Replace {name} blanks with values. URL-encodes values for url shortcuts so "Cartagena, CO" stays one parameter.
/// Errors on any blank left unfilled.
pub fn fill(template: &str, values: &HashMap<String, String>, for_url: bool) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start..].find('}') else { break };
        let name = &rest[start + 1..start + len];
        let v = values.get(name).map(|v| v.trim()).filter(|v| !v.is_empty()).ok_or_else(|| format!("Fill in {{{name}}}"))?;
        out.push_str(&rest[..start]);
        if for_url {
            for b in v.bytes() {
                match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
                    _ => out.push_str(&format!("%{b:02X}")),
                }
            }
        } else {
            out.push_str(v);
        }
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_links_are_openable() {
        for ok in ["https://airbnb.com", "HTTP://x.y", "music://music.apple.com/x", "mailto:me@x.com"] {
            assert!(openable(ok), "{ok}");
        }
        for no in ["C:\\Windows\\System32\\calc.exe", "file:///C:/x", "calc", "powershell -c x", "javascript:alert(1)", "https://x\"&calc"] {
            assert!(!openable(no), "{no}");
        }
    }

    #[test]
    fn fills_blanks() {
        let v: HashMap<String, String> = [("city".to_string(), "Cartagena, CO".to_string()), ("guests".to_string(), "2".to_string())].into();
        assert_eq!(
            fill("https://www.airbnb.com/s/{city}/homes?adults={guests}", &v, true).unwrap(),
            "https://www.airbnb.com/s/Cartagena%2C%20CO/homes?adults=2"
        );
        assert_eq!(fill("Find flights to {city}", &v, false).unwrap(), "Find flights to Cartagena, CO");
        assert!(fill("https://x/{missing}", &v, true).is_err());
        // a value can't smuggle in a different scheme: it's encoded, and the prefix stays the template's
        let evil: HashMap<String, String> = [("q".to_string(), "\"&calc".to_string())].into();
        assert_eq!(fill("https://x/?q={q}", &evil, true).unwrap(), "https://x/?q=%22%26calc");
    }
}
