//! Pure-Rust exact arithmetic evaluator for voice reflex (`reflex.rs`) and the Talking Agent `calculate` tool.

/// Evaluates a raw arithmetic expression (supports `+`, `-`, `*`/`x`/`×`, `/`/`÷`, `%`, `^`/`**`, parentheses,
/// decimals, and comma-separated thousands).
pub fn eval_expr(expr: &str) -> Result<f64, String> {
    let tokens = tokenize_expr(expr)?;
    if tokens.is_empty() {
        return Err("Empty arithmetic expression".into());
    }
    let mut parser = Parser { tokens: &tokens, pos: 0 };
    let val = parser.parse_add_sub()?;
    if parser.pos < parser.tokens.len() {
        return Err(format!("Unexpected token in expression: '{expr}'"));
    }
    if !val.is_finite() {
        return Err("Result is not finite".into());
    }
    Ok(val)
}

/// Formats a finite `f64` cleanly: integers have no `.0`, and floats trim IEEE-754 noise.
pub fn format_number(val: f64) -> String {
    if val.abs() < 1e-12 {
        return "0".into();
    }
    let rounded = val.round();
    if (val - rounded).abs() < 1e-9 && rounded.abs() < 9e15 {
        return format!("{}", rounded as i64);
    }
    let s = format!("{val:.8}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" { "0".into() } else { trimmed.to_string() }
}

/// Attempts to evaluate a natural-language voice query (EN or ES) as an exact arithmetic expression.
/// Returns `None` if the input contains non-math words, time colons (`9:00`), or lacks an operator.
pub fn try_eval_voice(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(':') {
        return None;
    }

    let normalized = normalize_voice_math(trimmed)?;
    let val = eval_expr(&normalized).ok()?;
    let formatted = format_number(val);
    Some((normalized, formatted))
}

fn normalize_voice_math(raw: &str) -> Option<String> {
    let mut s = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let mapped = match ch.to_ascii_lowercase() {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            '×' => '*',
            '÷' => '/',
            '−' | '–' | '—' => '-',
            '?' | '¿' | '!' | '¡' | '=' => ' ',
            c => c,
        };
        s.push(mapped);
    }
    // Strip commas after words/greetings (e.g. "Hey Relie, what is...") while keeping numeric thousands commas ("2,423").
    let s = s.replace(", ", " ");

    let mut s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    const PREFIXES: &[&str] = &[
        "hey relie ", "hey riley ", "ok relie ", "ok riley ", "oye relie ", "oye riley ",
        "relie ", "riley ", "oye ", "please ", "por favor ",
        "can you calculate ", "could you calculate ", "can you compute ",
        "what is ", "what's ", "whats ", "how much is ",
        "calculate ", "compute ", "evaluate ",
        "dime cuanto es ", "cuanto es ", "cuanto da ", "calcula ", "calcular ",
    ];
    loop {
        let mut stripped = false;
        for p in PREFIXES {
            if let Some(rest) = s.strip_prefix(p) {
                s = rest.trim().to_string();
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }

    // Reject AM/PM or date-like patterns early.
    let padded = format!(" {s} ");
    if padded.contains(" am ") || padded.contains(" pm ") {
        return None;
    }

    // Replace multi-word spoken operators before token-level mapping.
    let mut expr = s;
    for (pat, rep) in [
        ("multiplied by", " * "),
        ("multiplicado por", " * "),
        ("divided by", " / "),
        ("dividido entre", " / "),
        ("dividido por", " / "),
        ("to the power of", " ^ "),
        ("elevado a la", " ^ "),
        ("elevado a", " ^ "),
        ("percent of", " * 0.01 * "),
        ("por ciento de", " * 0.01 * "),
        ("al cuadrado", " ^ 2 "),
        ("al cubo", " ^ 3 "),
    ] {
        expr = expr.replace(pat, rep);
    }

    // Map single-word spoken operators; reject if any unknown alphabetic word remains.
    let mut out_tokens: Vec<String> = Vec::new();
    let mut has_operator = false;
    for tok in expr.split_whitespace() {
        match tok {
            "times" | "x" | "por" => {
                out_tokens.push("*".into());
                has_operator = true;
            }
            "over" | "entre" => {
                out_tokens.push("/".into());
                has_operator = true;
            }
            "plus" | "mas" => {
                out_tokens.push("+".into());
                has_operator = true;
            }
            "minus" | "menos" => {
                out_tokens.push("-".into());
                has_operator = true;
            }
            "mod" | "modulo" => {
                out_tokens.push("%".into());
                has_operator = true;
            }
            "squared" => {
                out_tokens.push("^".into());
                out_tokens.push("2".into());
                has_operator = true;
            }
            "cubed" => {
                out_tokens.push("^".into());
                out_tokens.push("3".into());
                has_operator = true;
            }
            _ => {
                // Allow pure symbolic math tokens (digits, commas, dots, operators, parens, 'x' between digits like 2x3).
                if !is_symbolic_math_token(tok) {
                    return None;
                }
                if tok.chars().any(|c| matches!(c, '+' | '-' | '*' | '/' | '%' | '^' | 'x')) {
                    has_operator = true;
                }
                out_tokens.push(tok.to_string());
            }
        }
    }

    if !has_operator {
        return None;
    }
    Some(out_tokens.join(" "))
}

fn is_symbolic_math_token(tok: &str) -> bool {
    let mut has_digit = false;
    let mut has_alpha = false;
    for c in tok.chars() {
        if c.is_ascii_digit() {
            has_digit = true;
        } else if matches!(c, '+' | '-' | '*' | '/' | '%' | '^' | '(' | ')' | '.' | ',') {
            // valid math punctuation
        } else if c == 'x' {
            // 'x' is only allowed as multiplication when adjacent to digits or standalone (handled above)
            has_alpha = true;
        } else {
            return false;
        }
    }
    !has_alpha || has_digit
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Plus,
    Minus,
    Mul,
    Div,
    Mod,
    Pow,
    LParen,
    RParen,
}

fn tokenize_expr(expr: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = expr.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit())) {
            let start = i;
            let mut raw_num = String::new();
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.' || chars[i] == ',') {
                if chars[i] != ',' {
                    raw_num.push(chars[i]);
                }
                i += 1;
            }
            let val: f64 = raw_num
                .parse()
                .map_err(|_| format!("Invalid number '{}'", &chars[start..i].iter().collect::<String>()))?;
            out.push(Tok::Num(val));
            continue;
        }
        match c {
            '+' => out.push(Tok::Plus),
            '-' | '−' | '–' | '—' => out.push(Tok::Minus),
            '*' => {
                if chars.get(i + 1) == Some(&'*') {
                    out.push(Tok::Pow);
                    i += 1;
                } else {
                    out.push(Tok::Mul);
                }
            }
            'x' | 'X' | '×' => out.push(Tok::Mul),
            '/' | '÷' => out.push(Tok::Div),
            '%' => out.push(Tok::Mod),
            '^' => out.push(Tok::Pow),
            '(' => out.push(Tok::LParen),
            ')' => out.push(Tok::RParen),
            _ => return Err(format!("Unexpected character '{c}' in expression")),
        }
        i += 1;
    }
    Ok(out)
}

