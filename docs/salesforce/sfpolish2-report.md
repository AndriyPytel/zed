# sfpolish2 — plan and checklist

## Plan
- A. `apex_assist::attach(editor, project, Flavour, org_fn)`: provider with a forced flavour (whole-buffer SOQL / Apex) and an org taken from the panel's OrgSelector. Own `is_completion_trigger` (identifier chars, `.`, `,`/space inside a query or generic). Synthetic List/Set/Map/builtin type snippets when no LSP answers. Attached after `cx.new` via `cx.defer` (the global observer installs its default provider at the end of the same update).
- B. Deploy/Validate output tab: relative paths, one row per component, `Type Name  line:col  problem` failure lines, click opens file at line:col.
- C. Deployments panel empty state + "+" toolbar button.
- D. Configure Logging modal layout and selection.

## Checklist
- [x] A apex_assist attach + tests
- [x] A salesforce_ui wiring (SOQL panel, Anonymous Apex)
- [x] B
- [x] C
- [x] D
- [x] cargo test -p apex_assist -p salesforce_ui
- [x] full zed build
- [x] committed

## Decisions / deviations
- A: `apex_assist::attach(editor, project, Flavour, org_fn)`; org = OrgSelector alias or username at completion time. Attached through `cx.defer` because the global observer runs at the end of the same update and would overwrite it. Without an LSP, Apex editors get List/Set/Map snippets and builtin types; typing identifiers, `.`, `,`, space and `<` trigger as described in `provider::triggers_on` (tested). Without a worktree, `sf` runs in `$HOME`.
- B: `render_result` takes the project root (relative paths, one row per component). `failure_links` + `output_links.rs`: failure lines are underlined; **cmd-click** opens file at line:col. Plain click is not supported: the output tab is a bare Editor item, no mouse-down hook (same limit as log Id links).
- C: empty state in the definitions pane; "+" first in the toolbar.
- D: StartDate falls back to CreatedDate (query adds CreatedDate); new rows show now. Row selection uses capture mouse-down (child editors swallowed clicks). Save = `ButtonStyle::Tinted(Accent)`. Modal: min height 420, tables scroll at 220/260 px max.
- Not launched; visual check by parent.
