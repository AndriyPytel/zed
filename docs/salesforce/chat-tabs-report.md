# Chat tabs report

## Done
- `crates/agent_ui/src/conversation_item.rs`: `ConversationItem` (tab title = conversation title, ZedAssistant icon, no nav history, no split, `key_context("AgentPanel")`, title editor + conversation view; `on_removed` returns the thread to the panel's retained set). Not serialized.
- `AgentPanel`: `open_thread_in_center`, `open_thread_in_center_by_id`, `release_hosted_thread`, `hosted_threads` map (included in `conversation_views()`); panel switches to a fresh draft when its active view moves to a tab; `load_agent_thread` is a no-op for hosted threads; workspace `ActiveItemChanged` re-emits `ActiveViewChanged`.
- Sidebar: `load_agent_thread_in_workspace` no longer takes `focus`; opens the thread in a tab instead of focusing the panel. `sync_active_entry_from_panel` prefers the active center `ConversationItem` for highlight. Re-click on active thread activates its tab.
- Action `agent::OpenThreadInTab` + "Open Thread in Tab" in the panel "..." menu (current-thread section, shown once the thread has messages).
- `ConversationView::root_thread` made `pub`.
- `cargo build -p zed --features gpui_platform/runtime_shaders` green.

## Assumptions / not done
- Agent icon not used (ZedAssistant for all).
- Existing agent_ui/sidebar tests not run (`cargo check --tests` needs the metal toolchain; not available). Tests that expect the panel to be focused after sidebar activation may fail.
- Sidebar thread-switcher preview now also opens a tab.
- No keybinding added for `OpenThreadInTab`.
