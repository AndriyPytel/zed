mod debug;
mod panel;
mod profile;
mod run_config;
pub mod store;
mod watch;

pub use panel::TestsPanel;
pub use profile::{Profile, ProfiledMethod, ProfiledQuery, build_profile};
use store::SavedRun;

use crate::coverage;
use crate::levels::{preset_levels, profile_levels};
use crate::logging::{TraceFlagRecord, create_record, delete_record, level_record_values, parse_flags, query, records, text, update_record};
use crate::org::{Org, OrgList};
use crate::sf::run_sf;
use anyhow::{Result, anyhow};
use editor::Editor;
use gpui::{Context, Window};
use multi_buffer::ToPoint as _;
use workspace::{Toast, Workspace, notifications::NotificationId};
use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const WAIT_MINUTES: u32 = 30;
const TRACE_LEVEL: &str = "Zed_Tests";
const PROFILE_LEVEL: &str = "Zed_Profile";
const UNFINISHED: &str = "('Queued', 'Preparing', 'Processing', 'Holding')";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Fail,
    CompileFail,
    Skip,
}

impl Outcome {
    fn parse(value: &str) -> Self {
        match value {
            "Pass" => Self::Pass,
            "CompileFail" => Self::CompileFail,
            "Skip" => Self::Skip,
            _ => Self::Fail,
        }
    }

