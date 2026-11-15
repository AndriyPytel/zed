use super::store::{self, Definition, HistoryEntry};
use super::{DeploymentsChanged, deployments_broadcast, notify_changed, quick_deploy, run_definition};
use crate::inventory::{age_label, now_secs};
use crate::panel_kit::{splitter, working_directory};
use crate::scope_modal;
use crate::ToggleDeployments;
use anyhow::Result;
use gpui::{
    Action, AnyElement, App, AsyncWindowContext, Context, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, IntoElement, Pixels, PromptLevel, Render, SharedString, Stateful, UniformListScrollHandle,
    WeakEntity, Window, px, uniform_list,
};
use std::ops::Range;
use std::path::PathBuf;
use ui::{Tooltip, prelude::*};
use util::ResultExt;
use workspace::{
    Workspace,
    dock::{DockPosition, Panel, PanelEvent},
};

const ORG_WIDTH: f32 = 130.;
const COUNT_WIDTH: f32 = 95.;
const TESTS_WIDTH: f32 = 120.;
const LAST_RUN_WIDTH: f32 = 200.;
const STARTED_WIDTH: f32 = 140.;
const STATUS_WIDTH: f32 = 90.;
const CHECK_WIDTH: f32 = 90.;
const DURATION_WIDTH: f32 = 80.;
const TEST_COUNT_WIDTH: f32 = 60.;
const QUICK_WIDTH: f32 = 120.;

#[derive(Clone, Copy, PartialEq)]
enum Selection {
    Definition(usize),
    OnSave,
}

pub struct DeploymentsPanel {
    workspace: WeakEntity<Workspace>,
    root: PathBuf,
    definitions: Vec<Definition>,
    history: Vec<HistoryEntry>,
    runs: Vec<HistoryEntry>,
    selected: Option<Selection>,
    selected_run: Option<usize>,
    error: Option<String>,
    split: f32,
    definitions_scroll: UniformListScrollHandle,
    runs_scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
    _subscription: gpui::Subscription,
}

fn cell(text: impl Into<SharedString>, width: Option<f32>, color: Color) -> gpui::Div {
    let cell = div().px_2().overflow_hidden();
    let cell = match width {
        Some(width) => cell.w(px(width)).flex_none(),
        None => cell.flex_1().min_w(px(120.)),
    };
    cell.child(Label::new(text).color(color).single_line())
}

fn status_cell(entry: Option<&HistoryEntry>, width: Option<f32>) -> gpui::Div {
    match entry {
        Some(entry) => cell(
            if entry.succeeded { "Succeeded" } else { "Failed" },
            width,
            if entry.succeeded { Color::Success } else { Color::Error },
        ),
        None => cell("—", width, Color::Muted),
    }
}

impl DeploymentsPanel {
    pub async fn load(workspace: WeakEntity<Workspace>, mut cx: AsyncWindowContext) -> Result<Entity<Self>> {
        workspace.update_in(&mut cx, |workspace, window, cx| cx.new(|cx| Self::new(workspace, window, cx)))
    }

