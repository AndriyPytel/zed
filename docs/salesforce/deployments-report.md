# Saved deployments — report

## Plan
- `deployments/store.rs`: Definition / Source / HistoryEntry, JSON files `<root>/.zed/salesforce-deployments.json` (schema 1, sorted by name, pretty) and `salesforce-deployments-history.json` (cap 200). Pure, unit tested.
- `transfer.rs`: `DeployOptions.tests` (`--tests`), `quick_deploy_args`, `Job::QuickDeploy`, `RunSummary` (success, deploy id, component/test counts, failures) parsed from the deploy envelope.
- `inventory.rs`: `changed_since(root, dirs, ref)` — git diff vs ref + untracked, mapped through the manifest like Modified.
- `scope_modal.rs`: "Saved:" dropdown, "Save as…" inline name row (overwrite asks to confirm), specified-tests field, Contents "Git diff since ref" + ref field, history record after each deploy (`start_job_then`).
- `deployments.rs` + `deployments/panel.rs`: bottom-dock "Deployments" panel (definitions table + history table, toolbar Run / Validate / Edit / Duplicate / Delete, Quick Deploy on validated rows). Registered in `zed.rs` (3 lines, outside the named crates) and `salesforce::ToggleDeployments`.
- `OrgSelector::select(name)` added by sf-logging-dev on request.

## Checklist
- [x] store + tests
- [x] transfer changes + tests
- [x] changed_since + test
- [x] modal: saved dropdown, save as, tests field, git source
- [x] panel
- [x] registration, cargo check
- [x] full build
- [ ] committed

## Decisions
- Times are unix seconds in the JSON; shown as UTC `YYYY-MM-DD HH:MM`.
- History keeps the result output text (truncated to 8000 chars) so a row can reopen it.
- Ad-hoc deploys from the modal are recorded as `(ad hoc)`.
- Not launched: UI is compile-checked only.
- `zed.rs` got 3 lines to load the panel (outside the named crates). `ScopeModal::new` takes an extra `Option<Definition>`; `scope_modal::open_definition` is the Edit entry point.
- Real FSL_Playground dry-run: `--test-level RunSpecifiedTests --tests X` is accepted and the envelope has `result.id`; `deploy quick` takes `--job-id` (args unit-tested only).
- Fixture `deploy_ok.json` has no `id`; the id is tested with inline JSON and `deploy_failed.json`.
- Panel icon: `IconName::Server` (no rocket icon exists).
