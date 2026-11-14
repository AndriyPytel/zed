use super::{
    Outcome, ParsedRun, Profile, StackFrame, TestResult, abort_queue_items, abort_running_classes, assign_logs, failed_selection, fetch_logs,
    build_profile, find_apex_file, resolve_org, selection_label, stack_frame, TraceFlag, start_trace, stop_trace, test_run_id_from_message,
    debug::{self, debug_target},
    run_config,
    watch::Watcher,
    store::{self, HISTORY_LIMIT, SavedRun},
};
use crate::ToggleTests;
use crate::coverage;
use crate::log_analyzer::parse_log_body;
use crate::log_view::LogView;
use crate::org::load_orgs;
use crate::panel_kit::{splitter, working_directory};
use crate::sf::{parse_test_envelope, run_sf, sf_path};
use crate::transfer::{DeployOptions, Job, run_job};
use chrono::{DateTime, Duration, Utc};
use collections::{HashMap, HashSet};
use editor::{Editor, SelectionEffects};
use gpui::{
    Action, AnyElement, App, AppContext, AsyncWindowContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, Pixels, Render, Task, UniformListScrollHandle, WeakEntity, Window, px, uniform_list,
};
use language::Point;
use project::Project;
use std::ops::Range;
use std::path::PathBuf;
use task::SharedTaskContext;
use ui::{Tooltip, prelude::*};
use util::ResultExt;
use util::command::{Stdio, new_command};
use workspace::{
    OpenOptions, Toast, Workspace,
    dock::{DockPosition, Panel, PanelEvent},
    notifications::NotificationId,
};

struct TestsToast;

const PROFILE_ROWS: usize = 5;

#[derive(Clone, Debug, PartialEq)]
enum RunState {
    Running,
    Finished,
    Stopped,
    Failed(String),
    DeployFailed(String),
}

struct Run {
    config: SavedRun,
    profile: bool,
    debug: bool,
    profile_summary: Option<Profile>,
    state: RunState,
    org: Option<String>,
    username: Option<String>,
    cwd: PathBuf,
    pid: Option<u32>,
    stop_requested: bool,
    test_run_id: Option<String>,
    results: Vec<TestResult>,
    logs: HashMap<String, String>,
    trace_error: Option<String>,
    task: Option<Task<()>>,
}

fn run_pane_text(state: &RunState, summary: &str, trace_error: Option<&str>) -> (String, bool) {
    let (text, is_error) = match state {
        RunState::Failed(message) | RunState::DeployFailed(message) => (message.as_str(), true),
        _ => (summary, false),
    };
    match trace_error {
        Some(error) => (format!("{text}\n\nTrace flag setup failed: {error}"), true),
        None => (text.to_string(), is_error),
    }
}

fn history_labels(entry: &SavedRun) -> (String, String) {
    let org = entry.org.clone().unwrap_or_default();
    if entry.is_ad_hoc() {
        (selection_label(&entry.tests), org)
    } else {
        let org = if org.is_empty() { org } else { format!("  {org}") };
        (entry.name.clone(), format!("{}{org}", selection_label(&entry.tests)))
    }
}

impl Run {
    fn title(&self) -> String {
        let label = if self.config.is_ad_hoc() { selection_label(&self.config.tests) } else { self.config.name.clone() };
        if self.debug {
            format!("{label} (debug)")
        } else if self.profile {
            format!("{label} (profile)")
        } else if self.config.coverage {
            format!("{label} (coverage)")
        } else {
            label
        }
    }

    fn summary(&self) -> String {
        match &self.state {
            RunState::Running => "Running…".to_string(),
            RunState::Stopped => "Stopped".to_string(),
            RunState::Failed(_) => "Failed to run".to_string(),
            RunState::DeployFailed(_) => "Deploy failed".to_string(),
            RunState::Finished => {
                let passed = self.results.iter().filter(|result| result.outcome.passed()).count();
                format!("{passed}/{} passed", self.results.len())
            }
        }
    }