    fn new(workspace: &Workspace, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let root = working_directory(workspace.project(), cx);
        let workspace_handle = workspace.weak_handle();
        let broadcaster = deployments_broadcast(cx);
        let subscription = cx.subscribe(&broadcaster, |this, _, _: &DeploymentsChanged, cx| this.reload(cx));
        let mut this = Self {
            workspace: workspace_handle,
            root,
            definitions: Vec::new(),
            history: Vec::new(),
            runs: Vec::new(),
            selected: None,
            selected_run: None,
            error: None,
            split: 0.5,
            definitions_scroll: UniformListScrollHandle::new(),
            runs_scroll: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            _subscription: subscription,
        };
        this.reload(cx);
        this
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let previous = self.selected_definition().map(|definition| definition.name.clone());
        let on_save_selected = self.on_save_selected();
        match store::load_definitions(&self.root) {
            Ok(definitions) => {
                self.definitions = definitions;
                self.error = None;
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        self.history = store::load_history(&self.root);
        self.selected = previous
            .and_then(|name| self.definitions.iter().position(|definition| definition.name == name))
            .map(Selection::Definition)
            .or(on_save_selected.then_some(Selection::OnSave))
            .or((!self.definitions.is_empty()).then_some(Selection::Definition(0)));
        self.refresh_runs();
        cx.notify();
    }

    fn refresh_runs(&mut self) {
        self.selected_run = None;
        let name = match self.selected_definition() {
            Some(definition) => Some(definition.name.as_str()),
            None => self.on_save_selected().then_some(store::DEPLOY_ON_SAVE),
        };
        self.runs = match name {
            Some(name) => self.history.iter().rev().filter(|entry| entry.definition == name).cloned().collect(),
            None => Vec::new(),
        };
    }

    fn on_save_selected(&self) -> bool {
        self.selected == Some(Selection::OnSave)
    }

    fn selected_definition(&self) -> Option<&Definition> {
        match self.selected {
            Some(Selection::Definition(index)) => self.definitions.get(index),
            Some(Selection::OnSave) | None => None,
        }
    }

    fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.selected = Some(selection);
        self.refresh_runs();
        cx.notify();
    }

    fn run(&mut self, validate: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(definition) = self.selected_definition().cloned() {
            run_definition(self.workspace.clone(), self.root.clone(), definition, validate, window, cx);
        }
    }

    fn new_deployment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = scope_modal::ScopeRequest {
            mode: scope_modal::Mode::Deploy,
            contents: scope_modal::Contents::Custom,
            paths: Vec::new(),
            org: None,
        };
        self.workspace
            .update(cx, |workspace, cx| scope_modal::open(workspace, request, window, cx))
            .log_err();
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(definition) = self.selected_definition().cloned() else {
            return;
        };
        self.workspace
            .update(cx, |workspace, cx| scope_modal::open_definition(workspace, definition, window, cx))
            .log_err();
    }

    fn duplicate(&mut self, cx: &mut Context<Self>) {
        let Some(mut definition) = self.selected_definition().cloned() else {
            return;
        };
        definition.name = store::copy_name(&self.definitions, &definition.name);
        let mut all = self.definitions.clone();
        all.push(definition);
        self.persist(all, cx);
    }

