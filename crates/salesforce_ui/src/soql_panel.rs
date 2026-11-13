use crate::org_selector::{OrgSelector, OrgSelectorEvent};
use crate::panel_kit::{
    error_editor, error_pane, set_error_text, short_error, splitter, tab_strip, working_directory,
    TabActions, TabRename,
};
use crate::query_result::{QueryResult, console_text, is_sosl, parse_result};
use std::time::Instant;
use crate::results_table::{ResultsEvent, ResultsTable};
use crate::sf::run_sf;
use crate::{RunSoqlQuery, ToggleSoqlQuery};
use anyhow::Result;
use editor::{Editor, EditorMode, MultiBuffer};
use gpui::{
    Action, App, AsyncWindowContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, Pixels, Render, Task, WeakEntity, Window, px,
};
use language::Buffer;
use project::Project;
use ui::{Tooltip, prelude::*};
use util::ResultExt;
use workspace::{
    Workspace,
    dock::{DockPosition, Panel, PanelEvent},
};

struct SoqlTab {
    id: usize,
    title: String,
    editor: Entity<Editor>,
    results: Entity<ResultsTable>,
    console: String,
    failed: bool,
    error_editor: Entity<Editor>,
    tooling: bool,
    run: Option<Task<()>>,
    _links: gpui::Subscription,
}

pub struct SoqlQueryPanel {
    project: Entity<Project>,
    workspace: WeakEntity<Workspace>,
    tabs: Vec<SoqlTab>,
    active: usize,
    next_id: usize,
    renaming: Option<TabRename>,
    org: Entity<OrgSelector>,
    _org_subscription: gpui::Subscription,
    split: f32,
    focus_handle: FocusHandle,
}

impl SoqlQueryPanel {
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
        let org = cx.new(|cx| OrgSelector::new("soql-org", project.clone(), window, cx));
        let org_subscription = cx.subscribe_in(&org, window, |this, _, event, window, cx| {
            let OrgSelectorEvent::LoadFailed(message) = event else {
                return;
            };
            for tab in &mut this.tabs {
                tab.console = short_error(message);
                tab.failed = true;
                set_error_text(&tab.error_editor, message, window, cx);
            }
            cx.notify();
        });
        let mut this = Self {
            project,
            workspace: workspace.weak_handle(),
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            renaming: None,
            org,
            _org_subscription: org_subscription,
            split: 0.4,
            focus_handle: cx.focus_handle(),
        };
        this.add_tab(window, cx);
        this
    }

    fn add_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next_id;
        self.next_id += 1;
        let buffer = cx.new(|cx| Buffer::local("", cx));
        let language_task = self.project.read(cx).languages().language_for_name("SOQL");
        let buffer_for_language = buffer.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(language) = language_task.await {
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
            editor.set_placeholder_text("Enter SOQL or SOSL", window, cx);
            editor
        });
        let org = self.org.downgrade();
        apex_assist::attach(
            &editor,
            self.project.clone(),
            apex_assist::Flavour::Soql,
            move |cx| {
                let org = org.upgrade()?;
                let org = org.read(cx).selected()?;
                Some(org.alias.clone().unwrap_or_else(|| org.username.clone()))
            },
            cx,
        );
        let results = cx.new(|cx| ResultsTable::new(true, cx).with_id_links());
        let links = cx.subscribe(&results, |this, _, event, cx| {
            if let ResultsEvent::OpenId(id) = event {
                crate::open_org::open_record(&this.org, &this.project, this.workspace.clone(), id, cx);
            }
        });
        self.tabs.push(SoqlTab {
            id,
            title: format!("SOQL Query {id}"),
            editor,
            results,
            console: String::new(),
            failed: false,
            error_editor: error_editor(window, cx),
            tooling: false,
            run: None,
            _links: links,
        });
        self.active = self.tabs.len() - 1;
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
            if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == rename.id) {
                tab.title = title;
            }
        }
        if let Some(tab) = self.tabs.get(self.active) {
            tab.editor.focus_handle(cx).focus(window, cx);
        }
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

    fn run_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(org) = self.org.read(cx).selected().cloned() else {
            return;
        };
        let cwd = working_directory(&self.project, cx);
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let query = tab.editor.read(cx).text(cx).trim().to_string();
        if query.is_empty() {
            return;
        }
        let id = tab.id;
        let tooling = tab.tooling;
        tab.console = "Running…".to_string();
        tab.failed = false;
        tab.run = Some(cx.spawn_in(window, async move |this, cx| {
            let started = Instant::now();
            let outcome = cx
                .background_spawn(async move { run_query(&query, &org.username, tooling, &cwd).await })
                .await;
            this.update_in(cx, |this, window, cx| {
                let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id) else {
                    return;
                };
                tab.run = None;
                match outcome {
                    Ok(result) => {
                        tab.console = console_text(result.rows.len(), started.elapsed().as_millis());
                        tab.results.update(cx, |results, cx| results.set_result(result, cx));
                    }
                    Err(error) => {
                        let message = error.to_string();
                        tab.console = short_error(&message);
                        tab.failed = true;
                        set_error_text(&tab.error_editor, &message, window, cx);
                        tab.results
                            .update(cx, |results, cx| results.set_result(QueryResult::default(), cx));
                    }
                }
                cx.notify();
            })
            .log_err();
        }));
        cx.notify();
    }

    fn render_toolbar(&self, tab: &SoqlTab, cx: &mut Context<Self>) -> impl IntoElement {
        let can_run = self.org.read(cx).selected().is_some() && tab.run.is_none();
        v_flex()
            .w_8()
            .items_center()
            .py_1()
            .gap_1()
            .border_r_1()
            .border_color(cx.theme().colors().border)
            .child(
                IconButton::new("soql-run", IconName::PlayFilled)
                    .icon_size(IconSize::Small)
                    .icon_color(Color::Success)
                    .disabled(!can_run)
                    .tooltip(Tooltip::text("Run (cmd-enter)"))
                    .on_click(cx.listener(|this, _, window, cx| this.run_active(window, cx))),
            )
            .child(
                IconButton::new("soql-tooling", IconName::ToolHammer)
                    .icon_size(IconSize::Small)
                    .toggle_state(tab.tooling)
                    .tooltip(Tooltip::text("Use Tooling API"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(tab) = this.tabs.get_mut(this.active) {
                            tab.tooling = !tab.tooling;
                        }
                        cx.notify();
                    })),
            )
    }
}

