use crate::org_selector::{OrgSelector, OrgSelectorEvent};
use crate::logging;
use crate::panel_kit::{short_error, splitter, working_directory};
use crate::query_result::QueryResult;
use crate::results_table::{ResultsEvent, ResultsTable};
use crate::org::{OrgBroadcast, org_broadcast};
use crate::log_view::{LogEvent, LogView};
use crate::sf::run_sf;
use crate::levels::{Layout, LevelsChanged, LevelsRow, preset_levels};
use crate::ToggleLogAnalyzer;
use anyhow::Result;
use gpui::{
    Action, App, AsyncWindowContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, Pixels, Render, Task, WeakEntity, Window, px,
};
use project::Project;
use serde_json::Value;
use std::time::Duration;
use ui::{Checkbox, ToggleState, Tooltip, prelude::*};
use util::ResultExt;
use workspace::{
    Workspace,
    dock::{DockPosition, Panel, PanelEvent},
};

const LIST_QUERY: &str = "SELECT Id, LogUser.Name, Application, Operation, StartTime, \
LastModifiedDate, DurationMilliseconds, Status, LogLength FROM ApexLog \
ORDER BY StartTime DESC LIMIT 200";

const COLUMNS: [&str; 8] = [
    "User",
    "Application",
    "Operation",
    "Start Time",
    "Last Modified",
    "Duration",
    "Status",
    "Size (bytes)",
];

#[derive(Debug, Clone, PartialEq)]
pub struct ApexLogRow {
    pub id: String,
    pub cells: [String; 8],
}

fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

pub fn parse_log_list(result: &Value) -> Vec<ApexLogRow> {
    result["records"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|record| ApexLogRow {
            id: text(&record["Id"]),
            cells: [
                text(&record["LogUser"]["Name"]),
                text(&record["Application"]),
                text(&record["Operation"]),
                text(&record["StartTime"]),
                text(&record["LastModifiedDate"]),
                format!("{} ms", text(&record["DurationMilliseconds"])),
                text(&record["Status"]),
                text(&record["LogLength"]),
            ],
        })
        .collect()
}

/// `sf apex get log -i` returns an array of `{log}` objects; a bare object is accepted too.
pub fn parse_log_body(result: &Value) -> Option<String> {
    let entry = result.get(0).unwrap_or(result);
    entry["log"].as_str().map(str::to_string)
}

pub struct LogAnalyzerPanel {
    project: Entity<Project>,
    org: Entity<OrgSelector>,
    _org_subscription: gpui::Subscription,
    table: Entity<ResultsTable>,
    _table_subscription: gpui::Subscription,
    log: Entity<LogView>,
    _log_subscription: gpui::Subscription,
    _logs_subscription: gpui::Subscription,
    workspace: WeakEntity<Workspace>,
    levels: Entity<LevelsRow>,
    _levels_subscription: gpui::Subscription,
    trace_on: bool,
    trace_status: Option<(String, bool)>,
    trace: Option<Task<()>>,
    rows: Vec<ApexLogRow>,
    split: f32,
    list: Option<Task<()>>,
    load: Option<Task<()>>,
    focus_handle: FocusHandle,
}