    fn persist(&mut self, definitions: Vec<Definition>, cx: &mut Context<Self>) {
        match store::save_definitions(&self.root, &definitions) {
            Ok(()) => notify_changed(cx),
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.selected_definition().map(|definition| definition.name.clone()) else {
            return;
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Delete saved deployment '{name}'?"),
            Some("Its run history stays in the history file."),
            &["Delete", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await.log_err() == Some(0) {
                this.update(cx, |this, cx| {
                    let remaining = this.definitions.iter().filter(|definition| definition.name != name).cloned().collect();
                    this.persist(remaining, cx);
                })
                .log_err();
            }
        })
        .detach();
    }

    fn open_run(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_run = Some(index);
        if let Some(entry) = self.runs.get(index) {
            let kind = if entry.check_only { "Validate" } else { "Deploy" };
            let text = format!("{}\n\n{}", store::format_time(entry.started), entry.output);
            scope_modal::show_output(&self.workspace, &format!("Salesforce: {kind} ({})", entry.definition), text, window, cx);
        }
        cx.notify();
    }

    fn row_frame(&self, id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<gpui::Div> {
        let colors = cx.theme().colors();
        let row = h_flex().id(id).h(px(26.)).w_full().items_center().hover(|style| style.bg(colors.element_hover));
        if selected { row.bg(colors.element_selected) } else { row }
    }

    fn header(&self, labels: Vec<AnyElement>, cx: &App) -> gpui::Div {
        h_flex()
            .h(px(26.))
            .w_full()
            .items_center()
            .bg(cx.theme().colors().title_bar_background)
            .border_b_1()
            .border_color(cx.theme().colors().border)
            .children(labels)
    }

    fn head(text: &'static str, width: Option<f32>) -> AnyElement {
        cell(text, width, Color::Muted).into_any_element()
    }

    fn last_run_cell(&self, name: &str) -> gpui::Div {
        let last = store::last_run(&self.history, name);
        let when = last.map(|entry| format!(" {}", age_label(now_secs(), entry.finished))).unwrap_or_default();
        let text = last.map(|entry| format!("{}{when}", if entry.succeeded { "Succeeded" } else { "Failed" }));
        let color = match last {
            Some(entry) if entry.succeeded => Color::Success,
            Some(_) => Color::Error,
            None => Color::Muted,
        };
        cell(text.unwrap_or_else(|| "—".to_string()), Some(LAST_RUN_WIDTH), color)
    }

    fn on_save_row(&self, cx: &mut Context<Self>) -> AnyElement {
        self.row_frame("sf-deployment-on-save", self.on_save_selected(), cx)
            .on_click(cx.listener(|this, _, _, cx| this.select(Selection::OnSave, cx)))
            .child(cell(store::DEPLOY_ON_SAVE, None, Color::Default))
            .child(cell("—", Some(ORG_WIDTH), Color::Muted))
            .child(cell("—", Some(COUNT_WIDTH), Color::Muted))
            .child(cell("—", Some(TESTS_WIDTH), Color::Muted))
            .child(self.last_run_cell(store::DEPLOY_ON_SAVE))
            .into_any_element()
    }

    fn definition_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let definition = &self.definitions[index];
        let components = match &definition.source {
            store::Source::GitDiff { since } => format!("diff {since}"),
            store::Source::Fixed => definition.components.len().to_string(),
        };
        self.row_frame(("sf-deployment", index), self.selected == Some(Selection::Definition(index)), cx)
            .on_click(cx.listener(move |this, _, _, cx| this.select(Selection::Definition(index), cx)))
            .child(cell(definition.name.clone(), None, Color::Default))
            .child(cell(definition.org.clone(), Some(ORG_WIDTH), Color::Default))
            .child(cell(components, Some(COUNT_WIDTH), Color::Default))
            .child(cell(definition.tests_label(), Some(TESTS_WIDTH), Color::Default))
            .child(self.last_run_cell(&definition.name))
            .into_any_element()
    }

    fn run_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let entry = &self.runs[index];
        let quick = entry.can_quick_deploy().then(|| {
            Button::new(("sf-quick-deploy", index), "Quick Deploy")
                .label_size(LabelSize::Small)
                .style(ButtonStyle::Filled)
                .tooltip(Tooltip::text("sf project deploy quick"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(entry) = this.runs.get(index).cloned() {
                        quick_deploy(this.workspace.clone(), this.root.clone(), &entry, window, cx);
                    }
                }))
        });
        self.row_frame(("sf-deployment-run", index), self.selected_run == Some(index), cx)
            .on_click(cx.listener(move |this, _, window, cx| this.open_run(index, window, cx)))
            .child(cell(store::format_time(entry.started), Some(STARTED_WIDTH), Color::Default))
            .child(cell(entry.org.clone(), Some(ORG_WIDTH), Color::Default))
            .child(status_cell(Some(entry), Some(STATUS_WIDTH)))
            .child(cell(if entry.check_only { "Yes" } else { "No" }, Some(CHECK_WIDTH), Color::Default))
            .child(cell(store::format_duration(entry.duration_secs()), Some(DURATION_WIDTH), Color::Default))
            .child(cell(entry.components.to_string(), Some(COUNT_WIDTH), Color::Default))
            .child(cell(entry.tests.to_string(), Some(TEST_COUNT_WIDTH), Color::Default))
            .child(cell(entry.deploy_id.clone().unwrap_or_default(), None, Color::Muted))
            .child(div().w(px(QUICK_WIDTH)).flex_none().children(quick))
            .into_any_element()
    }
}

impl EventEmitter<PanelEvent> for DeploymentsPanel {}

