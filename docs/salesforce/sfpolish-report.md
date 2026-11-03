# Salesforce polish — report

## Plan
1. SOQL/Log Analyzer/Anonymous Apex: drop query echo, short console, prominent error in results area.
2. Project panel "Compare with Server": single-component retrieve to .sf/zed-merge, open diff, toast "Not on server".

## Checklist
- [x] SOQL console: "<N> rows returned (<ms> ms)", no echo; error pane (XCircle + Error label + wrapped read-only editor, selectable) replaces the table; console line short, red
- [x] Log Analyzer + Anonymous Apex errors (and org load failures): LogView::set_error shows the same pane in place of the log body
- [x] Compare with Server (`salesforce::ComparePath`, files only)
- [x] full build; 34 unit tests pass (~/.local/state/zed-fork/sfpolish.log)
- [x] committed

## Decisions / deviations
- Touched `zed_actions` (one new action `ComparePath`); needed for the menu entry.
- Uses the default target org, no modal. Not-on-server detection: retrieve result has only Failed entries without filePath (verified on FSL_Playground with a nonexistent class). Identical files toast "Identical to server"; other failures toast the error.
- Log Analyzer list-load errors appear in the log pane, not the table.
- Not launched; UI untested at runtime.
