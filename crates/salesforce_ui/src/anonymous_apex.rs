use crate::apex_soap::{CATEGORIES, LEVELS, execute_anonymous};
use crate::log_view::LogView;
use crate::org::{Org, load_orgs};
use crate::{RunAnonymousApex, ToggleAnonymousApex};
use anyhow::Result;
use editor::{Editor, EditorMode, MultiBuffer};
use gpui::{
    Action, App, AsyncWindowContext, Context, DragMoveEvent, Entity, EventEmitter, FocusHandle,
    Focusable, IntoElement, PathPromptOptions, Pixels, Render, Task, WeakEntity, Window, px,
};
use language::Buffer;
use multi_buffer::MultiBufferOffset;
use project::Project;
use std::path::PathBuf;
use ui::{
    ButtonSize, ContextMenu, DropdownMenu, DropdownStyle, IconPosition, Tab, TabBar, TabPosition,
    Tooltip, prelude::*,
};
use util::ResultExt;
use workspace::{
    Workspace,
    dock::{DockPosition, Panel, PanelEvent},
};

const PRESETS: [&str; 2] = ["Default", "Debug only"];

fn preset_levels(preset: &str) -> [usize; CATEGORIES.len()] {
    let level = |name: &str| LEVELS.iter().position(|l| *l == name).unwrap_or(0);
    let mut levels = [level("INFO"); CATEGORIES.len()];
    let set = |levels: &mut [usize; CATEGORIES.len()], label: &str, value: usize| {
        if let Some(index) = CATEGORIES.iter().position(|(l, _)| *l == label) {
            levels[index] = value;
        }
    };
    set(&mut levels, "System", level("DEBUG"));
    if preset == "Debug only" {
        levels = [level("NONE"); CATEGORIES.len()];
        set(&mut levels, "Apex Code", level("FINEST"));
        set(&mut levels, "System", level("DEBUG"));
    } else {
        set(&mut levels, "Apex Code", level("DEBUG"));
    }
    levels
}

#[derive(Clone)]
struct DraggedSplit;

impl Render for DraggedSplit {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

struct ApexTab {
    id: usize,
    title: String,
    editor: Entity<Editor>,
    log: Entity<LogView>,
    levels: [usize; CATEGORIES.len()],
    preset: String,
    level_menus: Vec<Entity<ContextMenu>>,
    preset_menu: Entity<ContextMenu>,
    run: Option<Task<()>>,
}

pub struct AnonymousApexPanel {
    project: Entity<Project>,
    tabs: Vec<ApexTab>,
    active: usize,
    next_id: usize,
    orgs: Vec<Org>,
    selected_org: Option<usize>,
    org_menu: Entity<ContextMenu>,
    split: f32,
    focus_handle: FocusHandle,
}

impl AnonymousApexPanel {
    pub async fn load(
        workspace: WeakEntity<Workspace>,
        mut cx: AsyncWindowContext,
    ) -> Result<Entity<Self>> {
        workspace.update_in(&mut cx, |workspace, window, cx| {
            cx.new(|cx| Self::new(workspace, window, cx))
        })
    }

    fn new(workspace: &Workspace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let org_menu = ContextMenu::build(window, cx, |menu, _, _| menu);
        let mut this = Self {
            project: workspace.project().clone(),
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            orgs: Vec::new(),
            selected_org: None,
            org_menu,
            split: 0.45,
            focus_handle: cx.focus_handle(),
        };
        this.add_tab(window, cx);
        this.reload_orgs(window, cx);
        this
    }

    fn working_directory(&self, cx: &App) -> PathBuf {
        self.project
            .read(cx)
            .visible_worktrees(cx)
            .next()
            .map(|worktree| worktree.read(cx).abs_path().to_path_buf())
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_default()
    }

    fn reload_orgs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.working_directory(cx);
        cx.spawn_in(window, async move |this, cx| {
            let listed = cx.background_spawn(async move { load_orgs(&cwd).await }).await;
            this.update_in(cx, |this, window, cx| match listed {
                Ok(list) => {
                    this.orgs = list.orgs;
                    this.selected_org = list.default;
                    this.rebuild_org_menu(window, cx);
                }
                Err(error) => {
                    let message = format!("Could not list orgs: {error}");
                    this.set_all_logs(&message, window, cx);
                }
            })
            .log_err();
        })
        .detach();
    }

