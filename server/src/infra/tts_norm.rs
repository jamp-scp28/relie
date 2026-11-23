//! Pre-phonemization text normalizer for Kokoro TTS (English & Spanish).
//! Expands times, time ranges, percentages, decimals, and numbers into spoken words
//! so G2P (especially `spanish_to_phonemes` which drops digits/dashes) speaks them clearly.

pub fn normalize_tts_text(input: &str, is_es: bool) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() * 2);
    let mut i = 0;

    while i < chars.len() {
        // 1. Try time or time range starting at i (e.g. "9:00 AM - 5:00 PM", "09:00–17:00", "9 AM - 5 PM")
        if let Some((spoken, next_i)) = try_parse_time_or_range(&chars, i, is_es) {
            push_spaced(&mut out, &spoken);
            i = next_i;
            continue;
        }

        // 2. Negative sign before a digit (not preceded by alphanumeric)
        if is_dash(chars[i])
            && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit())
            && (i == 0 || matches!(chars[i - 1], ' ' | '\t' | '\n' | '(' | '[' | '=' | ':'))
        {
            if let Some((num_spoken, next_i)) = try_parse_number(&chars, i + 1, is_es) {
                push_spaced(&mut out, if is_es { "menos" } else { "minus" });
                push_spaced(&mut out, &num_spoken);
                i = next_i;
                continue;
            }
        }

        // 3. Number (integer, comma-formatted integer, decimal, or percentage)
        if chars[i].is_ascii_digit() {
            if let Some((num_spoken, next_i)) = try_parse_number(&chars, i, is_es) {
                push_spaced(&mut out, &num_spoken);
                i = next_i;
                continue;
            }
        }

        out.push(chars[i]);
        i += 1;
    }

    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn push_spaced(out: &mut String, s: &str) {
    if !out.is_empty() && !out.ends_with(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | '"')) {
        out.push(' ');
    }
    out.push_str(s);
}

fn is_dash(c: char) -> bool {
    matches!(c, '-' | '–' | '—' | '−')
}

#[derive(Clone, Copy)]
enum Meridiem {
    Am,
    Pm,
}

struct ParsedTime {
    hour: u32,
    minute: u32,
    meridiem: Option<Meridiem>,
}

fn try_parse_time_or_range(chars: &[char], start: usize, is_es: bool) -> Option<(String, usize)> {
    let (t1, after_t1) = try_parse_single_time(chars, start)?;
    let mut idx = after_t1;
    while idx < chars.len() && chars[idx] == ' ' {
        idx += 1;
    }

    // Check for range separator: "-", "–", "—"
    if idx < chars.len() && is_dash(chars[idx]) {
        let mut idx2 = idx + 1;
        while idx2 < chars.len() && chars[idx2] == ' ' {
            idx2 += 1;
        }
        if let Some((t2, after_t2)) = try_parse_single_time(chars, idx2) {
            let conn = if is_es { "a" } else { "to" };
            let spoken = format!("{} {conn} {}", format_time(&t1, is_es), format_time(&t2, is_es));
            return Some((spoken, after_t2));
        }
    }

    Some((format_time(&t1, is_es), after_t1))
}

