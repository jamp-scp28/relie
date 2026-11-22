//! Tier 0 Fast Reflex Router: zero-cost (<5 ms) Rust fuzzy matcher for unambiguous voice commands (EN + ES).
//! Falls back to the Talking Agent LLM (`talking.rs`) whenever input is conversational, ambiguous, or multi-step.
use super::{
    approvals, calc, guide,
    relie_tools::{self, Audience},
    routines, AppState,
};
use crate::infra::db;
use serde_json::{json, Value};

pub struct ReflexHit {
    pub reply: String,
    pub action: String,
    pub detail: Value,
}

pub fn normalize(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let mapped = match ch.to_ascii_lowercase() {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            c if c.is_ascii_alphanumeric() || c.is_ascii_whitespace() => c,
            _ => ' ',
        };
        s.push(mapped);
    }
    let mut collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    const PREFIXES: &[&str] = &[
        "hey relie ",
        "hey riley ",
        "ok relie ",
        "ok riley ",
        "oye relie ",
        "oye riley ",
        "relie ",
        "riley ",
        "oye ",
        "please ",
        "por favor ",
        "can you ",
        "could you ",
        "puedes ",
        "podrias ",
    ];
    loop {
        let mut stripped = false;
        for p in PREFIXES {
            if let Some(rest) = collapsed.strip_prefix(p) {
                collapsed = rest.trim().to_string();
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }
    const SUFFIXES: &[&str] = &[" please", " por favor"];
    for suf in SUFFIXES {
        if let Some(rest) = collapsed.strip_suffix(suf) {
            collapsed = rest.trim().to_string();
        }
    }
    collapsed
}

pub fn is_spanish(raw: &str) -> bool {
    let low = raw.to_lowercase();
    if low.chars().any(|c| matches!(c, 'á' | 'é' | 'í' | 'ó' | 'ú' | 'ñ' | 'ü' | '¿' | '¡')) {
        return true;
    }
    const ES_WORDS: &[&str] = &[
        "reloj", "turno", "descanso", "pausa", "musica", "cancion", "aprobar", "permitir",
        "rechazar", "denegar", "baja", "sube", "enfoca", "proyecto", "rutina", "molestar",
        "silencia", "guarda", "ejecuta", "saltar", "omitir", "volver", "reanudar", "estado",
        "por favor", "siguiente", "anterior", "aleatoria", "guia", "mantener",
    ];
    let padded = format!(" {low} ");
    ES_WORDS.iter().any(|w| padded.contains(&format!(" {w} ")))
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    // Optimal string alignment (Damerau-Levenshtein) so adjacent transpositions like "colck" -> "clock" cost 1.
    let mut d = vec![vec![0usize; n + 1]; m + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=m {
        for j in 1..=n {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            let mut val = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a_chars[i - 1] == b_chars[j - 2] && a_chars[i - 2] == b_chars[j - 1] {
                val = val.min(d[i - 2][j - 2] + cost);
            }
            d[i][j] = val;
        }
    }
    d[m][n]
}

pub fn similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let max_len = a.chars().count().max(b.chars().count());
    if max_len == 0 {
        return 1.0;
    }
    1.0 - (levenshtein(a, b) as f64 / max_len as f64)
}

fn best_phrase_score(norm: &str, phrases: &[&str]) -> f64 {
    let mut best = 0.0f64;
    for p in phrases {
        let s = similarity(norm, p);
        if s > best {
            best = s;
        }
    }
    best
}

#[derive(Debug, Clone, PartialEq)]
pub enum ReflexIntent {
    Clock(&'static str),
    Duck(bool),
    Music(&'static str),
    Approval(bool),
    Dnd(bool),
    GuideFeedback(bool),
    GuideClear,
    SaveRoutine(String),
    RunRoutine(String),
    ListRoutines,
    FocusProject(String),
    Calculate { expr: String, result: String },
}

const MATCH_THRESHOLD: f64 = 0.82;

/// Pure classification (no side effects) so unit tests can verify intent routing directly.
pub fn classify(raw: &str, guide_active: bool) -> Option<ReflexIntent> {
    let norm = normalize(raw);
    if norm.is_empty() {
        return None;
    }

    // 1. Voice routine commands (prefix-based)
    for pat in [
        "save that as a routine ",
        "save this as a routine ",
        "save as a routine ",
        "save routine ",
        "guarda esto como rutina ",
        "guardar rutina ",
        "guarda rutina ",
    ] {
        if let Some(rest) = norm.strip_prefix(pat) {
            let name = rest.trim();
            if !name.is_empty() {
                return Some(ReflexIntent::SaveRoutine(name.to_string()));
            }
        }
    }

    for pat in ["run my ", "ejecuta mi ", "corre mi "] {
        if let Some(rest) = norm.strip_prefix(pat) {
            let cleaned = rest
                .trim_end_matches(" routine")
                .trim_end_matches(" rutina")
                .trim_start_matches("rutina ")
                .trim();
            if !cleaned.is_empty() && (norm.ends_with(" routine") || norm.contains("rutina")) {
                return Some(ReflexIntent::RunRoutine(cleaned.to_string()));
            }
        }
    }
    for pat in ["run routine ", "ejecuta la rutina ", "ejecuta rutina ", "corre la rutina "] {
        if let Some(rest) = norm.strip_prefix(pat) {
            let name = rest.trim();
            if !name.is_empty() {
                return Some(ReflexIntent::RunRoutine(name.to_string()));
            }
        }
    }
    if best_phrase_score(&norm, &["list my routines", "list routines", "mis rutinas", "lista mis rutinas"]) >= MATCH_THRESHOLD {
        return Some(ReflexIntent::ListRoutines);
    }

    // 1b. Exact arithmetic (checked on raw input so operators like +, *, /, ^, % are preserved)
    if let Some((expr, result)) = calc::try_eval_voice(raw) {
        return Some(ReflexIntent::Calculate { expr, result });
    }

    // 2. Guide Keep / Skip / Stop (only when a walkthrough guide is active)
    if guide_active {
        if best_phrase_score(&norm, &["keep", "keep it", "keep this", "mantener", "dejar"]) >= MATCH_THRESHOLD {
            return Some(ReflexIntent::GuideFeedback(true));
        }
        if best_phrase_score(&norm, &["skip", "skip it", "next", "saltar", "siguiente"]) >= MATCH_THRESHOLD {
            return Some(ReflexIntent::GuideFeedback(false));
        }
        if best_phrase_score(&norm, &["stop guide", "cancel guide", "close guide", "detener guia", "cerrar guia"]) >= MATCH_THRESHOLD {
            return Some(ReflexIntent::GuideClear);
        }
    }

    // 3. Focus Project (prefix-based; actual project lookup happens in try_handle)
    for pat in ["focus project ", "open project ", "focus ", "enfoca proyecto ", "enfoca ", "abre proyecto "] {
        if let Some(rest) = norm.strip_prefix(pat) {
            let target = rest.trim();
            if !target.is_empty() && target.split_whitespace().count() <= 3 {
                return Some(ReflexIntent::FocusProject(target.to_string()));
            }
        }
    }

    // 4. Fixed-phrase reflex table (clock, duck, music, approvals, DND)
    let candidates: &[(&[&str], ReflexIntent)] = &[
        (&["clock in", "start work", "iniciar turno", "entrar a trabajar", "empezar a trabajar"], ReflexIntent::Clock("in")),
        (&["clock out", "end work", "terminar turno", "salir del trabajo", "cerrar reloj"], ReflexIntent::Clock("out")),
        (&["pause clock", "take a break", "pause work", "pausar reloj", "tomar descanso", "pausar turno"], ReflexIntent::Clock("pause")),
        (&["back from break", "resume work", "clock back", "volver del descanso", "reanudar trabajo"], ReflexIntent::Clock("back")),
        (&["snooze clock", "snooze break", "posponer descanso", "aplazar pausa"], ReflexIntent::Clock("snooze")),
        (&["skip break", "saltar descanso", "omitir pausa"], ReflexIntent::Clock("skip")),
        (&["clock status", "how long have i worked", "estado del reloj", "cuanto llevo trabajado"], ReflexIntent::Clock("status")),
        (&["duck audio", "lower background audio", "lower other audio", "baja el audio", "silencia otras apps"], ReflexIntent::Duck(true)),
        (&["unduck audio", "restore audio", "restaurar audio", "sube el audio", "devolver volumen"], ReflexIntent::Duck(false)),
        (&["play music", "resume music", "pon musica", "reproducir musica"], ReflexIntent::Music("play")),
        (&["pause music", "stop music", "pausa la musica", "deten la musica", "para la musica"], ReflexIntent::Music("pause")),
        (&["next song", "skip song", "next track", "siguiente cancion", "cambia de cancion"], ReflexIntent::Music("next")),
        (&["previous song", "last song", "cancion anterior", "regresa la cancion"], ReflexIntent::Music("previous")),
        (&["play something random", "random music", "musica aleatoria", "pon algo aleatorio"], ReflexIntent::Music("random")),
        (&["what song is playing", "what is playing", "que cancion esta sonando", "que suena"], ReflexIntent::Music("status")),
        (&["allow", "allow it", "approve", "approve it", "aprobar", "permitir", "aceptar"], ReflexIntent::Approval(true)),
        (&["deny", "deny it", "reject", "reject it", "denegar", "rechazar"], ReflexIntent::Approval(false)),
        (&["do not disturb on", "enable dnd", "dnd on", "no molestar", "activar no molestar"], ReflexIntent::Dnd(true)),
        (&["do not disturb off", "disable dnd", "dnd off", "desactivar no molestar", "quitar no molestar"], ReflexIntent::Dnd(false)),
    ];

    let mut best_intent: Option<ReflexIntent> = None;
    let mut best_score = 0.0f64;
    for (phrases, intent) in candidates {
        let score = best_phrase_score(&norm, phrases);
        if score > best_score {
            best_score = score;
            best_intent = Some(intent.clone());
        }
    }

    if best_score >= MATCH_THRESHOLD {
        best_intent
    } else {
        None
    }
}

pub async fn try_handle(s: &AppState, user_text: &str) -> Option<ReflexHit> {
    let guide_active = guide::current().is_some();
    let intent = classify(user_text, guide_active)?;
    let es = is_spanish(user_text);

    match intent {
        ReflexIntent::Clock(action) => {
            let res = relie_tools::call_raw(s, Audience::Talk, "clock_action", &json!({ "action": action })).await;
            match res {
                Ok(v) => {
                    let reply = match (action, es) {
                        ("in", true) => "Turno iniciado en el reloj de trabajo.".to_string(),
                        ("in", false) => "Clocked in.".to_string(),
                        ("out", true) => "Turno cerrado en el reloj de trabajo.".to_string(),
                        ("out", false) => "Clocked out.".to_string(),
                        ("pause", true) => "Reloj en pausa para descanso.".to_string(),
                        ("pause", false) => "Work clock paused for a break.".to_string(),
                        ("back", true) => "De vuelta al trabajo.".to_string(),
                        ("back", false) => "Back from break.".to_string(),
                        ("snooze", true) => "Descanso pospuesto.".to_string(),
                        ("snooze", false) => "Break snoozed.".to_string(),
                        ("skip", true) => "Descanso omitido.".to_string(),
                        ("skip", false) => "Break skipped.".to_string(),
                        ("status", true) => {
                            let state = v["state"].as_str().unwrap_or("inactivo");
                            format!("El reloj está en estado {state}.")
                        }
                        _ => {
                            let state = v["state"].as_str().unwrap_or("idle");
                            format!("Work clock is {state}.")
                        }
                    };
                    Some(ReflexHit { reply, action: format!("clock_action:{action}"), detail: v })
                }
                Err(e) => Some(ReflexHit {
                    reply: if es { format!("No pude actualizar el reloj: {e}") } else { format!("Couldn't update the clock: {e}") },
                    action: format!("clock_action:{action}"),
                    detail: json!({ "error": e }),
                }),
            }
        }
        ReflexIntent::Duck(active) => {
            let res = relie_tools::call_raw(s, Audience::Talk, "duck_audio", &json!({ "active": active })).await;
            let reply = match (res.is_ok(), active, es) {
                (true, true, true) => "Audio de otras aplicaciones reducido.".into(),
                (true, true, false) => "Background audio ducked.".into(),
                (true, false, true) => "Audio restaurado.".into(),
                (true, false, false) => "Audio restored.".into(),
                (false, _, true) => "No pude ajustar el audio.".into(),
                (false, _, false) => "Couldn't adjust audio ducking.".into(),
            };
            Some(ReflexHit {
                reply,
                action: format!("duck_audio:{active}"),
                detail: res.unwrap_or_else(|e| json!({ "error": e })),
            })
        }
        ReflexIntent::Music(cmd) => {
            let res = relie_tools::call_raw(s, Audience::Talk, "plugin_music", &json!({ "args": [cmd] })).await;
            match res {
                Ok(v) => {
                    let reply = match (cmd, es) {
                        ("play", true) => "Reproduciendo música.".into(),
                        ("play", false) => "Playing music.".into(),
                        ("pause", true) => "Música en pausa.".into(),
                        ("pause", false) => "Music paused.".into(),
                        ("next", true) => "Siguiente canción.".into(),
                        ("next", false) => "Skipped to the next track.".into(),
                        ("previous", true) => "Canción anterior.".into(),
                        ("previous", false) => "Back to the previous track.".into(),
                        ("random", true) => "Poniendo música aleatoria.".into(),
                        ("random", false) => "Starting random music.".into(),
                        _ => {
                            let title = v["title"].as_str().or_else(|| v["track"].as_str()).unwrap_or("");
                            if title.is_empty() {
                                if es { "Estado de música consultado.".into() } else { "Checked music status.".into() }
                            } else if es {
                                format!("Está sonando {title}.")
                            } else {
                                format!("Now playing {title}.")
                            }
                        }
                    };
                    Some(ReflexHit { reply, action: format!("plugin_music:{cmd}"), detail: v })
                }
                Err(_) => None, // fall back to LLM if music plugin isn't available
            }
        }
        ReflexIntent::Approval(allow) => {
            let pending_val = approvals::list(s);
            let pending = pending_val.as_array().map(|a| a.as_slice()).unwrap_or(&[]);
            if pending.is_empty() {
                let reply = if es {
                    "No hay aprobaciones pendientes.".into()
                } else {
                    "There are no pending approvals.".into()
                };
                return Some(ReflexHit { reply, action: "approval:none".into(), detail: json!({ "pending": 0 }) });
            }
            if pending.len() > 1 {
                // Multiple pending approvals: let the LLM disambiguate.
                return None;
            }
            let id = pending[0]["id"].as_str()?.to_string();
            let res = relie_tools::call_raw(s, Audience::Talk, "answer_approval", &json!({ "id": id, "allow": allow })).await;
            let reply = match (res.is_ok(), allow, es) {
                (true, true, true) => "Aprobado.".into(),
                (true, true, false) => "Approved.".into(),
                (true, false, true) => "Denegado.".into(),
                (true, false, false) => "Denied.".into(),
                (false, _, true) => "No pude responder la aprobación.".into(),
                (false, _, false) => "Couldn't answer the approval.".into(),
            };
            Some(ReflexHit {
                reply,
                action: format!("answer_approval:{allow}"),
                detail: res.unwrap_or_else(|e| json!({ "error": e })),
            })
        }
        ReflexIntent::Dnd(dnd) => {
            let res = super::talking::set_dnd(s, dnd);
            let reply = match (dnd, es) {
                (true, true) => "Modo no molestar activado.".into(),
                (true, false) => "Do not disturb enabled.".into(),
                (false, true) => "Modo no molestar desactivado.".into(),
                (false, false) => "Do not disturb disabled.".into(),
            };
            Some(ReflexHit { reply, action: format!("dnd:{dnd}"), detail: res })
        }
        ReflexIntent::GuideFeedback(keep) => {
            let next = guide::feedback(s, keep);
            let reply = match (keep, es) {
                (true, true) => "Entendido, mantendré esta guía visible.".into(),
                (true, false) => "Got it, I'll keep showing this guide step.".into(),
                (false, true) => "Paso omitido, reduciré esta guía la próxima vez.".into(),
                (false, false) => "Skipped. I'll fade this hint next time.".into(),
            };
            Some(ReflexHit { reply, action: format!("guide_feedback:{keep}"), detail: json!({ "nextLevel": next }) })
        }
        ReflexIntent::GuideClear => {
            guide::clear(s);
            let reply = if es { "Guía cerrada.".into() } else { "Walkthrough guide closed.".into() };
            Some(ReflexHit { reply, action: "guide_clear".into(), detail: json!({ "ok": true }) })
        }
        ReflexIntent::SaveRoutine(name) => match routines::save_recent(s, &name) {
            Ok(r) => {
                let count = r.steps.len();
                let reply = if es {
                    format!("Rutina {} guardada con {count} pasos.", r.name)
                } else {
                    format!("Saved routine {} with {count} steps.", r.name)
                };
                Some(ReflexHit { reply, action: format!("routine_save:{}", r.name), detail: json!(r) })
            }
            Err(e) => {
                let reply = if es { format!("No pude guardar la rutina: {e}") } else { format!("Couldn't save routine: {e}") };
                Some(ReflexHit { reply, action: "routine_save:err".into(), detail: json!({ "error": e }) })
            }
        },
        ReflexIntent::RunRoutine(name) => match routines::run(s, &name).await {
            Ok(v) => {
                let rname = v["routine"].as_str().unwrap_or(&name);
                let ok_n = v["stepsSucceeded"].as_u64().unwrap_or(0);
                let tot = v["stepsRun"].as_u64().unwrap_or(0);
                let reply = if es {
                    format!("Rutina {rname} ejecutada, {ok_n} de {tot} pasos completados.")
                } else {
                    format!("Ran routine {rname}, {ok_n} of {tot} steps succeeded.")
                };
                Some(ReflexHit { reply, action: format!("routine_run:{rname}"), detail: v })
            }
            Err(_) => None, // fall back to LLM if routine doesn't exist
        },
        ReflexIntent::ListRoutines => match routines::list(s) {
            Ok(list) => {
                let reply = if list.is_empty() {
                    if es { "Aún no tienes rutinas guardadas.".into() } else { "You don't have any saved routines yet.".into() }
                } else {
                    let names: Vec<String> = list.iter().map(|r| r.name.clone()).collect();
                    if es {
                        format!("Tus rutinas son: {}.", names.join(", "))
                    } else {
                        format!("Your saved routines are: {}.", names.join(", "))
                    }
                };
                Some(ReflexHit { reply, action: "routine_list".into(), detail: json!(list) })
            }
            Err(_) => None,
        },
        ReflexIntent::FocusProject(target) => {
            let projects: Vec<String> = {
                let c = s.db.lock().unwrap();
                db::list_projects(&c).unwrap_or_default()
            };
            let target_norm = normalize(&target);
            let best = projects
                .into_iter()
                .map(|p| {
                    let score = similarity(&target_norm, &normalize(&p));
                    (score, p)
                })
                .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            if let Some((score, proj)) = best {
                if score >= 0.78 {
                    let _ = relie_tools::call_raw(s, Audience::Talk, "focus_project", &json!({ "project": proj })).await;
                    let reply = if es { format!("Enfocando el proyecto {proj}.") } else { format!("Focusing project {proj}.") };
                    return Some(ReflexHit {
                        reply,
                        action: format!("focus_project:{proj}"),
                        detail: json!({ "project": proj }),
                    });
                }
            }
            None
        }
        ReflexIntent::Calculate { expr, result } => {
            let reply = if es {
                format!("El resultado es {result}.")
            } else {
                format!("The answer is {result}.")
            };
            Some(ReflexHit {
                reply,
                action: "calculate".into(),
                detail: json!({ "expression": expr, "result": result }),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_prefixes_and_accents() {
        assert_eq!(normalize("Hey Relie, please clock in!"), "clock in");
        assert_eq!(normalize("Oye Riley, pausa la música por favor"), "pausa la musica");
    }

    #[test]
    fn classifies_exact_and_fuzzy_commands() {
        assert_eq!(classify("clock in", false), Some(ReflexIntent::Clock("in")));
        assert_eq!(classify("Hey Relie colck in", false), Some(ReflexIntent::Clock("in")));
        assert_eq!(classify("duck adio", false), Some(ReflexIntent::Duck(true)));
        assert_eq!(classify("pausa la musica", false), Some(ReflexIntent::Music("pause")));
        assert_eq!(classify("aprobar", false), Some(ReflexIntent::Approval(true)));
        assert_eq!(classify("save that as a routine morning setup", false), Some(ReflexIntent::SaveRoutine("morning setup".into())));
        assert_eq!(classify("run my morning setup routine", false), Some(ReflexIntent::RunRoutine("morning setup".into())));
    }

    #[test]
    fn guide_commands_only_active_when_guide_is_showing() {
        assert_eq!(classify("skip", false), None);
        assert_eq!(classify("skip", true), Some(ReflexIntent::GuideFeedback(false)));
        assert_eq!(classify("keep", true), Some(ReflexIntent::GuideFeedback(true)));
    }

    #[test]
    fn leaves_conversational_queries_for_llm() {
        assert_eq!(classify("what is the status of my engineering goal and why did it fail", false), None);
        assert_eq!(classify("can you summarize the pdf about kubernetes", false), None);
    }

    #[test]
    fn classifies_exact_arithmetic() {
        assert_eq!(
            classify("2423 x 2342", false),
            Some(ReflexIntent::Calculate { expr: "2423 * 2342".into(), result: "5674666".into() })
        );
        assert_eq!(
            classify("Hey Relie, what is 2423 times 2342?", false),
            Some(ReflexIntent::Calculate { expr: "2423 * 2342".into(), result: "5674666".into() })
        );
    }
}
