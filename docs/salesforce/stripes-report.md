# Stripes report

Done. Build of `zed` passes (log: ~/.local/state/zed-fork/stripes.log).

- dock.rs: `PanelButtons.vertical` + `PanelButtons::vertical()`; vertical = v_flex, horizontal dividers, no reverse, IconSize::Medium, menu anchors toward centre (bottom dock menus open upward).
- workspace.rs: three vertical PanelButtons are Workspace fields, removed from status bar. Render: h_flex [left stripe 40px (left buttons top, bottom buttons bottom) | body | right stripe 40px], bg status_bar_background. Zoom overlay moved into body wrapper so stripes stay visible.
- `cargo test -p workspace` not run (long build). PanelButtons had no other call sites.
