//! Study cards: the cards file format, cloze gaps, answer matching and spaced-repetition scheduling.

#[derive(Debug, Default, PartialEq)]
pub struct Parsed {
    pub id: String,
    pub kind: String,
    pub q: String,
    pub a: String,
    pub note: String,
}

/// Cards file format (one card per "### " heading; Q/A/Note may span lines):
/// ```text
/// ### it-greet-01 · recall
/// Q: Buongiorno
/// A: Good morning
/// Note: until early afternoon; after that "Buonasera"
///
/// ### it-greet-02 · cloze
/// Q: {{Ciao}}, come stai?
/// ```
/// A cloze's answer is the text in {{ }} unless an A: line says otherwise.
pub fn parse(text: &str) -> Vec<Parsed> {
    let mut out = Vec::new();
    let mut cur: Option<Parsed> = None;
    let mut field = 0; // 1 q, 2 a, 3 note
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("### ") {
            out.extend(cur.take());
            let (id, kind) = h.split_once(['·', '|']).unwrap_or((h, "recall"));
            cur = Some(Parsed { id: id.trim().into(), kind: kind.trim().to_lowercase(), ..Default::default() });
            field = 0;
            continue;
        }
        if line.starts_with("# ") || line.starts_with("## ") {
            out.extend(cur.take()); // a section heading ends the card
            continue;
        }
        let Some(c) = cur.as_mut() else { continue };
        let (f, rest) = match line {
            l if l.starts_with("Q:") => (1, &l[2..]),
            l if l.starts_with("A:") => (2, &l[2..]),
            l if l.starts_with("Note:") => (3, &l[5..]),
            l => (field, l),
        };
        field = f;
        let target = match f {
            1 => &mut c.q,
            2 => &mut c.a,
            3 => &mut c.note,
            _ => continue,
        };
        target.push('\n');
        target.push_str(rest);
    }
    out.extend(cur);
    for c in &mut out {
        for f in [&mut c.q, &mut c.a, &mut c.note] {
            *f = f.trim().to_string();
        }
        if c.kind == "cloze" && c.a.is_empty() {
            c.a = cloze_answers(&c.q).join(" … ");
        }
    }
    out.retain(|c| !c.id.is_empty() && !c.q.is_empty() && !c.a.is_empty());
    out
}

pub fn cloze_answers(q: &str) -> Vec<String> {
    q.split("{{").skip(1).filter_map(|p| p.split_once("}}").map(|(a, _)| a.trim().to_string())).collect()
}

/// The question as shown: cloze gaps become "____".
pub fn masked(q: &str) -> String {
    let mut out = String::new();
    let mut rest = q;
    while let Some((before, after)) = rest.split_once("{{") {
        out.push_str(before);
        out.push_str("____");
        rest = after.split_once("}}").map_or("", |(_, r)| r);
    }
    out + rest
}

/// Typed answers match ignoring case, accents-as-typed, extra spaces and end punctuation.
pub fn same(a: &str, b: &str) -> bool {
    let n = |s: &str| s.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(|c: char| c.is_ascii_punctuation() || c == '¿' || c == '¡').to_string();
    n(a) == n(b)
}

/// SM-2 style scheduling. grade: 1 again, 2 hard, 3 good, 4 easy. Returns (interval days, ease, reps, lapses, due in s).
/// ponytail: SM-2, not FSRS; swap in FSRS (card_state already keeps reps/lapses/ease) if reviews feel badly timed.
pub fn schedule(prev: Option<(f64, f64, i64, i64)>, grade: i64) -> (f64, f64, i64, i64, i64) {
    let (iv, ease, reps, lapses) = prev.unwrap_or((0.0, 2.5, 0, 0));
    if grade <= 1 {
        // back in a minute: later in this session (it's re-queued), or first thing next session
        return (0.0, (ease - 0.2).max(1.3), 0, lapses + i64::from(reps > 0), 60);
    }
    let ease = (ease + match grade { 2 => -0.15, 4 => 0.15, _ => 0.0 }).max(1.3);
    let iv = match (reps, grade) {
        (0, 4) => 4.0,
        (0, _) => 1.0,
        (1, 2) => 2.0,
        (1, 3) => 3.0,
        (1, _) => 6.0,
        (_, 2) => (iv * 1.2).max(iv + 1.0),
        (_, 3) => iv * ease,
        _ => iv * ease * 1.3,
    };
    (iv, ease, reps + 1, lapses, (iv * 86_400.0) as i64)
}

/// The next unit number in a subject's sources/ ("01-greetings.md", "02-numbers.pdf" → 3): sources are learned in
/// that order, so a new one goes last.
pub fn next_unit<'a>(names: impl IntoIterator<Item = &'a str>) -> u32 {
    names.into_iter().filter_map(|n| n.split_once('-')?.0.parse::<u32>().ok()).max().unwrap_or(0) + 1
}

/// A subject name: letters, digits, spaces and dashes, 1-40 characters (it's a folder name and shows in the hub).
pub fn valid_subject(name: &str) -> bool {
    let n = name.trim();
    (1..=40).contains(&n.chars().count()) && n.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cards() {
        let cards = parse(
            "# Cards: greetings\n\n### g1 · recall\nQ: Buongiorno\nA: Good morning\nNote: until early\nafternoon\n\n\
             ### g2 · cloze\nQ: {{Ciao}}, come {{stai}}?\n\n### broken · recall\nQ: no answer\n\n## Notes\nnot a card",
        );
        assert_eq!(cards.len(), 2);
        assert_eq!((cards[0].id.as_str(), cards[0].a.as_str(), cards[0].note.as_str()), ("g1", "Good morning", "until early\nafternoon"));
        assert_eq!((cards[1].kind.as_str(), cards[1].a.as_str()), ("cloze", "Ciao … stai"));
        assert_eq!(masked(&cards[1].q), "____, come ____?");
        assert!(same(" CIAO! ", "ciao") && !same("ciao", "hola"));
    }

    #[test]
    fn units_and_subjects() {
        assert_eq!(next_unit(["01-greetings.md", "02-numbers.pdf", "notes.txt"]), 3);
        assert_eq!(next_unit(Vec::<&str>::new()), 1);
        assert!(valid_subject("Italian A1") && valid_subject("Git") && !valid_subject("../x") && !valid_subject(""));
    }

    #[test]
    fn schedules() {
        let (iv, _, reps, _, wait) = schedule(None, 3);
        assert_eq!((iv, reps, wait), (1.0, 1, 86_400));
        let s1 = schedule(Some((1.0, 2.5, 1, 0)), 3);
        assert_eq!(s1.0, 3.0);
        let s2 = schedule(Some((s1.0, s1.1, s1.2, s1.3)), 3);
        assert_eq!(s2.0, 7.5); // 3 × 2.5
        let lapse = schedule(Some((s2.0, s2.1, s2.2, s2.3)), 1);
        assert_eq!((lapse.2, lapse.3, lapse.4), (0, 1, 60)); // relearn from scratch, one lapse, back in a minute
        assert!(schedule(None, 4).0 > schedule(None, 2).0);
    }
}
