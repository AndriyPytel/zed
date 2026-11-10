# Zed UI anatomy for `salesforce_ui` (Zed v1.26.2, GPUI)

All paths relative to `~/Projects/zed-fork`. Line numbers are for this checkout. Read-only research; nothing built.

## 0. Summary of reuse decisions

| Need | Use | Copy from |
|---|---|---|
| Bottom dock panel | `workspace::Panel` impl, `DockPosition::Bottom` | `crates/outline_panel/src/outline_panel.rs:5588` (small impl), `crates/debugger_ui/src/debugger_panel.rs:1526` (Bottom valid) |
| Inner tabs | `ui::TabBar` + `ui::Tab` in your own view (NOT workspace `Pane`) | `crates/zed/src/watcher_debug.rs:459` |
| Toolbar | `IconButton` in `v_flex()` | `outline_panel.rs:5499` |
| Dropdowns | `ui::DropdownMenu` + `ContextMenu` entity | `crates/ui/src/components/dropdown_menu.rs:22,43` |
| Editor (Apex/SOQL) | `Editor::new(EditorMode::full()/AutoHeight..)` on `Buffer::local` + `set_language` | `crates/git_ui/src/git_panel.rs:1267-1300`, `:3989` |
| Table | `ui::Table` + `RedistributableColumnsState` + `uniform_list` | `crates/keymap_editor/src/keymap_editor.rs:654,2139` |
| Tree | `uniform_list` + `ListItem` + `Checkbox` | `crates/project_panel/src/project_panel.rs:7687` |
| Modal | `ModalView` + `EventEmitter<DismissEvent>` + `Focusable`; `ui::Modal` shell | `crates/zed/src/zed/open_url_modal.rs`, `crates/agent_ui/src/agent_configuration/configure_context_server_modal.rs:1113` |
| Process | `util::command::new_command` (smol-based async Command) | `crates/edit_prediction_context/src/bm25_context.rs:364` |
| Splitter | NO reusable component. Hand-roll `div().on_drag` + `on_drag_move` | `crates/workspace/src/dock.rs:1275` (handle), `crates/debugger_ui/src/session/running/memory_view.rs:908`, `redistributable_columns.rs:587` |
| Project panel menu | Hardcoded; **must patch fork** (no extension hook) | `project_panel.rs:1182` |
| Menu bar | `app_menus()` list; patch | `crates/zed/src/zed/app_menus.rs:9,32` |

## 1. Crate setup + registration

New crate `crates/salesforce_ui/` with `Cargo.toml` modelled on `crates/outline_panel/Cargo.toml` (`edition.workspace`, `publish.workspace`, `license = "GPL-3.0-or-later"`, `[lints] workspace = true`, `[lib] path = "src/salesforce_ui.rs"`, `doctest = false`).
Deps to list: `anyhow gpui ui workspace editor language project util serde serde_json settings theme menu zed_actions db(optional) multi_buffer collections smol futures`.

Edits needed (3 files):
1. Root `Cargo.toml`: add `"crates/salesforce_ui"` to `[workspace] members` (alphabetical list, e.g. outline_panel at `Cargo.toml:163`) and `salesforce_ui = { path = "crates/salesforce_ui" }` in `[workspace.dependencies]` (starts `Cargo.toml:279`; e.g. `outline_panel` at `:436`).
2. `crates/zed/Cargo.toml`: `salesforce_ui.workspace = true` (see `outline_panel.workspace = true` at `:173`).
3. `crates/zed/src/main.rs`: `salesforce_ui::init(cx);` next to `outline_panel::init(cx);` (`main.rs:747`; also `git_ui::init` `:776`, `debugger_ui::init` `:591`).
4. `crates/zed/src/zed.rs` `initialize_panels` (`zed.rs:778`): add
   `let sf_panel = SalesforcePanel::load(workspace_handle.clone(), cx.clone());` (~`:786`) and
   `add_panel_when_ready(sf_panel, workspace_handle.clone(), cx.clone()),` in the `futures::join!` (`:804-810`).
   `add_panel_when_ready` (`:788`) calls `workspace.add_panel(panel, window, cx)` (`workspace.rs:2828`).
   Load fn signature: `pub async fn load(workspace: WeakEntity<Workspace>, cx: AsyncWindowContext) -> anyhow::Result<Entity<Self>>` (`outline_panel.rs:1030`; it reads serialized state from `KeyValueStore` via `cx.background_spawn`, then `workspace.update_in(cx, |ws, window, cx| cx.new(|cx| Self::new(...)))`). Simplest: skip persistence, `workspace.update_in(&mut cx, |workspace, window, cx| cx.new(|cx| SalesforcePanel::new(workspace, window, cx)))`.
5. `actions!(salesforce, [ToggleFocus, OpenAnonymousApex, OpenSoql, OpenLogAnalyzer, DeployScope, RetrieveScope, ...])` — macro usage `outline_panel.rs:66`. In `init`:
```rust
pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(|ws, _: &ToggleFocus, window, cx| {
            ws.toggle_panel_focus::<SalesforcePanel>(window, cx);
        });
    }).detach();
}
```
(`outline_panel.rs:1005-1028`.) `register_action` = `workspace.rs:8494`.
Add a default keymap in `assets/keymaps/default-macos.json` only if wanted (context strings per panel via `.key_context("SalesforcePanel")`).

