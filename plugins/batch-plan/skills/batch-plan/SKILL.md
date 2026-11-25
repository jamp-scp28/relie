# Skill: Batch Plan (Parallel Task Decomposition)
**Description:** Breaks a large feature, multi-step process, or goal into self-contained, non-overlapping, wave-ordered tasks ready for Relie's Parallel Batch Runner (`Run All in Parallel`).

Use this skill when the user invokes `/batch-plan` or asks to break down a large feature, refactor, migration, or multi-part workflow into parallel tasks.

## Workflow

1. **Scout the codebase first (don't guess paths):**
   - Read `CODEMAP.md` / `ARCHITECTURE.md` or inspect the relevant directories (`server/`, `ui/`, etc.) to verify exact file paths, module boundaries, and existing patterns.
   - Identify shared integration points (e.g., `mod.rs`, router registration, shared types, UI panels) that multiple features touch.

2. **Partition by file ownership & waves:**
   - **Wave 1 (`[Wave 1]`):** Tasks that touch **disjoint sets of files** and can run concurrently in isolated git worktrees without merge conflicts (e.g. Task A owns `server/src/infra/foo.rs`, Task B owns `desktop/island-gpui/src/console/bar.rs`, Task C owns `server/src/app/baz.rs`).
   - **Wave 2 (`[Wave 2]`):** Integration, wiring, or follow-up tasks that depend on Wave 1's types/APIs or touch shared files (e.g., wiring into `mod.rs` / `console/view.rs`, or end-to-end verification). Wave 2 starts automatically after Wave 1 merges into the `relie/goal-*` integration branch.
   - Keep wave count small (usually 1–2 waves, 2–8 tasks total).

3. **Make every task self-contained:**
   - Each batch worker starts a **fresh** session in a new worktree with **zero memory** of this planning conversation.
   - Every `<next-steps>` line must include:
     1. **What to build/change** and **exact file path(s)**
     2. **Key contract** (function/endpoint/type names or behavior)
     3. **Verification** (e.g., `cargo test <mod>`, `npx tsc --noEmit`, or check script)
   - Keep each line under ~450 characters so it stays crisp and readable in the Batch Review modal.

4. **Output format (so the user knows exactly what they are approving):**
   - Start your reply prose with:
     - **Target Repository:** the exact repo name (e.g. `relie`, `my-app`) so the user and batch runner know which repository will be branched.
     - **What You Are Approving (Expected Result):** 2–3 plain-English bullets summarizing what will exist/work when all waves finish, what stays isolated on `relie/goal-*` until they approve the final merge gate, and how it will be verified.
   - Present a **Wave-by-Wave Plan** table with columns: `Wave | Task | Owned Files | Expected Outcome | Verification`.
   - Close with a `<next-steps>` block containing **2–8** items (ignore the default 1–2 step limit since the user explicitly requested a parallel batch plan).
   - Prefix every line with `[Wave 1]`, `[Wave 2]`, etc.
   - Do **not** include `git commit`, `git push`, or `merge` steps — Relie's batch runner auto-commits worktrees, merges them into `relie/goal-*`, and raises gates itself.

## Example

```markdown
<next-steps>
- [Wave 1] Add `rate_limit` config struct and parser in `server/src/domain/limits.rs`; verify with `cargo test limits`
- [Wave 1] Add a `rate_limit_banner` GPUI element in `desktop/island-gpui/src/console/rate_limit.rs` taking `remaining: u32, reset_at: String`; verify with `cargo test -q -p island-gpui rate_limit`
- [Wave 2] Wire `domain::limits` into `server/src/app/sessions.rs` and render `rate_limit_banner` in `desktop/island-gpui/src/console/session.rs`; verify with `cargo test -q -p relie-server -p island-gpui`
</next-steps>
```
