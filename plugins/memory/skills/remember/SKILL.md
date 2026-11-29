# Skill: Remember
**Description:** Save durable cross-session memories (`memory_save` / `memory_delete`) or reusable procedural skills (`skill_save` / `skill_delete`) on `/remember`, `/learn`, or user corrections.

**Tools:** on the `relie-backend` MCP these are two tools with an `action` field: `memory` (`save` / `list` / `delete`) and `skill` (`save` / `delete`). Below, `memory_save` means `memory` with `action: "save"`, `skill_delete` means `skill` with `action: "delete"`, and so on.

Use this skill to turn corrections, durable preferences, environment facts, and repeatable workflows into persistent knowledge without polluting the prompt.

## Triggers

- **`/remember` (or "remember that…", "always/never do X", user correction):**
  - Default to `memory_save` for concise facts, preferences, gotchas, or user context.
  - If the user asks to remember a multi-step procedure or playbook, route it to `skill_save` instead.
- **`/learn` (or after solving a tricky setup, multi-step bug, or repeatable workflow):**
  - Default to `skill_save` to capture a reusable procedure under `workspace/learned-skills/<slug>/SKILL.md`.
  - If the takeaway is just a single-line fact or warning, route it to `memory_save` instead.
- **Forgetting / updating:**
  - When a memory or skill is outdated, wrong, or the user asks to forget it, remove it with `memory_delete` or `skill_delete`, or overwrite it in place using the same key/name.

## Decision Matrix: `memory_save` vs `skill_save`

| Dimension | `memory_save` | `skill_save` |
| --- | --- | --- |
| **Best for** | Single-line facts, rules, preferences, gotchas | Multi-step workflows, playbooks, checklists, scripts |
| **Prompt cost** | Always injected (shared **2,400-char** cap) | Index line only; body read on demand |
| **Length** | 1 crisp sentence (~40–160 chars, no newlines) | Structured Markdown (body up to 32,000 chars) |
| **Scoping** | `project: null` (global) or `project: "<Name>"` | Workspace-wide (`learned-skills/<slug>/SKILL.md`) |
| **Keying** | Stable `(project, key)` upsert (case-insensitive) | Slugified `name` (`fix-cargo-lock`) |

**Rule of thumb:**
1. *Needed on most turns and fits in one line?* → `memory_save`.
2. *Only needed for a specific task/situation and takes multiple steps?* → `skill_save`.
3. *Temporary task state (today's bug, in-flight branch, session-only note)?* → **Do not save**; Relie goals and session history already track it.

### `memory_save` Kinds

| `kind` | Use for | Scope default | Example `(key → content)` |
| --- | --- | --- | --- |
| `preference` | Style, tooling, workflow, or formatting choices | Global or project | `pkg-manager` → `Use pnpm, never npm, in UI workspaces.` |
| `gotcha` | Non-obvious pitfalls, constraints, or "don't do X" rules | Usually project | `offline-cargo` → `Run cargo test --locked; unlocked builds fail offline.` |
| `fact` | Architecture, ports, paths, or repo conventions | Usually project | `api-port` → `Backend listens on :3100; UI proxies /api there.` |
| `user` | Durable user profile, locale, or environment facts | Global (`null`) | `timezone` → `America/Bogota; OS is Windows 11 (pwsh).` |

### `skill_save` Format

- `name`: Short kebab-case identifier (e.g. `unad-apa-export`).
- `description`: One line, <= 300 chars, stating **what** it does and **when** to trigger it.
- `body`: Actionable Markdown steps, commands, and checks. Do **not** include YAML frontmatter—Relie writes `--- name / description / source: learned ---` automatically.

## Guardrails

### 1. Never Store Secrets or Sensitive Data
Strictly forbidden in both `memory_save` and `skill_save`:
- API keys, bearer/OAuth tokens, passwords, private keys, or session cookies.
- Connection strings with embedded credentials or raw `.env` / `secrets/` values.
- Personal sensitive data (national IDs, bank/card numbers, private addresses).
- If a procedure needs credentials, reference **where** they are configured (e.g. `secrets/plugins/` or env var name), never the secret itself.

### 2. Prevent 2,400-Char Memory Bloat
Relie injects `Persistent memories` into every session and Talking Agent prompt up to a **2,400-character hard cap** (`MEMORIES_MAX_CHARS = 2400`); anything beyond that is dropped.
- **One line, high signal:** Aim for <= 120 chars per memory. Relie collapses whitespace/newlines when formatting, so multi-line dumps waste budget.
- **Upsert, don't duplicate:** Reuse the exact `(project, key)` when updating a fact or preference instead of creating a second key.
- **Offload detail:** Never put step-by-step instructions, logs, or file contents in `memory_save`—put workflows in `skill_save` and reference docs in `library/`.
- **Prune stale memories:** Delete superseded or no-longer-true entries with `memory_delete` whenever you notice them.