Multiple bottom panels (Anonymous Apex, SOQL, Log Analyzer as separate dock buttons)? Each `Panel` = one dock button. Options: (a) ONE `SalesforcePanel` with inner TabBar holding all kinds (recommended, matches IC's one tool window per kind but cheaper), or (b) three panel types, each with unique `persistent_name()`/`panel_key()` and own toggle action. `Panel` trait requires a distinct type per panel because `workspace.panel::<T>()` is type-keyed.

## 2. `Panel` trait (`crates/workspace/src/dock.rs:36-126`)

Required: `persistent_name()`, `panel_key()`, `position()`, `position_is_valid()`, `set_position()`, `default_size()`, `icon()`, `icon_tooltip()`, `toggle_action()`, `activation_priority()`. Supertraits: `Focusable + EventEmitter<PanelEvent> + Render`.
Useful optionals: `min_size`, `starts_open`, `set_active`, `activation_focus_handle` (return the editor focus handle), `enabled`, `supports_flexible_size`.
Bottom-only: `position_is_valid(p) => p == DockPosition::Bottom`; `position() => DockPosition::Bottom`; `default_size()` = height, e.g. `px(320.)`; `set_position` no-op. Example that accepts Bottom: `debugger_panel.rs:1526`; terminal: `terminal_view/src/terminal_panel.rs:1703,1714`.
Minimal impl block to copy: `outline_panel.rs:5588-5700` (+ `impl Focusable` `:5694`, `impl EventEmitter<PanelEvent> for X {}` `:5702`).
Icon: `ui::IconName` enum in `crates/icons/src/icons.rs:10` — custom SVG icons require adding to that enum + `assets/icons/*.svg` (fork). Use existing `IconName::Terminal`, `Play`, `ListTree`, `Database` etc. meanwhile. `ContextMenuEntry::custom_icon_path/custom_icon_svg` (context_menu.rs:137,144) accept paths for menus only.

## 3. Panel layout (Anonymous Apex / SOQL)

Panel root `v_flex().size_full().key_context("SalesforcePanel").track_focus(&self.focus_handle)`:
1. **Inner tab bar**: `TabBar::new("sf-tabs").track_scroll(&scroll).start_child(..).end_child(plus IconButton).children(tabs.map(|t| Tab::new(id).toggle_state(active).child(Label).end_slot(close IconButton).on_click(..)))` — API `crates/ui/src/components/tab_bar.rs:8-80`, `tab.rs:33-90`; in-the-wild: `crates/zed/src/watcher_debug.rs:459`, `workspace/src/pane.rs:3612` (full-featured, draggable; too coupled to `Item`).
   Keep `Vec<TabState { kind, title, state: AnyView/Entity<…> }>` and `active: usize`; render `active` child. Do not use `workspace::Pane` unless you want editor-like tab drag/pin (debugger does, `debugger_ui/src/session/running.rs:151-285` `SubView: Item`, heavy).
2. **Body** `h_flex().flex_1()`:
   - Left vertical toolbar: `v_flex().w_8().border_r_1().border_color(cx.theme().colors().border)` with `IconButton::new(id, IconName::X).icon_size(IconSize::Small).tooltip(Tooltip::text(..)).on_click(cx.listener(..))`.
   - Right: `v_flex()`:
     - org selector row `h_flex()` with `DropdownMenu`.
     - log-level row: `h_flex().flex_wrap().gap_2()` of 12 × (`Label::new("Apex Code").size(LabelSize::XSmall).color(Color::Muted)` + `DropdownMenu`). Use `.trigger_size(ButtonSize::Compact)`, `.style(DropdownStyle::Outlined)` (see `DropdownStyle` in dropdown_menu.rs).
     - split: `h_flex().flex_1()` [editor | handle | output].
3. Output pane: `v_flex()`: header row (search `Editor::single_line` styled like `outline_panel`'s `filter_editor`, `Checkbox`es, Raw/Tree toggle via `ToggleButtonGroup` or two `Button`s `.toggle_state()`); content = read-only `Editor` (log text) or tree (§6).

### DropdownMenu (`crates/ui/src/components/dropdown_menu.rs`)
```rust
let menu = ContextMenu::build(window, cx, |mut menu, _, _| {
    for (i, level) in LEVELS.iter().enumerate() {
        let this = this.clone(); // WeakEntity<Self>
        menu = menu.toggleable_entry(*level, selected == i, IconPosition::Start, None,
            move |window, cx| { this.update(cx, |s, cx| { s.set_level(i, cx) }).ok(); });
    }
    menu
});
DropdownMenu::new(("lvl", ix), current_label, menu).trigger_size(ButtonSize::Compact).full_width(false)
```
`ContextMenu::build` `context_menu.rs:286`; `.entry(label, Option<Box<dyn Action>>, handler)` `:496`; `.toggleable_entry` `:586`; `.separator()` `:477`; `.header()` `:458`; `.submenu` `:807`. `DropdownMenu` takes `Entity<ContextMenu>`, so **rebuild the menu entity when the selection changes** (build it in `render`/on-notify or cache per dropdown). `.with_handle(PopoverMenuHandle)` available (field `handle`, line ~38) to open programmatically. Examples of DropdownMenu with a stateful label: `crates/debugger_ui/src/dropdown_menus.rs`, `crates/settings_ui`.

## 4. Embedded Editor with a language

```rust
let buffer = cx.new(|cx| Buffer::local("", cx));           // language::Buffer
let multi = cx.new(|cx| MultiBuffer::singleton(buffer.clone(), cx));
let editor = cx.new(|cx| {
    let mut e = Editor::new(EditorMode::full(), multi, Some(project.clone()), window, cx);
    e.set_show_gutter(true, cx);          // config.rs:111
    e.set_show_line_numbers(true, cx);    // config.rs:188
    e.set_show_wrap_guides(false, cx);
    e.set_show_indent_guides(false, cx);
    e.set_use_modal_editing(false);       // editor.rs:3455 (true => vim-like)
    e.set_placeholder_text("...", window, cx);  // editor.rs:3315
    e
});
```
- Constructors: `Editor::single_line` (`editor.rs:1812`), `Editor::multi_line` (`:1821`), `Editor::auto_height(min,max,..)` (`:1828`), `Editor::for_buffer(buffer, project, window, cx)` (`:1869`), `for_multibuffer` (`:1879`), `Editor::new(mode, multibuffer, project, window, cx)`. Full-mode editor needs `Some(project)` for LSP/completions/git; passing `None` is fine for plain highlighting. Git-panel commit editor: `git_panel.rs:1267-1300` (`AutoHeight`, hides gutter/guides, placeholder).
- Read-only: `editor.set_read_only(true)` (`editor.rs:3433`). Text: `editor.set_text(str, window, cx)` (`:8979`), `editor.text(cx)` (`:8960`). Append to log: update the underlying `Buffer` with `buffer.edit([(buffer.len()..buffer.len(), chunk)], None, cx)` (works even if editor is read-only).
- Soft wrap: `set_soft_wrap_mode` (`config.rs:14`). Disable scrollbars/minimap: `disable_scrollbars_and_minimap(window, cx)` (`config.rs:168`).
- **Language by name**: Apex/SOQL come from extension → `LanguageRegistry` entry. Get registry: `project.read(cx).languages()` (`project.rs:2330`) → `Arc<LanguageRegistry>`; or `workspace.app_state().languages`.
  `let lang = registry.language_for_name("Apex");` returns `impl Future<Output=Result<Arc<Language>>>` (`language_registry.rs:567`; also `language_for_name_or_extension` `:587`, `available_language_for_name` `:600` for a sync existence check, `language_names()` `:503`, `language_name_for_extension` `:~580`). Usage example: `git_panel.rs:6251`. Pattern:
  ```rust
  let task = registry.language_for_name("Apex");
  cx.spawn_in(window, async move |this, cx| {
      let lang = task.await.log_err();
      buffer.update(cx, |b, cx| b.set_language(lang, cx))?; // buffer.rs:1571
      anyhow::Ok(())
  }).detach();
  ```
  Also `buffer.set_language_registry(registry)` (`buffer.rs:1599`) so injections resolve. If the extension isn't installed the future errs → leave plain text. Check exact grammar names (`Apex`, `SOQL`, `SOSL`) in the installed extension's `languages/*/config.toml` `name = ...`.
- LSP for scratch buffers: `Project::create_buffer(language, project_searchable, cx)` (`project.rs:3211`) / `BufferStore::create_local_buffer(text, language, searchable, cx)` (`buffer_store.rs:1726`) registers the buffer with the project (so language servers can attach) vs. bare `Buffer::local` (no LSP). Untitled buffers have no path, so Apex LS will likely not serve them; fine.
- Editor settings (font size, theme) follow the user's buffer settings automatically.

## 5. Results table (resizable, selectable cells)

`ui::Table` (`crates/ui/src/components/data_table.rs:356`):
```rust
let widths = cx.new(|_| RedistributableColumnsState::new(
    cols,
    vec![DefiniteLength::Fraction(1.0 / cols as f32); cols],     // redistributable_columns.rs:110
    vec![TableResizeBehavior::Resizable; cols]));
let interaction = cx.new(|cx| TableInteractionState::new(cx));  // data_table.rs:183,191
Table::new(cols)
    .interactable(&interaction)             // :495
    .striped()                              // :463
    .width_config(ColumnWidthConfig::redistributable(widths.clone()))  // :259
    .header(headers)                        // Vec<impl IntoElement>
    .uniform_list("soql-rows", row_count, cx.processor(|this, range: Range<usize>, window, cx| {
        range.map(|ix| this.rows[ix].iter().enumerate().map(|(col, v)|
            div().id((ix, col)).on_click(cx.listener(move |t, _, _, cx| t.select_cell(ix, col, cx)))
                 .when(selected, |d| d.bg(cx.theme().colors().element_selected))
                 .child(v.clone()).into_any_element()).collect()).collect()
    }))
```
- Reference: `keymap_editor.rs:654-680` (state), `:2139-2160` (table), `git_ui/src/git_graph.rs:1664` (second use), `tabular_data_preview/src/renderer/render_table.rs:40` (CSV preview — closest to SOQL results, also look at its cell selection code).
- Variable row height: `.variable_row_height_list(count, ListState, fn)` (`:448`). Pinned cols `.pin_cols(n)` (`:530`). `map_row` (`:535`) to add per-row handlers/styling. `TableResizeBehavior::{None, Resizable, MinSize(f32)}` (`redistributable_columns.rs` top). Column count is fixed at construction → rebuild `RedistributableColumnsState` when a new query returns different columns.
- Dynamic number of columns is OK (runtime `usize`), tables are not generic.
- Cell selection model is yours (`Option<(row, col)>` or a range + copy via `cx.write_to_clipboard(ClipboardItem::new_string(..))`).
- There is also `crates/gpui/examples/data_table.rs` (raw GPUI, not styled).

## 6. Tree view / big checkbox tree

Models:
- `uniform_list` in the project panel: `project_panel.rs:7687` — `uniform_list("entries", item_count, cx.processor(|this, range: Range<usize>, window, cx| -> Vec<impl IntoElement> { .. }))`, with `.track_scroll(&self.scroll_handle)`, `.with_decoration(ui::indent_guides(px(indent), IndentGuideColors::panel(cx)).with_compute_indents_fn(..))` (`:7706-7730`) and `.with_sizing_behavior(ListSizingBehavior::Infer)`. Model: keep a flat `Vec<Node{depth, expanded, children_range, state}>` of VISIBLE rows (rebuild on expand/collapse); render only `range`. Do NOT build 10k element nodes eagerly.
- Row: `ui::ListItem::new(id).indent_level(depth).indent_step_size(px(12.)).toggle(Some(expanded)).on_toggle(..)` (`crates/ui/src/components/list/list_item.rs:204,208,420` uses `Disclosure`), `.start_slot(Checkbox)`, `.child(Label)`, `.toggle_state(selected)`, `.on_click`. Lighter alternative: `ui::TreeViewItem` (`tree_view_item.rs:8`: `expanded`, `on_toggle`, `root_item`).
- Scrollbar: wrap with `.custom_scrollbars(Scrollbars::..)`/`WithScrollbar` (see `Scrollbars` use in `data_table.rs:12`).
- Log "Tree" view (nested log events): same flat-visible-rows technique.

### Tri-state checkbox (`crates/ui/src/components/toggle.rs`)
`ToggleState::{Unselected, Indeterminate, Selected}` (`crates/ui/src/traits/toggleable.rs:12`). 
```rust
Checkbox::new(("n", id), state)            // toggle.rs:60
    .label("Name")                         // :140 (plain label)
    .label_color(Color::Custom(hsla))      // :150  - colored labels (or build your own Label next to it and omit .label)
    .on_click(cx.listener(move |this, st: &ToggleState, _, cx| this.toggle_node(id, *st, cx)))
```
Tri-state propagation is yours: toggle node → set descendants → recompute ancestors (`Selected` if all, `Indeterminate` if some, else `Unselected`). In-repo Indeterminate use: `git_ui/src/git_panel.rs:6062,8820,9098`, `collab_ui/.../channel_modal.rs`. `Color::Custom(Hsla)` = `crates/ui/src/styles/color.rs:37`; for text use `Label::new(..).color(Color::Custom(..))` or `Color::Success/Warning/Error/Modified/Created/Deleted/Info`.

## 7. Log Analyzer panel

Layout: `v_flex()` with `Table` (§5, `.uniform_list`, click on row → select) top, then drag handle, then log viewer below/right (read-only `Editor`, §4). 
Row select → open the log: spawn `sf apex get log -i <id> --json` (§9), set text on viewer editor, optionally set language "Apex Log" if the extension provides one.
Search in viewer: `Editor` has built-in buffer search via `BufferSearchBar` only inside workspace panes; for a panel do own filtering: filter lines in your model and `set_text`, or use `editor.highlight_text::<Key>(ranges, style, cx)` (see `crates/editor/src/editor.rs` `highlight_text`) for match highlights.

## 8. Splitter

No generic `ResizablePanel`/split in `ui`. Options:
- A. Two-column `Table`-less trick: no.
- B. Hand-rolled (recommended): state `left_frac: f32`; root `h_flex().id("split").on_drag_move::<DraggedSplit>(cx.listener(|this, ev: &DragMoveEvent<DraggedSplit>, _, cx| { let b = ev.bounds; this.left_frac = ((ev.event.position.x - b.left()) / b.size.width).clamp(0.1,0.9); cx.notify(); }))`; handle = `div().id("handle").w(px(4.)).h_full().cursor_col_resize().on_drag(DraggedSplit, |s, _, _, cx| { cx.stop_propagation(); cx.new(|_| s.clone()) })` where `struct DraggedSplit; impl Render … { gpui::Empty }`. Copy exactly: `crates/workspace/src/dock.rs:1275-1300` (handle) + `workspace.rs:9564-9570` (`DraggedDock` ghost view) + `workspace.rs:9744` (`on_drag_move` consumer) + `memory_view.rs:908`.
- C. Reuse the redistributable-columns handle element: `render_redistributable_columns_resize_handles` (`redistributable_columns.rs:587`) / `bind_redistributable_columns` (`:553`) — works on a 2-col `RedistributableColumnsState` with any `h_flex` of two children; reuse only if you want its exact drag feel.
- D. `workspace::PaneGroup` as debugger does (`debugger_ui/src/session/running.rs:84,996`) — real panes, drag-drop of tabs; overkill.

## 9. Spawning `sf ... --json` and parsing off main thread

```rust
use util::command::new_command;             // crates/util/src/command.rs:16 (smol::process on non-mac, darwin impl on mac)
cx.spawn(async move |this, cx| {
    let out = cx.background_spawn(async move {
        let out = new_command("sf")
            .args(["org", "list", "--json"])
            .current_dir(&project_root)
            .output().await?;                       // async; returns std Output
        anyhow::ensure!(out.status.success(), String::from_utf8_lossy(&out.stderr).to_string());
        serde_json::from_slice::<OrgList>(&out.stdout).map_err(Into::into)
    }).await;
    this.update(cx, |this, cx| { this.set_orgs(out, cx); cx.notify(); }).ok();
}).detach();
```
- Pattern examples: `bm25_context.rs:364` (`new_command("git").args().current_dir().output().await`); `extension_builder.rs:214`; `git_panel.rs:2033,4081` (`cx.background_spawn`); `cx.spawn_in(window, async move |this, cx| ..)` when a `Window` is needed (`outline_panel.rs` `set_active`).
- Streaming (anonymous Apex log / tail): `Command::stdout(Stdio::piped())` + `.spawn()` → `Child`, read `BufReader::new(child.stdout.take()).lines()` (futures/smol) and push chunks via `this.update(cx, ..)`. Remote projects: `new_command` is local only — fine for SF CLI; fall back to `project.read(cx).is_local()` check.
- PATH problem: Zed launched from Dock has a minimal env. Use the project shell env: `project.read(cx).environment().update(cx, |env, cx| env.get_worktree_environment(worktree, cx)).await` (see `crates/project/src/environment.rs`) then `.envs(env)`; otherwise `sf` is not found on macOS GUI launch. Alternative: `std::env` login-shell capture is already done by Zed at startup (`shell_env`), verify `which sf` in dev.
- Never block the main thread: `.output().await` must be inside `cx.background_spawn` or at least `cx.spawn`; JSON parse of big results (SOQL 50k rows) inside background task.
- Cancelling: store `Task<()>` in the tab state; dropping cancels. Child kill-on-drop: set `.kill_on_drop(true)` if API available on `Command` (check darwin.rs).
- Log levels etc: pass via CLI flags / `sf apex run --file` with temp file (`std::env::temp_dir()`), or use `sf apex run` stdin.

## 10. Modals ("Select Deployment Scope")

Trait `workspace::ModalView: ManagedView` (`crates/workspace/src/modal_layer.rs:49`; defaults for `on_before_dismiss`, `fade_out_background`, `render_bare`). Need `impl Focusable`, `impl EventEmitter<DismissEvent>`, `impl ModalView`, `impl Render`.
Open: `workspace.toggle_modal(window, cx, |window, cx| ScopeModal::new(workspace_weak, window, cx))` (`workspace.rs:8543`; ModalLayer `modal_layer.rs:152`) — call inside a `register_action` handler or `workspace.update_in`. Dismiss: `cx.emit(DismissEvent)`.
Smallest example: `crates/zed/src/zed/open_url_modal.rs` (whole file; opened at `zed.rs:1059`). Rich example with `ui::Modal` shell: `configure_context_server_modal.rs:1113-1200`:
```rust
div().elevation_3(cx).w(rems(48.)).key_context("ScopeModal")
  .on_action(cx.listener(|t, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
  .on_action(cx.listener(|t, _: &menu::Confirm, w, cx| t.confirm(w, cx)))
  .child(Modal::new("sf-scope", None)
      .header(ModalHeader::new().headline("Select Deployment Scope"))
      .section(Section::new().child(/* dropdown row, checkbox row, tree in div().max_h(vh(0.6, window)).overflow_y_scroll() — or uniform_list with fixed height */))
      .footer(ModalFooter::new().end_slot(h_flex().gap_2().child(Button::new("cancel","Cancel")).child(Button::new("ok","Deploy").style(ButtonStyle::Filled)))))
```
`Modal/ModalHeader/ModalFooter/Section` = `crates/ui/src/components/modal.rs:8,92,251,297`. For a big tree use `uniform_list` with explicit height (`.h(vh(0.55, window))`) not `overflow_y_scroll` + all children. Capture focus: `.capture_any_mouse_down(.. focus_handle.focus(window, cx))` (as above). Other modals: `agent_ui/.../manage_profiles_modal.rs:500`, `snippets_ui.rs:120` (picker-based), `picker` crate for filterable lists.
Modals live in the workspace's `ModalLayer`; Cancel via Esc is handled by `menu::Cancel` action in your `key_context`.

## 11. Project panel context menu entries

`ProjectPanel::deploy_context_menu` (`project_panel.rs:1122`) builds the menu inline (`ContextMenu::build(window, cx, |menu, _, _| ...)` at `:1182`, items `New File … Delete … Expand All`, ends `:1296`; menu stored in `DeployedContextMenu` at `:1336`). **It is hardcoded** — no registry. Plan (minimal fork patch):
- Add to `project_panel.rs` a gpui Global registry, e.g.
  ```rust
  pub struct ContextMenuExtensions(Vec<Rc<dyn Fn(ContextMenu, &ProjectPath, bool /*is_dir*/, &mut App) -> ContextMenu>>);
  impl Global for ContextMenuExtensions {}
  pub fn register_context_menu_extension(cx: &mut App, f: ...)
  ```
  and inside `:1182` after the `.map(...)` closure, call each extension with the selected `entry.path`/`worktree_id`/`is_dir` (available as locals at `:1141-1150`: `entry`, `worktree`, `is_dir`, `is_root`; `ProjectPath{worktree_id, path}` built at `:1160`). Extensions add via `menu.separator().action("Deploy to Org…", Box::new(DeployPath{..}))` or `.entry(label, None, handler)` (`context_menu.rs:496`).
- Better, keep `project_panel` dependency-free of salesforce: dispatch through gpui **actions** (`menu.action("…", Box::new(salesforce_ui::DeploySelected))`) that `salesforce_ui` registers on `Workspace`; handler reads the selection: `workspace.panel::<ProjectPanel>(cx)?.read(cx).selected_entry_project_path(cx)` (`project_panel.rs:4429`; also `selected_entry` `:4424`). That requires project_panel to depend on the action crate → put the actions in `zed_actions` (`crates/zed_actions`) to avoid a cycle (project_panel already uses `zed_actions::workspace::CopyPath`, `:1217`).
- Condition entries by file kind: `.when(cond, |menu| …)` (FluentBuilder, pattern throughout `:1182-1296`); decide on extension (`.cls .trigger .flow-meta.xml`, SFDX project: `sfdx-project.json`), i.e. check `entry.path`.
- Alternative w/o patching: none (editor right-click is separate: `Editor::set_custom_context_menu`, used at `git_panel.rs:1295`, and `Editor::mouse_context_menu` code-actions).

## 12. Top-level menu and actions

- App menu (macOS menubar / Linux title bar menu): `crates/zed/src/zed/app_menus.rs:9` `pub fn app_menus(cx) -> Vec<Menu>`; View menu items at `:~28-60` (`MenuItem::action("Project Panel", project_panel::ToggleFocus)`); submenus via `MenuItem::submenu(Menu{name, disabled, items})` (`:32`, `:77`). Add a whole `Menu::new("Salesforce").items([...])` to the returned Vec, plus `MenuItem::action("Salesforce Panel", salesforce_ui::ToggleFocus)` in the view_items vec.
- Command palette: any `actions!` item is auto-listed (name `salesforce: toggle focus`).
- Action definitions with params: `#[derive(Clone, Default, PartialEq, Deserialize, JsonSchema, Action)] #[action(namespace = salesforce)] struct DeployPath { path: String }` (see actions with fields e.g. `git::RestoreFile { skip_prompt }` used at `project_panel.rs:1260`).
- Keybindings: `assets/keymaps/default-macos.json`, `default-linux.json` (`"context": "ProjectPanel"` at default-macos.json:1061).
- Status bar button comes free from `Panel::icon()`; hide-setting via `hide_button_setting` (`outline_panel.rs:5683`).
- Panel settings (dock side, default size): `Settings` trait in `outline_panel_settings.rs:49` + `settings_content` additions; skip for v1 (hardcode `px(320.)`).

## 13. Misc gotchas

- Updating an entity while workspace is mid-update panics ("already being updated"): use `window.defer(cx, ..)` (`outline_panel.rs:1017`).
- `uniform_list` rows must be the same height; use `ListItem` (fixed height) or `.h(px(..))`; use `ListState`/`list()` for variable height.
- Focus: every interactive sub-view needs `track_focus(&focus_handle)`; the panel's `Focusable::focus_handle` must be the root's; return editor's handle from `activation_focus_handle`.
- Rem sizing/themes: use `cx.theme().colors().{border, panel_background, editor_background, element_selected, text_muted}` (`theme::ActiveTheme`), `Color::*` for text, never raw RGB (except the requested colored tree labels → `Color::Custom(hsla)`).
- Comments policy in this repo's AGENTS.md (root `AGENTS.md`): follow its rules (no change-history comments).
- Build target dir busy — don't `cargo` concurrently with the background build.


---

# Addendum A — Agent chat as a center-pane tab

## A1. How the agent panel hosts a thread today
- Sizes: `crates/agent_ui/src/agent_panel.rs` 14.8k lines, `conversation_view.rs` 20k, `conversation_view/thread_view.rs` 15k. Very large; wrap, don't fork.
- `AgentPanel` (`agent_panel.rs:1116`) owns `base_view: BaseView` (`:1078`: `Uninitialized | AgentThread{conversation_view: Entity<ConversationView>} | Terminal`), `draft_thread: Option<Entity<ConversationView>>` (`:1130`), `retained_threads: HashMap<ThreadId, Entity<ConversationView>>` (`:1131`). It renders the active `ConversationView` entity as a child plus its OWN chrome (toolbar, title editor `title_editor` field `:957` is for terminals; for threads the title editor lives in `ThreadView.title_editor`, see test wrapper below).
- `ConversationView` (`conversation_view.rs:803`) = connection/agent state machine + `Render` (`:3931`) + `Focusable` (`:3887`, delegates to active `ThreadView`). `ThreadView` (`conversation_view/thread_view.rs`) = message list + `message_editor`. `ConversationView::title(cx)` `:1857`, `thread_id: ThreadId` (pub(crate) `:811`), `active_thread()` `:850`, `root_thread(cx)` `:886`, `root_thread_view()` `:891`, `activation_focus_handle(cx)` `:3897`. Event: `EventEmitter<RootThreadUpdated>` (`:694`).
- Construct: `ConversationView::new(agent: Rc<dyn AgentServer>, connection_store, connection_key: Agent, resume_session_id, thread_id, work_dirs, title, initial_content, workspace: WeakEntity<Workspace>, project, thread_store, source: AgentThreadSource, window, cx)` (`conversation_view.rs:1061`), called from `agent_panel.rs:4674-4691` inside `create_agent_thread_with_server`. Panel-owned deps (`connection_store`, `thread_store`, `AgentServer` via agent registry) are what make constructing it outside the panel awkward — go through the panel.
- Panel is an `impl Panel` (`:5039`); `activation_focus_handle` forwards to the conversation (`:5046`). `position_is_valid != Bottom` (`:5058`).

## A2. Item trait (`crates/workspace/src/item.rs:170`)
Required: `type Event`, `tab_content_text(&self, detail, cx) -> SharedString` (`:187`), plus supertraits `Focusable + EventEmitter<Event> + Render`. Everything else has defaults: `tab_icon` `:195`, `tab_tooltip_*` `:202,210`, `to_item_events` `:214` (map your events to `ItemEvent::{UpdateTab, UpdateBreadcrumbs, ...}` so the tab title refreshes), `deactivated`, `on_removed`, `navigate`, `include_in_nav_history()` `:382` (return false), `can_split` `:264` / `clone_on_split` `:267`, `is_dirty`, `added_to_workspace` `:362`, `show_toolbar` `:370`, `handle_drop` `:388`.
Existing ready-made precedents:
- **`ThreadViewItem` test wrapper** `conversation_view.rs:9707-9748` — literally `struct { conversation_view: Entity<ConversationView> }`, `Item` (`Event=()`, `include_in_nav_history=false`, title), `Focusable` → `conversation_view.read(cx).focus_handle(cx)`, `Render` → `v_flex().size_full().children(title_editor).child(conversation_view.clone())`. Proves ConversationView renders fine inside a pane. (Test-only today; promote to a real type in `agent_ui`.) Its comment: title editor is chrome of the panel, so the item must render it.
- `AgentDiffPane` (`agent_diff.rs:510`) — real tab opened from agent: `workspace.add_item_to_active_pane(Box::new(entity), None, true, window, cx)` (`agent_diff.rs:2134`; API `workspace.rs:4946`; `add_item_to_center` `:4926`).
- `AgentRegistryPage` (`agent_registry_ui.rs:700`), `AcpTools` (`acp_tools.rs:675`), `KeymapEditor` (serializable, `keymap_editor.rs:145` registers via `register_serializable_item::<KeymapEditor>(cx)` → `workspace.rs:1309`).

## A3. Plan: `ConversationItem`
```rust
pub struct ConversationItem { conversation_view: Entity<ConversationView>, focus_handle: FocusHandle, _sub: Subscription }
impl Item for ConversationItem {
    type Event = ItemEvent?;   // or () + cx.observe(&conversation_view, |_, _, cx| cx.emit(...))
    fn tab_content_text(..) -> SharedString { self.conversation_view.read(cx).title(cx) }
    fn tab_icon(..) -> Some(Icon::new(IconName::ZedAssistant))
    fn include_in_nav_history() -> bool { false }
    fn can_split(&self) -> bool { false }        // an entity cannot render in two panes at once
    fn on_removed(..)  // hand ConversationView back / retain in AgentPanel.retained_threads
}
impl Focusable -> self.conversation_view.read(cx).focus_handle(cx)   // delegates to message editor
impl Render -> v_flex().size_full().child(thread header: title editor + minimal actions).child(self.conversation_view.clone())
```
Steps:
1. Get/create the `Entity<ConversationView>`: reuse AgentPanel's (`retained_threads`, `conversation_views()` `agent_panel.rs:4145`, `active_conversation_view()` `:4041`) or create via `AgentPanel::load_agent_thread` (`:4497`) / `create_thread_with_options` (`:~3250`). Add a new `pub fn open_thread_in_center(&mut self, thread_id, window, cx)` on `AgentPanel` that finds/creates the view, wraps it in `ConversationItem`, and calls `workspace.add_item_to_active_pane(Box::new(item), None, true, window, cx)`; if the tab already exists, `workspace.activate_item`.
2. **Single owner problem**: one `Entity<ConversationView>` can render in only one place. When it is in a tab, the panel must not render it (set panel `base_view` to a fresh draft or `Uninitialized`), and conversely. Handle by making the panel's `visible_surface()` skip views currently hosted by an item (track `HashSet<ThreadId>` in panel), or just drop thread display from the dock panel entirely.
3. **Chrome**: toolbar/agent selector/title editor/context menu live in `AgentPanel::render` (not in ConversationView). Port the minimum (title editor from `ThreadView.title_editor`, new-thread button, agent/model selectors are inside ThreadView/message editor already).
4. **Focus**: Item focus = `Focusable::focus_handle`; pane focuses it on activation. ThreadView/ConversationView key contexts (`AcpThread`/`AgentPanel` dispatch contexts, many keymap bindings under `"context": "AgentPanel"` in `assets/keymaps/*.json`) must be matched: add `.key_context("AgentPanel")` on the item root or extend keymap contexts to `"AgentPanel || ConversationItem"`. Actions registered through `AgentPanel` `on_action` handlers on the panel root won't fire inside the tab — check `grep -n on_action agent_panel.rs`/thread_view.rs and move to ThreadView (many are already on ThreadView).
5. **Serialization**: skip for v1 (tabs vanish on restart; thread stays in the sidebar/metadata store and can be reopened). Full: `impl SerializableItem` (`item.rs:409-436`: `serialized_item_kind`, `deserialize`, `serialize`, `should_serialize`, `cleanup`) storing `ThreadId`, + `register_serializable_item::<ConversationItem>(cx)` in `agent_ui::init`; `deserialize` must ask the `AgentPanel` to materialize the view (panel is added async, so await `workspace.panel::<AgentPanel>`). Example storage: `keymap_editor`'s `persistence` module (db migration + `workspace::WorkspaceDb`).
6. Closing tab: `Item::on_removed` / dirty-state — decide: closing the tab keeps the thread (retained) — call `AgentPanel::retain...`.
7. Streaming/“running” indicator on tab: `Item::tab_content` custom (spinner `Icon::new(IconName::LoadCircle)` + `Label`), subscribe to the thread's `AcpThreadEvent` (`acp_thread.rs:3626`) and emit `ItemEvent::UpdateTab`.

## A4. How the Threads Sidebar opens a thread today → redirect to tab
- `crates/sidebar/src/sidebar.rs`: row `confirm` (`:3640`) / click → `Sidebar::activate_thread` (`:4051`) → `activate_thread_locally` (`:3966`) → `Self::load_agent_thread_in_workspace` (`:3719`) → `AgentPanel::load_agent_thread(agent, thread_id, folder_paths, title, focus, AgentThreadSource::Sidebar, window, cx)` (`agent_panel.rs:4497`), then `workspace.focus_panel::<AgentPanel>` (`:3750+`). Also `open_workspace_and_activate_thread` (`:4076`) for closed workspaces; `activate_thread_in_other_window` (`:4008`).
- Change: replace the `workspace.focus_panel/reveal_panel::<AgentPanel>` tail of `load_agent_thread_in_workspace` with `panel.open_thread_in_center(thread_id, window, cx)` (A3.1). `is_thread_active_in_workspace` (used `:3978`) must also check center-pane items. `AgentPanelEvent::ActiveViewChanged` (`agent_panel.rs:4517`) is what the sidebar observes to highlight the active thread — emit it from the item too or sidebar highlight breaks.
- The Threads Sidebar itself is the `MultiWorkspace` sidebar (`workspace::Sidebar`, `multi_workspace.rs`; `ToggleWorkspaceSidebar`, `sidebar.rs:69`) — a left-docked non-Panel surface, not a `Panel`.

---

# Addendum B — JetBrains-style tool-window stripes

## B1. How panel buttons render today
- `workspace::PanelButtons` (`crates/workspace/src/dock.rs:390`, ctor `:1379`, `impl Render` `:1390-1573`). It is a `StatusItemView` (`:1576`) added to the **status bar**: `workspace.rs:1974-1987`:
  ```rust
  let left_dock_buttons = cx.new(|cx| PanelButtons::new(left_dock.clone(), cx));   // 1974
  ... bottom / right likewise (1975-1976)
  status_bar.add_left_item(left_dock_buttons, window, cx);       // 1984
  status_bar.add_right_item(right_dock_buttons, window, cx);     // 1985
  status_bar.add_right_item(bottom_dock_buttons, window, cx);    // 1986
  ```
- One button per `dock.panel_entries` entry with `Panel::icon()` (`dock.rs:1409`) and `icon_tooltip()` (`:1410`; both required or the button is skipped). Wrapped in `right_click_menu(name)` (menu: "Dock Left/Right/Bottom", Flex/Fixed width, hide-button via `hide_button_setting`, `:1442-1521`). Button = `IconButton::new((name, is_active), icon).icon_size(IconSize::Small).toggle_state(is_active_button)`; click → `window.dispatch_action(entry.panel.toggle_action(..))`; if the panel is the open active one, dispatches `dock.toggle_action()` to close (`:1425-1437`). `icon_label()` → `CountBadge` (`:1439`).
- Layout: `h_flex().gap_1()` + `Divider::vertical()` placement (`:1560-1572`); right dock buttons reversed (`:1555`).
- Dock = `Entity<Dock>` (`dock.rs`), `Dock::render` (`:1270`) with resize handle; opened state `is_open`, `active_panel_index`, `panel_entries`.

## B2. Where the window layout is built
`impl Render for Workspace` at `workspace.rs:9573`. Structure: titlebar → `div().id("workspace")…` (`:9690`) containing a `BottomDockLayout` match (`:9780`; variants `Full` / `LeftAligned` / `RightAligned` / `Contained`, each `flex_row [render_dock(Left) | center column | render_dock(Right)]` with the bottom dock inside or under the center; `render_dock` at `:8645`, calls at `:9794, 9828, 9857, 9896, ...10016`), then zoomed-panel overlay, notifications; after it `parent.child(self.status_bar.clone())` (`:10076`).
Docks are NOT layout peers of a sidebar; the multi-workspace sidebar is hosted outside this (`multi_workspace.rs`).

## B3. Minimal change for stripes
Goal: icons in a vertical strip at the window's far left/right edge (and optionally bottom-dock icons in a strip too), nothing in the status bar.
1. **Add a vertical mode to `PanelButtons`**: new field `orientation: Axis` (or `vertical: bool`) set in `PanelButtons::new(dock, orientation, cx)` (`dock.rs:1379`). In `render` (`:1390`) change only the container (`:1560-1572`): `v_flex().gap_1().py_1().items_center()` instead of `h_flex()`, divider `Divider::horizontal()`, drop the Right-`reverse()` (`:1555`), and flip popup anchors (`menu_anchor/menu_attach` `:1397-1400`: left stripe → `Anchor::TopLeft/TopRight`, right stripe → `TopRight/TopLeft`). Button element, tooltips, right-click menu, badges, toggle logic unchanged.
2. **Build the stripes in `Workspace::new`** (`workspace.rs:1974-1987`): create `left_dock_buttons`/`right_dock_buttons`/`bottom_dock_buttons` as vertical; keep them as fields on `Workspace` (e.g. `left_stripe: Entity<PanelButtons>`) instead of `status_bar.add_*_item`. Remove the three `add_*_item` calls (`:1984-1986`).
3. **Render them**: in `Render for Workspace`, wrap the BottomDockLayout row. Simplest — immediately inside the `div().id("workspace")` flex_col at `:9690`, make the body `h_flex().size_full()` : `[left_stripe (w_8, border_r) | existing_body.flex_1() | right_stripe (w_8, border_l)]`. I.e. at the `.child({ match bottom_dock_layout {…} })` (`:9780`) wrap that child: `h_flex().size_full().child(div().w_8().h_full().child(self.left_stripe.clone())).child(<existing match>.flex_1()).child(div().w_8()…right_stripe)`. Bottom-dock buttons (Terminal, our Salesforce panels with `position()==Bottom`) go into the left stripe's lower group (IntelliJ puts bottom tool windows at the bottom of the left/right stripe): render two `PanelButtons` stacked in the left stripe: `v_flex().justify_between()[left_dock_buttons / bottom_dock_buttons]`, right stripe = `right_dock_buttons`.
4. **Hiding from the status bar**: nothing else needed; `StatusItemView for PanelButtons` (`dock.rs:1576`) stays unused. Zen/zoom: zoomed overlay (`:~10040-10070`) covers `.inset_0()` of the inner div — stripes outside it remain visible, which is the desired behaviour.
5. **One icon per panel pinned**: already true — every `Panel` with `icon()` is listed regardless of open state. Per-panel hide setting still works. Ordering follows `activation_priority()` (`Panel::activation_priority`, e.g. outline `6`, `outline_panel.rs:5668`); set priorities to control stripe order. Our `SalesforcePanel` icon/tooltip → stripe automatically.
6. Project/Git/Outline/Terminal/Agent all implement `Panel`, so they appear with no per-panel code. Panels with `position_is_valid(Bottom)=false` (agent, outline) simply never show in the bottom group.
7. Optional: gate behind a workspace setting `tool_window_stripes` (`WorkspaceSettings`, `crates/workspace/src/workspace_settings.rs`, settings content in `crates/settings_content`) — only if needed; otherwise hard switch in the fork.
8. Test impact: `crates/workspace` dock tests reference `PanelButtons::new(dock, cx)`; update call sites (grep `PanelButtons::new`). Status-bar tests/golden layout may exist in `crates/zed` (`status_bar`). Keep API change small by adding `PanelButtons::vertical(dock, cx)` constructor rather than changing `new`.