    pub fn passed(self) -> bool {
        self == Self::Pass
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TestResult {
    pub namespace: Option<String>,
    pub class: String,
    pub method: String,
    pub outcome: Outcome,
    pub run_time_ms: u64,
    pub message: Option<String>,
    pub stack_trace: Option<String>,
    pub log_id: Option<String>,
}

impl TestResult {
    pub fn full_name(&self) -> String {
        match &self.namespace {
            Some(namespace) => format!("{namespace}.{}.{}", self.class, self.method),
            None => format!("{}.{}", self.class, self.method),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedRun {
    pub test_run_id: Option<String>,
    pub results: Vec<TestResult>,
    pub coverage: Vec<(String, coverage::ClassCoverage)>,
}

/// `sf apex run test --json --wait N` with classes and methods through `--tests`, or the org's local tests when the list is empty;
/// `--synchronous` is not used because it accepts only one class.
pub fn run_args(tests: &[String], coverage: bool, username: &str) -> Vec<String> {
    let mut args: Vec<String> = ["apex", "run", "test", "--wait"].map(String::from).into();
    args.push(WAIT_MINUTES.to_string());
    if tests.is_empty() {
        args.extend(["--test-level".into(), "RunLocalTests".into()]);
    }
    for test in tests {
        args.push("--tests".into());
        args.push(test.clone());
    }
    if coverage {
        args.push("--code-coverage".into());
    }
    args.extend(["--target-org".into(), username.into()]);
    args
}

/// `sf` prints test fields capitalised (`MethodName`) in `--json` output; the lowercase-first spelling is also accepted.
fn field<'a>(test: &'a Value, name: &str) -> &'a Value {
    let capitalised = name[..1].to_uppercase() + &name[1..];
    match &test[capitalised.as_str()] {
        Value::Null => &test[name],
        value => value,
    }
}

pub fn parse_run(result: &Value) -> ParsedRun {
    let results = result["tests"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|test| TestResult {
            namespace: field(field(test, "apexClass"), "namespacePrefix").as_str().filter(|prefix| !prefix.is_empty()).map(str::to_string),
            class: text(field(field(test, "apexClass"), "name")),
            method: text(field(test, "methodName")),
            outcome: Outcome::parse(field(test, "outcome").as_str().unwrap_or("Fail")),
            run_time_ms: field(test, "runTime").as_u64().unwrap_or(0),
            message: field(test, "message").as_str().filter(|message| !message.is_empty()).map(str::to_string),
            stack_trace: field(test, "stackTrace").as_str().filter(|trace| !trace.is_empty()).map(str::to_string),
            log_id: field(test, "apexLogId").as_str().map(str::to_string),
        })
        .collect();
    ParsedRun {
        test_run_id: result["summary"]["testRunId"].as_str().map(str::to_string),
        results,
        coverage: coverage::parse_coverage(result),
    }
}

pub fn failed_selection(results: &[TestResult]) -> Vec<String> {
    results.iter().filter(|result| !result.outcome.passed()).map(TestResult::full_name).collect()
}

/// A timed-out wait ends with "... sf apex get test --test-run-id 707..."; the run is still queued in the org.
pub fn test_run_id_from_message(message: &str) -> Option<String> {
    let start = message.find("707")?;
    let id: String = message[start..].chars().take_while(char::is_ascii_alphanumeric).collect();
    (id.len() == 15 || id.len() == 18).then_some(id)
}

#[derive(Debug, PartialEq)]
pub struct StackFrame {
    pub name: String,
    pub line: u32,
}

/// Parses `Class.Outer.method: line 14, column 1`. `name` is the outermost class, which names the file.
pub fn stack_frame(trace: &str) -> Option<StackFrame> {
    let (location, position) = trace.lines().next()?.split_once(": line ")?;
    let line = position.split(',').next()?.trim().parse().ok()?;
    let name = location.strip_prefix("Class.").or_else(|| location.strip_prefix("Trigger."))?;
    Some(StackFrame { name: name.split('.').next()?.to_string(), line })
}

/// The org writes test code units as `Class.method()`.
pub fn code_unit_name(rest: &str) -> &str {
    rest.rsplit('|').next().unwrap_or_default().trim_end_matches("()")
}

pub fn code_unit_names(log: &str) -> Vec<&str> {
    log.lines().filter(|line| line.contains("|CODE_UNIT_STARTED|")).map(code_unit_name).collect()
}

/// Gives every result without a log the first log whose `CODE_UNIT_STARTED` names that test.
pub fn assign_logs(results: &mut [TestResult], logs: &[(String, String)]) {
    for result in results.iter_mut().filter(|result| result.log_id.is_none()) {
        let name = result.full_name();
        result.log_id = logs
            .iter()
            .find(|(_, body)| code_unit_names(body).contains(&name.as_str()))
            .map(|(id, _)| id.clone());
    }
}

pub fn is_test_source(source: &str) -> bool {
    let source = source.to_lowercase();
    source.contains("@istest") || source.contains("testmethod")
}

fn without_is_test(line: &str) -> Option<&str> {
    let rest = line.trim_start();
    let head = rest.get(..7)?;
    if !head.eq_ignore_ascii_case("@istest") {
        return None;
    }
    let rest = &rest[7..];
    Some(match rest.trim_start().strip_prefix('(') {
        Some(arguments) => arguments.split_once(')').map_or("", |(_, tail)| tail),
        None => rest,
    })
}

fn method_name(declaration: &str) -> Option<&str> {
    if declaration.to_lowercase().contains(" class ") {
        return None;
    }
    let before = declaration.split_once('(')?.0.trim_end();
    let name = before.rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).next()?;
    (!name.is_empty()).then_some(name)
}

/// The `Class.method` of the test method containing `row`, else the class when the file has tests.
pub fn test_at_cursor(source: &str, stem: &str, row: usize) -> Option<String> {
    if !is_test_source(source) {
        return None;
    }
    let lines: Vec<&str> = source.lines().collect();
    let mut annotated = false;
    for (index, line) in lines.iter().enumerate() {
        let lowered = line.to_lowercase();
        let after_annotation = without_is_test(line);
        let declaration = after_annotation.unwrap_or(line);
        let is_test = annotated || after_annotation.is_some() || lowered.contains("testmethod");
        let trimmed = declaration.trim();
        if trimmed.is_empty() || trimmed.starts_with('@') {
            annotated |= after_annotation.is_some();
            continue;
        }
        if is_test && let Some(name) = method_name(declaration) {
            let mut depth = 0i32;
            let mut opened = false;
            let mut end = index;
            'scan: for (offset, body) in lines[index..].iter().enumerate() {
                for character in body.chars() {
                    match character {
                        '{' => {
                            depth += 1;
                            opened = true;
                        }
                        '}' => depth -= 1,
                        _ => {}
                    }
                    if opened && depth == 0 {
                        end = index + offset;
                        break 'scan;
                    }
                }
            }
            if (index..=end).contains(&row) {
                return Some(format!("{stem}.{name}"));
            }
        }
        annotated = false;
    }
    Some(stem.to_string())
}

fn collect_test_classes(path: &Path, tests: &mut Vec<String>) {
    if path.is_dir() {
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        let mut children: Vec<PathBuf> = entries.filter_map(|entry| entry.ok().map(|entry| entry.path())).collect();
        children.sort();
        for child in children {
            collect_test_classes(&child, tests);
        }
    } else if path.extension().is_some_and(|extension| extension == "cls")
        && std::fs::read_to_string(path).is_ok_and(|source| is_test_source(&source))
        && let Some(stem) = path.file_stem().and_then(|stem| stem.to_str())
        && !tests.iter().any(|test| test == stem)
    {
        tests.push(stem.to_string());
    }
}

pub fn start(workspace: &mut Workspace, tests: Vec<String>, coverage: bool, profile: bool, debug: bool, window: &mut Window, cx: &mut Context<Workspace>) {
    let Some(panel) = workspace.panel::<TestsPanel>(cx) else {
        return;
    };
    workspace.focus_panel::<TestsPanel>(window, cx);
    panel.update(cx, |panel, cx| {
        if debug {
            panel.start_debug(tests, window, cx)
        } else if profile {
            panel.start_profile(tests, window, cx)
        } else {
            panel.start(tests, coverage, window, cx)
        }
    });
}

pub fn rerun_last(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let Some(panel) = workspace.panel::<TestsPanel>(cx) else {
        return;
    };
    workspace.focus_panel::<TestsPanel>(window, cx);
    panel.update(cx, |panel, cx| panel.rerun_last(window, cx));
}

pub fn watch(workspace: &mut Workspace, run: SavedRun, window: &mut Window, cx: &mut Context<Workspace>) {
    let Some(panel) = workspace.panel::<TestsPanel>(cx) else {
        return;
    };
    workspace.focus_panel::<TestsPanel>(window, cx);
    panel.update(cx, |panel, cx| panel.watch(run, cx));
}

pub fn file_saved(workspace: &mut Workspace, path: PathBuf, window: &mut Window, cx: &mut Context<Workspace>) {
    if let Some(panel) = workspace.panel::<TestsPanel>(cx) {
        panel.update(cx, |panel, cx| panel.file_saved(path, window, cx));
    }
}

pub fn modify_run_configuration(workspace: &mut Workspace, tests: Vec<String>, window: &mut Window, cx: &mut Context<Workspace>) {
    run_config::open(workspace, SavedRun::ad_hoc(tests, false), None, window, cx);
}

/// The org a run targets: the named alias or username, else the default org.
pub fn resolve_org(orgs: &OrgList, wanted: Option<&str>) -> Result<Org, String> {
    match wanted {
        Some(wanted) => orgs
            .orgs
            .iter()
            .find(|org| org.username == wanted || org.alias.as_deref() == Some(wanted))
            .cloned()
            .ok_or_else(|| format!("Unknown org \"{wanted}\"")),
        None => orgs
            .default
            .and_then(|default| orgs.orgs.get(default).cloned())
            .ok_or_else(|| "No default org: run `sf config set target-org`".to_string()),
    }
}

/// Runs the test method or class under the cursor of the active Apex file.
pub fn start_at_cursor(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let Some(editor) = workspace.active_item_as::<Editor>(cx) else {
        return;
    };
    let target = editor.update(cx, |editor, cx| {
        let buffer = editor.buffer().read(cx);
        let path = buffer.as_singleton()?.read(cx).file()?.as_local()?.abs_path(cx);
        let stem = path.extension().is_some_and(|extension| extension == "cls").then(|| path.file_stem()?.to_str().map(str::to_string)).flatten()?;
        let snapshot = buffer.snapshot(cx);
        let row = editor.selections.newest_anchor().head().to_point(&snapshot).row as usize;
        test_at_cursor(&snapshot.text(), &stem, row)
    });
    match target {
        Some(tests) => start(workspace, vec![tests], false, false, false, window, cx),
        None => workspace.show_toast(
            Toast::new(NotificationId::unique::<TestsToast>(), "No Apex test under the cursor".to_string()),
            cx,
        ),
    }
}

struct TestsToast;

/// Finds `Name.cls` or `Name.trigger` under the project's package directories.
pub fn find_apex_file(root: &Path, name: &str) -> Option<PathBuf> {
    fn search(dir: &Path, names: &[String]) -> Option<PathBuf> {
        let mut children: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.filter_map(|entry| entry.ok().map(|entry| entry.path())).collect();
        children.sort();
        children.iter().find_map(|child| {
            if child.is_dir() {
                search(child, names)
            } else {
                let file = child.file_name()?.to_str()?;
                names.iter().any(|name| name == file).then(|| child.clone())
            }
        })
    }
    let names = [format!("{name}.cls"), format!("{name}.trigger")];
    crate::inventory::package_dirs(root).ok()?.iter().find_map(|dir| search(&root.join(dir), &names))
}

pub fn tests_from_paths(paths: &[PathBuf]) -> Vec<String> {
    let mut tests = Vec::new();
    for path in paths {
        collect_test_classes(path, &mut tests);
    }
    tests
}

pub fn selection_label(tests: &[String]) -> String {
    match tests {
        [] => "All tests".to_string(),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first} +{}", rest.len()),
    }
}