fn try_parse_single_time(chars: &[char], start: usize) -> Option<(ParsedTime, usize)> {
    // Must not be attached to a preceding letter/digit
    if start > 0 && chars[start - 1].is_ascii_alphanumeric() {
        return None;
    }
    let mut i = start;
    let mut h_digits = 0u32;
    let mut hour = 0u32;
    while i < chars.len() && chars[i].is_ascii_digit() && h_digits < 2 {
        hour = hour * 10 + chars[i].to_digit(10)?;
        h_digits += 1;
        i += 1;
    }
    if h_digits == 0 || (i < chars.len() && chars[i].is_ascii_digit()) {
        return None;
    }

    let mut minute = 0u32;
    let mut has_colon = false;
    if i < chars.len() && chars[i] == ':' {
        if i + 2 >= chars.len() || !chars[i + 1].is_ascii_digit() || !chars[i + 2].is_ascii_digit() {
            return None;
        }
        // Reject things like 12:34:56 or 1:234
        if chars.get(i + 3).is_some_and(|c| c.is_ascii_digit() || *c == ':') {
            return None;
        }
        minute = chars[i + 1].to_digit(10)? * 10 + chars[i + 2].to_digit(10)?;
        if minute >= 60 {
            return None;
        }
        has_colon = true;
        i += 3;
    }

    // Check optional AM/PM (with optional space and optional dots: "AM", "a.m.", "PM", "p.m.")
    let mut m_idx = i;
    while m_idx < chars.len() && chars[m_idx] == ' ' {
        m_idx += 1;
    }
    let (meridiem, end_idx) = if let Some((m, after_m)) = parse_meridiem(chars, m_idx) {
        (Some(m), after_m)
    } else {
        (None, i)
    };

    // Without ':' we require AM/PM (so plain numbers like "9" aren't treated as times).
    if !has_colon && meridiem.is_none() {
        return None;
    }
    if meridiem.is_some() && !(1..=12).contains(&hour) {
        return None;
    }
    if meridiem.is_none() && hour >= 24 {
        return None;
    }

    Some((ParsedTime { hour, minute, meridiem }, end_idx))
}

fn parse_meridiem(chars: &[char], start: usize) -> Option<(Meridiem, usize)> {
    let slice: String = chars.get(start..start.saturating_add(4).min(chars.len()))?.iter().collect();
    let low = slice.to_ascii_lowercase();
    let (m, len) = if low.starts_with("a.m.") {
        (Meridiem::Am, 4)
    } else if low.starts_with("p.m.") {
        (Meridiem::Pm, 4)
    } else if low.starts_with("am") {
        (Meridiem::Am, 2)
    } else if low.starts_with("pm") {
        (Meridiem::Pm, 2)
    } else {
        return None;
    };
    let end = start + len;
    if chars.get(end).is_some_and(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some((m, end))
}

fn format_time(t: &ParsedTime, is_es: bool) -> String {
    if is_es {
        let h_word = if t.hour == 1 {
            "una".to_string()
        } else {
            u64_to_es(u64::from(t.hour))
        };
        let suffix = match t.meridiem {
            Some(Meridiem::Am) => " de la mañana",
            Some(Meridiem::Pm) => {
                if t.hour == 12 || t.hour < 7 {
                    " de la tarde"
                } else {
                    " de la noche"
                }
            }
            None => "",
        };
        if t.minute == 0 {
            if t.meridiem.is_some() {
                format!("{h_word}{suffix}")
            } else {
                format!("{h_word} horas")
            }
        } else if t.minute == 30 {
            format!("{h_word} y media{suffix}")
        } else {
            format!("{h_word} y {}{suffix}", u64_to_es(u64::from(t.minute)))
        }
    } else {
        let h_word = u64_to_en(u64::from(t.hour));
        match t.meridiem {
            Some(m) => {
                let mer = match m {
                    Meridiem::Am => "AM",
                    Meridiem::Pm => "PM",
                };
                if t.minute == 0 {
                    format!("{h_word} {mer}")
                } else if t.minute < 10 {
                    format!("{h_word} oh {} {mer}", u64_to_en(u64::from(t.minute)))
                } else {
                    format!("{h_word} {} {mer}", u64_to_en(u64::from(t.minute)))
                }
            }
            None => {
                if t.minute == 0 {
                    if t.hour == 0 {
                        "zero hundred".into()
                    } else if t.hour <= 12 {
                        format!("{h_word} o'clock")
                    } else {
                        format!("{h_word} hundred")
                    }
                } else if t.minute < 10 {
                    format!("{h_word} oh {}", u64_to_en(u64::from(t.minute)))
                } else {
                    format!("{h_word} {}", u64_to_en(u64::from(t.minute)))
                }
            }
        }
    }
}

fn try_parse_number(chars: &[char], start: usize, is_es: bool) -> Option<(String, usize)> {
    let mut i = start;
    let mut int_digits = String::new();
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() {
            int_digits.push(c);
            i += 1;
        } else if c == ','
            && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit())
            && chars.get(i + 2).is_some_and(|n| n.is_ascii_digit())
            && chars.get(i + 3).is_some_and(|n| n.is_ascii_digit())
            && !chars.get(i + 4).is_some_and(|n| n.is_ascii_digit())
        {
            i += 1;
        } else {
            break;
        }
    }
    if int_digits.is_empty() {
        return None;
    }

    let mut frac_digits = String::new();
    if i < chars.len() && chars[i] == '.' && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
        i += 1;
        while i < chars.len() && chars[i].is_ascii_digit() {
            frac_digits.push(chars[i]);
            i += 1;
        }
    }

    let mut is_percent = false;
    if i < chars.len() && chars[i] == '%' {
        is_percent = true;
        i += 1;
    }

    let int_word = if let Ok(n) = int_digits.parse::<u64>() {
        if n <= 999_999_999_999_999 {
            if is_es { u64_to_es(n) } else { u64_to_en(n) }
        } else {
            digits_to_words(&int_digits, is_es)
        }
    } else {
        digits_to_words(&int_digits, is_es)
    };

    let mut spoken = if frac_digits.is_empty() {
        int_word
    } else {
        let point = if is_es { "punto" } else { "point" };
        format!("{int_word} {point} {}", digits_to_words(&frac_digits, is_es))
    };

    if is_percent {
        spoken.push_str(if is_es { " por ciento" } else { " percent" });
    }
    Some((spoken, i))
}

