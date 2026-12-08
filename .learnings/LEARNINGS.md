# Learnings

Corrections, insights, and knowledge gaps captured during development.

**Categories**: correction | insight | knowledge_gap | best_practice

---

## [LRN-20261208-001] correction

**Logged**: 2026-12-08T00:00:00+08:00
**Priority**: high
**Status**: promoted
**Area**: frontend

### Summary
The standalone UI framework must use application-neutral names.

### Details
Public APIs, environment variables, FFI symbols, resource paths, platform identifiers, examples, tests, and framework documentation must not inherit the consuming application's name. Use structural `ui`, `UI_*`, `UI_WEBVIEW_*`, `ui_webview_*`, `ui-webview-*` and similarly neutral names.

### Suggested Action
Keep the repository-wide application-neutral boundary check green whenever adding framework-facing surfaces.

### Metadata
- Pattern-Key: naming.application-brand
- Recurrence-Count: 1
- First-Seen: 2026-12-08
- Last-Seen: 2026-12-08
- Promotion: `crates/ui-platform/tests/platform_boundary.rs`; `docs/src/engine/external-surfaces.md`

### Maintenance
- Claim: framework-owned names and text stay independent of the consuming application.
- Scope: the UI framework repository and its public documentation.
- Authority: current user instruction and the framework boundary test.
- Decay: decision / durable
- Revalidate: when adding a public API, runtime setting, platform identifier, example, or framework document.
- Validation: verified; 2026-12-08 boundary check observed red before migration.
- Evidence: repository scan and boundary check passed after migration.
- Disposition: retain; enforced by automated boundary test.
- Guidance: `crates/ui-platform/tests/platform_boundary.rs` and `docs/src/engine/external-surfaces.md`.