impl LogAnalyzerPanel {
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
        let org = cx.new(|cx| OrgSelector::new("log-analyzer-org", project.clone(), window, cx));
        let org_subscription = cx.subscribe_in(&org, window, |this, _, event, window, cx| {
            match event {
                OrgSelectorEvent::LoadFailed(message) => {
                    this.log.update(cx, |log, cx| log.set_error(message, window, cx))
                }
                OrgSelectorEvent::Changed => {
                    this.refresh(false, window, cx);
                    this.restart_trace(window, cx);
                }
            }
        });
        let broadcaster = org_broadcast(cx);
        let logs_subscription = cx.subscribe_in(&broadcaster, window, |this, _, event, window, cx| {
            let OrgBroadcast::LogsChanged(username) = event else {
                return;
            };
            if this.org.read(cx).selected().is_some_and(|org| &org.username == username) {
                this.refresh(true, window, cx);
            }
        });
        let table = cx.new(|cx| {
            let mut table = ResultsTable::new(false, cx);
            table.set_result(
                QueryResult {
                    columns: COLUMNS.iter().map(|name| name.to_string()).collect(),
                    rows: Vec::new(),
                    nodes: Vec::new(),
                },
                cx,
            );
            table
        });
        let table_subscription = cx.subscribe_in(&table, window, |this, _, event, window, cx| {
            let ResultsEvent::RowSelected(row) = event else {
                return;
            };
            this.open_log(*row, window, cx);
        });
        let log = cx.new(|cx| LogView::new(window, cx));
        let log_subscription = cx.subscribe(&log, |this, _, event, cx| {
            let LogEvent::OpenId(id) = event;
            crate::open_org::open_record(&this.org, &this.project, this.workspace.clone(), id, cx);
        });
        let levels = cx.new(|cx| LevelsRow::new(0, Layout::Wrapped, preset_levels("Default"), window, cx));
        let levels_subscription = cx.subscribe_in(&levels, window, |this, _, _: &LevelsChanged, window, cx| {
            this.restart_trace(window, cx)
        });
        Self {
            project,
            org,
            workspace: workspace.weak_handle(),
            levels,
            _levels_subscription: levels_subscription,
            trace_on: false,
            trace_status: None,
            trace: None,
            _org_subscription: org_subscription,
            table,
            _table_subscription: table_subscription,
            log,
            _log_subscription: log_subscription,
            _logs_subscription: logs_subscription,
            rows: Vec::new(),
            split: 0.5,
            list: None,
            load: None,
            focus_handle: cx.focus_handle(),
        }
    }

    fn refresh(&mut self, quiet: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(org) = self.org.read(cx).selected().cloned() else {
            return;
        };
        let cwd = working_directory(&self.project, cx);
        if !quiet {
            self.log.update(cx, |log, cx| log.set_message("Loading logs…", window, cx));
        }
        self.list = Some(cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    run_sf(
                        &[
                            "data",
                            "query",
                            "--use-tooling-api",
                            "--query",
                            LIST_QUERY,
                            "--target-org",
                            &org.username,
                        ],
                        &cwd,
                    )
                    .await
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.list = None;
                match result {
                    Ok(value) => {
                        this.rows = parse_log_list(&value);
                        let count = this.rows.len();
                        let result = QueryResult {
                            columns: COLUMNS.iter().map(|name| name.to_string()).collect(),
                            rows: this.rows.iter().map(|row| row.cells.to_vec()).collect(),
                            nodes: Vec::new(),
                        };
                        this.table.update(cx, |table, cx| table.set_result(result, cx));
                        if !quiet {
                            this.log.update(cx, |log, cx| {
                                log.set_message(&format!("{count} logs"), window, cx)
                            });
                        }
                    }
                    Err(error) => this
                        .log
                        .update(cx, |log, cx| log.set_error(&error.to_string(), window, cx)),
                }
            })
            .log_err();
        }));
        cx.notify();
    }

    fn restart_trace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.trace = None;
        self.trace_status = None;
        let (true, Some(org)) = (self.trace_on, self.org.read(cx).selected().cloned()) else {
            cx.notify();
            return;
        };
        let levels = self.levels.read(cx).levels();
        let cwd = working_directory(&self.project, cx);
        let alias = org.alias.clone().unwrap_or_else(|| org.username.clone());
        self.trace = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let (username, alias, cwd) = (org.username.clone(), alias.clone(), cwd.clone());
                let result = cx
                    .background_spawn(async move { logging::ensure_trace(&username, &alias, levels, &cwd).await })
                    .await;
                let wait = if result.is_ok() { 50 * 60 } else { 5 * 60 };
                let updated = this.update(cx, |this, cx| {
                    this.trace_status = Some(match result {
                        Ok(until) => (
                            format!("Tracing until {}", until.with_timezone(&chrono::Local).format("%H:%M")),
                            false,
                        ),
                        Err(error) => (short_error(&error.to_string()), true),
                    });
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(wait)).await;
            }
        }));
        cx.notify();
    }

    fn open_logging_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let org = self.org.read(cx).selected().cloned();
        self.workspace
            .update(cx, |workspace, cx| crate::logging_modal::open(workspace, org, window, cx))
            .log_err();
    }

    fn open_log(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(org), Some(entry)) = (self.org.read(cx).selected().cloned(), self.rows.get(row).cloned())
        else {
            return;
        };
        let cwd = working_directory(&self.project, cx);
        let headline = format!("{} — {}", entry.cells[2], entry.cells[3]);
        self.log.update(cx, |log, cx| log.set_message("Loading log…", window, cx));
        self.load = Some(cx.spawn_in(window, async move |this, cx| {
            let id = entry.id.clone();
            let result = cx
                .background_spawn(async move {
                    run_sf(
                        &["apex", "get", "log", "--log-id", &id, "--target-org", &org.username],
                        &cwd,
                    )
                    .await
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.load = None;
                this.log.update(cx, |log, cx| match result {
                    Ok(value) => match parse_log_body(&value) {
                        Some(body) => log.set_log(&headline, &body, window, cx),
                        None => log.set_message("The log has no body", window, cx),
                    },
                    Err(error) => log.set_error(&error.to_string(), window, cx),
                });
            })
            .log_err();
        }));
    }
}

