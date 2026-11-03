# Record Id links and Open in Org — report

## Plan
1. `record_id.rs`: pure `find_ids(text)` (checksum, structure), unit tests on FSL_Playground Ids and false positives.
2. `open_org.rs`: `open_in_org` (--path / --source-file via `sf org open --url-only`), Setup URL fallback by Tooling Id query, `Open in Org` for project-panel paths.
3. ResultsTable: Id cells as links (Table + Tree), click opens `/<id>`, cmd-c copies the Id.
4. LogView: Ids highlighted in Raw (editor highlights) and Tree; cmd-click opens `/<id>`.
5. Project panel entry `Open in Org` (`zed_actions::salesforce::OpenInOrg`).

## Checklist
- [x] record_id + tests
- [x] open_org
- [x] ResultsTable links (SOQL panel only)
- [x] LogView links (Anonymous Apex, Log Analyzer)
- [x] project panel / action
- [x] status bar widget (item 6)
- [x] full build
- [x] committed

## Decisions / deviations
- Id rule deviates from the brief: real Ids have letters at index 3-4 (`001WU...`), so "4th char is a digit" would reject them. Rule used: 15/18 alphanumerics, >=3 digits, >=1 letter, digits at index 5-7, word-bounded (not next to `_`), 18-char needs a valid case checksum.
- `sf org open --source-file` exits 0 and opens the org home (no `startURL`) for types it cannot resolve (verified: Flow, ApexClass, LWC, remote site settings in FSL_Playground, all installed/managed). Open in Org therefore treats a URL without `startURL=` as failure and falls back to the Tooling Id query + Setup URL. Flow fallback: latest `Flow` version by `Definition.DeveloperName`/`NamespacePrefix` -> `/builder_platform_interaction/flowBuilder.app?flowId=<id>` (verified query and startURL on FSL__Fix_Schedule_Overlaps). Never verified: the CLI's own success path for a non-managed Flow.
- Org for log links: the panel's selected org at click time (not tracked per log).
- SOQL: click on an Id cell selects it and opens `/<id>`; cmd-c still copies the Id. Tree leaf rows with an Id value open on click. Log Analyzer table has no links.
- LogView Raw: Ids styled with editor highlights (accent + underline); open on cmd-click only (mouse-down capture sets a flag, the resulting selection change maps the cursor to an Id range). No hover cursor in Raw. Tree rows: plain click opens the first Id in the line.
- Project panel: `salesforce::OpenInOrg`, uses the default org, errors as toast ("Cannot open <Type> in org").
- Status bar: icon `Server` (no cloud icon in `icons`, crate not in scope). Entries: Open <org> in Browser, toggle per org (click = `sf config set target-org <alias|username>` in the project root), Open in Browser submenu (per org; ContextMenu has no end slot together with a check), Refresh. Default change goes through a global event; every OrgSelector switches. Loaded lazily on first render in an sfdx project.
- Not launched. 40+ unit tests pass; full build: ~/.local/state/zed-fork/sflinks.log.

## Items 7-10
- 7 Delete from Server…: `salesforce::DeletePath`, confirm prompt lists up to 20 components, then `sf project delete source --wait 30 --no-prompt --metadata … --target-org <default>`. Note: the CLI also removes the local files. Args unit-tested; `--check-only` run once on FSL_Playground (ApexClass:ZedHello, reported "not found", nothing deleted). Real delete never run.
- 8 Retrieve from a folder: preselected components turn their status filter on (`Tree::reveal_checked`, unit-tested), so Local Only items are visible and checked.
- 9 `OrgBroadcast::LogsChanged(username)` after an Anonymous Apex run; Log Analyzer on the same org refreshes its list quietly (the open log view is not replaced).
- 10 Checks (code + tests only): deploy/retrieve/push/pull/delete args are covered by unit tests and match the CLI (Deploy Modified/All use the same `deploy_args`); `cmd-c`/`ctrl-c` -> `salesforce::CopyCell` is bound in context `SalesforceResults` in both default keymaps and the table root sets that key context. Fixed: with more than 6 columns the old fractional widths made columns unreadable; now resizable 160 px columns (min 5 rem) with horizontal scroll. Not seen on screen.
