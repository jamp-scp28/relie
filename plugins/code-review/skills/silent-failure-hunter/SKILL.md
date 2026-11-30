---
name: silent-failure-hunter
description: Audits diffs for swallowed errors, silent fallbacks, ignored results, and deceptive defaults that mask failures.
---

# Skill: Silent Failure Hunter

Audit the branch diff specifically for **silent failures**—places where errors, invalid states, or failed I/O are swallowed, downgraded, or masked by fallback values instead of surfacing clearly.

## What to Hunt
1. **Swallowed results & exceptions:**
   - `let _ = ...` on fallible calls (`Result`, `io::Result`, DB writes, process spawns, network/IPC calls).
   - `.ok()`, `.unwrap_or_default()`, `.unwrap_or_else(...)`, or `try { ... } catch { }` blocks that discard error context without logging or propagating.
   - `Promise` / async tasks spawned without awaiting or handling rejection/errors.
2. **Deceptive fallbacks & empty defaults:**
   - Returning `Ok(vec![])`, `None`, `Default::default()`, or stale cached data when a parse, read, or query actually failed.
   - Wildcard match arms (`_ => ...`) that silently ignore new enum variants or error cases.
3. **Partial updates & lost signals:**
   - Multi-step mutations where step 2 fails after step 1 succeeded, leaving inconsistent state with no rollback or error surfaced.
   - Timeouts, cancellations, or non-zero exit codes treated as success or empty output.
4. **Outcome check:** Verify planned outcomes against the diff and record them in `outcomes`.

## Evidence-Ceiling Guidelines
- **Only state what you directly observed** in the diff, files read, or tool/command output. Never claim a file, symbol, test, or behavior exists unless you read or ran it.
- **Cite exact locations** (`path/to/file.ext:line` or `line-range`) for every finding and concrete evidence (file/symbol/command output) for every outcome.
- **Cap claims at observed evidence:** Distinguish verified facts from inferred risks. If a caller, runtime path, or test suite was not inspected or executed, state that gap explicitly instead of assuming it passes or fails.
- **Never fabricate** line numbers, error messages, or test counts.

## Output Schema

End your response with a single `<review-result>` block containing valid JSON matching this exact schema:

<review-result>
```json
{
  "verdict": "APPROVE | APPROVE_WITH_NOTES | CHANGES_REQUESTED | BLOCK",
  "summary": "Concise 1-3 sentence summary of the review decision and key evidence.",
  "outcomes": [
    {
      "expected": "Planned outcome or requirement being checked",
      "status": "MET | PARTIAL | DRIFTED | MISSING",
      "evidence": "Observed file/symbol/test evidence or explicit gap"
    }
  ],
  "findings": [
    {
      "id": "F1",
      "severity": "blocker | important | minor",
      "category": "short-kebab-category",
      "location": "path/to/file.ext:123",
      "summary": "What is wrong and why it matters based on observed code.",
      "suggested_fix": "Concrete, minimal fix to resolve the finding."
    }
  ]
}
```
</review-result>

### Schema Rules
- `verdict`: must be one of `"APPROVE"`, `"APPROVE_WITH_NOTES"`, `"CHANGES_REQUESTED"`, `"BLOCK"`.
  - Use `"BLOCK"` for failed verification, broken critical paths, security/gate bypasses, or missing core outcomes.
  - Use `"CHANGES_REQUESTED"` when any `blocker` or `important` finding requires a fix before merge.
  - Use `"APPROVE_WITH_NOTES"` when only `minor` findings exist and all outcomes are `MET`.
  - Use `"APPROVE"` when all outcomes are `MET` and `findings` is empty.
- `outcomes[].status`: must be one of `"MET"`, `"PARTIAL"`, `"DRIFTED"`, `"MISSING"`.
- `findings[].severity`: must be one of `"blocker"`, `"important"`, `"minor"`.
- Emit `findings: []` if there are no issues. Emit `outcomes: []` only if no planned outcomes were provided.
