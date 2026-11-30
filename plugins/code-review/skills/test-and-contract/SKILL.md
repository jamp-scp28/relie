---
name: test-and-contract
description: Verifies API/schema/type contracts, cross-module invariants, and test coverage adequacy for changed behavior.
---

# Skill: Test & Contract Review

Audit the branch diff for **contract integrity** (types, schemas, wire formats, invariants) and **test adequacy** (whether tests actually verify the new or changed behavior).

## What to Check
1. **Cross-boundary contracts:**
   - Serialization & wire formats: `serde` `rename_all`, field aliases, enum variant casing, TypeScript/UI type parity, HTTP/IPC routes, and DB column/migration alignment.
   - Function & module invariants: preconditions, postconditions, default values, and backward compatibility with existing callers.
2. **Test coverage & assertion quality:**
   - Every new behavior, parser, state transition, or bug fix has a targeted test covering both happy path and failure/edge cases.
   - Tests assert real behavior and observable outputs rather than tautologies, over-mocked stubs, or relaxed assertions.
   - Existing tests were not weakened, skipped, or deleted to make the suite pass.
   - Review `impactDelta` (`changedSymbols`, `impactedCallers`, `impactedFiles`, `breakingChanges`, `hazards` — where co-change and test gaps appear) to verify untouched callers still satisfy updated contracts, co-change partners are not left out of sync, and changed files have matching test coverage.
3. **Verification & security integrity:** Check `verify_cmd` status (including whether the run covers all modified crates/packages) and any reported `securityFindings`.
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