    fn classes(&self) -> Vec<String> {
        let mut classes: Vec<String> = Vec::new();
        for result in &self.results {
            if !classes.contains(&result.class) {
                classes.push(result.class.clone());
            }
        }
        classes
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Selected {
    Run(usize),
    Class(usize, String),
    Method(usize, usize),
}

impl Selected {
    fn run(&self) -> usize {
        match self {
            Self::Run(run) | Self::Class(run, _) | Self::Method(run, _) => *run,
        }
    }
}

#[derive(Clone)]
enum Row {
    Run(usize),
    Class(usize, String),
    Method(usize, usize),
}

pub struct TestsPanel {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    runs: Vec<Run>,
    saved: Vec<SavedRun>,
    history: Vec<SavedRun>,
    last: Option<SavedRun>,
    watcher: Option<Watcher>,
    selected: Option<Selected>,
    collapsed: HashSet<(usize, Option<String>)>,
    log: Entity<LogView>,
    log_task: Option<Task<()>>,
    split: f32,
    scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
}

fn outcome_style(outcome: Outcome) -> (IconName, Color) {
    match outcome {
        Outcome::Pass => (IconName::Check, Color::Success),
        Outcome::Skip => (IconName::Circle, Color::Muted),
        Outcome::Fail | Outcome::CompileFail => (IconName::XCircle, Color::Error),
    }
}

impl TestsPanel {
    pub async fn load(workspace: WeakEntity<Workspace>, mut cx: AsyncWindowContext) -> anyhow::Result<Entity<Self>> {
        workspace.update_in(&mut cx, |workspace, window, cx| cx.new(|cx| Self::new(workspace, window, cx)))
    }

    fn new(workspace: &Workspace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let root = working_directory(workspace.project(), cx);
        let history = store::load_history(&root);
        Self {
            workspace: workspace.weak_handle(),
            project: workspace.project().clone(),
            runs: Vec::new(),
            saved: store::load_saved(&root).log_err().unwrap_or_default(),
            last: history.last().cloned(),
            history,
            watcher: None,
            selected: None,
            collapsed: HashSet::default(),
            log: cx.new(|cx| LogView::new(window, cx)),
            log_task: None,
            split: 0.5,
            scroll: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
        }
    }

    fn toast(&self, message: String, cx: &mut App) {
        self.workspace
            .update(cx, |workspace, cx| {
                workspace.show_toast(Toast::new(NotificationId::unique::<TestsToast>(), message), cx)
            })
            .log_err();
    }

    pub fn reload_saved(&mut self, cx: &mut Context<Self>) {
        let root = working_directory(&self.project, cx);
        self.saved = store::load_saved(&root).log_err().unwrap_or_default();
        cx.notify();
    }

    pub fn start(&mut self, tests: Vec<String>, coverage: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.start_run(SavedRun::ad_hoc(tests, coverage), window, cx);
    }

    pub fn start_profile(&mut self, tests: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.launch(SavedRun::ad_hoc(tests, false), true, false, window, cx);
    }

    pub fn start_debug(&mut self, tests: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.launch(SavedRun::ad_hoc(tests, false), false, true, window, cx);
    }

    pub fn start_run(&mut self, config: SavedRun, window: &mut Window, cx: &mut Context<Self>) {
        self.launch(config, false, false, window, cx);
    }

    fn launch(&mut self, config: SavedRun, profile: bool, debug: bool, window: &mut Window, cx: &mut Context<Self>) {
        if config.is_ad_hoc() && config.tests.is_empty() {
            self.toast("No Apex test classes in the selection".to_string(), cx);
            return;
        }
        let index = self.runs.len();
        let cwd = working_directory(&self.project, cx);
        self.runs.push(Run {
            config: config.clone(),
            profile,
            debug,
            profile_summary: None,
            state: RunState::Running,
            org: None,
            username: None,
            cwd: cwd.clone(),
            pid: None,
            stop_requested: false,
            test_run_id: None,
            results: Vec::new(),
            logs: HashMap::default(),
            trace_error: None,
            task: None,
        });
        self.select(Selected::Run(index), window, cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let outcome = Self::execute(&this, index, &config, profile, &cwd, cx).await;
            this.update_in(cx, |this, window, cx| {
                if config.coverage
                    && let Ok(parsed) = &outcome
                    && let Err(error) = coverage::record_run(&cwd, parsed.coverage.clone(), cx)
                {
                    this.toast(error.to_string(), cx);
                }
                let run = &mut this.runs[index];
                run.pid = None;
                run.state = match outcome {
                    Ok(parsed) => {
                        run.test_run_id = parsed.test_run_id;
                        run.results = parsed.results;
                        if profile {
                            let logs: Vec<(String, String)> = run.logs.iter().map(|(id, body)| (id.clone(), body.clone())).collect();
                            run.profile_summary = Some(build_profile(&run.results, &logs));
                        }
                        RunState::Finished
                    }
                    Err(_) if run.stop_requested => RunState::Stopped,
                    Err(message) => {
                        run.test_run_id = test_run_id_from_message(&message);
                        RunState::Failed(message)
                    }
                };
                if this.selected.as_ref().is_some_and(|selected| selected.run() == index) {
                    let selected = this.selected.clone();
                    if let Some(selected) = selected {
                        this.select(selected, window, cx);
                    }
                }
                if debug && this.runs[index].state == RunState::Finished {
                    this.open_debug_session(index, window, cx);
                }
                this.deploy_next(window, cx);
                cx.notify();
            })
            .log_err();
        });
        self.runs[index].task = Some(task);
    }

    fn open_debug_session(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let run = &self.runs[index];
        let target = match debug_target(&run.results, &run.logs) {
            Ok(target) => target,
            Err(message) => {
                self.toast(message, cx);
                return;
            }
        };
        let log_file = std::env::temp_dir().join(format!("zed-apex-debug-{}-{index}.log", std::process::id()));
        if let Err(error) = std::fs::write(&log_file, &target.log) {
            self.toast(format!("Could not save the log for the debugger: {error}"), cx);
            return;
        }
        let scenario = debug::scenario(&target.test, &log_file, debug::sources(&run.cwd, &target.log));
        self.workspace
            .update(cx, |workspace, cx| workspace.start_debug_session(scenario, SharedTaskContext::default(), None, None, window, cx))
            .log_err();
    }

    async fn execute(
        this: &WeakEntity<Self>,
        index: usize,
        config: &SavedRun,
        profile: bool,
        cwd: &PathBuf,
        cx: &mut AsyncWindowContext,
    ) -> Result<ParsedRun, String> {
        let orgs = {
            let cwd = cwd.clone();
            cx.background_spawn(async move { load_orgs(&cwd).await }).await.map_err(|error| error.to_string())?
        };
        let org = resolve_org(&orgs, config.org.as_deref())?;
        this.update(cx, |this, cx| {
            let label = org.alias.clone().unwrap_or_else(|| org.username.clone());
            let run = &mut this.runs[index];
            run.org = Some(label.clone());
            run.username = Some(org.username.clone());
            this.record_history(SavedRun { org: Some(label), ..config.clone() }, cx);
            cx.notify();
        })
        .log_err();
        let since: DateTime<Utc> = Utc::now() - Duration::minutes(1);
        let flag = {
            let (cwd, username) = (cwd.clone(), org.username.clone());
            cx.background_spawn(async move { start_trace(profile, &username, &cwd).await }).await
        };
        let flag = match flag {
            Ok(flag) => Some(flag),
            Err(error) => {
                this.update(cx, |this, _| this.runs[index].trace_error = Some(error.to_string())).log_err();
                None
            }
        };
        let result = Self::run_cli(this, index, config, &org.username, cwd, cx).await;
        let mut parsed = match result {
            Ok(parsed) => parsed,
            Err(error) => {
                Self::end_trace(this, flag, &org.username, cwd, cx).await;
                return Err(error);
            }
        };
        let logs = {
            let (cwd, username) = (cwd.clone(), org.username.clone());
            cx.background_spawn(async move { fetch_logs(since, &username, &cwd).await }).await.log_err().unwrap_or_default()
        };
        Self::end_trace(this, flag, &org.username, cwd, cx).await;
        assign_logs(&mut parsed.results, &logs);
        this.update(cx, |this, _| this.runs[index].logs = logs.into_iter().collect()).log_err();
        Ok(parsed)
    }

    async fn end_trace(this: &WeakEntity<Self>, flag: Option<TraceFlag>, username: &str, cwd: &PathBuf, cx: &mut AsyncWindowContext) {
        if let Some(flag) = flag {
            let (cwd, username) = (cwd.clone(), username.to_string());
            if let Err(error) = cx.background_spawn(async move { stop_trace(&flag, &username, &cwd).await }).await {
                this.update(cx, |this, cx| this.toast(error.to_string(), cx)).log_err();
            }
        }
    }

    async fn run_cli(
        this: &WeakEntity<Self>,
        index: usize,
        config: &SavedRun,
        username: &str,
        cwd: &PathBuf,
        cx: &mut AsyncWindowContext,
    ) -> Result<ParsedRun, String> {
        let child = new_command("sf")
            .args(config.args(username))
            .arg("--json")
            .env("PATH", sf_path())
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("failed to start sf: {error}"))?;
        let pid = child.id();
        this.update(cx, |this, cx| {
            this.runs[index].pid = Some(pid);
            cx.notify();
        })
        .log_err();
        let output = cx
            .background_spawn(async move { child.output().await })
            .await
            .map_err(|error| error.to_string())?;
        let result = parse_test_envelope(&output.stdout, &String::from_utf8_lossy(&output.stderr)).map_err(|error| error.to_string())?;
        Ok(super::parse_run(&result))
    }