impl EventEmitter<PanelEvent> for LogAnalyzerPanel {}

impl Focusable for LogAnalyzerPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for LogAnalyzerPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let can_refresh = self.org.read(cx).selected().is_some() && self.list.is_none();
        let toolbar = v_flex()
            .w_8()
            .items_center()
            .py_1()
            .gap_1()
            .border_r_1()
            .border_color(cx.theme().colors().border)
            .child(
                IconButton::new("log-refresh", IconName::ArrowCircle)
                    .icon_size(IconSize::Small)
                    .disabled(!can_refresh)
                    .tooltip(Tooltip::text("Refresh"))
                    .on_click(cx.listener(|this, _, window, cx| this.refresh(false, window, cx))),
            )
            .child(
                IconButton::new("log-configure", IconName::Settings)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Configure Logging"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_logging_settings(window, cx))),
            );
        let trace_row = h_flex()
            .gap_3()
            .px_2()
            .pb_1()
            .child(
                Checkbox::new(
                    "log-trace-me",
                    if self.trace_on { ToggleState::Selected } else { ToggleState::Unselected },
                )
                .label("Trace me")
                .on_click(cx.listener(|this, state: &ToggleState, window, cx| {
                    this.trace_on = state.selected();
                    this.restart_trace(window, cx);
                })),
            )
            .children(self.trace_status.clone().map(|(text, failed)| {
                Label::new(text)
                    .size(LabelSize::Small)
                    .color(if failed { Color::Error } else { Color::Muted })
            }));
        h_flex()
            .size_full()
            .items_stretch()
            .key_context("LogAnalyzer")
            .track_focus(&self.focus_handle)
            .bg(cx.theme().colors().panel_background)
            .child(toolbar)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(self.org.clone())
                    .child(self.levels.clone())
                    .child(trace_row)
                    .child(splitter(
                        "log-analyzer-split",
                        self.split,
                        false,
                        self.table.clone(),
                        self.log.clone(),
                        |this: &mut Self, ratio| this.split = ratio,
                        cx,
                    )),
            )
    }
}

impl Panel for LogAnalyzerPanel {
    fn persistent_name() -> &'static str {
        "LogAnalyzerPanel"
    }

    fn panel_key() -> &'static str {
        "LogAnalyzerPanel"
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
        Some(IconName::Table)
    }

    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        Some("Log Analyzer")
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleLogAnalyzer)
    }

    fn activation_priority(&self) -> u32 {
        22
    }

    fn activation_focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sf::parse_envelope;

    fn fixture(name: &str) -> Value {
        let bytes = std::fs::read(format!(
            "{}/tests/fixtures/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        parse_envelope(&bytes, "").unwrap()
    }

    #[test]
    fn list_rows_follow_the_column_order() {
        let rows = parse_log_list(&fixture("apex_log_list"));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "07LWU00000AAAAA2A1");
        assert_eq!(rows[0].cells[0], "Andrii Pytel");
        assert_eq!(rows[0].cells[5], "1234 ms");
        assert_eq!(rows[0].cells[7], "5678");
        assert_eq!(rows[1].cells[0], "");
        assert_eq!(rows[1].cells[6], "Assertion Failed");
    }

    #[test]
    fn log_body_from_array_or_object() {
        let body = parse_log_body(&fixture("apex_log_get")).unwrap();
        assert!(body.contains("EXECUTION_STARTED"));
        assert_eq!(parse_log_body(&serde_json::json!({"log": "x"})).as_deref(), Some("x"));
        assert_eq!(parse_log_body(&serde_json::json!([])), None);
    }
}