pub fn abort_query(test_run_id: &str) -> String {
    format!("SELECT Id FROM ApexTestQueueItem WHERE ParentJobId = '{test_run_id}' AND Status IN {UNFINISHED}")
}

/// Unfinished queue items of the classes (of every class when `tests` is empty), newest run first. The `sf` process does not abort the org run on SIGINT (verified on sf 2.145),
/// and the run id is only known once `sf` has printed its result.
pub fn abort_classes_query(tests: &[String]) -> String {
    let mut classes: Vec<&str> = tests.iter().map(|test| test.split('.').next().unwrap_or(test)).collect();
    classes.sort_unstable();
    classes.dedup();
    let names = classes.iter().map(|class| format!("'{class}'")).collect::<Vec<_>>().join(", ");
    let class_filter = if classes.is_empty() { String::new() } else { format!("ApexClass.Name IN ({names}) AND ") };
    format!("SELECT Id, ParentJobId FROM ApexTestQueueItem WHERE {class_filter}Status IN {UNFINISHED} ORDER BY CreatedDate DESC")
}

pub async fn abort_running_classes(tests: &[String], username: &str, cwd: &Path) -> Result<()> {
    let items = query(&abort_classes_query(tests), true, username, cwd).await?;
    let items = records(&items);
    let Some(newest_run) = items.first().map(|item| text(&item["ParentJobId"])) else {
        return Ok(());
    };
    for item in items.iter().filter(|item| text(&item["ParentJobId"]) == newest_run) {
        update_record("ApexTestQueueItem", &text(&item["Id"]), "Status=Aborted", username, cwd).await?;
    }
    Ok(())
}

