# Deploy and Retrieve scope dialogs — report

## Plan
- `scope.rs`: pure tree model (tri-state, filters, expand/collapse), status join. Fixture tests.
- `inventory.rs`: package dirs, local components (`sf project generate manifest`), modified (git status -> manifest), server listing (`sf org list metadata`), disk cache.
- `transfer.rs`: deploy/retrieve argument builders, result parsers, Salesforce output tab.
- `scope_modal.rs`: Deploy and Retrieve modal (OrgSelector, dropdowns, checkboxes, uniform_list tree).
- Entry points: project panel right-click (`zed_actions::salesforce::{DeployPath,RetrievePath}`), actions DeployModified, DeployAll, Retrieve, PushMetadata, PullMetadata, app menu "Salesforce".

## Checklist
- [x] classification + cache with fixture tests
- [x] tree modal compiles (not rendered: app not launched)
- [x] deploy path (args + result parser tested; dry-run verified via CLI)
- [x] retrieve path
- [x] context menu + actions + menu
- [ ] full build
- [ ] committed

## Facts (FSL_Playground, read-only)
- `sf org list metadata -m T`: `result` is an array of `{fullName,type,fileName,manageableState,namespacePrefix}`; empty type gives `[]`.
- `sf project generate manifest --source-dir <dir> --output-dir <tmp>` writes package.xml with one `<members>` per Type:Name.

## Decisions / deviations
- Not launched: modal layout, tri-state clicks, dropdowns, context menu and the Salesforce menu are compile-checked only.
- Real FSL_Playground facts: dry-run deploy of the scratch project (`/Users/apytel/Projects/scratch/zed-sf-playground`) succeeded and a deliberate compile error produced `status 1` with `result.files[]` (`state Failed`, `filePath`, `lineNumber`, `columnNumber`, `error`) — fixtures `deploy_ok.json`, `deploy_failed.json`. Plain retrieve of an installed class worked. All ApexClass/LWC on the playground are `manageableState: installed`, so the server listing drops them (managed components cannot be retrieved or deployed).
- `sf project retrieve start --output-dir` must be inside the project: merge retrieves into `<root>/.sf/zed-merge` (`.sf` is gitignored in sfdx projects), source format, flat (`classes/X.cls`). Local counterpart = package-dir file whose path ends with the retrieved relative path.
- Retrieve for Merge opens `git_ui_core::FileDiffView` (local left, retrieved right) per changed file; unmatched files are copied to `<source root>/main/default/<rel>` (or `<source root>/<rel>`). Plain Retrieve lets the CLI write into the project, then moves newly created files from the default package dir to the chosen source root if it differs.
- Server listing: `sf org list metadata-types` filters the common-type list; every locally present type is always listed (6 types in parallel). In-folder types (Report, Dashboard, EmailTemplate, Document) are not listed unless local.
- Modified = `git status --porcelain` under package dirs -> `generate manifest` with the changed files as `--source-dir`.
- Cache: `~/.local/state/zed-salesforce/<username>.json`; footer shows relative age ("5 min ago"), not wall-clock time.
- Output: result opens as a read-only editor tab titled "Salesforce: Deploy|Validate|Retrieve|Retrieve for Merge|Push|Pull", not a bottom panel. Failure lines are `path:line:column message`; they are not clickable (the user can open them via the tab text only).
- Push/Pull run `sf project deploy|retrieve start` for the default target org, no modal.
- Deploy default filters Local Only + Local+Server; Retrieve default Local+Server + Server Only. Server-only items checked in a deploy are sent as-is (CLI will report an error).
- Extra edits: `OrgSelectorEvent::Changed` added (other panels now `else { return }` on LoadFailed); `run_sf_envelope` added to sf.rs; `zed_actions::salesforce::{DeployPath,RetrievePath}`; project panel entries only show when the worktree root has sfdx-project.json (any file or folder in it, not only package dirs).
