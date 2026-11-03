# SOQL Query + Log Analyzer tool windows — report

## Plan
- Shared modules extracted from anonymous_apex.rs: `panel_kit.rs` (splitter, tab strip, working dir), `org_selector.rs` (OrgSelector entity).
- `query_result.rs`: pure parser of `sf data query` / `sf data search` JSON -> columns, flattened rows, tree. Fixtures from FSL_Playground (read-only).
- `results_table.rs`: reusable Table (resizable, striped, cell select, cmd-c) + Tree view entity.
- `soql_panel.rs`: SoqlQueryPanel. `log_analyzer.rs`: LogAnalyzerPanel (+ ApexLog row parser).

## Checklist
- [x] shared modules extracted, anonymous apex uses them
- [x] SOQL table renders data from fixture
- [x] SOQL run path (SOQL / SOSL / tooling)
- [x] Log Analyzer list + view
- [x] full build
- [x] committed

## Fixture facts (real, FSL_Playground)
- query: `result.records[]`, each has `attributes`; relationship = nested object with `attributes`; subquery = `{totalSize, done, records}` or null; aggregates have `attributes.type=AggregateResult`.
- search: `result.searchRecords[]` (mixed types, `attributes.type`), no totalSize.
- error: envelope `status 1`, `message`.
- ApexLog query: org had 0 rows; get-log shape taken from CLI docs (`result: [{log}]`), accepted as array or object.

## Decisions / deviations
- Not launched: no runtime check of the SOQL language lookup ("SOQL" falls back to plain text), cmd-enter precedence, cmd-c, column widths with many columns (fraction-based, no horizontal scroll).
- Table rendering verified only through parser tests on real fixtures (`crates/salesforce_ui/tests/fixtures`), not a GPUI render test.
- Subquery cell in Table shows `(N records)`; full records are in Tree. Null shows empty.
- Tree: top-level records open, nested nodes start collapsed. cmd-c in Tree copies the value (or label).
- Log Analyzer: no auto-refresh; press Refresh after choosing an org. ApexLog fixtures are hand-made (playground org had 0 logs); get-log body shape (`result: [{log}]`) is from CLI docs, parser also takes a bare object.
- SOSL ignores the Tooling toggle.
- Icons: SOQL = DatabaseZap, Log Analyzer = Table, Refresh = ArrowCircle, Tooling = ToolHammer.
- Panel priorities 21/22. Keymap: `SoqlQuery > Editor` cmd/ctrl-enter, `SalesforceResults` cmd/ctrl-c.
- Splitter supports one per panel (shared drag payload type).
- Real-org reads only on FSL_Playground: data query x4 (incl. one error), data search, apex list log.
- Build: ~/.local/state/zed-fork/soql.log green; 15 unit tests pass.