    fn set_all_logs(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            tab.log.update(cx, |log, cx| log.set_message(message, window, cx));
        }
    }

    fn rebuild_org_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let selected = self.selected_org;
        let orgs = self.orgs.clone();
        self.org_menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
            for (index, org) in orgs.iter().enumerate() {
                let this = this.clone();
                menu = menu.toggleable_entry(
                    org.label(),
                    selected == Some(index),
                    IconPosition::Start,
                    None,
                    move |window, cx| {
                        this.update(cx, |panel, cx| panel.select_org(index, window, cx)).ok();
                    },
                );
            }
            menu
        });
        cx.notify();
    }

    fn select_org(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_org = Some(index);
        self.rebuild_org_menu(window, cx);
    }

    fn add_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next_id;
        self.next_id += 1;
        let buffer = cx.new(|cx| Buffer::local("", cx));
        let languages = self.project.read(cx).languages().clone();
        let language_task = languages.language_for_name("Apex");
        let buffer_for_language = buffer.clone();
        cx.spawn(async move |_, cx| {
            if let Some(language) = language_task.await.log_err() {
                buffer_for_language.update(cx, |buffer, cx| buffer.set_language(Some(language), cx));
            }
        })
        .detach();
        let multi_buffer = cx.new(|cx| MultiBuffer::singleton(buffer, cx));
        let project = self.project.clone();
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(EditorMode::full(), multi_buffer, Some(project), window, cx);
            editor.set_show_gutter(true, cx);
            editor.set_show_line_numbers(true, cx);
            editor.set_show_wrap_guides(false, cx);
            editor.set_show_indent_guides(false, cx);
            editor.set_use_modal_editing(false);
            editor.set_placeholder_text("Enter anonymous Apex", window, cx);
            editor
        });
        let log = cx.new(|cx| LogView::new(window, cx));
        let preset = PRESETS[0].to_string();
        let preset_menu = ContextMenu::build(window, cx, |menu, _, _| menu);
        self.tabs.push(ApexTab {
            id,
            title: format!("Anonymous Apex {id}"),
            editor,
            log,
            levels: preset_levels(&preset),
            preset,
            level_menus: Vec::new(),
            preset_menu,
            run: None,
        });
        self.active = self.tabs.len() - 1;
        self.rebuild_tab_menus(id, window, cx);
        cx.notify();
    }

    fn close_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.retain(|tab| tab.id != id);
        if self.tabs.is_empty() {
            self.add_tab(window, cx);
        }
        self.active = self.active.min(self.tabs.len() - 1);
        cx.notify();
    }

    fn tab_mut(&mut self, id: usize) -> Option<&mut ApexTab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    fn rebuild_tab_menus(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.entity().downgrade();
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) else {
            return;
        };
        let levels = tab.levels;
        let level_menus = (0..CATEGORIES.len())
            .map(|category| {
                let panel = panel.clone();
                ContextMenu::build(window, cx, move |mut menu, _, _| {
                    for (level, name) in LEVELS.iter().enumerate() {
                        let panel = panel.clone();
                        menu = menu.toggleable_entry(
                            *name,
                            levels[category] == level,
                            IconPosition::Start,
                            None,
                            move |window, cx| {
                                panel
                                    .update(cx, |panel, cx| {
                                        panel.set_level(id, category, level, window, cx)
                                    })
                                    .ok();
                            },
                        );
                    }
                    menu
                })
            })
            .collect();
        let current_preset = tab.preset.clone();
        let preset_menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
            for preset in PRESETS {
                let panel = panel.clone();
                menu = menu.toggleable_entry(
                    preset,
                    current_preset == preset,
                    IconPosition::Start,
                    None,
                    move |window, cx| {
                        panel.update(cx, |panel, cx| panel.set_preset(id, preset, window, cx)).ok();
                    },
                );
            }
            menu
        });
        if let Some(tab) = self.tab_mut(id) {
            tab.level_menus = level_menus;
            tab.preset_menu = preset_menu;
        }
        cx.notify();
    }

    fn set_level(&mut self, id: usize, category: usize, level: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_mut(id) {
            tab.levels[category] = level;
            tab.preset = "Custom".to_string();
        }
        self.rebuild_tab_menus(id, window, cx);
    }

    fn set_preset(&mut self, id: usize, preset: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_mut(id) {
            tab.levels = preset_levels(preset);
            tab.preset = preset.to_string();
        }
        self.rebuild_tab_menus(id, window, cx);
    }

    fn run_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(org) = self.selected_org.and_then(|index| self.orgs.get(index)).cloned() else {
            return;
        };
        let cwd = self.working_directory(cx);
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let code = tab.editor.update(cx, |editor, cx| {
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let selection = editor
                .selections
                .newest::<MultiBufferOffset>(&editor.display_snapshot(cx));
            if selection.is_empty() {
                editor.text(cx)
            } else {
                snapshot.text_for_range(selection.range()).collect::<String>()
            }
        });
        if code.trim().is_empty() {
            return;
        }
        let id = tab.id;
        let levels = tab.levels;
        let log = tab.log.clone();
        log.update(cx, |log, cx| log.set_message("Running…", window, cx));
        tab.run = Some(cx.spawn_in(window, async move |this, cx| {
            let username = org.username.clone();
            let result = cx
                .background_spawn(async move {
                    execute_anonymous(&username, &code, &levels, &cwd).await
                })
                .await;
            log.update_in(cx, |log, window, cx| match result {
                Ok(result) => log.set_log(&result.headline(), &result.debug_log, window, cx),
                Err(error) => log.set_message(&format!("Error: {error}"), window, cx),
            })
            .log_err();
            this.update(cx, |this, cx| {
                if let Some(tab) = this.tab_mut(id) {
                    tab.run = None;
                }
                cx.notify();
            })
            .log_err();
        }));
        cx.notify();
    }

    fn open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = paths.await.ok().and_then(|result| result.log_err().flatten()).and_then(|mut paths| paths.pop())
            else {
                return;
            };
            let Some(text) = cx
                .background_spawn(async move { std::fs::read_to_string(path) })
                .await
                .log_err()
            else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                if let Some(tab) = this.tabs.get(this.active) {
                    tab.editor.update(cx, |editor, cx| editor.set_text(text, window, cx));
                }
            })
            .log_err();
        })
        .detach();
    }

    fn save_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let text = tab.editor.read(cx).text(cx);
        let name = format!("{}.apex", tab.title);
        let path = cx.prompt_for_new_path(&self.working_directory(cx), Some(&name));
        cx.spawn_in(window, async move |_, cx| {
            let Some(path) = path.await.ok().and_then(|result| result.log_err().flatten()) else {
                return;
            };
            cx.background_spawn(async move { std::fs::write(path, text) })
                .await
                .log_err();
        })
        .detach();
    }

    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.tabs.len();
        TabBar::new("anonymous-apex-tabs")
            .children(self.tabs.iter().enumerate().map(|(index, tab)| {
                let id = tab.id;
                Tab::new(("anonymous-apex-tab", id))
                    .position(if index == 0 {
                        TabPosition::First
                    } else if index + 1 == count {
                        TabPosition::Last
                    } else {
                        TabPosition::Middle(index.cmp(&self.active))
                    })
                    .toggle_state(index == self.active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active = index;
                        cx.notify();
                    }))
                    .child(Label::new(tab.title.clone()).size(LabelSize::Small))
                    .end_slot(
                        IconButton::new(("close-tab", id), IconName::Close)
                            .icon_size(IconSize::XSmall)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_tab(id, window, cx)
                            })),
                    )
            }))
    }

    fn render_toolbar(&self, running: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let can_run = self.selected_org.is_some() && !running;
        v_flex()
            .w_8()
            .items_center()
            .py_1()
            .gap_1()
            .border_r_1()
            .border_color(cx.theme().colors().border)
            .child(
                IconButton::new("apex-run", IconName::PlayFilled)
                    .icon_size(IconSize::Small)
                    .icon_color(Color::Success)
                    .disabled(!can_run)
                    .tooltip(Tooltip::text("Run (cmd-enter)"))
                    .on_click(cx.listener(|this, _, window, cx| this.run_active(window, cx))),
            )
            .child(
                IconButton::new("apex-debug", IconName::DebugIgnoreBreakpoints)
                    .icon_size(IconSize::Small)
                    .disabled(true)
                    .tooltip(Tooltip::text("Debug is not supported")),
            )
            .child(
                IconButton::new("apex-add", IconName::Plus)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("New Anonymous Apex"))
                    .on_click(cx.listener(|this, _, window, cx| this.add_tab(window, cx))),
            )
            .child(
                IconButton::new("apex-remove", IconName::Dash)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Close Anonymous Apex"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(id) = this.tabs.get(this.active).map(|tab| tab.id) {
                            this.close_tab(id, window, cx);
                        }
                    })),
            )
            .child(
                IconButton::new("apex-open", IconName::FolderOpen)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Open File"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_file(window, cx))),
            )
            .child(
                IconButton::new("apex-save", IconName::FileCode)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Save to File"))
                    .on_click(cx.listener(|this, _, window, cx| this.save_file(window, cx))),
            )
            .child(
                IconButton::new("apex-edit", IconName::Pencil)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Focus Editor"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(tab) = this.tabs.get(this.active) {
                            tab.editor.focus_handle(cx).focus(window, cx);
                        }
                    })),
            )
    }

    fn render_org_row(&self) -> impl IntoElement {
        let label = self
            .selected_org
            .and_then(|index| self.orgs.get(index))
            .map(Org::label)
            .unwrap_or_else(|| "<Select org>".to_string());
        h_flex().w_full().px_2().py_1().child(
            DropdownMenu::new("apex-org", label, self.org_menu.clone())
                .style(DropdownStyle::Outlined)
                .trigger_size(ButtonSize::Compact)
                .full_width(true),
        )
    }

    fn render_levels_row(&self, tab: &ApexTab) -> impl IntoElement {
        h_flex()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .px_2()
            .pb_1()
            .child(
                h_flex()
                    .gap_1()
                    .child(Label::new("Preset").size(LabelSize::XSmall).color(Color::Muted))
                    .child(
                        DropdownMenu::new(("apex-preset", tab.id), tab.preset.clone(), tab.preset_menu.clone())
                            .style(DropdownStyle::Outlined)
                            .trigger_size(ButtonSize::Compact),
                    ),
            )
            .children(CATEGORIES.iter().enumerate().filter_map(|(index, (label, _))| {
                let menu = tab.level_menus.get(index)?.clone();
                Some(
                    h_flex()
                        .gap_1()
                        .child(Label::new(*label).size(LabelSize::XSmall).color(Color::Muted))
                        .child(
                            DropdownMenu::new(
                                ("apex-level", tab.id * 100 + index),
                                LEVELS[tab.levels[index]],
                                menu,
                            )
                            .style(DropdownStyle::Outlined)
                            .trigger_size(ButtonSize::Compact),
                        ),
                )
            }))
    }

    fn render_split(&self, tab: &ApexTab, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().colors().border;
        h_flex()
            .id("apex-split")
            .flex_1()
            .min_h_0()
            .on_drag_move::<DraggedSplit>(cx.listener(
                |this, event: &DragMoveEvent<DraggedSplit>, _, cx| {
                    let bounds = event.bounds;
                    this.split = ((event.event.position.x - bounds.left()) / bounds.size.width)
                        .clamp(0.1, 0.9);
                    cx.notify();
                },
            ))
            .child(
                div()
                    .h_full()
                    .min_w_0()
                    .overflow_hidden()
                    .w(gpui::relative(self.split))
                    .child(tab.editor.clone()),
            )
            .child(
                div()
                    .id("apex-split-handle")
                    .w(px(4.))
                    .h_full()
                    .flex_none()
                    .bg(border)
                    .cursor_col_resize()
                    .on_drag(DraggedSplit, |split, _, _, cx| {
                        cx.stop_propagation();
                        cx.new(|_| split.clone())
                    }),
            )
            .child(div().h_full().flex_1().min_w_0().child(tab.log.clone()))
    }
}

