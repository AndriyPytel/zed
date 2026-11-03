# Anonymous Apex tool window — report

## Checklist
- [x] crate `crates/salesforce_ui` registered (workspace Cargo.toml, zed Cargo.toml, main.rs `salesforce_ui::init`, zed.rs `initialize_panels`)
- [x] sf.rs (`run_sf`, envelope parser), org.rs (`sf org list --skip-connection-status`, `sf config get target-org`), tests green
- [x] log_parser.rs + 4 unit tests (pure, no Metal; `cargo test -p salesforce_ui` = 9 tests pass)
- [x] log_view.rs: Raw (read-only Editor) / Tree (uniform_list, collapsible), search, Debug Only, Highlighting, prev/next/wrap/end toolbar
- [x] anonymous_apex.rs: Panel (Bottom, icon FileCode, "Anonymous Apex"), inner tabs + "+", org dropdown, Preset + level dropdowns, hand-rolled splitter, Run via button and cmd-enter
- [x] apex_soap.rs: SOAP executeAnonymous via curl, never executed
- [x] full build green (`cargo build -p zed --features gpui_platform/runtime_shaders`, log ~/.local/state/zed-fork/anon-apex.log)
- [x] committed

## Decisions / deviations
- Data Access level omitted: could not verify a `Data_access` LogCategory (developer.salesforce.com docs are JS-rendered, WSDL needs login). Spec says omit what the WSDL lacks. 10 dropdowns instead of 11. One-line change in `apex_soap::CATEGORIES` if it exists.
- SOAP `DebuggingHeader` sends only `categories`, no deprecated `debugLevel`. If the API rejects it (schema), add `<apex:debugLevel>None</apex:debugLevel>`... untested.
- HTTP via `curl` (spec fallback): body (with session id) in a 0600 temp file, never in argv; removed after the call.
- Orgs load at panel creation: `sf org list --skip-connection-status` (local only) + `sf config get target-org`. No org contact until Run. Run does `sf org display` + SOAP.
- Org selection is panel-wide, not per tab. Levels/preset are per tab, in memory.
- Presets: Default = all INFO, Apex Code DEBUG, System DEBUG. Debug only = Apex Code FINEST, System DEBUG, rest NONE. Manual change shows "Custom".
- Icons from existing enum: Run=PlayFilled, Debug-off=DebugIgnoreBreakpoints (disabled), Open=FolderOpen, Save=FileCode, Edit=Pencil (focuses editor), panel icon=FileCode. No custom SVGs.
- Log search filters lines (Raw and Tree); prev/next steps through the filtered matches in Raw.
- Keymap: `AnonymousApex > Editor && mode == full` `cmd-enter` (macOS) / `ctrl-enter` (Linux) -> `salesforce::RunAnonymousApex`, appended at end of default keymaps to beat `editor::NewlineBelow`. Not visually verified.
- Not verified at runtime (app not launched): Apex language lookup name "Apex", cmd-enter precedence, SOAP header shape.