/// The same update for a run whose process has already ended and whose id is known.
pub async fn abort_queue_items(test_run_id: &str, username: &str, cwd: &Path) -> Result<()> {
    let items = query(&abort_query(test_run_id), true, username, cwd).await?;
    for item in records(&items) {
        update_record("ApexTestQueueItem", &text(&item["Id"]), "Status=Aborted", username, cwd).await?;
    }
    Ok(())
}

/// The run's DEVELOPER_LOG flag: created for the run, or the user's existing one, borrowed until the run ends.
pub enum TraceFlag {
    Created(String),
    Reused(TraceFlagRecord),
}

impl TraceFlag {
    pub fn id(&self) -> &str {
        match self {
            Self::Created(id) => id,
            Self::Reused(saved) => &saved.id,
        }
    }
}

fn reuse_values(level_id: &str, expiration: DateTime<Utc>) -> String {
    format!("DebugLevelId={level_id} ExpirationDate={}", crate::logging::format_time(expiration))
}

// Salesforce rejects an ExpirationDate in the past, so an expired flag gets the earliest valid one.
fn restore_values(saved: &TraceFlagRecord, now: DateTime<Utc>) -> String {
    let mut values = format!("DebugLevelId={}", saved.debug_level_id);
    let expiration = saved.expiration.map(|time| if time > now { time } else { now + Duration::minutes(1) });
    for (field, time) in [("StartDate", saved.start), ("ExpirationDate", expiration)] {
        if let Some(time) = time {
            values.push_str(&format!(" {field}={}", crate::logging::format_time(time)));
        }
    }
    values
}

fn restore_failure(flag_id: &str, error: &anyhow::Error) -> String {
    format!("Could not restore trace flag {flag_id}: {error}")
}

/// Points the user's DEVELOPER_LOG flag at the run's debug level for an hour; creates the flag when the user has none.
pub async fn start_trace(profiling: bool, username: &str, cwd: &Path) -> Result<TraceFlag> {
    let (level_name, level_set) = if profiling { (PROFILE_LEVEL, profile_levels()) } else { (TRACE_LEVEL, preset_levels("Debug only")) };
    let users = query(&format!("SELECT Id FROM User WHERE Username = '{username}'"), false, username, cwd).await?;
    let user_id = records(&users).first().map(|user| text(&user["Id"])).ok_or_else(|| anyhow!("Cannot find the user {username}"))?;
    let existing = parse_flags(
        &query(
            &format!(
                "SELECT Id, LogType, TracedEntityId, StartDate, ExpirationDate, DebugLevelId FROM TraceFlag WHERE TracedEntityId = '{user_id}' AND LogType = 'DEVELOPER_LOG'"
            ),
            true,
            username,
            cwd,
        )
        .await?,
    );
    let levels = query(&format!("SELECT Id FROM DebugLevel WHERE DeveloperName = '{level_name}'"), true, username, cwd).await?;
    let level_id = match records(&levels).first() {
        Some(level) => text(&level["Id"]),
        None => {
            create_record("DebugLevel", &level_record_values(level_name, &level_set), username, cwd).await?
        }
    };
    let expiration = Utc::now() + Duration::hours(1);
    match existing.into_iter().next() {
        Some(saved) => {
            update_record("TraceFlag", &saved.id, &reuse_values(&level_id, expiration), username, cwd).await?;
            Ok(TraceFlag::Reused(saved))
        }
        None => {
            let values = format!(
                "TracedEntityId={user_id} LogType=DEVELOPER_LOG DebugLevelId={level_id} ExpirationDate={}",
                crate::logging::format_time(expiration)
            );
            create_record("TraceFlag", &values, username, cwd).await.map(TraceFlag::Created)
        }
    }
}

/// Deletes a flag the run created, or restores the saved values of one it borrowed; the error names the flag.
pub async fn stop_trace(flag: &TraceFlag, username: &str, cwd: &Path) -> Result<()> {
    let outcome = match flag {
        TraceFlag::Created(id) => delete_record("TraceFlag", id, username, cwd).await,
        TraceFlag::Reused(saved) => update_record("TraceFlag", &saved.id, &restore_values(saved, Utc::now()), username, cwd).await,
    };
    outcome.map_err(|error| anyhow!(restore_failure(flag.id(), &error)))
}

