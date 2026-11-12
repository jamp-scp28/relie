//! Background jobs: every N minutes, run a plugin tool (e.g. `jira-api.ps1 pull ...`) or hire an agent with a saved
//! prompt. A tool job writes into a folder inside library/ that is filed under its project, so the project's agents
//! see the results (and the user can @reference them). Jobs an agent creates wait for the user's approval.
use super::{e500, emit, AppState, Error, Result};
use crate::infra::db;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    path::Path,
    sync::Mutex,
    time::Duration,
};
use tokio::process::Command;

/// Longest a tool run may take before it's stopped.
const RUN_LIMIT: Duration = Duration::from_secs(15 * 60);
/// How much of a run's output is kept in the database (the full log goes to workspace/jobs/<name>.log).
const OUTPUT_KEEP: usize = 4000;

/// Jobs with a run in progress, so the scheduler and "Run now" never start one twice.
static RUNNING: Mutex<Option<HashSet<i64>>> = Mutex::new(None);

fn claim(id: i64) -> bool {
    RUNNING.lock().unwrap().get_or_insert_with(HashSet::new).insert(id)
}

fn release(id: i64) {
    if let Some(set) = RUNNING.lock().unwrap().as_mut() {
        set.remove(&id);
    }
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 60 && n.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct JobReq {
    pub name: String,
    pub project: Option<String>,
    /// "tool" (default when `tool` is set) or "agent".
    pub kind: Option<String>,
    pub tool: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub prompt: Option<String>,
    pub every_min: i64,
    pub out_dir: Option<String>,
    pub approved: Option<bool>,
    pub created_by: Option<String>,
}

/// The library-relative output folder a tool job writes to: given, else <Project>/<job name>, else Jobs/<job name>.
fn out_dir_for(ws: &Path, req_out: Option<&str>, project: Option<&str>, name: &str) -> Result<String> {
    let raw = req_out.map(str::trim).filter(|o| !o.is_empty()).map(String::from).unwrap_or_else(|| format!("{}/{name}", project.unwrap_or("Jobs")));
    let rel = raw.replace('\\', "/").trim_start_matches("library/").trim_matches('/').to_string();
    crate::domain::paths::inside(&ws.join("library"), &rel).map_err(|e| Error::Bad(format!("Output folder: {e}")))?;
    Ok(rel)
}

pub fn list(s: &AppState) -> Result<Value> {
    let jobs = db::list_jobs(&s.db.lock().unwrap()).map_err(e500)?;
    let tools: Vec<Value> = crate::infra::plugins::scan(&s.ws)
        .iter()
        .flat_map(|p| p.tools.iter().map(move |t| json!({ "name": t.name, "plugin": p.name, "description": t.description })))
        .collect();
    Ok(json!({ "jobs": jobs, "tools": tools }))
}

/// Creates a job. `from_agent`: it came from a plugin tool (an agent), so it waits for the user's approval.
pub fn create(s: &AppState, r: JobReq, from_agent: bool) -> Result<Value> {
    let name = r.name.trim();
    if !valid_name(name) {
        return Err(Error::Bad("Job name: 1-60 letters, digits, - or _ (e.g. agil-jira-open)".into()));
    }
    let project = r.project.as_deref().map(|p| p.trim().trim_start_matches("p:")).filter(|p| !p.is_empty());
    if project.is_some_and(|p| !valid_name(p)) {
        return Err(Error::Bad("Project: letters, digits, - or _".into()));
    }
    if !(1..=10080).contains(&r.every_min) {
        return Err(Error::Bad("Schedule: every 1 to 10080 minutes (one week)".into()));
    }
    let kind = r.kind.as_deref().unwrap_or(if r.tool.is_some() { "tool" } else { "agent" });
    let (tool, out_dir, prompt) = match kind {
        "tool" => {
            let wanted = r.tool.as_deref().map(str::trim).unwrap_or_default();
            let found = crate::infra::plugins::scan(&s.ws).into_iter().flat_map(|p| p.tools).find(|t| t.name.eq_ignore_ascii_case(wanted) || t.name.trim_end_matches(".ps1").trim_end_matches(".py").eq_ignore_ascii_case(wanted));
            let Some(t) = found else {
                return Err(Error::Bad(format!("Unknown tool \"{wanted}\": a job runs one of the plugin tools (e.g. jira-api.ps1)")));
            };
            if r.args.len() > 40 || r.args.iter().any(|a| a.len() > 2000) {
                return Err(Error::Bad("Too many or too long arguments".into()));
            }
            (Some(t.name), Some(out_dir_for(&s.ws, r.out_dir.as_deref(), project, name)?), None)
        }
        "agent" => {
            let p = r.prompt.as_deref().map(str::trim).unwrap_or_default();
            if p.is_empty() || p.len() > 8000 {
                return Err(Error::Bad("An agent job needs a prompt (up to 8000 characters)".into()));
            }
            let out = r.out_dir.as_deref().filter(|o| !o.trim().is_empty()).map(|o| out_dir_for(&s.ws, Some(o), project, name)).transpose()?;
            (None, out, Some(p.to_string()))
        }
        _ => return Err(Error::Bad("kind must be tool or agent".into())),
    };
    let now = chrono::Utc::now();
    let approved = r.approved.unwrap_or(!from_agent);
    let created_by = r.created_by.as_deref().unwrap_or(if from_agent { "agent" } else { "user" });
    let id = {
        let c = s.db.lock().unwrap();
        if db::get_job(&c, name).map_err(e500)?.is_some() {
            return Err(Error::Conflict(format!("A job named \"{name}\" already exists")));
        }
        let job = db::NewJob {
            name,
            project,
            kind,
            tool: tool.as_deref(),
            args: &r.args,
            prompt: prompt.as_deref(),
            every_min: r.every_min,
            out_dir: out_dir.as_deref(),
            approved,
            created_by,
        };
        db::add_job(&c, &job, now.timestamp(), &now.to_rfc3339()).map_err(e500)?
    };
    let job = db::get_job(&s.db.lock().unwrap(), &id.to_string()).map_err(e500)?.unwrap_or_default();
    emit(s, json!({ "type": "jobs", "created": job, "needsApproval": !approved }));
    Ok(json!({
        "job": job,
        "note": if !approved { "Created. It waits for the user's approval in Relie (Brain menu → Jobs) before its first run." } else { "Created; first run starts within 30 seconds." },
    }))
}

fn find(s: &AppState, key: &str) -> Result<Value> {
    db::get_job(&s.db.lock().unwrap(), key).map_err(e500)?.ok_or_else(|| Error::NotFound(format!("No job \"{key}\"")))
}

/// Patches a job (enabled, approved, everyMin, args, prompt, outDir, project). Approving or re-enabling runs it soon.
/// `from_agent`: an agent may change its jobs but never approve one.
pub fn update(s: &AppState, key: &str, mut patch: Value, from_agent: bool) -> Result<Value> {
    let job = find(s, key)?;
    let id = job["id"].as_i64().unwrap_or_default();
    if from_agent {
        if let Some(m) = patch.as_object_mut() {
            m.remove("approved");
        }
        // what an approved job runs changed: the user approves it again
        if ["args", "prompt", "tool", "outDir"].iter().any(|k| patch.get(*k).is_some()) {
            patch["approved"] = json!(false);
        }
    }
    if let Some(m) = patch.get("everyMin").and_then(Value::as_i64) {
        if !(1..=10080).contains(&m) {
            return Err(Error::Bad("Schedule: every 1 to 10080 minutes".into()));
        }
    }
    if let Some(o) = patch.get("outDir").and_then(Value::as_str) {
        let proj = patch.get("project").and_then(Value::as_str).or(job["project"].as_str());
        patch["outDir"] = json!(out_dir_for(&s.ws, Some(o), proj, job["name"].as_str().unwrap_or("job"))?);
    }
    if patch.get("approved") == Some(&json!(true)) || patch.get("enabled") == Some(&json!(true)) {
        patch["nextRunAt"] = json!(chrono::Utc::now().timestamp());
    }
    db::update_job(&s.db.lock().unwrap(), id, &patch).map_err(e500)?;
    let job = find(s, &id.to_string())?;
    emit(s, json!({ "type": "jobs" }));
    Ok(json!({ "job": job }))
}

pub fn delete(s: &AppState, key: &str) -> Result<Value> {
    let job = find(s, key)?;
    db::delete_job(&s.db.lock().unwrap(), job["id"].as_i64().unwrap_or_default()).map_err(e500)?;
    emit(s, json!({ "type": "jobs" }));
    Ok(json!({ "deleted": job["name"] }))
}

/// Starts a run now (in the background). Unapproved jobs can't run.
pub fn run_now(s: &AppState, key: &str) -> Result<Value> {
    let job = find(s, key)?;
    if !job["approved"].as_bool().unwrap_or(false) {
        return Err(Error::Conflict("This job is waiting for approval".into()));
    }
    let id = job["id"].as_i64().unwrap_or_default();
    if !claim(id) {
        return Err(Error::Conflict("This job is already running".into()));
    }
    let next = chrono::Utc::now().timestamp() + job["everyMin"].as_i64().unwrap_or(60) * 60;
    let _ = db::mark_job_started(&s.db.lock().unwrap(), id, next, &chrono::Utc::now().to_rfc3339());
    emit(s, json!({ "type": "jobs" }));
    let s2 = s.clone();
    tokio::spawn(async move { execute(&s2, job).await });
    Ok(json!({ "started": true }))
}

/// Every 30 s: start the jobs that are due.
pub fn start_jobs(s: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(30));
        loop {
            every.tick().await;
            let now = chrono::Utc::now();
            let due = db::due_jobs(&s.db.lock().unwrap(), now.timestamp()).unwrap_or_default();
            for id in due {
                if !claim(id) {
                    continue;
                }
                let Ok(Some(job)) = db::get_job(&s.db.lock().unwrap(), &id.to_string()) else {
                    release(id);
                    continue;
                };
                let next = now.timestamp() + job["everyMin"].as_i64().unwrap_or(60) * 60;
                let _ = db::mark_job_started(&s.db.lock().unwrap(), id, next, &now.to_rfc3339());
                emit(&s, json!({ "type": "jobs" }));
                let s2 = s.clone();
                tokio::spawn(async move { execute(&s2, job).await });
            }
        }
    });
}

