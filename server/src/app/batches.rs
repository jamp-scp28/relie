//! Parallel batch runner & git worktree orchestration.
use super::{e500, emit, sessions, AppState, Error, Result};
use crate::infra::{db, gitstatus, worktree};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};

const RESOLVER_PREFIX: &str = "[Resolve & Unblock]";

pub(crate) fn batch_lock(batch_id: i64) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut g = map.lock();
    g.entry(batch_id)
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

fn replace_repo_dir(base_dirs: &[String], repo_root: &str, wt_str: &str) -> Vec<String> {
    let mut dirs = base_dirs.to_vec();
    let mut replaced = false;
    for d in &mut dirs {
        if d == repo_root || gitstatus::repo_root(Path::new(d)).is_some_and(|r| r.display().to_string() == repo_root) {
            *d = wt_str.to_string();
            replaced = true;
        }
    }
    if !replaced {
        dirs.push(wt_str.to_string());
    }
    dirs
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchTaskInput {
    pub title: String,
    pub prompt: Option<String>,
    pub extra_context: Option<String>,
    pub wave: Option<i64>,
    pub engine: Option<String>,
    pub model: Option<String>,
    pub skip: Option<bool>,
    #[serde(alias = "owned_files")]
    pub owned_files: Option<Vec<String>>,
    #[serde(alias = "expected_outcome")]
    pub expected_outcome: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartBatchRequest {
    pub source_session_id: Option<String>,
    pub goal_id: Option<i64>,
    pub title: Option<String>,
    pub repo_root: Option<String>,
    pub max_concurrency: Option<usize>,
    pub proposal_ids_to_consume: Option<Vec<i64>>,
    #[serde(alias = "expected_result")]
    pub expected_result: Option<String>,
    pub tasks: Vec<BatchTaskInput>,
}

pub fn list(s: &AppState, goal_id: Option<i64>) -> Result<Value> {
    let c = s.db.lock();
    let batches = db::list_batches(&c, goal_id).map_err(e500)?;
    Ok(json!({ "batches": batches }))
}

pub fn get(s: &AppState, batch_id: i64) -> Result<Value> {
    let c = s.db.lock();
    let b = db::get_batch_row(&c, batch_id)
        .map_err(e500)?
        .ok_or_else(|| Error::NotFound(format!("Batch #{batch_id} not found")))?;
    let val = db::batch_to_json(&c, &b).map_err(e500)?;
    Ok(json!({ "batch": val }))
}

pub async fn start_batch(s: &AppState, req: StartBatchRequest) -> Result<Value> {
    let active_count = req.tasks.iter().filter(|t| !t.skip.unwrap_or(false) && !t.title.trim().is_empty()).count();
    if active_count == 0 {
        return Err(Error::Bad("At least one non-skipped task is required".into()));
    }
    let max_conc = req.max_concurrency.unwrap_or(3).clamp(1, 6);
    let now = chrono::Utc::now().to_rfc3339();

    // Resolve source session, project, dirs, mcp, goal_id
    let (source_sid, goal_id, project, dirs, _mcp) = {
        let c = s.db.lock();
        let src_sid = if let Some(ref sid) = req.source_session_id {
            sid.clone()
        } else if let Some(gid) = req.goal_id {
            c.query_row(
                "SELECT id FROM sessions WHERE goal_id = ?1 ORDER BY updated_at DESC LIMIT 1",
                [gid],
                |r| r.get::<_, String>(0),
            )
            .map_err(|_| Error::NotFound("No session found for this goal".into()))?
        } else {
            return Err(Error::Bad("sourceSessionId or goalId is required".into()));
        };

        let meta = db::session_meta(&c, &src_sid).map_err(|_| Error::NotFound("Source session not found".into()))?;
        let (sess_goal, _, _) = db::session_lineage(&c, &src_sid).unwrap_or((None, None, 0));
        let mut gid = req.goal_id.or(sess_goal);
        // Promote batches launched without an open goal (including from the Loose group) to their own Goal.
        if gid.and_then(|g| db::get_goal(&c, g).ok().flatten()).is_none_or(|g| !g.is_open()) {
            let g_title = req
                .title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .unwrap_or("Parallel Batch");
            let new_g = db::add_goal(&c, meta.project.as_deref(), g_title, "", "", &now).map_err(e500)?;
            gid = Some(new_g);
        }
        (src_sid, gid, meta.project, meta.dirs, meta.mcp)
    };

    let repo_root = resolve_repo_root(
        req.repo_root.as_deref(),
        &dirs,
        req.title.as_deref().unwrap_or(""),
        &req.tasks,
    );
    let base_branch = if !repo_root.is_empty() {
        let r = repo_root.clone();
        tokio::task::spawn_blocking(move || worktree::current_branch(Path::new(&r)))
            .await
            .unwrap_or(None)
            .unwrap_or_else(|| "main".into())
    } else {
        String::new()
    };

    let title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("Parallel Batch")
        .to_string();

    let batch_id = {
        let c = s.db.lock();
        let bid = db::create_batch(
            &c,
            goal_id,
            &source_sid,
            &title,
            project.as_deref(),
            &repo_root,
            &base_branch,
            "",
            max_conc,
            &now,
        )
        .map_err(e500)?;

        let int_branch = if !repo_root.is_empty() {
            match goal_id {
                Some(g) => format!("relie/goal-{g}-b{bid}"),
                None => format!("relie/batch-{bid}"),
            }
        } else {
            String::new()
        };
        db::set_batch_integration_branches(&c, bid, &int_branch, "", &now).map_err(e500)?;
        if let Some(exp) = req.expected_result.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            db::set_batch_expected_result(&c, bid, Some(exp), &now).map_err(e500)?;
        }

        for (i, t) in req.tasks.iter().enumerate() {
            let t_title = t.title.trim();
            if t_title.is_empty() {
                continue;
            }
            let status = if t.skip.unwrap_or(false) { "skipped" } else { "queued" };
            let prompt = t.prompt.as_deref().map(str::trim).filter(|p| !p.is_empty()).unwrap_or(t_title);
            let extra = t.extra_context.as_deref().map(str::trim).unwrap_or("");
            let wave = t.wave.unwrap_or(1).max(1);
            let tid = db::add_batch_task(
                &c,
                bid,
                i as i64,
                wave,
                t_title,
                prompt,
                extra,
                t.engine.as_deref().map(str::trim).filter(|e| !e.is_empty()),
                t.model.as_deref().map(str::trim).filter(|m| !m.is_empty()),
                status,
                &now,
            )
            .map_err(e500)?;
            let owned: Vec<String> = t
                .owned_files
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|f| f.trim().to_string())
                .filter(|f| !f.is_empty())
                .collect();
            let outcome = t.expected_outcome.as_deref().map(str::trim).unwrap_or("");
            if !owned.is_empty() || !outcome.is_empty() {
                db::set_task_contract(&c, tid, &owned, outcome, &now).map_err(e500)?;
            }
        }

        if let Some(ref pids) = req.proposal_ids_to_consume {
            for pid in pids {
                let _ = db::take_proposal(&c, *pid);
            }
        }
        if let Some(g) = goal_id {
            let _ = db::add_event(&c, g, "note", None, &format!("started batch #{bid}: {title} ({active_count} tasks)"), &now);
        }
        bid
    };

    // Create the integration branch from base_branch
    if !repo_root.is_empty() {
        let int_branch = {
            let c = s.db.lock();
            db::get_batch_row(&c, batch_id).map_err(e500)?.map(|b| b.integration_branch).unwrap_or_default()
        };
        let r = repo_root.clone();
        let b = base_branch.clone();
        let ib = int_branch.clone();
        let res = tokio::task::spawn_blocking(move || worktree::ensure_branch(Path::new(&r), &ib, &b))
            .await
            .map_err(e500)?;
        if let Err(e) = res {
            let now = chrono::Utc::now().to_rfc3339();
            let c = s.db.lock();
            let _ = db::update_batch_status(&c, batch_id, "failed", &now);
            return Err(Error::Bad(format!("Failed to create integration branch {int_branch}: {e}")));
        }
    }

    emit(s, json!({ "type": "proposals" }));
    emit(s, json!({ "type": "goals" }));
    emit(s, json!({ "type": "batches" }));

    dispatch_ready(s, batch_id).await;

    get(s, batch_id)
}

