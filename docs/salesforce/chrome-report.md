# Chrome report

## Plan
1. Stripe buttons: 32x32 buttons, 4px inset in 40px stripe, element_active/element_hover, radius 6px, no clipping (dock.rs PanelButtons, multi_workspace.rs sessions button, workspace.rs stripes).
2. Full bottom dock: MultiWorkspace hands its sidebar element to Workspace (`set_sidebar`), Workspace renders it inside the top row (Full) so the bottom dock spans under left dock, center, right dock and sidebar. Other layouts: sidebar sits beside the body. Stripes stay full height.
3. "Close All Tabs" icon button in pane tab bar end controls -> `workspace::CloseAllItems`.

## Checklist
- [x] 1 stripe geometry
- [x] 2 sidebar inside workspace
- [x] 3 close all tabs
- [x] cargo build -p zed
- [x] commit

## Notes
- Sidebar header (title-bar height row) now sits below the title bar, since the title bar lives in Workspace.

- Sidebar drag-resize subtracts the 40px stripe now that the sidebar is not at the window edge.
- Items 1-3 implemented; cargo check -p workspace passes. Full build running.

- Post-click breakage cause: inner IconButton painted its own Subtle selected/hover/focus_visible/active background (4px radius, button box) over the frame. Fix: inner button is ButtonStyle::Transparent in all states; only the 32x32 / 6px frame paints active and hover.