fn tail(text: &str, keep: usize) -> String {
    let n = text.chars().count();
    if n <= keep {
        text.to_string()
    } else {
        format!("…{}", text.chars().skip(n - keep).collect::<String>())
    }
}

/// One run of a job (already claimed); records the outcome and releases it.
async fn execute(s: &AppState, job: Value) {
    let id = job["id"].as_i64().unwrap_or_default();
    let name = job["name"].as_str().unwrap_or("job").to_string();
    let outcome = match job["kind"].as_str() {
        Some("agent") => run_agent(s, &job).await,
        _ => run_tool(s, &job).await,
    };
    let (status, output, session) = match outcome {
        Ok((out, sess)) => ("ok", out, sess),
        Err(e) => ("error", e, None),
    };
    let _ = db::finish_job(&s.db.lock().unwrap(), id, status, &tail(&output, OUTPUT_KEEP), session.as_deref());
    println!("[relie] job {name} → {status}");
    release(id);
    emit(s, json!({ "type": "jobs", "ran": name, "status": status }));
    if status == "ok" {
        emit(s, json!({ "type": "projects" }));
        emit(s, json!({ "type": "library" }));
    }
}

async fn run_tool(s: &AppState, job: &Value) -> std::result::Result<(String, Option<String>), String> {
    let name = job["name"].as_str().unwrap_or("job");
    let tool_name = job["tool"].as_str().unwrap_or_default();
    let tool = crate::infra::plugins::scan(&s.ws)
        .into_iter()
        .flat_map(|p| p.tools)
        .find(|t| t.name.eq_ignore_ascii_case(tool_name) || t.name.trim_end_matches(".ps1").trim_end_matches(".py").eq_ignore_ascii_case(tool_name))
        .ok_or_else(|| format!("Tool {tool_name} is no longer installed or its plugin is disabled"))?;
    let out_rel = job["outDir"].as_str().unwrap_or(name).to_string();
    let out_abs = s.ws.join("library").join(&out_rel);
    std::fs::create_dir_all(&out_abs).map_err(|e| format!("Couldn't create {out_rel}: {e}"))?;
    let out_ws_rel = format!("library/{out_rel}");
    let project = job["project"].as_str().unwrap_or("");
    let args: Vec<String> = job["args"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(|a| a.replace("{out_abs}", &out_abs.display().to_string()).replace("{out}", &out_ws_rel).replace("{project}", project).replace("{job}", name))
        .collect();

    let mut parts = tool.command.split_whitespace();
    let program = parts.next().ok_or("Empty tool command")?;
    let mut cmd = Command::new(program);
    cmd.args(parts)
        .args(&args)
        .current_dir(&s.ws)
        .env("RELIE_WORKSPACE", &s.ws)
        .env("RELIE_PORT", s.port.to_string())
        .env("RELIE_TOKEN", &*s.token)
        .env("RELIE_LINKS", "{}")
        .env("RELIE_JOB", name)
        .env("RELIE_JOB_OUT", &out_abs)
        .creation_flags(crate::infra::os::NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(RUN_LIMIT, cmd.output())
        .await
        .map_err(|_| format!("Stopped after {} min", RUN_LIMIT.as_secs() / 60))?
        .map_err(|e| format!("Couldn't start {tool_name}: {e}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));

    // full log for the user; the database keeps the tail
    let log_dir = s.ws.join("jobs");
    let _ = std::fs::create_dir_all(&log_dir);
    let _ = std::fs::write(
        log_dir.join(format!("{name}.log")),
        format!("# {name} · {} · {tool_name} {}\n\n{text}", chrono::Local::now().format("%Y-%m-%d %H:%M"), args.join(" ")),
    );
    if !out.status.success() {
        return Err(if text.trim().is_empty() { format!("{tool_name} exited with {}", out.status) } else { text });
    }
    // file the results under the project and index them
    {
        let mut c = s.db.lock().unwrap();
        if !project.is_empty() {
            let _ = db::tag_project_item(&c, "library", &out_rel, Some(project));
        }
        let _ = db::rescan_library(&mut c, &s.ws);
    }
    Ok((if text.trim().is_empty() { format!("Done → {out_ws_rel}") } else { text }, None))
}

async fn run_agent(s: &AppState, job: &Value) -> std::result::Result<(String, Option<String>), String> {
    // a previous run still working: don't stack another agent on top
    if let Some(prev) = job["lastSession"].as_str() {
        if s.procs.lock().unwrap().contains_key(prev) {
            return Ok(("Skipped: the previous run's agent is still working".into(), None));
        }
    }
    let name = job["name"].as_str().unwrap_or("job");
    let mut prompt = format!("[Background job \"{name}\"] {}", job["prompt"].as_str().unwrap_or_default());
    if let Some(out) = job["outDir"].as_str() {
        let _ = std::fs::create_dir_all(s.ws.join("library").join(out));
        prompt += &format!("\n\nWrite this job's results into library/{out}/ (it's filed under the project).");
        if let Some(p) = job["project"].as_str() {
            let _ = db::tag_project_item(&s.db.lock().unwrap(), "library", out, Some(p));
        }
    }
    let project = job["project"].as_str().map(String::from);
    let v = super::sessions::create(s, prompt, None, project).await.map_err(|e| e.to_string())?;
    let sid = v["session"]["id"].as_str().map(String::from);
    Ok((format!("Started agent session {}", sid.as_deref().unwrap_or("?")), sid))
}