pub fn dispatch_ready<'a>(s: &'a AppState, batch_id: i64) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
    loop {
        let (batch, tasks, source_meta) = {
            let c = s.db.lock();
            let Some(b) = db::get_batch_row(&c, batch_id).ok().flatten() else {
                return;
            };
            if b.status != "running" {
                return;
            }
            let tasks = db::list_batch_tasks(&c, batch_id).unwrap_or_default();
            let meta = db::session_meta(&c, &b.source_session_id).ok();
            (b, tasks, meta)
        };

        let running_count = tasks.iter().filter(|t| t.status == "running" || t.status == "merging").count();
        let active_wave = tasks
            .iter()
            .filter(|t| t.status == "queued" || t.status == "running" || t.status == "merging")
            .map(|t| t.wave)
            .min();

        let Some(wave) = active_wave else {
            finalize_batch(s, batch_id).await;
            return;
        };

        let prior_wave_failed = tasks
            .iter()
            .any(|t| t.wave < wave && (t.status == "failed" || t.status == "conflict"));
        if prior_wave_failed {
            finalize_batch(s, batch_id).await;
            return;
        }

        if running_count >= batch.max_concurrency {
            return;
        }

        let Some(next_task) = tasks.iter().find(|t| t.wave == wave && t.status == "queued").cloned() else {
            // Current wave still has running/merging tasks, wait for them to finish.
            return;
        };

        // Provision worktree if repo_root is present
        let (worker_dirs, wt_path_str, branch_name) = if !batch.repo_root.is_empty() {
            let repo = Path::new(&batch.repo_root);
            let repo_name = repo
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "repo".into());
            let wt_path = worktree::worktree_base(repo, Some(&s.ws)).join(format!("{repo_name}-b{batch_id}-t{}", next_task.id));
            let branch = format!("relie/b{batch_id}-t{}", next_task.id);

            let r_clone = batch.repo_root.clone();
            let wt_clone = wt_path.clone();
            let ws_clone = s.ws.clone();
            let br_clone = branch.clone();
            let int_br = batch.integration_branch.clone();
            let wt_res = tokio::task::spawn_blocking(move || {
                worktree::ensure_outside_workspace(&wt_clone, &ws_clone)?;
                worktree::create_worker_worktree(Path::new(&r_clone), &wt_clone, &br_clone, &int_br)
            })
            .await;

            match wt_res {
                Ok(Ok(())) => {
                    let wt_str = wt_path.display().to_string();
                    let base_dirs = source_meta.as_ref().map(|m| m.dirs.as_slice()).unwrap_or(&[]);
                    (replace_repo_dir(base_dirs, &batch.repo_root, &wt_str), wt_str, branch)
                }
                Ok(Err(e)) => {
                    let now = chrono::Utc::now().to_rfc3339();
                    let c = s.db.lock();
                    let _ = db::update_task_status(&c, next_task.id, "failed", Some(&format!("Worktree error: {e}")), &now);
                    emit(s, json!({ "type": "batches" }));
                    continue;
                }
                Err(e) => {
                    let now = chrono::Utc::now().to_rfc3339();
                    let c = s.db.lock();
                    let _ = db::update_task_status(&c, next_task.id, "failed", Some(&format!("Worktree join error: {e}")), &now);
                    emit(s, json!({ "type": "batches" }));
                    continue;
                }
            }
        } else {
            let dirs = source_meta.as_ref().map(|m| m.dirs.clone()).unwrap_or_default();
            (dirs, String::new(), String::new())
        };

        let mut full_prompt = next_task.prompt.clone();
        if !next_task.extra_context.trim().is_empty() {
            full_prompt.push_str(&format!("\n\n[User's additional instructions / context:]\n{}", next_task.extra_context.trim()));
        }
        if !wt_path_str.is_empty() {
            full_prompt.push_str(&format!(
                "\n\n[Parallel batch worker #{} (wave {}) in isolated git worktree `{}` on branch `{}`.\n\
                 - Make all edits inside your assigned worktree directory.\n\
                 - Commit your changes to `{}` when finished.\n\
                 - Do not spawn sub-sessions or merge into main yourself.]",
                next_task.id, next_task.wave, wt_path_str, branch_name, branch_name
            ));
        }

        let engine = next_task
            .engine
            .clone()
            .or_else(|| source_meta.as_ref().map(|m| m.engine.clone()));
        let model = next_task.model.clone().or_else(|| {
            let same_engine = engine.as_deref().is_none_or(|e| source_meta.as_ref().is_some_and(|m| m.engine == e));
            if same_engine {
                source_meta.as_ref().and_then(|m| m.model.clone())
            } else {
                None
            }
        });
        let mcp = source_meta.as_ref().map(|m| m.mcp.clone()).unwrap_or_default();

        // Pre-insert session placeholder or create via sessions::create_batch_worker
        let now = chrono::Utc::now().to_rfc3339();
        match sessions::create_batch_worker(
            s,
            next_task.id,
            full_prompt,
            engine,
            model,
            batch.project.clone(),
            &worker_dirs,
            &mcp,
            batch.goal_id,
            batch.source_session_id.clone(),
            &wt_path_str,
            &branch_name,
        )
        .await
        {
            Ok(_) => {
                emit(s, json!({ "type": "batches" }));
            }
            Err(e) => {
                if !wt_path_str.is_empty() && !batch.repo_root.is_empty() {
                    let r = batch.repo_root.clone();
                    let w = wt_path_str.clone();
                    let br = branch_name.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        worktree::remove_worktree(Path::new(&r), Path::new(&w));
                        worktree::delete_branch(Path::new(&r), &br);
                    })
                    .await;
                }
                let c = s.db.lock();
                let _ = db::update_task_status(&c, next_task.id, "failed", Some(&e.to_string()), &now);
                emit(s, json!({ "type": "batches" }));
            }
        }
    }
    })
}