impl Focusable for DeploymentsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DeploymentsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_selection = self.selected_definition().is_some();
        let button = |id: &'static str, icon: IconName, tip: &'static str, enabled: bool| {
            IconButton::new(id, icon).icon_size(IconSize::Small).disabled(!enabled).tooltip(Tooltip::text(tip))
        };
        let toolbar = v_flex()
            .w_8()
            .items_center()
            .py_1()
            .gap_1()
            .border_r_1()
            .border_color(cx.theme().colors().border)
            .child(button("dep-new", IconName::Plus, "New Deployment…", true).on_click(cx.listener(|this, _, window, cx| this.new_deployment(window, cx))))
            .child(button("dep-run", IconName::PlayFilled, "Run", has_selection).on_click(cx.listener(|this, _, window, cx| this.run(false, window, cx))))
            .child(button("dep-validate", IconName::Check, "Validate", has_selection).on_click(cx.listener(|this, _, window, cx| this.run(true, window, cx))))
            .child(button("dep-edit", IconName::Pencil, "Edit", has_selection).on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))))
            .child(button("dep-duplicate", IconName::Copy, "Duplicate", has_selection).on_click(cx.listener(|this, _, _, cx| this.duplicate(cx))))
            .child(button("dep-delete", IconName::Trash, "Delete", has_selection).on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))))
            .child(button("dep-refresh", IconName::ArrowCircle, "Refresh", true).on_click(cx.listener(|this, _, _, cx| this.reload(cx))));
        let empty_state = v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .child(Label::new("No saved deployments").color(Color::Muted))
            .child(
                Button::new("dep-new-empty", "New Deployment…")
                    .style(ButtonStyle::Filled)
                    .on_click(cx.listener(|this, _, window, cx| this.new_deployment(window, cx))),
            );
        let definitions = v_flex()
            .size_full()
            .child(self.header(
                vec![
                    Self::head("Name", None),
                    Self::head("Org", Some(ORG_WIDTH)),
                    Self::head("Components", Some(COUNT_WIDTH)),
                    Self::head("Tests", Some(TESTS_WIDTH)),
                    Self::head("Last run", Some(LAST_RUN_WIDTH)),
                ],
                cx,
            ))
            .child(if self.definitions.is_empty() {
                v_flex().flex_1().child(empty_state.flex_1()).child(self.on_save_row(cx)).into_any_element()
            } else {
                uniform_list(
                    "sf-deployments",
                    self.definitions.len() + 1,
                    cx.processor(|this, range: Range<usize>, _, cx| {
                        range
                            .map(|index| {
                                if index < this.definitions.len() {
                                    this.definition_row(index, cx)
                                } else {
                                    this.on_save_row(cx)
                                }
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.definitions_scroll)
                .flex_1()
                .into_any_element()
            });
        let runs = v_flex()
            .size_full()
            .child(self.header(
                vec![
                    Self::head("Started", Some(STARTED_WIDTH)),
                    Self::head("Org", Some(ORG_WIDTH)),
                    Self::head("Status", Some(STATUS_WIDTH)),
                    Self::head("Check Only", Some(CHECK_WIDTH)),
                    Self::head("Duration", Some(DURATION_WIDTH)),
                    Self::head("Components", Some(COUNT_WIDTH)),
                    Self::head("Tests", Some(TEST_COUNT_WIDTH)),
                    Self::head("Deploy Id", None),
                    div().w(px(QUICK_WIDTH)).flex_none().into_any_element(),
                ],
                cx,
            ))
            .child(
                uniform_list(
                    "sf-deployment-runs",
                    self.runs.len(),
                    cx.processor(|this, range: Range<usize>, _, cx| range.map(|index| this.run_row(index, cx)).collect::<Vec<_>>()),
                )
                .track_scroll(&self.runs_scroll)
                .flex_1(),
            );
        let body = match &self.error {
            Some(error) => v_flex().flex_1().p_2().child(Label::new(error.clone()).color(Color::Error)).into_any_element(),
            None => splitter(
                "deployments-split",
                self.split,
                false,
                definitions,
                runs,
                |this: &mut Self, ratio| this.split = ratio,
                cx,
            )
            .into_any_element(),
        };
        h_flex()
            .size_full()
            .items_stretch()
            .key_context("Deployments")
            .track_focus(&self.focus_handle)
            .bg(cx.theme().colors().panel_background)
            .child(toolbar)
            .child(v_flex().flex_1().min_w_0().child(body))
    }
}

impl Panel for DeploymentsPanel {
    fn persistent_name() -> &'static str {
        "DeploymentsPanel"
    }

    fn panel_key() -> &'static str {
        "DeploymentsPanel"
    }

    fn position(&self, _: &Window, _: &App) -> DockPosition {
        DockPosition::Bottom
    }

    fn position_is_valid(&self, position: DockPosition) -> bool {
        position == DockPosition::Bottom
    }

    fn set_position(&mut self, _: DockPosition, _: &mut Window, _: &mut Context<Self>) {}

    fn default_size(&self, _: &Window, _: &App) -> Pixels {
        px(320.)
    }

    fn icon(&self, _: &Window, _: &App) -> Option<IconName> {
        Some(IconName::Server)
    }

    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        Some("Deployments")
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleDeployments)
    }

    fn activation_priority(&self) -> u32 {
        23
    }

    fn activation_focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