    pub fn watch(&mut self, run: SavedRun, cx: &mut Context<Self>) {
        if run.tests.is_empty() {
            self.toast("Watch needs specific tests: All tests runs cannot be watched".to_string(), cx);
            return;
        }
        self.toast(format!("Watching {}: saving an Apex file deploys it and reruns the tests", selection_label(&run.tests)), cx);
        self.watcher = Some(Watcher::new(run));
        cx.notify();
    }

    pub fn stop_watch(&mut self, cx: &mut Context<Self>) {
        self.watcher = None;
        cx.notify();
    }

    pub fn file_saved(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let root = working_directory(&self.project, cx);
        let run_active = self.run_active();
        let keys = self.watcher.as_mut().and_then(|watcher| watcher.save(&root, &path, run_active));
        if let Some(keys) = keys {
            self.deploy(keys, window, cx);
        }
    }

    fn run_active(&self) -> bool {
        self.runs.iter().any(|run| run.state == RunState::Running)
    }

    fn deploy_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let run_active = self.run_active();
        if let Some(keys) = self.watcher.as_mut().and_then(|watcher| watcher.next(run_active)) {
            self.deploy(keys, window, cx);
        }
    }

    fn deploy(&mut self, keys: Vec<crate::scope::Key>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = self.watcher.as_ref().map(|watcher| watcher.run.clone()) else {
            return;
        };
        let cwd = working_directory(&self.project, cx);
        cx.spawn_in(window, async move |this, cx| {
            let deployed = {
                let (cwd, org, config) = (cwd.clone(), config.org.clone(), config.clone());
                cx.background_spawn(async move {
                    let orgs = load_orgs(&cwd).await.map_err(|error| error.to_string())?;
                    let username = resolve_org(&orgs, org.as_deref())?.username;
                    let output = run_job(Job::Deploy { keys, options: DeployOptions::default(), username }, cwd).await;
                    match output.summary {
                        Some(summary) if summary.success => Ok(config),
                        _ => Err(output.text),
                    }
                })
                .await
            };
            this.update_in(cx, |this, window, cx| {
                let Some(watcher) = this.watcher.as_mut() else {
                    return;
                };
                let rerun = watcher.deployed(deployed.is_ok());
                match deployed {
                    Ok(config) if rerun => this.start_run(config, window, cx),
                    Ok(_) => {}
                    Err(message) => {
                        let index = this.runs.len();
                        this.runs.push(Run {
                            config,
                            profile: false,
                            debug: false,
                            profile_summary: None,
                            state: RunState::DeployFailed(message),
                            org: None,
                            username: None,
                            cwd,
                            pid: None,
                            stop_requested: false,
                            test_run_id: None,
                            results: Vec::new(),
                            logs: HashMap::default(),
                            trace_error: None,
                            task: None,
                        });
                        this.select(Selected::Run(index), window, cx);
                        this.deploy_next(window, cx);
                    }
                }
            })
            .log_err();
        })
        .detach();
    }

    pub fn rerun(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.current_run().filter(|run| run.state != RunState::Running) else {
            return;
        };
        let (config, profile, debug) = (run.config.clone(), run.profile, run.debug);
        self.launch(config, profile, debug, window, cx);
    }

    pub fn rerun_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.last.clone() {
            Some(config) => self.start_run(config, window, cx),
            None => self.toast("No previous test run".to_string(), cx),
        }
    }

    fn record_history(&mut self, entry: SavedRun, cx: &mut Context<Self>) {
        let root = working_directory(&self.project, cx);
        if let Some(history) = store::append_history(&root, entry.clone(), HISTORY_LIMIT).log_err() {
            self.history = history;
        }
        self.last = Some(entry);
    }

    fn open_editor(&self, run: SavedRun, replacing: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |workspace, cx| run_config::open(workspace, run, replacing, window, cx))
            .log_err();
    }

    fn delete_saved(&mut self, name: &str, cx: &mut Context<Self>) {
        let root = working_directory(&self.project, cx);
        self.saved.retain(|run| run.name != name);
        if let Err(error) = store::save_saved(&root, &self.saved) {
            self.toast(format!("Cannot delete the saved run: {error}"), cx);
        }
        cx.notify();
    }

    pub fn rerun_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.current_run().filter(|run| run.state != RunState::Running) else {
            return;
        };
        let config = SavedRun {
            org: run.config.org.clone(),
            ..SavedRun::ad_hoc(failed_selection(&run.results), run.config.coverage)
        };
        let (profile, debug) = (run.profile, run.debug);
        self.launch(config, profile, debug, window, cx);
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected.as_ref().map(Selected::run) else {
            return;
        };
        let run = &mut self.runs[index];
        match (&run.state, run.pid, run.test_run_id.clone(), run.username.clone()) {
            (RunState::Running, Some(pid), _, username) => {
                run.stop_requested = true;
                let tests = run.config.tests.clone();
                let cwd = run.cwd.clone();
                cx.background_spawn(async move {
                    new_command("kill").args(["-INT", &pid.to_string()]).status().await.log_err();
                    if let Some(username) = username {
                        abort_running_classes(&tests, &username, &cwd).await.log_err();
                    }
                })
                .detach();
            }
            (RunState::Failed(_), _, Some(test_run_id), Some(username)) => {
                let cwd = run.cwd.clone();
                run.task = Some(cx.spawn(async move |this, cx| {
                    let aborted = cx
                        .background_spawn(async move { abort_queue_items(&test_run_id, &username, &cwd).await })
                        .await;
                    this.update(cx, |this, cx| {
                        match aborted {
                            Ok(()) => this.runs[index].state = RunState::Stopped,
                            Err(error) => this.toast(format!("Stop failed: {error}"), cx),
                        }
                        cx.notify();
                    })
                    .log_err();
                }));
            }
            _ => {}
        }
        cx.notify();
    }

    fn current_run(&self) -> Option<&Run> {
        self.selected.as_ref().map(Selected::run).or(self.runs.len().checked_sub(1)).and_then(|index| self.runs.get(index))
    }

    fn can_stop(&self) -> bool {
        self.current_run().is_some_and(|run| match &run.state {
            RunState::Running => run.pid.is_some() && !run.stop_requested,
            RunState::Failed(_) => run.test_run_id.is_some(),
            _ => false,
        })
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (index, run) in self.runs.iter().enumerate().rev() {
            rows.push(Row::Run(index));
            if self.collapsed.contains(&(index, None)) {
                continue;
            }
            for class in run.classes() {
                rows.push(Row::Class(index, class.clone()));
                if self.collapsed.contains(&(index, Some(class.clone()))) {
                    continue;
                }
                rows.extend(
                    run.results
                        .iter()
                        .enumerate()
                        .filter(|(_, result)| result.class == class)
                        .map(|(result, _)| Row::Method(index, result)),
                );
            }
        }
        rows
    }

    fn select(&mut self, selected: Selected, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(selected.clone());
        self.log_task = None;
        let run = &self.runs[selected.run()];
        match &selected {
            Selected::Method(_, result) => {
                let result = run.results[*result].clone();
                self.open_log(selected.run(), result, window, cx);
            }
            _ => {
                let (text, is_error) = run_pane_text(&run.state, &run.summary(), run.trace_error.as_deref());
                self.log.update(cx, |log, cx| {
                    if is_error {
                        log.set_error(&text, window, cx);
                    } else {
                        log.set_message(&text, window, cx);
                    }
                });
            }
        }
        cx.notify();
    }

    fn open_log(&mut self, index: usize, result: TestResult, window: &mut Window, cx: &mut Context<Self>) {
        let headline = result.full_name();
        let Some(log_id) = result.log_id else {
            self.log.update(cx, |log, cx| log.set_message("No log for this test", window, cx));
            return;
        };
        if let Some(body) = self.runs[index].logs.get(&log_id) {
            self.log.update(cx, |log, cx| log.set_log(&headline, body, window, cx));
            return;
        }
        let (Some(username), cwd) = (self.runs[index].username.clone(), self.runs[index].cwd.clone()) else {
            return;
        };
        self.log.update(cx, |log, cx| log.set_message("Loading log…", window, cx));
        self.log_task = Some(cx.spawn_in(window, async move |this, cx| {
            let id = log_id.clone();
            let fetched = cx
                .background_spawn(async move {
                    run_sf(&["apex", "get", "log", "--log-id", &id, "--target-org", &username], &cwd).await
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.log.update(cx, |log, cx| match fetched.as_ref().map(parse_log_body) {
                    Ok(Some(body)) => {
                        log.set_log(&headline, &body, window, cx);
                        this.runs[index].logs.insert(log_id, body);
                    }
                    Ok(None) => log.set_message("The log has no body", window, cx),
                    Err(error) => log.set_error(&error.to_string(), window, cx),
                });
            })
            .log_err();
        }));
    }

    fn open_profile_entry(&mut self, index: usize, headline: String, log_id: String, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(body) = self.runs[index].logs.get(&log_id).cloned() else {
            self.log.update(cx, |log, cx| log.set_message("The log is not loaded", window, cx));
            return;
        };
        self.log.update(cx, |log, cx| {
            log.set_log(&headline, &body, window, cx);
            if let Some(line) = line {
                log.reveal_line(line, window, cx);
            }
        });
    }

    fn profile_details(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let index = self.selected.as_ref()?.run();
        let profile = self.runs[index].profile_summary.as_ref().filter(|_| !matches!(self.selected, Some(Selected::Method(..))))?;
        let entry = |id: (&'static str, usize), time: u64, text: String, log_id: Option<String>, line: Option<usize>, cx: &mut Context<Self>| {
            let headline = text.clone();
            Button::new(id, format!("{time} ms  {text}"))
                .label_size(LabelSize::Small)
                .style(ButtonStyle::Subtle)
                .tooltip(Tooltip::text("Open in the log"))
                .disabled(log_id.is_none())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(log_id) = log_id.clone() {
                        this.open_profile_entry(index, headline.clone(), log_id, line, window, cx);
                    }
                }))
        };
        let methods = profile.methods.iter().take(PROFILE_ROWS).enumerate().map(|(position, method)| {
            entry(("sf-profile-method", position), method.run_time_ms, method.name.clone(), method.log_id.clone(), method.line, cx)
        }).collect::<Vec<_>>();
        let queries = profile.queries.iter().take(PROFILE_ROWS).enumerate().map(|(position, query)| {
            let text = format!("{}  ({})", query.query, query.method);
            entry(("sf-profile-query", position), query.duration_ms, text, Some(query.log_id.clone()), Some(query.line), cx)
        }).collect::<Vec<_>>();
        Some(
            v_flex()
                .p_2()
                .gap_1()
                .border_b_1()
                .border_color(cx.theme().colors().border)
                .child(Label::new("Longest methods").size(LabelSize::Small).color(Color::Muted))
                .children(methods)
                .child(Label::new("Longest SOQL queries").size(LabelSize::Small).color(Color::Muted))
                .when(profile.queries.is_empty(), |this| this.child(Label::new("No SOQL queries in the logs").size(LabelSize::Small)))
                .children(queries)
                .into_any_element(),
        )
    }

    fn open_frame(&mut self, frame: StackFrame, window: &mut Window, cx: &mut Context<Self>) {
        let root = working_directory(&self.project, cx);
        let Some(path) = find_apex_file(&root, &frame.name) else {
            self.toast(format!("Cannot find {} in the project", frame.name), cx);
            return;
        };
        self.workspace
            .update(cx, |workspace, cx| {
                let task = workspace.open_abs_path(path, OpenOptions::default(), window, cx);
                cx.spawn_in(window, async move |_, cx| {
                    let item = task.await?;
                    cx.update(|window, cx| {
                        if let Some(target) = item.downcast::<Editor>() {
                            target.update(cx, |editor, cx| {
                                let point = Point::new(frame.line.saturating_sub(1), 0);
                                editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                                    selections.select_ranges([point..point]);
                                });
                            });
                        }
                    })
                })
                .detach_and_log_err(cx);
            })
            .log_err();
    }

    fn toggle(&mut self, key: (usize, Option<String>), cx: &mut Context<Self>) {
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        cx.notify();
    }

    fn row(&self, row: &Row, position: usize, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors();
        let frame = h_flex().id(("sf-test-row", position)).h(px(26.)).w_full().items_center().gap_1().hover(|style| style.bg(colors.element_hover));
        match row.clone() {
            Row::Run(index) => {
                let run = &self.runs[index];
                let (icon, color) = match &run.state {
                    RunState::Running => (IconName::ArrowCircle, Color::Accent),
                    RunState::Finished if run.results.iter().all(|result| result.outcome.passed()) => (IconName::Check, Color::Success),
                    RunState::Stopped => (IconName::Stop, Color::Muted),
                    _ => (IconName::XCircle, Color::Error),
                };
                let selected = self.selected == Some(Selected::Run(index));
                let org = run.org.clone().map(|org| format!("  {org}")).unwrap_or_default();
                frame
                    .when(selected, |row| row.bg(colors.element_selected))
                    .px_2()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle((index, None), cx);
                        this.select(Selected::Run(index), window, cx);
                    }))
                    .child(Icon::new(icon).size(IconSize::Small).color(color))
                    .child(Label::new(run.title()).single_line())
                    .child(Label::new(format!("{}{org}", run.summary())).color(Color::Muted).size(LabelSize::Small).single_line())
                    .into_any_element()
            }
            Row::Class(index, class) => {
                let results: Vec<&TestResult> = self.runs[index].results.iter().filter(|result| result.class == class).collect();
                let passed = results.iter().all(|result| result.outcome.passed());
                let (icon, color) = if passed { (IconName::Check, Color::Success) } else { (IconName::XCircle, Color::Error) };
                let selected = self.selected == Some(Selected::Class(index, class.clone()));
                let count = results.iter().filter(|result| result.outcome.passed()).count();
                let label = format!("{count}/{}", results.len());
                let key = class.clone();
                frame
                    .when(selected, |row| row.bg(colors.element_selected))
                    .pl(px(24.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle((index, Some(key.clone())), cx);
                        this.select(Selected::Class(index, key.clone()), window, cx);
                    }))
                    .child(Icon::new(icon).size(IconSize::Small).color(color))
                    .child(Label::new(class).single_line())
                    .child(Label::new(label).color(Color::Muted).size(LabelSize::Small))
                    .into_any_element()
            }
            Row::Method(index, result_index) => {
                let result = &self.runs[index].results[result_index];
                let (icon, color) = outcome_style(result.outcome);
                let selected = self.selected == Some(Selected::Method(index, result_index));
                frame
                    .when(selected, |row| row.bg(colors.element_selected))
                    .pl(px(48.))
                    .on_click(cx.listener(move |this, _, window, cx| this.select(Selected::Method(index, result_index), window, cx)))
                    .child(Icon::new(icon).size(IconSize::Small).color(color))
                    .child(Label::new(result.method.clone()).single_line())
                    .child(Label::new(format!("{} ms", result.run_time_ms)).color(Color::Muted).size(LabelSize::Small))
                    .into_any_element()
            }
        }
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors();
        let header = |label: &'static str| Label::new(label).size(LabelSize::XSmall).color(Color::Muted);
        let saved_rows = self.saved.iter().enumerate().map(|(position, run)| {
            let (start, edit, delete, watch) = (run.clone(), run.clone(), run.name.clone(), run.clone());
            h_flex()
                .id(("sf-saved-run", position))
                .h(px(26.))
                .w_full()
                .px_2()
                .gap_1()
                .items_center()
                .hover(|style| style.bg(colors.element_hover))
                .on_click(cx.listener(move |this, _, window, cx| this.start_run(start.clone(), window, cx)))
                .child(Label::new(run.name.clone()).single_line().flex_1())
                .child(
                    IconButton::new(("sf-saved-run-watch", position), IconName::Eye)
                        .icon_size(IconSize::XSmall)
                        .tooltip(Tooltip::text("Watch"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.watch(watch.clone(), cx)
                        })),
                )
                .child(
                    IconButton::new(("sf-saved-run-edit", position), IconName::Pencil)
                        .icon_size(IconSize::XSmall)
                        .tooltip(Tooltip::text("Modify Run Configuration…"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_editor(edit.clone(), Some(edit.name.clone()), window, cx)
                        })),
                )
                .child(
                    IconButton::new(("sf-saved-run-delete", position), IconName::Trash)
                        .icon_size(IconSize::XSmall)
                        .tooltip(Tooltip::text("Delete"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.delete_saved(&delete, cx)
                        })),
                )
        });
        let history_rows = self.history.iter().enumerate().rev().map(|(position, entry)| {
            let again = entry.clone();
            let (title, detail) = history_labels(entry);
            h_flex()
                .id(("sf-test-history", position))
                .h(px(26.))
                .w_full()
                .px_2()
                .gap_1()
                .items_center()
                .hover(|style| style.bg(colors.element_hover))
                .on_click(cx.listener(move |this, _, window, cx| this.start_run(again.clone(), window, cx)))
                .child(Label::new(title).single_line())
                .child(Label::new(detail).color(Color::Muted).size(LabelSize::Small).single_line())
        });
        v_flex()
            .id("sf-tests-sidebar")
            .w(px(220.))
            .flex_none()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(colors.border)
            .child(
                h_flex()
                    .px_2()
                    .justify_between()
                    .items_center()
                    .child(header("Saved runs"))
                    .child(
                        IconButton::new("sf-saved-run-new", IconName::Plus)
                            .icon_size(IconSize::XSmall)
                            .tooltip(Tooltip::text("New saved run"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_editor(SavedRun::ad_hoc(Vec::new(), false), None, window, cx)
                            })),
                    ),
            )
            .children(saved_rows)
            .child(div().px_2().child(header("History")))
            .children(history_rows)
            .into_any_element()
    }

    fn details(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(Selected::Method(index, result_index)) = self.selected.clone() else {
            return None;
        };
        let result = self.runs[index].results.get(result_index)?;
        if result.outcome.passed() {
            return None;
        }
        let frame = result.stack_trace.as_deref().and_then(stack_frame);
        let trace = result.stack_trace.clone();
        Some(
            v_flex()
                .p_2()
                .gap_1()
                .border_b_1()
                .border_color(cx.theme().colors().border)
                .child(Label::new(result.message.clone().unwrap_or_else(|| "Failed".to_string())).color(Color::Error))
                .when_some(trace.zip(frame), |this, (trace, frame)| {
                    this.child(
                        Button::new("sf-test-frame", trace)
                            .label_size(LabelSize::Small)
                            .style(ButtonStyle::Subtle)
                            .tooltip(Tooltip::text("Open in editor"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_frame(StackFrame { name: frame.name.clone(), line: frame.line }, window, cx)
                            })),
                    )
                })
                .into_any_element(),
        )
    }
}