pub async fn on_session_done(s: &AppState, session_id: &str, ok: bool, err_msg: Option<&str>) {
    let (found, is_review) = {
        let c = s.db.lock();
        if let Some(t) = db::find_task_by_session(&c, session_id).ok().flatten() {
            if t.status != "running" {
                (None, false)
            } else {
                (db::get_batch_row(&c, t.batch_id).ok().flatten().map(|b| (t, b)), false)
            }
        } else {
            let rev = db::find_review_by_session(&c, session_id).ok().flatten().is_some();
            (None, rev)
        }
    };
    let Some((task, batch)) = found else {
        if is_review {
            super::review::on_review_session_done(s, session_id, ok, err_msg).await;
        }
        return;
    };

    let is_resolver = task.title.starts_with(RESOLVER_PREFIX);
    let now = chrono::Utc::now().to_rfc3339();
    if !ok {
        if !is_resolver && !task.worktree_path.is_empty() && !batch.repo_root.is_empty() {
            let r = batch.repo_root.clone();
            let w = task.worktree_path.clone();
            let _ = tokio::task::spawn_blocking(move || worktree::remove_worktree(Path::new(&r), Path::new(&w))).await;
        }
        {
            let c = s.db.lock();
            let _ = db::update_task_status(&c, task.id, "failed", err_msg, &now);
        }
        emit(s, json!({ "type": "batches" }));
        dispatch_ready(s, batch.id).await;
        return;
    }

    if is_resolver {
        let lock = batch_lock(batch.id);
        let _guard = lock.lock().await;
        let all_tasks = {
            let c = s.db.lock();
            db::list_batch_tasks(&c, batch.id).unwrap_or_default()
        };
        if !task.worktree_path.is_empty() && !batch.repo_root.is_empty() {
            let r = batch.repo_root.clone();
            let wt = task.worktree_path.clone();
            let conflict_branches: Vec<String> = all_tasks
                .iter()
                .filter(|t| t.id != task.id && t.status == "conflict" && !t.branch_name.is_empty())
                .map(|t| t.branch_name.clone())
                .collect();
            let commit_res = tokio::task::spawn_blocking(move || {
                let wt_path = Path::new(&wt);
                let (files, stat) = worktree::dirty_summary(wt_path);
                let msg = crate::domain::commit_msg::for_commit(
                    "resolve batch conflicts and failures",
                    &files,
                    stat.as_deref(),
                );
                let res = worktree::commit_all_if_dirty(wt_path, &msg);
                for br in conflict_branches {
                    worktree::delete_branch(Path::new(&r), &br);
                }
                res
            })
            .await;
            if let Ok(Err(e)) = commit_res {
                {
                    let c = s.db.lock();
                    let _ = db::update_task_status(&c, task.id, "failed", Some(&format!("Auto-commit failed: {e}")), &now);
                }
                drop(_guard);
                emit(s, json!({ "type": "batches" }));
                dispatch_ready(s, batch.id).await;
                return;
            }
        }
        let now2 = chrono::Utc::now().to_rfc3339();
        {
            let c = s.db.lock();
            let _ = db::update_task_status(&c, task.id, "done", None, &now2);
            for t in &all_tasks {
                if t.id != task.id && (t.status == "failed" || t.status == "conflict") {
                    let _ = db::update_task_status(&c, t.id, "done", None, &now2);
                }
            }
        }
        drop(_guard);
        emit(s, json!({ "type": "batches" }));
        dispatch_ready(s, batch.id).await;
        return;
    }

    if task.worktree_path.is_empty() || batch.repo_root.is_empty() {
        {
            let c = s.db.lock();
            let _ = db::update_task_status(&c, task.id, "merged", None, &now);
        }
        emit(s, json!({ "type": "batches" }));
        dispatch_ready(s, batch.id).await;
        return;
    }

    {
        let c = s.db.lock();
        let _ = db::update_task_status(&c, task.id, "merging", None, &now);
    }
    emit(s, json!({ "type": "batches" }));

    let lock = batch_lock(batch.id);
    let _guard = lock.lock().await;

    // Re-read integration_worktree under the per-batch lock so concurrent workers don't race.
    let current_int_wt = {
        let c = s.db.lock();
        db::get_batch_row(&c, batch.id)
            .ok()
            .flatten()
            .map(|b| b.integration_worktree)
            .unwrap_or_else(|| batch.integration_worktree.clone())
    };

    let repo_root = batch.repo_root.clone();
    let wt_path = task.worktree_path.clone();
    let worker_branch = task.branch_name.clone();
    let int_branch = batch.integration_branch.clone();
    let mut int_wt = current_int_wt.clone();
    let task_title = task.title.clone();
    let task_id = task.id;
    let batch_id = batch.id;
    let ws_root = s.ws.clone();

    let merge_res = tokio::task::spawn_blocking(move || -> Result<(String, std::result::Result<&'static str, (String, &'static str)>)> {
        let repo = Path::new(&repo_root);
        let wt = Path::new(&wt_path);
        let (dirty_files, dirty_stat) = worktree::dirty_summary(wt);
        let auto_commit_msg = crate::domain::commit_msg::for_commit(&task_title, &dirty_files, dirty_stat.as_deref());
        let committed = match worktree::commit_all_if_dirty(wt, &auto_commit_msg) {
            Ok(c) => c,
            Err(e) => {
                worktree::remove_worktree(repo, wt);
                return Ok((int_wt, Err((format!("Auto-commit failed: {e}"), "conflict"))));
            }
        };
        if !committed && worktree::commits_ahead(repo, &int_branch, &worker_branch) == 0 {
            worktree::remove_worktree(repo, wt);
            worktree::delete_branch(repo, &worker_branch);
            return Ok((int_wt, Ok("done")));
        }
        if int_wt.is_empty() {
            let repo_name = repo
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "repo".into());
            let p = worktree::worktree_base(repo, Some(&ws_root)).join(format!("{repo_name}-b{batch_id}-int"));
            int_wt = p.display().to_string();
        }
        if let Err(e) = worktree::ensure_outside_workspace(Path::new(&int_wt), &ws_root)
            .and_then(|()| worktree::attach_worktree(repo, Path::new(&int_wt), &int_branch))
        {
            worktree::remove_worktree(repo, wt);
            return Ok((int_wt, Err((format!("Integration worktree failed: {e}"), "conflict"))));
        }
        let (merge_files, merge_stat) = worktree::branch_diff_summary(Path::new(&int_wt), &int_branch, &worker_branch);
        let merge_msg = crate::domain::commit_msg::for_task_merge(
            task_id,
            &task_title,
            &worker_branch,
            &merge_files,
            merge_stat.as_deref(),
        );
        let m = worktree::merge_into_integration(Path::new(&int_wt), &worker_branch, &merge_msg);
        // Always clean up the worker worktree once merged (or on conflict, keeping the branch)
        worktree::remove_worktree(repo, wt);
        if m.is_ok() {
            worktree::delete_branch(repo, &worker_branch);
        }
        Ok((int_wt, m.map(|()| "merged").map_err(|e| (e, "conflict"))))
    })
    .await;

    let now2 = chrono::Utc::now().to_rfc3339();
    {
        let c = s.db.lock();
        match merge_res {
            Ok(Ok((new_int_wt, Ok(new_status)))) => {
                if !new_int_wt.is_empty() && new_int_wt != current_int_wt {
                    let _ = db::set_batch_integration_worktree(&c, batch.id, &new_int_wt, &now2);
                }
                let _ = db::update_task_status(&c, task.id, new_status, None, &now2);
            }
            Ok(Ok((new_int_wt, Err((err, status))))) => {
                if !new_int_wt.is_empty() && new_int_wt != current_int_wt {
                    let _ = db::set_batch_integration_worktree(&c, batch.id, &new_int_wt, &now2);
                }
                let _ = db::update_task_status(&c, task.id, status, Some(&err), &now2);
            }
            Ok(Err(e)) => {
                let _ = db::update_task_status(&c, task.id, "failed", Some(&e.to_string()), &now2);
            }
            Err(e) => {
                let _ = db::update_task_status(&c, task.id, "failed", Some(&e.to_string()), &now2);
            }
        }
    }
    drop(_guard);
    emit(s, json!({ "type": "batches" }));
    dispatch_ready(s, batch.id).await;
}

