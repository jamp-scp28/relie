# Changelog

All notable changes to Relie are documented in this file.

## [0.3.56] - 2026-11-30

### Added
- **Windows Code Signing & Release Pipeline**: Added SignPath Foundation–compliant `CODE_SIGNING_POLICY.md`, `SECURITY.md`, `docs/code-signing.md`, `scripts/verify-signature.ps1`, Windows PE metadata and MSI bundle target in `desktop/tauri.conf.json` / `desktop/Cargo.toml`, CI-driven tag signing and `SHA256SUMS.txt` generation in `.github/workflows/build.yml`, and CI-driven `-Release` tag push in `scripts/build-release.ps1`.
- **README Product Screenshots & Capture Opt-In**: Added product screenshots (`docs/screenshots/*`), updated `README.md` with the Code Signing & Verification section and visual walkthrough, and added `RELIE_ALLOW_CAPTURE` opt-in in `desktop/island-gpui/src/win32.rs`.

### Fixed
- **GPUI Face Animation Regressions**: Eliminated `FaceRaster` LRU cache thrashing and Layer 2 SVG Gaussian blur filters on the shared UI thread, fixed 60° inner-ring wrap symmetry so the mechanical ring rotates without snapping, and fixed `IslandView` ticker/frame scheduling (`desktop/island-gpui/src/face.rs`, `desktop/island-gpui/src/lib.rs`).

## [0.3.55] - 2026-11-30

### Added
- **Automated Batch Code Review & Decision Packet**: Added end-to-end review orchestration (`server/src/domain/review.rs`, `server/src/infra/preflight.rs`, SQLite migrations, HTTP routes, `[review]` `repo.toml` config), built-in `plugins/code-review` skill profiles (`two-stage`, `silent-failure-hunter`, `adversarial`, `test-and-contract`), and the native GPUI Decision Packet card with finding selection and fix/review actions.
- **Native Codemap Impact Analysis**: Added a built-in blast-radius and gap engine (`ImpactDelta`, `compute_impact_risk_tier`) wired into preflight and displayed in the Decision Packet card.
- **Embedded Security Scanner**: Added an embedded AST, secret, and opengrep security scanner (`SecurityFinding`, `SecuritySeverity`) integrated into review preflight and Decision Packet rendering.
- **Brain Console Notes Hub**: Added a Notes hub to the Brain Console accessible via `Ctrl+N`.
- **Zero-Token Background Narration**: Added `server/src/app/narration.rs`, `split_spoken`, and `<spoken>` activity filtering so background events and digests narrate without extra LLM token usage.

### Changed
- Replaced `FlowmapDelta` with native `ImpactDelta` and `SecurityFinding` across preflight packets, review skills, and the GPUI review card.

### Fixed
- **Duplicate Batch & Review Gates**: Deduplicated `[Gate] Merge` and `[Gate] Review BLOCKED` gates on batch/review finalization, added startup SQLite deduplication for pre-existing duplicate rows, and added defensive UI partition deduplication.
- **Decision Packet Fix-Wave Locking**: Locked finding checkboxes, disabled `Fix Selected` and `Spin Reviewer`, and showed a `Fixing` indicator while fix waves or reviewers are active—persisting across tab and session switches.
- **GPUI Stability & Polish**: Fixed a GPUI double-lease panic on chat link clicks, stopped F/D session fan flicker by rotating the centered goal's fan with the ring, and truncated long batch review header titles.

## [0.3.54] - 2026-11-30

- Maintenance release ([compare v0.3.53...v0.3.54](https://github.com/jamp-scp28/relie/compare/v0.3.53...v0.3.54)).

## [0.3.53] - 2026-11-25

- New app icon, scrollable text boxes, and card/face polish ([compare v0.3.52...v0.3.53](https://github.com/jamp-scp28/relie/compare/v0.3.52...v0.3.53)).

## [0.3.52] - 2026-11-25

- Ops triage HUD, title refresher, FP16 voice models, and GPUI-only UI (Next.js removed).
