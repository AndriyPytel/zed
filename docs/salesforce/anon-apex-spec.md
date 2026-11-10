# Anonymous Apex panel — design (fixed)

Reproduces Illuminated Cloud's "Anonymous Apex" tool window. Reference screenshot description:
title "Anonymous Apex" + inner tabs ("Anonymous Apex 1" ×); left vertical icon toolbar (Run ▶, Debug-off, +, −, Open file, Save, Edit); row 1: org selector `DX <alias> (<username>)` full width; row 2: "Preset" dropdown + 11 labelled level dropdowns
(Apex Code, Apex Profiling, Callout, Data Access, Database, NBA, System, Validation, Visualforce, Wave, Workflow) with values NONE/ERROR/WARN/INFO/DEBUG/FINE/FINER/FINEST;
then a horizontal split: left = Apex code editor (line numbers), right = log viewer:
log toolbar row: filter icon, search field, "Debug Only" checkbox, "Highlighting" checkbox; left mini toolbar (prev/next match, wrap, scroll to end); bottom toggle "Raw | Tree".
Output starts with "Success." / compile or runtime error, then the debug log.

## Crate `crates/salesforce_ui`
Registered like other panels (see zed-ui-anatomy.md §1). No Qt-like layering rules; keep modules small:
- `sf.rs` — `async fn run_sf(args: &[&str], cwd) -> Result<serde_json::Value>`: spawns `sf <args> --json` with `util::command::new_command` in `cx.background_spawn`, PATH prefixed with `~/.local/bin:/opt/homebrew/bin`; parses the `{status, result}` envelope, error -> `anyhow!(message)`.
- `org.rs` — list orgs (`sf org list --json`), default org = `sf config get target-org --json` run in the worktree root; `OrgSelector` = `DropdownMenu` showing `DX <alias> (<username>)`. Never guess an org: if no default, show "<Select org>" and Run is disabled.
- `apex_soap.rs` — executeAnonymous over the Apex SOAP API with a DebuggingHeader, because `sf apex run` cannot set per-category levels. Get `accessToken` + `instanceUrl` + `apiVersion` from `sf org display --target-org <user> --json`; POST `{instanceUrl}/services/Soap/s/{apiVersion}` with `SessionHeader` + `DebuggingHeader{categories[{category, level}]}`; parse `compiled, compileProblem, line, column, success, exceptionMessage, exceptionStackTrace` and the `DebuggingInfo/debugLog` response header. Use Zed's `http_client` if straightforward, otherwise `curl` via the same process helper. Category names come from the Apex WSDL `LogCategory` enum (verify against developer.salesforce.com docs: Db, Workflow, Validation, Callout, Apex_code, Apex_profiling, Visualforce, System, Wave, Nba, Data_access?) — map UI labels to them; a category the WSDL does not have is omitted from the UI.
- `log_parser.rs` — pure, unit-tested: parse a debug log into lines `{time, nanos, event, rest}` and a tree: nodes open on *_BEGIN/_STARTED/_ENTRY and close on matching *_END/_FINISHED/_EXIT (CODE_UNIT, METHOD, CONSTRUCTOR, SOQL_EXECUTE, SOSL_EXECUTE, DML, CALLOUT_REQUEST/RESPONSE, EXECUTION, FLOW_*, VF_*), continuation lines (no timestamp) belong to the previous line.
- `log_view.rs` — `LogView` entity reused later by Log Analyzer: read-only single-buffer `Editor` (Raw) and a `uniform_list` tree (Tree); search field filters/highlights; "Debug Only" shows only USER_DEBUG lines; "Highlighting" colors lines by event (USER_DEBUG = teal `Color::Custom` like IC, EXCEPTION/FATAL_ERROR = error, SOQL/DML = accent). Raw/Tree toggle buttons at the bottom.
- `anonymous_apex.rs` — `AnonymousApexPanel: Panel`, default dock Bottom, icon + tooltip "Anonymous Apex", toggle action `salesforce::ToggleAnonymousApex`. Holds `Vec<AnonymousApexTab>`; "+" adds "Anonymous Apex N". Each tab: Apex editor (language "Apex" via `languages().language_for_name`, fallback plain text) | splitter | `LogView`. Run (▶ and `cmd-enter` inside the editor) executes the selection or the whole buffer. Level dropdowns + Preset ("Default", "Debug only": Apex Code FINEST, System DEBUG, others INFO/NONE) — values persist per tab in memory only.
- Splitter: hand-rolled drag handle (zed-ui-anatomy.md §8).

## Hard rules
- Never run anything against an org while developing (no `sf apex run`, no SOAP calls, no `org display`). Only `sf … --help` and docs. The parent runs the first real execution after asking the user.
- No code comments (doc comments only for non-obvious constraints, ≤3 sentences).