async fn finalize_batch(s: &AppState, batch_id: i64) {
    let lock = batch_lock(batch_id);
    let _guard = lock.lock().await;
    let (batch, tasks) = {
        let c = s.db.lock();
        let Some(b) = db::get_batch_row(&c, batch_id).ok().flatten() else {
            return;
        };
        let tasks = db::list_batch_tasks(&c, batch_id).unwrap_or_default();
        (b, tasks)
    };

    let has_failures = tasks.iter().any(|t| t.status == "failed" || t.status == "conflict");
    let new_status = if has_failures { "failed" } else { "completed" };
    let has_int_commits = if new_status == "completed" && !batch.repo_root.is_empty() && !batch.integration_branch.is_empty() {
        let r = batch.repo_root.clone();
        let b = batch.base_branch.clone();
        let ib = batch.integration_branch.clone();
        tokio::task::spawn_blocking(move || worktree::commits_ahead(Path::new(&r), &b, &ib) > 0)
            .await
            .unwrap_or(false)
    } else {
        false
    };

    let repo_cfg = if !batch.repo_root.is_empty() {
        super::gates::load_repo_config(&s.ws, &batch.repo_root)
    } else {
        super::gates::RepoConfig::default()
    };

    let mut temp_preflight_wt: Option<std::path::PathBuf> = None;
    let preflight_pkt = if new_status == "completed" && has_int_commits {
        let needs_wt = repo_cfg.review.verify_cmd.as_deref().is_some_and(|c| !c.trim().is_empty())
            || repo_cfg.review.impact_analysis
            || repo_cfg.review.security_scan;
        let effective_wt = if !batch.integration_worktree.is_empty() && Path::new(&batch.integration_worktree).exists() {
            std::path::PathBuf::from(&batch.integration_worktree)
        } else if needs_wt {
            let repo = Path::new(&batch.repo_root);
            let repo_name = repo
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "repo".into());
            let p = worktree::worktree_base(repo, Some(&s.ws)).join(format!("{repo_name}-b{batch_id}-pre"));
            let r_clone = batch.repo_root.clone();
            let p_clone = p.clone();
            let ws_clone = s.ws.clone();
            let ib = batch.integration_branch.clone();
            let attached = tokio::task::spawn_blocking(move || {
                worktree::ensure_outside_workspace(&p_clone, &ws_clone)?;
                worktree::attach_worktree(Path::new(&r_clone), &p_clone, &ib)
            })
            .await
            .ok()
            .and_then(|res| res.ok())
            .is_some();
            if attached {
                temp_preflight_wt = Some(p.clone());
                p
            } else {
                std::path::PathBuf::from(&batch.repo_root)
            }
        } else {
            std::path::PathBuf::from(&batch.repo_root)
        };
        super::review::run_and_persist_preflight(s, &batch, &tasks, &effective_wt).await
    } else {
        None
    };

    if let Some(ref pre_wt) = temp_preflight_wt {
        let r = batch.repo_root.clone();
        let pw = pre_wt.clone();
        let _ = tokio::task::spawn_blocking(move || worktree::remove_worktree(Path::new(&r), &pw)).await;
    }

    if !batch.integration_worktree.is_empty() && !batch.repo_root.is_empty() {
        let r = batch.repo_root.clone();
        let iw = batch.integration_worktree.clone();
        let _ = tokio::task::spawn_blocking(move || worktree::remove_worktree(Path::new(&r), Path::new(&iw))).await;
    }

    let now = chrono::Utc::now().to_rfc3339();
    let should_auto_review = {
        let c = s.db.lock();
        let _ = db::set_batch_integration_worktree(&c, batch_id, "", &now);
        let _ = db::update_batch_status(&c, batch_id, new_status, &now);
        if has_int_commits {
            let gate_text = format!(
                "[Gate] Merge {} into {} (batch #{})",
                batch.integration_branch, batch.base_branch, batch_id
            );
            let pattern = format!("[Gate] Merge %(batch #{batch_id})%");
            let _ = c.execute(
                "DELETE FROM proposals WHERE kind = 'gate' AND text LIKE ?1",
                [&pattern],
            );
            let _ = c.execute(
                "INSERT INTO proposals (session_id, text, created_at, goal_id, kind) VALUES (?1, ?2, ?3, ?4, 'gate')",
                rusqlite::params![&batch.source_session_id, &gate_text, &now, batch.goal_id],
            );
        }
        if let Some(g) = batch.goal_id {
            let _ = db::add_event(&c, g, "note", None, &format!("batch #{batch_id} {new_status}"), &now);
        }

        if new_status == "completed" && has_int_commits {
            let policy = repo_cfg.review.auto_review.as_deref().unwrap_or("off");
            let is_critical = preflight_pkt
                .as_ref()
                .is_some_and(|p| p.risk_tier == crate::domain::review::RiskTier::Critical);
            let has_pending_fix_followup = db::list_batch_reviews(&c, batch_id)
                .ok()
                .and_then(|revs| revs.into_iter().last())
                .is_some_and(|r| r.verdict.as_deref() == Some("CHANGES_REQUESTED"));
            policy == "always" || (policy == "critical" && is_critical) || has_pending_fix_followup
        } else {
            false
        }
    };

    drop(_guard);
    emit(s, json!({ "type": "batches" }));
    emit(s, json!({ "type": "proposals" }));
    emit(s, json!({ "type": "goals" }));

    if should_auto_review {
        if let Err(e) = super::review::start_review(s, batch_id, Default::default()).await {
            eprintln!("[relie] auto-review for batch #{batch_id}: {e}");
        }
    }
}

