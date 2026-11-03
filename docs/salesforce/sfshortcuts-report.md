# sfshortcuts - plan and checklist

## Plan
- zed_actions::salesforce: DeployContext, RetrieveContext (no payload), DeployPaths/RetrievePaths {paths}.
- project_panel handles Context actions with the whole multi-selection -> *Paths; right-click Deploy/Retrieve use the selection too.
- salesforce_ui: Context in editor = active file; *Paths: one file -> deploy_file / retrieve_file, else scope modal pre-checked with those paths.
- Keymaps (default-macos, jetbrains): ctrl-alt-shift-d Deploy, ctrl-alt-shift-r Retrieve, ctrl-alt-shift-m Deploy Modified, ctrl-alt-shift-c Compare (cmd-alt-d is the macOS Dock toggle).
- Setting salesforce.deploy_on_save off|file; cmd-s -> save then background quick deploy; toast result.
- Modals sized to content (scope, retrieve, new component).

## Checklist
- [x] actions
- [x] project panel multi-selection
- [x] context dispatch + scope pre-check
- [x] keymaps + conflict check
- [x] deploy on save
- [x] modal sizing
- [x] full build
- [x] committed (tests not run: apex_assist, another child, was mid-edit)

## Decisions / conflicts
- Project panel handles DeployContext/RetrieveContext with effective_entries (marks, else selection) -> DeployPaths/RetrievePaths. Workspace handles Context in editors (active file). One file = direct; several/folder = scope modal pre-checked. Right-click uses *Paths only when >1 entry, else old DeployPath/RetrievePath (modal).
- Keys in context `Editor || ProjectPanel` (default-macos + jetbrains): cmd-alt-d, cmd-alt-r, cmd-alt-shift-d. Override: cmd-alt-r Task Rerun (Workspace) and project panel Reveal in Finder (alt-cmd-r) in those contexts. cmd-alt-c CompareContext only in Editor; project panel keeps CopyPath.
- New action CompareContext (zed_actions). Setting `salesforce.deploy_on_save` (off|file) added to settings_content, vscode_import (`salesforce: None`), assets/settings/default.json. User settings untouched.
- Deploy on save: Editor Saved event (incl. autosave) + is_package_file -> plain default-option deploy in background; toast autohide "Deployed X (n.ns)"; failure toast with first problem, click opens output tab.
- Scope modal: fixed 790px height removed; tree height = max(rows,3)*24 clamped to 60% viewport; gap_2 -> gap_1. New component modal already content-sized.
- Not launched.