/// Fetches the logs written since `since`, for matching to methods by `CODE_UNIT_STARTED`.
pub async fn fetch_logs(since: DateTime<Utc>, username: &str, cwd: &Path) -> Result<Vec<(String, String)>> {
    let soql = format!(
        "SELECT Id FROM ApexLog WHERE StartTime >= {} ORDER BY StartTime",
        crate::logging::format_time(since)
    );
    let listed = query(&soql, true, username, cwd).await?;
    let mut logs = Vec::new();
    for record in records(&listed) {
        let id = text(&record["Id"]);
        let body = run_sf(&["apex", "get", "log", "--log-id", &id, "--target-org", username], cwd).await?;
        if let Some(body) = crate::log_analyzer::parse_log_body(&body) {
            logs.push((id, body));
        }
    }
    Ok(logs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(format!("{name}.json"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn arguments_select_classes_and_methods() {
        let tests = vec!["AccountTest".to_string(), "OrderTest.skipsClosed".to_string()];
        assert_eq!(
            run_args(&tests, false, "dev@x.com"),
            [
                "apex", "run", "test", "--wait", "30", "--tests", "AccountTest", "--tests",
                "OrderTest.skipsClosed", "--target-org", "dev@x.com"
            ]
        );
        assert!(run_args(&tests, true, "dev@x.com").contains(&"--code-coverage".to_string()));
        assert!(!run_args(&tests, false, "dev@x.com").contains(&"--synchronous".to_string()));
    }

    #[test]
    fn an_empty_selection_runs_the_local_tests() {
        assert_eq!(
            run_args(&[], false, "dev@x.com"),
            ["apex", "run", "test", "--wait", "30", "--test-level", "RunLocalTests", "--target-org", "dev@x.com"]
        );
    }

    #[test]
    fn parses_a_passing_run() {
        let run = parse_run(&fixture("apex_test_pass")["result"]);
        assert_eq!(run.test_run_id.as_deref(), Some("707000000000AAA"));
        assert_eq!(run.results.len(), 1);
        assert_eq!(run.results[0].full_name(), "AccountServiceTest.createsAccount");
        assert!(run.results[0].outcome.passed());
        assert_eq!(run.results[0].run_time_ms, 12);
        assert_eq!(run.results[0].log_id.as_deref(), Some("07L000000000001AAA"));
    }

    #[test]
    fn parses_the_real_cli_output_with_capitalised_fields() {
        let pass = parse_run(&fixture("apex_test_run_real_pass")["result"]);
        assert_eq!(pass.test_run_id.as_deref(), Some("707WU00001TackV"));
        assert_eq!(pass.results.len(), 2);
        assert_eq!(pass.results[0].class, "tt_UtilControllerTest");
        assert!(pass.results.iter().all(|result| result.outcome.passed() && result.run_time_ms > 0));
        let fail = parse_run(&fixture("apex_test_run_real_fail")["result"]);
        let failed = fail.results.iter().find(|result| !result.outcome.passed()).unwrap();
        assert_eq!(failed.method, "failsOnPurpose");
        assert!(failed.message.as_deref().unwrap().contains("expected failure"));
        assert!(failed.stack_trace.as_deref().and_then(stack_frame).is_some());
        assert!(fail.results.iter().any(|result| result.run_time_ms >= 1500));
        assert_eq!(failed_selection(&fail.results), ["ZedDemoServiceTest.failsOnPurpose"]);
        let method = parse_run(&fixture("apex_test_run_real_method")["result"]);
        assert_eq!(method.results.len(), 1);
        assert_eq!(method.results[0].method, "addsNumbers");
    }

    #[test]
    fn a_coverage_run_carries_the_coverage_of_its_classes() {
        let run = parse_run(&fixture("apex_test_run_real_coverage")["result"]);
        assert_eq!(run.coverage.len(), 1);
        assert_eq!(run.coverage[0].0, "ZedDemoService");
        assert!(parse_run(&fixture("apex_test_pass")["result"]).coverage.is_empty());
    }

    #[test]
    fn parses_failures_and_selects_them_for_rerun() {
        let run = parse_run(&fixture("apex_test_fail")["result"]);
        let failed = &run.results[1];
        assert_eq!(failed.outcome, Outcome::Fail);
        assert!(failed.message.as_deref().unwrap().starts_with("System.AssertException"));
        assert_eq!(failed.stack_trace.as_deref(), Some("Class.AccountServiceTest.rejectsBlankName: line 14, column 1"));
        assert_eq!(failed_selection(&run.results), ["AccountServiceTest.rejectsBlankName"]);
        assert!(run.results[2].message.is_none());
    }

    #[test]
    fn parses_a_compile_error() {
        let run = parse_run(&fixture("apex_test_compile_error")["result"]);
        assert_eq!(run.results[0].outcome, Outcome::CompileFail);
        assert!(!run.results[0].outcome.passed());
        assert_eq!(stack_frame(run.results[0].stack_trace.as_deref().unwrap()), Some(StackFrame { name: "BrokenTest".into(), line: 3 }));
    }

    #[test]
    fn namespaced_results_build_namespaced_rerun_selections() {
        let run = parse_run(&fixture("apex_test_run_real_pass")["result"]);
        let first = &run.results[0];
        assert_eq!(first.namespace.as_deref(), Some("trlhdtips"));
        assert_eq!(first.full_name(), "trlhdtips.tt_UtilControllerTest.testGetCurrentUser");
        let args = run_args(&failed_selection(&[TestResult { outcome: Outcome::Fail, ..first.clone() }]), false, "u@x.org");
        assert!(args.windows(2).any(|pair| pair == ["--tests", "trlhdtips.tt_UtilControllerTest.testGetCurrentUser"]));
        let plain = parse_run(&fixture("apex_test_run_real_fail")["result"]);
        assert_eq!(plain.results[0].namespace, None);
        assert_eq!(plain.results[0].full_name(), format!("{}.{}", plain.results[0].class, plain.results[0].method));
    }

    fn expired_flag() -> crate::logging::TraceFlagRecord {
        let listing = serde_json::json!({"records": [{
            "Id": "7tf000000000001", "LogType": "DEVELOPER_LOG", "TracedEntityId": "005x",
            "DebugLevelId": "7dl000000000009", "StartDate": "2026-01-01T10:00:00.000+0000",
            "ExpirationDate": "2026-01-01T11:00:00.000+0000"
        }]});
        crate::logging::parse_flags(&listing).remove(0)
    }

    #[test]
    fn a_reused_flag_is_pointed_at_our_level_and_restored_to_its_saved_values() {
        let flag = expired_flag();
        let expiration = Utc::now() + Duration::hours(1);
        let reuse = reuse_values("7dl000000000001", expiration);
        assert!(reuse.starts_with("DebugLevelId=7dl000000000001 ExpirationDate="));
        assert!(!reuse.contains("StartDate"));
        assert_eq!(
            restore_values(&flag, flag.start.unwrap()),
            "DebugLevelId=7dl000000000009 StartDate=2026-01-01T10:00:00.000Z ExpirationDate=2026-01-01T11:00:00.000Z"
        );
    }

    #[test]
    fn an_expired_flag_cannot_get_its_past_expiry_back() {
        let flag = expired_flag();
        let now = flag.expiration.unwrap() + Duration::days(1);
        let values = restore_values(&flag, now);
        assert!(values.starts_with("DebugLevelId=7dl000000000009"));
        assert!(values.ends_with(&format!("ExpirationDate={}", crate::logging::format_time(now + Duration::minutes(1)))), "{values}");
    }

    #[test]
    fn a_failed_restore_names_the_flag() {
        assert!(TraceFlag::Reused(expired_flag()).id() == "7tf000000000001");
        assert!(restore_failure("7tf000000000001", &anyhow!("boom")).contains("7tf000000000001"));
    }

    #[test]
    fn a_run_with_failing_tests_is_finished_with_results() {
        let envelope = fixture("apex_test_run_real_fail");
        let result = crate::sf::parse_test_envelope(envelope.to_string().as_bytes(), "").unwrap();
        let results = parse_run(&result).results;
        assert_eq!(results.len(), 4);
        assert_eq!(results.iter().filter(|result| !result.outcome.passed()).count(), 1);
    }

    #[test]
    fn a_failing_coverage_run_keeps_its_results_and_coverage() {
        let envelope = fixture("apex_test_run_real_coverage");
        let result = crate::sf::parse_test_envelope(envelope.to_string().as_bytes(), "").unwrap();
        assert!(!parse_run(&result).results.is_empty());
    }

    #[test]
    fn an_expired_login_envelope_shows_the_real_error() {
        let envelope = fixture("apex_test_expired_login");
        let error = crate::sf::parse_test_envelope(envelope.to_string().as_bytes(), "").unwrap_err();
        assert!(error.to_string().contains("expired access/refresh token"), "{error}");
    }

    #[test]
    fn an_error_envelope_without_a_message_is_not_the_generic_text() {
        let envelope = fixture("apex_test_error_no_message");
        let error = crate::sf::parse_test_envelope(envelope.to_string().as_bytes(), "").unwrap_err();
        assert_eq!(error.to_string(), "UnexpectedError");
    }

    #[test]
    fn invalid_class_is_a_cli_error_envelope() {
        let envelope = fixture("apex_test_invalid_class");
        let error = crate::sf::parse_envelope(envelope.to_string().as_bytes(), "").unwrap_err();
        assert!(error.to_string().contains("HealthCheckTest"));
    }

    #[test]
    fn stack_frames_name_the_outer_class_file() {
        assert_eq!(stack_frame("Class.Outer.Inner.run: line 7, column 2"), Some(StackFrame { name: "Outer".into(), line: 7 }));
        assert_eq!(stack_frame("Trigger.AccountTrigger: line 3, column 1"), Some(StackFrame { name: "AccountTrigger".into(), line: 3 }));
        assert_eq!(stack_frame("External entry point"), None);
    }

    #[test]
    fn run_id_is_read_from_a_timeout_message() {
        let message = "The test run timed out. Run \"sf apex get test --test-run-id 707xx0000000001AAA\" to get results.";
        assert_eq!(test_run_id_from_message(message).as_deref(), Some("707xx0000000001AAA"));
        assert_eq!(test_run_id_from_message("no id here"), None);
    }

    #[test]
    fn a_real_class_log_is_matched_to_every_method_of_the_class() {
        let log = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/apex_test_real_class_run.log")).unwrap();
        let mut results = parse_run(&fixture("apex_test_run_real_log")["result"]).results;
        assert_eq!(results.len(), 3);
        assign_logs(&mut results, &[("07L1".to_string(), log)]);
        assert!(results.iter().all(|result| result.log_id.as_deref() == Some("07L1")));
    }

    #[test]
    fn logs_are_matched_to_methods_by_code_unit() {
        let log = |name: &str| {
            format!("10:00:00.0 (1)|EXECUTION_STARTED\n10:00:00.0 (2)|CODE_UNIT_STARTED|[EXTERNAL]|01p000000000001|{name}\n10:00:00.1 (3)|USER_DEBUG|x")
        };
        let mut results = parse_run(&fixture("apex_test_fail")["result"]).results;
        results.iter_mut().for_each(|result| result.log_id = None);
        let logs = vec![
            ("07L1".to_string(), log("AccountServiceTest.rejectsBlankName")),
            ("07L2".to_string(), log("AccountServiceTest.createsAccount")),
        ];
        assign_logs(&mut results, &logs);
        assert_eq!(results[0].log_id.as_deref(), Some("07L2"));
        assert_eq!(results[1].log_id.as_deref(), Some("07L1"));
        assert_eq!(results[2].log_id, None);
    }

    const SOURCE: &str = "@isTest\nprivate class AccountServiceTest {\n    @isTest\n    static void createsAccount() {\n        insert new Account();\n    }\n\n    @IsTest(SeeAllData=true)\n    static void second() {\n        System.assert(true);\n    }\n\n    static testMethod void legacy() {\n    }\n\n    static void helper() {\n    }\n}\n";

    #[test]
    fn cursor_in_a_method_runs_that_method() {
        assert_eq!(test_at_cursor(SOURCE, "AccountServiceTest", 4).as_deref(), Some("AccountServiceTest.createsAccount"));
        assert_eq!(test_at_cursor(SOURCE, "AccountServiceTest", 8).as_deref(), Some("AccountServiceTest.second"));
        assert_eq!(test_at_cursor(SOURCE, "AccountServiceTest", 9).as_deref(), Some("AccountServiceTest.second"));
        assert_eq!(test_at_cursor(SOURCE, "AccountServiceTest", 12).as_deref(), Some("AccountServiceTest.legacy"));
    }

    #[test]
    fn cursor_outside_a_test_method_runs_the_class() {
        assert_eq!(test_at_cursor(SOURCE, "AccountServiceTest", 0).as_deref(), Some("AccountServiceTest"));
        assert_eq!(test_at_cursor(SOURCE, "AccountServiceTest", 16).as_deref(), Some("AccountServiceTest"));
        assert_eq!(test_at_cursor("public class Plain {\n}\n", "Plain", 0), None);
    }

    #[test]
    fn paths_resolve_to_test_classes() {
        let root = std::env::temp_dir().join(format!("zed16_paths_{}", std::process::id()));
        let classes = root.join("classes");
        std::fs::create_dir_all(&classes).unwrap();
        std::fs::write(classes.join("AccountServiceTest.cls"), SOURCE).unwrap();
        std::fs::write(classes.join("Plain.cls"), "public class Plain {}").unwrap();
        std::fs::write(classes.join("Plain.cls-meta.xml"), "<x/>").unwrap();
        assert_eq!(tests_from_paths(&[root.clone()]), ["AccountServiceTest"]);
        assert_eq!(tests_from_paths(&[classes.join("AccountServiceTest.cls"), classes.join("Plain.cls")]), ["AccountServiceTest"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn apex_files_are_found_in_package_directories() {
        let root = std::env::temp_dir().join(format!("zed16_find_{}", std::process::id()));
        let classes = root.join("force-app/main/default/classes");
        std::fs::create_dir_all(&classes).unwrap();
        std::fs::write(root.join("sfdx-project.json"), r#"{"packageDirectories":[{"path":"force-app","default":true}]}"#).unwrap();
        std::fs::write(classes.join("Thing.cls"), "public class Thing {}").unwrap();
        assert_eq!(find_apex_file(&root, "Thing"), Some(classes.join("Thing.cls")));
        assert_eq!(find_apex_file(&root, "Missing"), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn abort_classes_query_names_each_class_once() {
        let tests = ["A.one".to_string(), "A.two".to_string(), "B".to_string()];
        let query = abort_classes_query(&tests);
        assert!(query.contains("ApexClass.Name IN ('A', 'B')"));
        assert!(query.ends_with("ORDER BY CreatedDate DESC"));
    }

    #[test]
    fn abort_classes_query_without_tests_has_no_class_filter() {
        let query = abort_classes_query(&[]);
        assert!(!query.contains("ApexClass.Name"));
        assert!(query.contains("WHERE Status IN"));
        assert!(query.ends_with("ORDER BY CreatedDate DESC"));
    }

    #[test]
    fn abort_query_targets_unfinished_items_of_the_run() {
        let query = abort_query("707000000000AAA");
        assert!(query.contains("ParentJobId = '707000000000AAA'"));
        assert!(query.contains("'Processing'"));
        assert!(!query.contains("'Completed'"));
    }

    #[test]
    fn runs_target_the_named_org_or_the_default() {
        let org = |alias: Option<&str>, username: &str| Org { alias: alias.map(str::to_string), username: username.into(), instance_url: None };
        let orgs = OrgList { orgs: vec![org(Some("dev"), "a@x.com"), org(None, "b@x.com")], default: Some(0) };
        assert_eq!(resolve_org(&orgs, None).unwrap().username, "a@x.com");
        assert_eq!(resolve_org(&orgs, Some("b@x.com")).unwrap().username, "b@x.com");
        assert_eq!(resolve_org(&orgs, Some("dev")).unwrap().username, "a@x.com");
        assert!(resolve_org(&orgs, Some("nope")).is_err());
        assert!(resolve_org(&OrgList { orgs: vec![], default: None }, None).is_err());
    }

    #[test]
    fn labels_summarize_a_selection() {
        assert_eq!(selection_label(&[]), "All tests");
        assert_eq!(selection_label(&["A".into()]), "A");
        assert_eq!(selection_label(&["A".into(), "B".into(), "C".into()]), "A +2");
    }

    fn live_org() -> String {
        std::env::var("LIVE_ORG").expect("LIVE_ORG: username of the org to check")
    }

    async fn live_flags(cwd: &Path) -> String {
        let soql = "SELECT Id, DebugLevelId, StartDate, ExpirationDate FROM TraceFlag";
        query(soql, true, &live_org(), cwd).await.unwrap()["records"].to_string()
    }

    // Live check against FSL_Playground: `LIVE_STOP=1` aborts the run midway like the Stop button.
    #[test]
    #[ignore]
    fn live_trace_around_a_test_run() {
        smol::block_on(async {
            let org = live_org();
            let cwd = PathBuf::from(std::env::var("LIVE_PROJECT").expect("LIVE_PROJECT: sfdx project dir"));
            let cwd = cwd.as_path();
            let stop = std::env::var("LIVE_STOP").is_ok();
            let tests = vec![if stop { "ZedDemoSlow1Test" } else { "ZedDemoLogTest" }.to_string()];
            println!("BEFORE {}", live_flags(cwd).await);
            let since = Utc::now() - Duration::minutes(1);
            let flag = start_trace(false, &org, cwd).await.unwrap();
            println!("DURING {}", live_flags(cwd).await);
            let args = run_args(&tests, false, &org);
            let args: Vec<&str> = args.iter().map(String::as_str).chain(["--json"]).collect();
            if stop {
                let mut child = std::process::Command::new("sf").args(&args).current_dir(cwd).stdout(std::process::Stdio::null()).spawn().unwrap();
                smol::Timer::after(std::time::Duration::from_secs(6)).await;
                child.kill().unwrap();
                abort_running_classes(&tests, &org, cwd).await.unwrap();
            } else {
                let result = crate::sf::run_sf_envelope(&args, cwd).await.unwrap();
                println!("RESULTS {:?}", parse_run(&result["result"]).results.iter().map(|r| (r.full_name(), r.outcome.passed())).collect::<Vec<_>>());
            }
            let logs = fetch_logs(since, &org, cwd).await.unwrap();
            println!("LOGS {} {:?}", logs.len(), logs.iter().map(|(id, body)| (id.clone(), body.len())).collect::<Vec<_>>());
            if let Some((_, body)) = logs.first() {
                std::fs::write(std::env::var("LIVE_LOG_OUT").unwrap_or("/tmp/zed15-live2.log".into()), body).unwrap();
            }
            stop_trace(&flag, &org, cwd).await.unwrap();
            println!("AFTER {}", live_flags(cwd).await);
        });
    }
}