pub async fn merge_batch_to_base(s: &AppState, batch_id: i64) -> Result<Value> {
    let lock = batch_lock(batch_id);
    let _guard = lock.lock().await;
    let batch = {
        let c = s.db.lock();
        db::get_batch_row(&c, batch_id)
            .map_err(e500)?
            .ok_or_else(|| Error::NotFound(format!("Batch #{batch_id} not found")))?
    };
    if batch.repo_root.is_empty() || batch.integration_branch.is_empty() {
        return Err(Error::Bad("This batch has no git integration branch".into()));
    }
    let repo = batch.repo_root.clone();
    let int_br = batch.integration_branch.clone();
    let base_br = if batch.base_branch.is_empty() { "main".into() } else { batch.base_branch.clone() };
    let int_wt = batch.integration_worktree.clone();

    let res = tokio::task::spawn_blocking(move || {
        let r = Path::new(&repo);
        if !int_wt.is_empty() {
            worktree::remove_worktree(r, Path::new(&int_wt));
        }
        worktree::merge_integration_into_base(r, &int_br, &base_br)
    })
    .await
    .map_err(e500)?;

    match res {
        Ok(msg) => {
            let now = chrono::Utc::now().to_rfc3339();
            let c = s.db.lock();
            db::update_batch_status(&c, batch_id, "merged", &now).map_err(e500)?;
            db::set_batch_integration_worktree(&c, batch_id, "", &now).map_err(e500)?;
            // Also clear any matching gate proposal
            let pattern = format!("%(batch #{batch_id})%");
            let _ = c.execute("DELETE FROM proposals WHERE kind = 'gate' AND text LIKE ?1", [&pattern]);
            if let Some(g) = batch.goal_id {
                let _ = db::add_event(
                    &c,
                    g,
                    "note",
                    None,
                    &format!("merged batch #{batch_id} ({}) into {}", batch.integration_branch, batch.base_branch),
                    &now,
                );
            }
            emit(s, json!({ "type": "batches" }));
            emit(s, json!({ "type": "proposals" }));
            emit(s, json!({ "type": "goals" }));
            Ok(json!({ "ok": true, "message": msg }))
        }
        Err(e) => Err(Error::Conflict(format!("Merge failed: {e}"))),
    }
}

