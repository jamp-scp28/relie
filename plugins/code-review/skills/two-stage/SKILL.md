---
name: two-stage
description: Two-stage pre-merge code review: Stage 1 checks spec and expected-vs-actual outcome compliance; Stage 2 audits code quality, risk, and verification.
---

# Skill: Two-Stage Code Review

Run an independent, two-stage pre-merge review of the branch diff against its planned outcomes and preflight signals.

## Stage 1 — Spec & Outcome Compliance (Expected vs. Actual)
1. **Compare planned outcomes to the diff:** For every expected outcome or acceptance criterion, locate the exact implementation in the changed files and verify it is wired end-to-end (not stubbed, dead code, or orphaned).
2. **Check scope and drift:** Inspect `changed_files`, `unexpected_files`, and `untouched_files`. Flag any missing planned work or unrequested edits to unrelated modules.
3. **Record each outcome** in `outcomes` with status `MET`, `PARTIAL`, `DRIFTED`, or `MISSING` and concrete evidence.

## Stage 2 — Code Quality & Risk Audit
1. **Correctness & invariants:** Check boundary conditions, state transitions, error propagation, concurrency/locking, and resource cleanup.
2. **Critical paths & blast radius:** Pay extra attention to `critical_paths_hit`, `impactDelta` (`changedSymbols`, `impactedCallers`, `impactedFiles`, `breakingChanges`, `hazards` — where co-change and test gaps appear), `securityFindings`, and `verify_cmd` results.
3. **Maintainability:** Flag duplicated logic, leaky abstractions, or missing tests for new behavior. Avoid nitpicks that do not affect correctness, contracts, or maintainability.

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