impl EventEmitter<PanelEvent> for TestsPanel {}

impl Focusable for TestsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TestsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_run = self.current_run().is_some_and(|run| run.state != RunState::Running);
        let has_failures = self.current_run().is_some_and(|run| run.state != RunState::Running && !failed_selection(&run.results).is_empty());
        let can_stop = self.can_stop();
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
            .child(button("sf-tests-rerun", IconName::PlayFilled, "Rerun", has_run).on_click(cx.listener(|this, _, window, cx| this.rerun(window, cx))))
            .child(button("sf-tests-rerun-failed", IconName::RotateCw, "Rerun failed", has_failures).on_click(cx.listener(|this, _, window, cx| this.rerun_failed(window, cx))))
            .child(button("sf-tests-stop", IconName::Stop, "Stop", can_stop).on_click(cx.listener(|this, _, _, cx| this.stop(cx))))
            .child(button("sf-tests-stop-watch", IconName::Eye, "Stop Watch", self.watcher.is_some()).on_click(cx.listener(|this, _, _, cx| this.stop_watch(cx))))
            .child(button("sf-tests-clear-coverage", IconName::Eraser, "Clear Coverage", true).on_click(cx.listener(|_, _, window, cx| {
                window.dispatch_action(Box::new(crate::ClearCoverage), cx)
            })))
            .child(button("sf-tests-clear", IconName::Trash, "Clear", !self.runs.iter().any(|run| run.state == RunState::Running) && !self.runs.is_empty()).on_click(cx.listener(|this, _, _, cx| {
                this.runs.clear();
                this.selected = None;
                this.collapsed.clear();
                cx.notify();
            })));
        let rows = self.rows();
        let tree = if rows.is_empty() {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .child(Label::new("No test runs").color(Color::Muted))
                .into_any_element()
        } else {
            uniform_list(
                "sf-tests-tree",
                rows.len(),
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range.map(|position| this.row(&rows[position], position, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        let sidebar = self.sidebar(cx);
        let detail = v_flex().size_full().children(self.details(cx)).children(self.profile_details(cx)).child(div().flex_1().min_h_0().child(self.log.clone()));
        h_flex()
            .size_full()
            .items_stretch()
            .key_context("Tests")
            .track_focus(&self.focus_handle)
            .bg(cx.theme().colors().panel_background)
            .child(toolbar)
            .child(sidebar)
            .child(v_flex().flex_1().min_w_0().child(splitter(
                "tests-split",
                self.split,
                false,
                tree,
                detail,
                |this: &mut Self, ratio| this.split = ratio,
                cx,
            )))
    }
}

impl Panel for TestsPanel {
    fn persistent_name() -> &'static str {
        "TestsPanel"
    }

    fn panel_key() -> &'static str {
        "TestsPanel"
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
        Some(IconName::TodoComplete)
    }

    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        Some("Tests")
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleTests)
    }

    fn activation_priority(&self) -> u32 {
        24
    }

    fn activation_focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_trace_setup_is_added_to_the_failed_run_text() {
        let (text, is_error) =
            run_pane_text(&RunState::Failed("expired access/refresh token".into()), "Failed to run", Some("no access"));
        assert_eq!(text, "expired access/refresh token\n\nTrace flag setup failed: no access");
        assert!(is_error);
    }

    #[test]
    fn a_finished_run_shows_its_failed_trace_setup() {
        let (text, is_error) = run_pane_text(&RunState::Finished, "3/4 passed", Some("no access"));
        assert_eq!(text, "3/4 passed\n\nTrace flag setup failed: no access");
        assert!(is_error);
    }

    #[test]
    fn a_run_without_trace_failure_shows_only_its_summary() {
        assert_eq!(run_pane_text(&RunState::Finished, "3/4 passed", None), ("3/4 passed".to_string(), false));
    }

    fn entry(name: &str, org: Option<&str>, tests: &[&str]) -> SavedRun {
        SavedRun { name: name.into(), org: org.map(Into::into), tests: tests.iter().map(|test| test.to_string()).collect(), coverage: false }
    }

    #[test]
    fn an_ad_hoc_history_row_is_titled_with_the_test_class_and_shows_only_the_org_muted() {
        let (title, detail) = history_labels(&entry(store::AD_HOC, Some("dev"), &["MyTest"]));
        assert_eq!(title, "MyTest");
        assert_eq!(detail, "dev");
    }

    #[test]
    fn an_ad_hoc_history_row_never_shows_the_reserved_name() {
        let (title, detail) = history_labels(&entry(store::AD_HOC, None, &[]));
        assert_eq!(title, "All tests");
        assert!(!format!("{title}{detail}").contains("ad hoc"));
    }

    #[test]
    fn a_saved_history_row_keeps_its_name_with_the_selection_and_org_muted() {
        let (title, detail) = history_labels(&entry("Smoke", Some("dev"), &["A", "B"]));
        assert_eq!(title, "Smoke");
        assert_eq!(detail, "A +1  dev");
    }
}