pub async fn resolve_batch(s: &AppState, batch_id: i64) -> Result<Value> {
    let lock = batch_lock(batch_id);
    let _guard = lock.lock().await;

    let (batch, tasks, source_meta) = {
        let c = s.db.lock();
        let b = db::get_batch_row(&c, batch_id)
            .map_err(e500)?
            .ok_or_else(|| Error::NotFound(format!("Batch #{batch_id} not found")))?;
        let t = db::list_batch_tasks(&c, batch_id).map_err(e500)?;
        let meta = db::session_meta(&c, &b.source_session_id).ok();
        (b, t, meta)
    };

    if batch.status == "running" || tasks.iter().any(|t| t.status == "running" || t.status == "merging") {
        return Err(Error::Conflict("Batch is currently running".into()));
    }

    let failed_tasks: Vec<&db::BatchTaskRow> = tasks
        .iter()
        .filter(|t| t.status == "failed" || t.status == "conflict")
        .collect();
    if failed_tasks.is_empty() {
        return Err(Error::Bad("No failed or conflicted tasks to resolve".into()));
    }

    let now = chrono::Utc::now().to_rfc3339();
    let mut int_wt = batch.integration_worktree.clone();
    if !batch.repo_root.is_empty() && !batch.integration_branch.is_empty() {
        let repo_root = batch.repo_root.clone();
        let base_br = if batch.base_branch.is_empty() { "main".into() } else { batch.base_branch.clone() };
        let int_br = batch.integration_branch.clone();
        if int_wt.is_empty() {
            let repo = Path::new(&repo_root);
            let repo_name = repo
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "repo".into());
            int_wt = worktree::worktree_base(repo, Some(&s.ws))
                .join(format!("{repo_name}-b{batch_id}-int"))
                .display()
                .to_string();
        }
        let wt_clone = int_wt.clone();
        let ws_clone = s.ws.clone();
        tokio::task::spawn_blocking(move || -> std::result::Result<(), String> {
            let repo = Path::new(&repo_root);
            worktree::ensure_outside_workspace(Path::new(&wt_clone), &ws_clone)?;
            worktree::ensure_branch(repo, &int_br, &base_br)?;
            worktree::attach_worktree(repo, Path::new(&wt_clone), &int_br)?;
            worktree::reset_integration_worktree(Path::new(&wt_clone))?;
            Ok(())
        })
        .await
        .map_err(e500)?
        .map_err(Error::Bad)?;

        let c = s.db.lock();
        db::set_batch_integration_worktree(&c, batch_id, &int_wt, &now).map_err(e500)?;
    }

    let resolver_wave = failed_tasks.iter().map(|t| t.wave).min().unwrap_or(1);
    let next_ord = tasks.iter().map(|t| t.ord).max().unwrap_or(0) + 1;

    let mut summary_lines = Vec::new();
    for t in &tasks {
        let mut line = format!("- [W{}] #{} ({}) {}", t.wave, t.id, t.status, t.title);
        if !t.branch_name.is_empty() && (t.status == "conflict" || t.status == "failed") {
            line.push_str(&format!(" | branch: `{}`", t.branch_name));
        }
        if let Some(ref err) = t.error {
            if !err.trim().is_empty() {
                line.push_str(&format!(" | error: {}", err.trim()));
            }
        }
        summary_lines.push(line);
    }

    let work_dir_note = if !int_wt.is_empty() {
        format!(
            "Work inside the integration worktree `{}` on branch `{}` (base `{}`).",
            int_wt, batch.integration_branch, batch.base_branch
        )
    } else {
        "Work in the assigned project directory.".to_string()
    };

    let prompt = format!(
        "Audit and resolve the failures/conflicts in Parallel Batch #{batch_id} (\"{}\") so remaining waves or final merge can proceed cleanly.\n\n\
         {work_dir_note}\n\n\
         Batch tasks:\n{}\n\n\
         Instructions:\n\
         1. Inspect the current state of the integration branch (`git status`, `git log -n 10 --oneline`).\n\
         2. For any `conflict` task whose worker branch still exists, inspect its commits/diff (`git log ..<branch>` / `git diff ...<branch>`) and merge or cleanly apply its intended changes.\n\
         3. For any `failed` task, diagnose the root cause (code bug, missing wiring, build/test failure, or verification gap) and fix/complete it.\n\
         4. Run the relevant build/test/verification commands to confirm the integration branch is clean and passing.\n\
         5. Commit all resolved changes to `{}` (do NOT merge into `{}` yourself — Relie's merge gate handles that).",
        batch.title,
        summary_lines.join("\n"),
        batch.integration_branch,
        batch.base_branch,
    );

    let resolver_title = format!("{RESOLVER_PREFIX} Audit and resolve batch #{batch_id} issues");
    let resolver_task_id = {
        let c = s.db.lock();
        let tid = db::add_batch_task(
            &c,
            batch_id,
            next_ord,
            resolver_wave,
            &resolver_title,
            &prompt,
            "",
            None,
            None,
            "queued",
            &now,
        )
        .map_err(e500)?;
        db::update_batch_status(&c, batch_id, "running", &now).map_err(e500)?;
        if let Some(g) = batch.goal_id {
            let _ = db::add_event(&c, g, "note", None, &format!("started resolver for batch #{batch_id}"), &now);
        }
        tid
    };

    emit(s, json!({ "type": "batches" }));
    emit(s, json!({ "type": "goals" }));

    let base_dirs = source_meta.as_ref().map(|m| m.dirs.as_slice()).unwrap_or(&[]);
    let worker_dirs = if !int_wt.is_empty() && !batch.repo_root.is_empty() {
        replace_repo_dir(base_dirs, &batch.repo_root, &int_wt)
    } else {
        base_dirs.to_vec()
    };
    let engine = source_meta.as_ref().map(|m| m.engine.clone());
    let model = source_meta.as_ref().and_then(|m| m.model.clone());
    let mcp = source_meta.as_ref().map(|m| m.mcp.clone()).unwrap_or_default();

    let spawn_res = sessions::create_batch_worker(
        s,
        resolver_task_id,
        prompt,
        engine,
        model,
        batch.project.clone(),
        &worker_dirs,
        &mcp,
        batch.goal_id,
        batch.source_session_id.clone(),
        &int_wt,
        &batch.integration_branch,
    )
    .await;

    if let Err(e) = spawn_res {
        let now2 = chrono::Utc::now().to_rfc3339();
        {
            let c = s.db.lock();
            let _ = db::update_task_status(&c, resolver_task_id, "failed", Some(&e.to_string()), &now2);
        }
        drop(_guard);
        finalize_batch(s, batch_id).await;
        return Err(e);
    }

    emit(s, json!({ "type": "batches" }));
    get(s, batch_id)
}