/// SOSL goes to `sf data search`, everything else to `sf data query`; SOSL has no Tooling API variant.
async fn run_query(
    query: &str,
    username: &str,
    tooling: bool,
    cwd: &std::path::Path,
) -> Result<QueryResult> {
    let mut args = if is_sosl(query) {
        vec!["data", "search"]
    } else {
        vec!["data", "query"]
    };
    args.extend(["--query", query, "--target-org", username]);
    if tooling && !is_sosl(query) {
        args.push("--use-tooling-api");
    }
    Ok(parse_result(&run_sf(&args, cwd).await?))
}

impl EventEmitter<PanelEvent> for SoqlQueryPanel {}

impl Focusable for SoqlQueryPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SoqlQueryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab_content = self.tabs.get(self.active).map(|tab| {
            let results = v_flex()
                .size_full()
                .child(div().flex_1().min_h_0().child(if tab.failed {
                    error_pane(&tab.error_editor, cx).into_any_element()
                } else {
                    tab.results.clone().into_any_element()
                }))
                .child(
                    div()
                        .id("soql-console")
                        .h(px(80.))
                        .flex_none()
                        .overflow_y_scroll()
                        .border_t_1()
                        .border_color(cx.theme().colors().border)
                        .p_1()
                        .child(
                            Label::new(tab.console.clone())
                                .size(LabelSize::Small)
                                .color(if tab.failed { Color::Error } else { Color::Default }),
                        ),
                );
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(self.render_toolbar(tab, cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(self.org.clone())
                        .child(splitter(
                            "soql-split",
                            self.split,
                            false,
                            tab.editor.clone(),
                            results,
                            |this: &mut Self, ratio| this.split = ratio,
                            cx,
                        )),
                )
        });
        v_flex()
            .size_full()
            .key_context("SoqlQuery")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &RunSoqlQuery, window, cx| this.run_active(window, cx)))
            .bg(cx.theme().colors().panel_background)
            .child(tab_strip(
                "soql-tabs",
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

impl Panel for SoqlQueryPanel {
    fn persistent_name() -> &'static str {
        "SoqlQueryPanel"
    }

    fn panel_key() -> &'static str {
        "SoqlQueryPanel"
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
        Some(IconName::DatabaseZap)
    }

    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        Some("SOQL Query")
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleSoqlQuery)
    }

    fn activation_priority(&self) -> u32 {
        21
    }

    fn activation_focus_handle(&self, cx: &App) -> FocusHandle {
        match self.tabs.get(self.active) {
            Some(tab) => tab.editor.focus_handle(cx),
            None => self.focus_handle.clone(),
        }
    }
}
