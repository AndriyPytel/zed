# apex_assist — plan and checklist

## Findings so far
- `aer lsp` (v1.4.48): completion trigger chars `.` `:`; no resolveProvider. Probe inside `[SELECT Id, Na FROM Account WHERE Na]` returns generic Apex identifiers/keywords (`m`, `if`, `else`, ...): no SOQL awareness, no org schema, no initializationOptions documented (`aer lsp --help`: only `-p`, `--package-dir`, `-d`, `--no-cache`; `.aerrc` is flag defaults only). So config alone cannot fix it.
- Zed: `Project` already merges completions of all language servers of a buffer. `Editor::set_completion_provider(Option<Rc<dyn CompletionProvider>>)` is an existing public hook. Snippet insertion only happens for `Completion`s whose `source` is `CompletionSource::Lsp` with `insert_text_format == SNIPPET` (`Completion::is_snippet`).
- Salesforce jorje / soql-language-server: extra Java/Node processes; rejected (no new processes).

## Decision
In-process: `apex_assist::ApexAssistProvider` wraps the default `Entity<Project>` provider, installed on Apex editors from `crates/zed` (registration only; no editor/project change).
- SOQL context (inside `[ ... ]`, or in SOQL buffers): provider answers itself from a position parser + describe cache, and drops aer's generic identifiers.
- Otherwise: delegate to Project and rewrite `List`/`Set`/`Map` class items into snippets (`List<$1>$0`, `Map<$1, $2>$0`).
- Describe cache: `sf sobject describe --sobject X --target-org <org> --json` -> `~/.local/state/zed-salesforce/describe/<org>/X.json`, loaded lazily in background; refresh action.

## Checklist
- [x] SOQL position parser + fixture tests (`soql.rs`, 14 tests)
- [x] describe cache (`schema.rs`): memory + `~/.local/state/zed-salesforce/describe/<org>/<Object>.json` (slim form) + `_objects.json`; target org from `sf config get target-org` in the first worktree. Refresh: command palette `apex assist: refresh schema` (drops memory + disk).
- [x] provider (`provider.rs`, `items.rs`, `generics.rs`): fields of FROM object, `Owner.` relationship paths (retriggers menu), functions, keywords per clause, operators by field type, picklist/boolean/date-literal values, subquery child relationships, objects after FROM. Bind `:` passes aer through. Space/comma re-open the menu inside a query.
- [x] generics: aer's `List`/`Set`/`Map` items become snippets `List<$1>$0`, `Map<$1, $2>$0`, sorted first, menu reopens inside `<>` with only types (classes, interfaces, enums + builtin types).
- [x] registration: `apex_assist::init(cx)` in crates/zed/src/main.rs; installs the provider on full editors with a project (no editor/project change).
- [x] cargo test -p apex_assist (22 pass), full zed build passes.
- [ ] Visual check in app (parent). Not launched.

## Notes
- No settings change needed; aer stays the Apex server, our provider wraps `Project` completions.
- Fabricated SOQL completions use `CompletionSource::Lsp` (needed for sort_text and snippets) with `resolved: true`; server id is borrowed from an aer item.
- If `sf` has no target-org or describe fails, aer's own list is shown unchanged.
- First completion for a new object waits for `sf sobject describe` (~1-2 s), later ones are instant.