pub async fn cancel_batch(s: &AppState, batch_id: i64) -> Result<Value> {
    let (batch, tasks) = {
        let c = s.db.lock();
        let b = db::get_batch_row(&c, batch_id)
            .map_err(e500)?
            .ok_or_else(|| Error::NotFound(format!("Batch #{batch_id} not found")))?;
        let t = db::list_batch_tasks(&c, batch_id).map_err(e500)?;
        (b, t)
    };

    for t in &tasks {
        if t.status == "running" {
            if let Some(ref sid) = t.session_id {
                sessions::signal_stop(s, sid, super::StopReason::UserStop);
            }
        }
    }

    if !batch.repo_root.is_empty() {
        let repo = batch.repo_root.clone();
        let int_wt = batch.integration_worktree.clone();
        let int_br = batch.integration_branch.clone();
        let wts: Vec<(String, String)> = tasks
            .iter()
            .filter(|t| !t.worktree_path.is_empty())
            .map(|t| (t.worktree_path.clone(), t.branch_name.clone()))
            .collect();
        let _ = tokio::task::spawn_blocking(move || {
            let r = Path::new(&repo);
            for (wt, br) in wts {
                worktree::remove_worktree(r, Path::new(&wt));
                if !br.is_empty() {
                    worktree::delete_branch(r, &br);
                }
            }
            if !int_wt.is_empty() {
                worktree::remove_worktree(r, Path::new(&int_wt));
            }
            if !int_br.is_empty() {
                worktree::delete_branch(r, &int_br);
            }
        })
        .await;
    }

    let now = chrono::Utc::now().to_rfc3339();
    {
        let c = s.db.lock();
        for t in &tasks {
            if t.status == "queued" || t.status == "running" || t.status == "merging" {
                let _ = db::update_task_status(&c, t.id, "skipped", Some("Batch cancelled"), &now);
            }
        }
        let _ = db::set_batch_integration_worktree(&c, batch_id, "", &now);
        let _ = db::update_batch_status(&c, batch_id, "cancelled", &now);
    }
    emit(s, json!({ "type": "batches" }));
    get(s, batch_id)
}

