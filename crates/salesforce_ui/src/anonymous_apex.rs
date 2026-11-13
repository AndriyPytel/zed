use crate::apex_soap::execute_anonymous;
use crate::levels::{Layout, LevelsRow, preset_levels};
use crate::org::{OrgBroadcast, org_broadcast};
use crate::log_view::{LogEvent, LogView};
use crate::org_selector::{OrgSelector, OrgSelectorEvent};
use crate::panel_kit::{TabActions, TabRename, splitter, tab_strip, working_directory};
use crate::{RunAnonymousApex, ToggleAnonymousApex};
use anyhow::Result;
use editor::{Editor, EditorMode, MultiBuffer};
use gpui::{
    Action, App, AsyncWindowContext, Context, Entity, EventEmitter, FocusHandle,
    Focusable, IntoElement, PathPromptOptions, Pixels, Render, Task, WeakEntity, Window, px,
};
use language::Buffer;
use multi_buffer::MultiBufferOffset;
use project::Project;
use ui::{Tooltip, prelude::*};
use util::ResultExt;
use workspace::{
    Workspace,
    dock::{DockPosition, Panel, PanelEvent},
};

struct ApexTab {
    id: usize,
    title: String,
    editor: Entity<Editor>,
    log: Entity<LogView>,
    levels: Entity<LevelsRow>,
    run: Option<Task<()>>,
    _links: gpui::Subscription,
}

pub struct AnonymousApexPanel {
    project: Entity<Project>,
    workspace: WeakEntity<Workspace>,
    tabs: Vec<ApexTab>,
    active: usize,
    next_id: usize,
    renaming: Option<TabRename>,
    org: Entity<OrgSelector>,
    _org_subscription: gpui::Subscription,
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
        let project = workspace.project().clone();
        let org = cx.new(|cx| OrgSelector::new("apex-org", project, window, cx));
        let org_subscription = cx.subscribe_in(&org, window, |this, _, event, window, cx| {
            let OrgSelectorEvent::LoadFailed(message) = event else {
                return;
            };
            this.set_all_logs(message, window, cx);
        });
        let mut this = Self {
            project: workspace.project().clone(),
            workspace: workspace.weak_handle(),
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            renaming: None,
            org,
            _org_subscription: org_subscription,
            split: 0.45,
            focus_handle: cx.focus_handle(),
        };
        this.add_tab(window, cx);
        this
    }

    fn set_all_logs(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            tab.log.update(cx, |log, cx| log.set_error(message, window, cx));
        }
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
        let org = self.org.downgrade();
        apex_assist::attach(
            &editor,
            self.project.clone(),
            apex_assist::Flavour::Apex,
            move |cx| {
                let org = org.upgrade()?;
                let org = org.read(cx).selected()?;
                Some(org.alias.clone().unwrap_or_else(|| org.username.clone()))
            },
            cx,
        );
        let log = cx.new(|cx| LogView::new(window, cx));
        let links = cx.subscribe(&log, |this, _, event, cx| {
            let LogEvent::OpenId(id) = event;
            crate::open_org::open_record(&this.org, &this.project, this.workspace.clone(), id, cx);
        });
        let levels = cx.new(|cx| LevelsRow::new(id, Layout::Wrapped, preset_levels("Default"), window, cx));
        self.tabs.push(ApexTab {
            id,
            title: format!("Anonymous Apex {id}"),
            editor,
            log,
            levels,
            run: None,
            _links: links,
        });
        self.active = self.tabs.len() - 1;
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

    fn start_rename(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) {
            self.renaming = Some(TabRename::new(id, &tab.title, Self::finish_rename, window, cx));
            cx.notify();
        }
    }

    fn finish_rename(&mut self, apply: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rename) = self.renaming.take() else {
            return;
        };
        let title = rename.text(cx);
        if apply && !title.is_empty() {
            if let Some(tab) = self.tab_mut(rename.id) {
                tab.title = title;
            }
        }
        if let Some(tab) = self.tabs.get(self.active) {
            tab.editor.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn tab_mut(&mut self, id: usize) -> Option<&mut ApexTab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    fn run_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(org) = self.org.read(cx).selected().cloned() else {
            return;
        };
        let cwd = working_directory(&self.project, cx);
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
        let levels = tab.levels.read(cx).levels();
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
                Err(error) => log.set_error(&error.to_string(), window, cx),
            })
            .log_err();
            this.update(cx, |this, cx| {
                if let Some(tab) = this.tab_mut(id) {
                    tab.run = None;
                }
                org_broadcast(cx).update(cx, |_, cx| cx.emit(OrgBroadcast::LogsChanged(org.username.clone())));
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
        let path = cx.prompt_for_new_path(&working_directory(&self.project, cx), Some(&name));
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

    fn render_toolbar(&self, running: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let can_run = self.org.read(cx).selected().is_some() && !running;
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

    fn render_split(&self, tab: &ApexTab, cx: &mut Context<Self>) -> impl IntoElement {
        splitter(
            "apex-split",
            self.split,
            false,
            tab.editor.clone(),
            tab.log.clone(),
            |this: &mut Self, ratio| this.split = ratio,
            cx,
        )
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
                .items_stretch()
                .child(self.render_toolbar(tab.run.is_some(), cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(self.org.clone())
                        .child(tab.levels.clone())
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
            .child(tab_strip(
                "anonymous-apex-tabs",
                &self.tabs.iter().map(|tab| (tab.id, tab.title.clone())).collect::<Vec<_>>(),
                self.active,
                self.renaming.as_ref(),
                TabActions {
                    select: |this: &mut Self, index, _, cx| {
                        this.active = index;
                        cx.notify();
                    },
                    close: |this: &mut Self, id, window, cx| this.close_tab(id, window, cx),
                    add: |this: &mut Self, window, cx| this.add_tab(window, cx),
                    start_rename: |this: &mut Self, id, window, cx| this.start_rename(id, window, cx),
                    finish_rename: Self::finish_rename,
                },
                cx,
            ))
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
