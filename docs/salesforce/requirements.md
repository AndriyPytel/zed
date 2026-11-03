# Zed fork — user requirements (source of truth)

Status: ✅ done+verified in app · 🟡 done, not verified in app · 🔧 in progress (owner) · ⬜ not started

## Shell / look (WebStorm + Air)
- ✅ Prime Agent over ACP; Islands Dark theme; project tree left; JetBrains icons
- ✅ Tool-window stripes; grey rounded active button inside the stripe (also after click)
- ✅ Bottom dock spans full window width (under Project and Agent Sessions)
- 🟡 Close All Tabs button in the tab bar
- ✅ Checkbox outlines visible in Islands Dark

## Agent sessions / chat
- ✅ AI icon on right stripe opens Agent Sessions; + New Session; every chat is an editor tab
- 🟡 Empty "New … Thread" drafts hidden from the list
- 🟡 Opening an archived session does not crash
- ✅ Subagents nested under the parent session, open as live chat tab
- ✅ Chat: `<span style=color>`; 🟡 background, https images (wikimedia rejects Zed's User-Agent with 400 — test another host), `<details>` renders expanded
- ✅ Salesforce Ids in chat messages are links (click → org not yet clicked)

## Salesforce (Illuminated Cloud parity)
- ✅ Anonymous Apex (SOAP, per-category levels incl. Data Access, cmd-enter)
- ✅ SOQL Query (Table/Tree, SOSL, Tooling); no "Executing" echo; prominent errors
- ✅ Log Analyzer (list on org select, open log)
- ✅ Deploy scope dialog (dry-run verified); Retrieve; Retrieve for Merge diff
- ✅ Project panel menu: Deploy to Server… / Retrieve from Server…
- 🟡 Compare with Server (menu, no modal)
- 🔧 Ids as links into the org: SOQL cells, Apex/Log Analyzer logs (sf-links-dev)
- 🔧 Open in Org from project panel, Flows -> Flow Builder (sf-links-dev)
- ✅ Status bar connection widget: org list, set default, open org in browser
- 🟡 Delete from Server in the project panel menu (with confirm)
- 🟡 Verify in app: Push / Pull / Deploy Modified / Deploy All actions; cmd-c cell copy; wide-table column widths
- 🟡 Retrieve dialog: right-click on a folder pre-checks its components even when Local Only filter is off (show them)
- 🟡 Fresh logs appear in Log Analyzer without manual Refresh (refresh after an Anonymous Apex run in the same org)

## Tooling
- ✅ Apex LSP: `aer` v1.4.48 in ~/.local/bin, `aer lsp` starts

## Open questions to the user
- Delete test DebugLevel `ZedFork` / TraceFlag / ApexLog from FSL_Playground?
- Which other metadata types must "Open in Org" support (Layout, PermissionSet, Profile…)?
- Risk: token via `SF_TEMP_SHOW_SECRETS` may be removed in a future sf CLI.
