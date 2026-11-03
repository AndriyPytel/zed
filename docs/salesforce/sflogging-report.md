# Salesforce logging UX report

## Done
- Tab rename (double-click, right-click Rename/Close, Enter/Esc, blur commits) in `panel_kit::tab_strip`; in-memory (panels do not serialize tabs). +/- removed from both left toolbars.
- `levels.rs`: shared `LevelsRow` (preset + 11 category dropdowns; label-above grid in panels, table cells in the modal). Presets: Default (Standard), Debug only, Finest, None.
- `logging.rs`: Tooling API load/diff helpers, `ensure_trace`. DebugLevel fields: ApexCode ApexProfiling Callout DataAccess Database Nba System Validation Visualforce Wave Workflow (+ DeveloperName, MasterLabel).
- `logging_modal.rs`: Configure Logging modal, user picker, inline row errors, save applies create/update/delete.
- Entry points: `salesforce::ConfigureLogging`, Log Analyzer toolbar button (gear), status-bar org menu.
- Log Analyzer: levels row + "Trace me" (Zed_<alias> level, USER_DEBUG flag, 1h, refresh every 50 min).

## Verified
- cargo test -p salesforce_ui: 63 pass. Full `cargo build -p zed` passes.
- Live on FSL_Playground: DebugLevel create/update/delete and TraceFlag update work through the same `sf data ... --use-tooling-api` calls. Created `Zed_FSL_Playground`; temp level deleted.
- An entity can have only one overlapping USER_DEBUG flag; `ensure_trace` updates the existing one instead of creating.

## Notes
- Existing USER_DEBUG flag 7tfWU00000KdbxxYAB (ZedFork) had its expiration moved to +1h during testing; level restored to ZedFork.
- Added `chrono` (clock feature) to salesforce_ui.
- Not visually checked.