/// Picks the target git repository for a batch: honors an explicit `repo_root` if provided,
/// otherwise scores all git roots in `dirs` against file paths and repo names mentioned in tasks.
fn resolve_repo_root(explicit: Option<&str>, dirs: &[String], title: &str, tasks: &[BatchTaskInput]) -> String {
    if let Some(raw) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(root) = gitstatus::repo_root(Path::new(raw)) {
            return root.display().to_string();
        }
        return raw.to_string();
    }
    let candidates = gitstatus::repo_roots(dirs);
    if candidates.len() <= 1 {
        return candidates.into_iter().next().unwrap_or_default();
    }

    let mut corpus = String::from(title);
    for t in tasks.iter().filter(|t| !t.skip.unwrap_or(false)) {
        corpus.push(' ');
        corpus.push_str(&t.title);
        if let Some(ref p) = t.prompt {
            corpus.push(' ');
            corpus.push_str(p);
        }
        if let Some(ref e) = t.extra_context {
            corpus.push(' ');
            corpus.push_str(e);
        }
    }
    let corpus_lower = corpus.to_ascii_lowercase();
    let path_tokens: Vec<String> = corpus
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '(' | ')' | '[' | ']' | ',' | ';' | ':')).to_string())
        .filter(|w| (w.contains('/') || w.contains('\\')) && !w.starts_with("http"))
        .collect();

    let mut best_idx = 0;
    let mut best_score: i64 = -1;
    for (idx, cand) in candidates.iter().enumerate() {
        let root = Path::new(cand);
        let mut score: i64 = 0;
        if let Some(name) = root.file_name().and_then(|n| n.to_str()) {
            let name_l = name.to_ascii_lowercase();
            if !name_l.is_empty() && corpus_lower.contains(&name_l) {
                score += 3;
            }
        }
        for tok in &path_tokens {
            let rel = tok.trim_start_matches("./").trim_start_matches(".\\");
            let joined = root.join(rel);
            if joined.exists() {
                score += 10;
            } else if let Some(parent) = joined.parent() {
                if parent != root && parent.exists() {
                    score += 5;
                }
            }
        }
        if score > best_score {
            best_score = score;
            best_idx = idx;
        }
    }
    candidates.into_iter().nth(best_idx).unwrap_or_default()
}