fn digits_to_words(digits: &str, is_es: bool) -> String {
    digits
        .chars()
        .filter_map(|c| c.to_digit(10))
        .map(|d| if is_es { u64_to_es(u64::from(d)) } else { u64_to_en(u64::from(d)) })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn u64_to_en(n: u64) -> String {
    const ONES: &[&str] = &[
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
        "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen",
        "eighteen", "nineteen",
    ];
    const TENS: &[&str] = &[
        "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    if n < 20 {
        return ONES[n as usize].to_string();
    }
    if n < 100 {
        let (t, r) = (n / 10, n % 10);
        return if r == 0 {
            TENS[t as usize].to_string()
        } else {
            format!("{} {}", TENS[t as usize], ONES[r as usize])
        };
    }
    if n < 1_000 {
        let (h, r) = (n / 100, n % 100);
        return if r == 0 {
            format!("{} hundred", ONES[h as usize])
        } else {
            format!("{} hundred {}", ONES[h as usize], u64_to_en(r))
        };
    }
    const SCALES: &[(u64, &str)] = &[
        (1_000_000_000_000, "trillion"),
        (1_000_000_000, "billion"),
        (1_000_000, "million"),
        (1_000, "thousand"),
    ];
    for &(scale, label) in SCALES {
        if n >= scale {
            let (q, r) = (n / scale, n % scale);
            return if r == 0 {
                format!("{} {label}", u64_to_en(q))
            } else {
                format!("{} {label} {}", u64_to_en(q), u64_to_en(r))
            };
        }
    }
    unreachable!()
}

pub fn u64_to_es(n: u64) -> String {
    u64_to_es_inner(n, false)
}

fn u64_to_es_inner(n: u64, apocopate: bool) -> String {
    const ONES: &[&str] = &[
        "cero", "uno", "dos", "tres", "cuatro", "cinco", "seis", "siete", "ocho", "nueve",
        "diez", "once", "doce", "trece", "catorce", "quince", "dieciséis", "diecisiete",
        "dieciocho", "diecinueve",
    ];
    const TWENTIES: &[&str] = &[
        "veinte", "veintiuno", "veintidós", "veintitrés", "veinticuatro", "veinticinco",
        "veintiséis", "veintisiete", "veintiocho", "veintinueve",
    ];
    const TENS: &[&str] = &[
        "", "", "", "treinta", "cuarenta", "cincuenta", "sesenta", "setenta", "ochenta", "noventa",
    ];
    const HUNDREDS: &[&str] = &[
        "", "ciento", "doscientos", "trescientos", "cuatrocientos", "quinientos",
        "seiscientos", "setecientos", "ochocientos", "novecientos",
    ];

    if n == 1 && apocopate {
        return "un".into();
    }
    if n == 21 && apocopate {
        return "veintiún".into();
    }
    if n < 20 {
        return ONES[n as usize].to_string();
    }
    if n < 30 {
        return TWENTIES[(n - 20) as usize].to_string();
    }
    if n < 100 {
        let (t, r) = (n / 10, n % 10);
        return if r == 0 {
            TENS[t as usize].to_string()
        } else {
            format!("{} y {}", TENS[t as usize], u64_to_es_inner(r, apocopate))
        };
    }
    if n == 100 {
        return "cien".into();
    }
    if n < 1_000 {
        let (h, r) = (n / 100, n % 100);
        return if r == 0 {
            HUNDREDS[h as usize].to_string()
        } else {
            format!("{} {}", HUNDREDS[h as usize], u64_to_es_inner(r, apocopate))
        };
    }
    if n < 1_000_000 {
        let (q, r) = (n / 1_000, n % 1_000);
        let prefix = if q == 1 {
            "mil".to_string()
        } else {
            format!("{} mil", u64_to_es_inner(q, true))
        };
        return if r == 0 {
            prefix
        } else {
            format!("{prefix} {}", u64_to_es_inner(r, apocopate))
        };
    }
    if n < 1_000_000_000_000 {
        let (q, r) = (n / 1_000_000, n % 1_000_000);
        let prefix = if q == 1 {
            "un millón".to_string()
        } else {
            format!("{} millones", u64_to_es_inner(q, true))
        };
        return if r == 0 {
            prefix
        } else {
            format!("{prefix} {}", u64_to_es_inner(r, apocopate))
        };
    }
    let (q, r) = (n / 1_000_000_000_000, n % 1_000_000_000_000);
    let prefix = if q == 1 {
        "un billón".to_string()
    } else {
        format!("{} billones", u64_to_es_inner(q, true))
    };
    if r == 0 {
        prefix
    } else {
        format!("{prefix} {}", u64_to_es_inner(r, apocopate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_times_and_ranges_en_and_es() {
        assert_eq!(
            normalize_tts_text("Open 9:00 AM - 5:00 PM daily.", false),
            "Open nine AM to five PM daily."
        );
        assert_eq!(
            normalize_tts_text("Abierto de 9:00 AM – 5:00 PM.", true),
            "Abierto de nueve de la mañana a cinco de la tarde."
        );
        assert_eq!(
            normalize_tts_text("Hours: 09:00–17:00", false),
            "Hours: nine o'clock to seventeen hundred"
        );
        assert_eq!(
            normalize_tts_text("Horario: 09:30 - 17:00", true),
            "Horario: nueve y media a diecisiete horas"
        );
    }

    #[test]
    fn normalizes_numbers_decimals_and_percents() {
        assert_eq!(
            normalize_tts_text("The answer is 5674666.", false),
            "The answer is five million six hundred seventy four thousand six hundred sixty six."
        );
        assert_eq!(
            normalize_tts_text("El resultado es 5,674,666.", true),
            "El resultado es cinco millones seiscientos setenta y cuatro mil seiscientos sesenta y seis."
        );
        assert_eq!(
            normalize_tts_text("Growth is 12.5% and -3 degrees.", false),
            "Growth is twelve point five percent and minus three degrees."
        );
    }
}
