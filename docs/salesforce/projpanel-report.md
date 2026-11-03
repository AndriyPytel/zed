# Project panel (WebStorm style) report

## Plan
- Header row: title "Project", buttons Select Opened File, Collapse All, ⋮ menu
- ⋮ toggles: Show Hidden Files (= !hide_hidden; hidden_files glob `**/.*`), Show Excluded Files (= !hide_gitignore),
  Hide Salesforce metadata files (new setting `project_panel.hide_salesforce_meta_files`), Auto-scroll from Source (auto_reveal_entries)
- New submenu for sfdx worktrees, ordered by directory; actions from zed_actions::salesforce::New* {directory}

## Checklist
- [x] setting hide_salesforce_meta_files (settings_content, default.json, ProjectPanelSettings)
- [x] filter in update_visible_entries
- [x] header + menu
- [x] New submenu
- [x] cargo check / full build
- [x] commit

## Assumptions
- "Excluded" mapped to gitignored entries; file_scan_exclusions untouched

Status: full build passes. Not verified in app. project_panel tests not run.