struct Parser<'a> {
    tokens: &'a [Tok],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos)
    }

    fn parse_add_sub(&mut self) -> Result<f64, String> {
        let mut lhs = self.parse_mul_div()?;
        while let Some(tok) = self.peek() {
            match tok {
                Tok::Plus => {
                    self.pos += 1;
                    lhs += self.parse_mul_div()?;
                }
                Tok::Minus => {
                    self.pos += 1;
                    lhs -= self.parse_mul_div()?;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_mul_div(&mut self) -> Result<f64, String> {
        let mut lhs = self.parse_power()?;
        while let Some(tok) = self.peek() {
            match tok {
                Tok::Mul => {
                    self.pos += 1;
                    lhs *= self.parse_power()?;
                }
                Tok::Div => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return Err("Division by zero".into());
                    }
                    lhs /= rhs;
                }
                Tok::Mod => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return Err("Modulo by zero".into());
                    }
                    lhs %= rhs;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_power(&mut self) -> Result<f64, String> {
        let base = self.parse_unary()?;
        if matches!(self.peek(), Some(Tok::Pow)) {
            self.pos += 1;
            let exp = self.parse_power()?;
            return Ok(base.powf(exp));
        }
        Ok(base)
    }

    fn parse_unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(Tok::Plus) => {
                self.pos += 1;
                self.parse_unary()
            }
            Some(Tok::Minus) => {
                self.pos += 1;
                Ok(-self.parse_unary()?)
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<f64, String> {
        match self.peek().cloned() {
            Some(Tok::Num(n)) => {
                self.pos += 1;
                Ok(n)
            }
            Some(Tok::LParen) => {
                self.pos += 1;
                let val = self.parse_add_sub()?;
                if !matches!(self.peek(), Some(Tok::RParen)) {
                    return Err("Missing closing parenthesis".into());
                }
                self.pos += 1;
                Ok(val)
            }
            _ => Err("Expected number or '('".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_exact_arithmetic() {
        assert_eq!(format_number(eval_expr("2423 * 2342").unwrap()), "5674666");
        assert_eq!(format_number(eval_expr("2423 x 2342").unwrap()), "5674666");
        assert_eq!(format_number(eval_expr("2,423 × 2,342").unwrap()), "5674666");
        assert_eq!(format_number(eval_expr("(10 + 5) * 2 - 4 / 2").unwrap()), "28");
        assert_eq!(format_number(eval_expr("2 ^ 10").unwrap()), "1024");
        assert_eq!(format_number(eval_expr("0.1 + 0.2").unwrap()), "0.3");
        assert!(eval_expr("10 / 0").is_err());
    }

    #[test]
    fn evaluates_voice_math_en_and_es() {
        assert_eq!(try_eval_voice("2423 x 2342").unwrap().1, "5674666");
        assert_eq!(try_eval_voice("Hey Relie, what is 2423 times 2342?").unwrap().1, "5674666");
        assert_eq!(try_eval_voice("¿Cuánto es 2423 por 2342?").unwrap().1, "5674666");
        assert_eq!(try_eval_voice("15 percent of 200").unwrap().1, "30");
        assert_eq!(try_eval_voice("9 al cuadrado").unwrap().1, "81");
    }

    #[test]
    fn ignores_non_math_and_times() {
        assert_eq!(try_eval_voice("9:00 AM - 5:00 PM"), None);
        assert_eq!(try_eval_voice("clock in"), None);
        assert_eq!(try_eval_voice("42"), None);
        assert_eq!(try_eval_voice("what is the weather in Seattle"), None);
    }
}
