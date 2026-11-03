# Salesforce file actions — report

## Plan
- zed_actions::salesforce: New* actions {directory}, DeployFile/RetrieveFile {path}, is_package_file().
- salesforce_ui/file_actions.rs: DeployFile (no modal, output tab), RetrieveFile (confirm, overwrite).
- salesforce_ui/new_component.rs: name modal + generators + open main file; name validation.
- Menus: editor right-click "Salesforce" submenu, pane tab menu, only when is_package_file.

## Checklist
- [x] actions in zed_actions, sibling told
- [x] DeployFile / RetrieveFile handlers
- [x] creation modal + generators + validation tests
- [x] editor + tab menus
- [x] full build
- [x] committed

## Facts / decisions
- Generators: `sf template generate ...` (the `apex|lightning|visualforce generate` forms are deprecated; same flags). Test class = `apex class --template ApexUnitTest`. Main file = first `created` entry from the JSON that is not -meta.xml / __tests__.
- Target folder: clicked dir if named classes|triggers|lwc|aura|pages|components, else `<pkg>/main/default/<folder>` (created if missing); outside package dirs -> error in modal.
- Deploy to Server: `DeployFile` (no modal, default options, output tab). Retrieve: `RetrieveFile` after a warning prompt. Compare/Open in Org reuse ComparePath/OpenInOrg.
- `zed_actions::salesforce::is_package_file` reads sfdx-project.json synchronously at menu build; zed_actions gained serde_json dep.
- NewStaticResource declared in zed_actions, no handler (optional).
- Not launched: modal and menus compile-checked; generators/keys verified via CLI in zed-sf-playground (files removed afterwards). 4 unit tests pass.