impl EventEmitter<PanelEvent> for AnonymousApexPanel {}

impl Focusable for AnonymousApexPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for AnonymousApexPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab_content = self.tabs.get(self.active).map(|tab| {
            h_flex()
                .flex_1()
                .min_h_0()
                .child(self.render_toolbar(tab.run.is_some(), cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(self.render_org_row())
                        .child(self.render_levels_row(tab))
                        .child(self.render_split(tab, cx)),
                )
        });
        v_flex()
            .size_full()
            .key_context("AnonymousApex")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &RunAnonymousApex, window, cx| {
                this.run_active(window, cx)
            }))
            .bg(cx.theme().colors().panel_background)
            .child(self.render_tab_bar(cx))
            .children(tab_content)
    }
}

impl Panel for AnonymousApexPanel {
    fn persistent_name() -> &'static str {
        "AnonymousApexPanel"
    }

    fn panel_key() -> &'static str {
        "AnonymousApexPanel"
    }

    fn position(&self, _: &Window, _: &App) -> DockPosition {
        DockPosition::Bottom
    }

    fn position_is_valid(&self, position: DockPosition) -> bool {
        position == DockPosition::Bottom
    }

    fn set_position(&mut self, _: DockPosition, _: &mut Window, _: &mut Context<Self>) {}

    fn default_size(&self, _: &Window, _: &App) -> Pixels {
        px(360.)
    }

    fn icon(&self, _: &Window, _: &App) -> Option<IconName> {
        Some(IconName::FileCode)
    }

    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        Some("Anonymous Apex")
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleAnonymousApex)
    }

    fn activation_priority(&self) -> u32 {
        20
    }

    fn activation_focus_handle(&self, cx: &App) -> FocusHandle {
        match self.tabs.get(self.active) {
            Some(tab) => tab.editor.focus_handle(cx),
            None => self.focus_handle.clone(),
        }
    }
}
