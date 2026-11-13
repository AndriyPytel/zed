use crate::inventory::{components_for_paths, parse_package_dirs};
use crate::org::load_orgs;
use crate::scope::Key;
use crate::sf::run_sf_envelope;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct DeployOptions {
    pub ignore_errors: bool,
    pub ignore_warnings: bool,
    pub check_only: bool,
    pub test_level: Option<&'static str>,
    pub tests: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum Job {
    Deploy { keys: Vec<Key>, options: DeployOptions, username: String },
    Retrieve { keys: Vec<Key>, username: String, source_root: String },
    RetrieveForMerge { keys: Vec<Key>, username: String, source_root: String },
    Push { username: Option<String> },
    Pull { username: Option<String> },
    Delete { keys: Vec<Key>, username: String, check_only: bool },
    QuickDeploy { job_id: String, username: String },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunSummary {
    pub success: bool,
    pub deploy_id: Option<String>,
    pub components: u32,
    pub tests: u32,
    pub failures: String,
}

#[derive(Default)]
pub struct JobOutput {
    pub text: String,
    pub links: Vec<OutputLink>,
    pub diffs: Vec<(PathBuf, PathBuf)>,
    pub summary: Option<RunSummary>,
}

const SUMMARY_FAILURES: usize = 3;

pub fn summarize(envelope: &Value) -> RunSummary {
    let result = &envelope["result"];
    let mut failures: Vec<String> = result["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|file| file["state"].as_str() == Some("Failed"))
        .map(|file| {
            let name = file["fullName"].as_str().unwrap_or("");
            format!("{name}: {}", file["error"].as_str().map(strip_position).unwrap_or("failed"))
        })
        .collect();
    failures.extend(
        result["details"]["runTestResult"]["failures"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|failure| format!("{}.{}", failure["name"].as_str().unwrap_or(""), failure["methodName"].as_str().unwrap_or(""))),
    );
    if !result.is_object() {
        failures.push(envelope["message"].as_str().unwrap_or("sf command failed").to_string());
    }
    let more = failures.len().saturating_sub(SUMMARY_FAILURES);
    failures.truncate(SUMMARY_FAILURES);
    let mut text = failures.join("; ");
    if more > 0 {
        text.push_str(&format!("; and {more} more"));
    }
    RunSummary {
        success: render_result("", envelope, Path::new("")).0,
        deploy_id: result["id"].as_str().map(str::to_string),
        components: result["numberComponentsTotal"].as_u64().unwrap_or(0) as u32,
        tests: result["numberTestsTotal"].as_u64().unwrap_or(0) as u32,
        failures: text,
    }
}

pub fn quick_deploy_args(job_id: &str, username: &str) -> Vec<String> {
    let mut args: Vec<String> = ["project", "deploy", "quick", "--wait", "30", "--job-id", job_id]
        .map(str::to_string)
        .to_vec();
    args.extend(org_args(Some(username)));
    args
}

fn metadata_args(keys: &[Key]) -> Vec<String> {
    keys.iter()
        .flat_map(|(type_name, name)| ["--metadata".to_string(), format!("{type_name}:{name}")])
        .collect()
}

fn org_args(username: Option<&str>) -> Vec<String> {
    username
        .map(|username| vec!["--target-org".to_string(), username.to_string()])
        .unwrap_or_default()
}

pub fn deploy_args(keys: &[Key], options: &DeployOptions, username: &str) -> Vec<String> {
    let mut args: Vec<String> = ["project", "deploy", "start", "--wait", "30"]
        .map(str::to_string)
        .to_vec();
    args.extend(metadata_args(keys));
    for (enabled, flag) in [
        (options.ignore_errors, "--ignore-errors"),
        (options.ignore_warnings, "--ignore-warnings"),
        (options.check_only, "--dry-run"),
    ] {
        if enabled {
            args.push(flag.to_string());
        }
    }
    if let Some(level) = options.test_level {
        args.extend(["--test-level".to_string(), level.to_string()]);
        if level == "RunSpecifiedTests" {
            for test in &options.tests {
                args.extend(["--tests".to_string(), test.clone()]);
            }
        }
    }
    args.extend(org_args(Some(username)));
    args
}

pub fn retrieve_args(keys: &[Key], username: &str, output_dir: Option<&Path>) -> Vec<String> {
    let mut args: Vec<String> = ["project", "retrieve", "start", "--wait", "30"]
        .map(str::to_string)
        .to_vec();
    args.extend(metadata_args(keys));
    if let Some(dir) = output_dir {
        args.extend(["--output-dir".to_string(), dir.to_string_lossy().into_owned()]);
    }
    args.extend(org_args(Some(username)));
    args
}

pub fn delete_args(keys: &[Key], username: &str, check_only: bool) -> Vec<String> {
    let mut args: Vec<String> = ["project", "delete", "source", "--wait", "30", "--no-prompt"]
        .map(str::to_string)
        .to_vec();
    args.extend(metadata_args(keys));
    if check_only {
        args.push("--check-only".to_string());
    }
    args.extend(org_args(Some(username)));
    args
}

pub fn tracking_args(verb: &str, username: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = ["project", verb, "start", "--wait", "30"].map(str::to_string).to_vec();
    args.extend(org_args(username));
    args
}

fn strip_position(error: &str) -> &str {
    match error.rfind(" (") {
        Some(index) if error.ends_with(')') && error[index + 2..error.len() - 1].contains(':') => &error[..index],
        _ => error,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputLink {
    pub line_text: String,
    pub path: PathBuf,
    pub row: u32,
    pub column: u32,
}

fn relative(path: &str, root: &Path) -> String {
    Path::new(path).strip_prefix(root).map_or_else(|_| path.to_string(), |p| p.to_string_lossy().into_owned())
}

fn primary_path(file: &Value) -> Option<&str> {
    file["filePath"].as_str()
}

/// `sf` reports a class and its `-meta.xml` as separate rows; they are one component.
fn merge_components(files: &[&Value]) -> Vec<Value> {
    let mut merged: Vec<Value> = Vec::new();
    for file in files {
        let key = |f: &Value| (f["type"].clone(), f["fullName"].clone(), f["state"].clone());
        match merged.iter_mut().find(|m| key(m) == key(file)) {
            Some(existing) => {
                let existing_is_meta = primary_path(existing).is_some_and(|p| p.ends_with("-meta.xml"));
                let incoming_is_meta = primary_path(file).is_some_and(|p| p.ends_with("-meta.xml"));
                if existing_is_meta && !incoming_is_meta {
                    *existing = (*file).clone();
                }
            }
            None => merged.push((*file).clone()),
        }
    }
    merged
}

fn failure_line(file: &Value) -> String {
    let kind = file["type"].as_str().unwrap_or("");
    let name = file["fullName"].as_str().unwrap_or("");
    let message = file["error"].as_str().map(strip_position).unwrap_or("failed");
    match (file["lineNumber"].as_u64(), file["columnNumber"].as_u64()) {
        (Some(line), Some(column)) => format!("{kind} {name}  {line}:{column}  {message}"),
        (Some(line), None) => format!("{kind} {name}  {line}  {message}"),
        _ => format!("{kind} {name}  {message}"),
    }
}

pub fn failure_links(envelope: &Value, root: &Path) -> Vec<OutputLink> {
    let files: Vec<&Value> = envelope["result"]["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|file| file["state"].as_str() == Some("Failed"))
        .collect();
    merge_components(&files)
        .iter()
        .filter_map(|file| {
            let path = PathBuf::from(primary_path(file)?);
            let path = if path.is_absolute() { path } else { root.join(path) };
            Some(OutputLink {
                line_text: failure_line(file),
                path,
                row: file["lineNumber"].as_u64().unwrap_or(1) as u32,
                column: file["columnNumber"].as_u64().unwrap_or(1) as u32,
            })
        })
        .collect()
}

pub fn render_result(title: &str, envelope: &Value, root: &Path) -> (bool, String) {
    let mut lines = vec![title.to_string()];
    let result = &envelope["result"];
    let success = envelope["status"].as_i64() == Some(0);
    if !result.is_object() {
        let message = envelope["message"].as_str().unwrap_or("sf command failed");
        lines.push(format!("Error: {message}"));
        return (false, lines.join("\n"));
    }
    if let Some(status) = result["status"].as_str() {
        lines.push(format!("Status: {status}"));
    }
    if let (Some(done), Some(total)) = (
        result["numberComponentsDeployed"].as_u64(),
        result["numberComponentsTotal"].as_u64(),
    ) {
        let errors = result["numberComponentErrors"].as_u64().unwrap_or(0);
        lines.push(format!("Components: {done}/{total} deployed, {errors} with errors"));
    }
    let files = result["files"].as_array().cloned().unwrap_or_default();
    let (failed, others): (Vec<&Value>, Vec<&Value>) = files
        .iter()
        .partition(|file| file["state"].as_str() == Some("Failed"));
    for file in merge_components(&others) {
        lines.push(format!(
            "{:<9} {} {}  {}",
            file["state"].as_str().unwrap_or(""),
            file["type"].as_str().unwrap_or(""),
            file["fullName"].as_str().unwrap_or(""),
            relative(file["filePath"].as_str().unwrap_or(""), root)
        ));
    }
    let failed = merge_components(&failed);
    if !failed.is_empty() {
        lines.push(String::new());
        lines.push("Failures:".to_string());
    }
    for file in &failed {
        lines.push(failure_line(file));
    }
    for failure in result["details"]["runTestResult"]["failures"].as_array().into_iter().flatten() {
        lines.push(format!(
            "Test failure: {}.{} {}",
            failure["name"].as_str().unwrap_or(""),
            failure["methodName"].as_str().unwrap_or(""),
            failure["message"].as_str().unwrap_or("")
        ));
    }
    for message in result["messages"].as_array().into_iter().flatten() {
        lines.push(format!(
            "Warning: {} {}",
            message["fileName"].as_str().unwrap_or(""),
            message["problem"].as_str().unwrap_or("")
        ));
    }
    (success && result["success"].as_bool().unwrap_or(true), lines.join("\n"))
}

fn result_files(envelope: &Value) -> Vec<(String, PathBuf)> {
    envelope["result"]["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| {
            let state = file["state"].as_str()?.to_string();
            Some((state, PathBuf::from(file["filePath"].as_str()?)))
        })
        .collect()
}

/// New components land in the default package directory; moving them keeps `source_root` the home of unmatched files.
pub fn relocated(path: &Path, root: &Path, default_dir: &str, source_root: &str) -> Option<PathBuf> {
    if default_dir == source_root {
        return None;
    }
    let tail = path.strip_prefix(root.join(default_dir)).ok()?;
    Some(root.join(source_root).join(tail))
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

pub struct MergePlan {
    pub diffs: Vec<(PathBuf, PathBuf)>,
    pub added: Vec<PathBuf>,
    pub unchanged: usize,
}

/// Retrieved files are matched to local ones by their path under the output directory.
pub fn plan_merge(root: &Path, package_dirs: &[String], output_dir: &Path, retrieved: &[PathBuf], source_root: &str) -> MergePlan {
    let mut local = Vec::new();
    for dir in package_dirs {
        walk_files(&root.join(dir), &mut local);
    }
    let mut plan = MergePlan { diffs: Vec::new(), added: Vec::new(), unchanged: 0 };
    for file in retrieved {
        let Ok(relative) = file.strip_prefix(output_dir) else {
            continue;
        };
        match local.iter().find(|candidate| candidate.ends_with(relative)) {
            Some(existing) if std::fs::read(existing).ok() == std::fs::read(file).ok() => plan.unchanged += 1,
            Some(existing) => plan.diffs.push((existing.clone(), file.clone())),
            None => {
                let base = root.join(source_root);
                let base = if base.join("main/default").is_dir() { base.join("main/default") } else { base };
                let target = base.join(relative);
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent).ok();
                }
                if std::fs::copy(file, &target).is_ok() {
                    plan.added.push(target);
                }
            }
        }
    }
    plan
}

pub enum Comparison {
    Differs(PathBuf, PathBuf),
    Identical,
    NotOnServer,
}

/// Retrieves the one component behind `path` from the default org into `.sf/zed-merge`; a component the server lacks comes back as Failed entries without a file path.
pub async fn compare_with_server(root: &Path, path: &Path) -> anyhow::Result<Comparison> {
    let keys = components_for_paths(root, &[path.to_path_buf()]).await?;
    anyhow::ensure!(!keys.is_empty(), "Not a Salesforce component");
    let orgs = load_orgs(root).await?;
    let org = orgs
        .default
        .and_then(|index| orgs.orgs.get(index))
        .ok_or_else(|| anyhow::anyhow!("No default org"))?;
    let output_dir = root.join(".sf/zed-merge");
    std::fs::remove_dir_all(&output_dir).ok();
    let args = retrieve_args(&keys, &org.username, Some(&output_dir));
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let envelope = run_sf_envelope(&refs, root).await?;
    if envelope["status"].as_i64().unwrap_or(1) != 0 {
        anyhow::bail!("{}", crate::sf::envelope_failure(&envelope, ""));
    }
    let retrieved: Vec<PathBuf> = result_files(&envelope).into_iter().map(|(_, file)| file).collect();
    compare_retrieved(path, &output_dir, retrieved)
}

fn compare_retrieved(path: &Path, output_dir: &Path, retrieved: Vec<PathBuf>) -> anyhow::Result<Comparison> {
    if retrieved.is_empty() {
        return Ok(Comparison::NotOnServer);
    }
    let pair = retrieved.into_iter().find_map(|file| {
        let relative = file.strip_prefix(output_dir).ok()?;
        path.ends_with(relative).then(|| (path.to_path_buf(), file))
    });
    match pair {
        Some((local, server)) if std::fs::read(&local).ok() == std::fs::read(&server).ok() => Ok(Comparison::Identical),
        Some((local, server)) => Ok(Comparison::Differs(local, server)),
        None => anyhow::bail!("Retrieved files do not match {}", path.display()),
    }
}

pub async fn run_job(job: Job, root: PathBuf) -> JobOutput {
    let project_json = std::fs::read_to_string(root.join("sfdx-project.json")).unwrap_or_default();
    let package_dirs = parse_package_dirs(&project_json);
    let default_dir = package_dirs.first().cloned().unwrap_or_default();
    let run = |args: Vec<String>| {
        let root = root.clone();
        async move {
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            run_sf_envelope(&refs, &root).await
        }
    };
    let failed = |title: &str, error: anyhow::Error| JobOutput {
        text: format!("{title}\nError: {error}"),
        diffs: Vec::new(),
        summary: None,
        ..Default::default()
    };
    let failed_with_summary = |title: &str, error: anyhow::Error| JobOutput {
        summary: Some(RunSummary { failures: error.to_string(), ..Default::default() }),
        ..failed(title, error)
    };
    match job {
        Job::Deploy { keys, options, username } => {
            let title = format!(
                "{} {} components to {username}",
                if options.check_only { "Validating" } else { "Deploying" },
                keys.len()
            );
            match run(deploy_args(&keys, &options, &username)).await {
                Ok(envelope) => JobOutput {
                    text: render_result(&title, &envelope, &root).1,
                    links: failure_links(&envelope, &root),
                    diffs: Vec::new(),
                    summary: Some(summarize(&envelope)),
                },
                Err(error) => failed_with_summary(&title, error),
            }
        }
        Job::QuickDeploy { job_id, username } => {
            let title = format!("Quick deploying validation {job_id} to {username}");
            match run(quick_deploy_args(&job_id, &username)).await {
                Ok(envelope) => JobOutput {
                    text: render_result(&title, &envelope, &root).1,
                    links: failure_links(&envelope, &root),
                    diffs: Vec::new(),
                    summary: Some(summarize(&envelope)),
                },
                Err(error) => failed_with_summary(&title, error),
            }
        }
        Job::Delete { keys, username, check_only } => {
            let title = format!(
                "{} {} components on {username}",
                if check_only { "Validating deletion of" } else { "Deleting" },
                keys.len()
            );
            match run(delete_args(&keys, &username, check_only)).await {
                Ok(envelope) => JobOutput { text: render_result(&title, &envelope, &root).1, diffs: Vec::new(), summary: None, ..Default::default() },
                Err(error) => failed(&title, error),
            }
        }
        Job::Push { username } => {
            let title = "Pushing metadata with source tracking";
            match run(tracking_args("deploy", username.as_deref())).await {
                Ok(envelope) => JobOutput { text: render_result(title, &envelope, &root).1, diffs: Vec::new(), summary: None, ..Default::default() },
                Err(error) => failed(title, error),
            }
        }
        Job::Pull { username } => {
            let title = "Pulling metadata with source tracking";
            match run(tracking_args("retrieve", username.as_deref())).await {
                Ok(envelope) => JobOutput { text: render_result(title, &envelope, &root).1, diffs: Vec::new(), summary: None, ..Default::default() },
                Err(error) => failed(title, error),
            }
        }
        Job::Retrieve { keys, username, source_root } => {
            let title = format!("Retrieving {} components from {username}", keys.len());
            match run(retrieve_args(&keys, &username, None)).await {
                Ok(envelope) => {
                    let mut moved = Vec::new();
                    for (state, path) in result_files(&envelope) {
                        if state != "Created" {
                            continue;
                        }
                        if let Some(target) = relocated(&path, &root, &default_dir, &source_root) {
                            if let Some(parent) = target.parent() {
                                std::fs::create_dir_all(parent).ok();
                            }
                            if std::fs::rename(&path, &target).is_ok() {
                                moved.push(format!("Moved {} -> {}", path.display(), target.display()));
                            }
                        }
                    }
                    let mut text = render_result(&title, &envelope, &root).1;
                    for line in moved {
                        text.push('\n');
                        text.push_str(&line);
                    }
                    JobOutput { text, diffs: Vec::new(), summary: None, ..Default::default() }
                }
                Err(error) => failed(&title, error),
            }
        }
        Job::RetrieveForMerge { keys, username, source_root } => {
            let title = format!("Retrieving {} components from {username} for merge", keys.len());
            let output_dir = root.join(".sf/zed-merge");
            std::fs::remove_dir_all(&output_dir).ok();
            match run(retrieve_args(&keys, &username, Some(&output_dir))).await {
                Ok(envelope) => {
                    let retrieved: Vec<PathBuf> = result_files(&envelope).into_iter().map(|(_, path)| path).collect();
                    let plan = plan_merge(&root, &package_dirs, &output_dir, &retrieved, &source_root);
                    let mut text = render_result(&title, &envelope, &root).1;
                    text.push_str(&format!("\n\n{} differ, {} unchanged, {} added", plan.diffs.len(), plan.unchanged, plan.added.len()));
                    for (local, _) in &plan.diffs {
                        text.push_str(&format!("\nDiff: {}", local.display()));
                    }
                    for added in &plan.added {
                        text.push_str(&format!("\nAdded: {}", added.display()));
                    }
                    JobOutput { text, diffs: plan.diffs, summary: None, ..Default::default() }
                }
                Err(error) => failed(&title, error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn keys() -> Vec<Key> {
        vec![("ApexClass".into(), "A".into()), ("Layout".into(), "Account-My Layout".into())]
    }

    #[test]
    fn deploy_arguments() {
        let options = DeployOptions { ignore_errors: true, check_only: true, test_level: Some("RunLocalTests"), ..Default::default() };
        let args = deploy_args(&keys(), &options, "me@x.com");
        assert_eq!(
            args.join(" "),
            "project deploy start --wait 30 --metadata ApexClass:A --metadata Layout:Account-My Layout --ignore-errors --dry-run --test-level RunLocalTests --target-org me@x.com"
        );
    }

    #[test]
    fn specified_tests_are_passed_only_with_run_specified_tests() {
        let mut options = DeployOptions { test_level: Some("RunSpecifiedTests"), tests: vec!["ATest".into(), "BTest".into()], ..Default::default() };
        let joined = deploy_args(&keys()[..1], &options, "me").join(" ");
        assert!(joined.contains("--test-level RunSpecifiedTests --tests ATest --tests BTest --target-org me"));
        options.test_level = Some("RunLocalTests");
        assert!(!deploy_args(&keys()[..1], &options, "me").contains(&"--tests".to_string()));
    }

    #[test]
    fn quick_deploy_arguments() {
        assert_eq!(
            quick_deploy_args("0AfXX", "me@x.com").join(" "),
            "project deploy quick --wait 30 --job-id 0AfXX --target-org me@x.com"
        );
    }

    #[test]
    fn summary_of_success_and_failure() {
        let ok = summarize(&fixture("deploy_ok.json"));
        assert!(ok.success);
        assert!(ok.failures.is_empty());
        let with_id = summarize(&serde_json::json!({"status": 0, "result": {"id": "0Af1", "numberComponentsTotal": 4, "numberTestsTotal": 2}}));
        assert_eq!((with_id.deploy_id.as_deref(), with_id.components, with_id.tests), (Some("0Af1"), 4, 2));
        let failed = summarize(&fixture("deploy_failed.json"));
        assert!(!failed.success);
        assert!(!failed.failures.is_empty());
        assert!(failed.deploy_id.is_some());
    }

    #[test]
    fn delete_arguments() {
        assert_eq!(
            delete_args(&keys()[..1], "me@x.com", false).join(" "),
            "project delete source --wait 30 --no-prompt --metadata ApexClass:A --target-org me@x.com"
        );
        assert!(delete_args(&keys()[..1], "me@x.com", true).contains(&"--check-only".to_string()));
    }

    #[test]
    fn retrieve_arguments() {
        let args = retrieve_args(&keys()[..1], "me@x.com", Some(Path::new("/p/.sf/zed-merge")));
        assert_eq!(
            args.join(" "),
            "project retrieve start --wait 30 --metadata ApexClass:A --output-dir /p/.sf/zed-merge --target-org me@x.com"
        );
        assert_eq!(tracking_args("deploy", None).join(" "), "project deploy start --wait 30");
    }

    #[test]
    fn failed_deploy_lists_file_line_column() {
        let (success, text) = render_result("t", &fixture("deploy_failed.json"), Path::new("/Users/apytel/Projects/scratch/zed-sf-playground"));
        assert!(!success);
        assert!(text.contains("\nApexClass ZedHello  3:9  Illegal conversion from Integer to String"));
        assert!(!text.contains("(3:9)"));
        assert!(text.contains("Components: 0/1 deployed, 1 with errors"));
    }

    #[test]
    fn failure_link_points_at_the_class_line_and_column() {
        let root = Path::new("/Users/apytel/Projects/scratch/zed-sf-playground");
        let links = failure_links(&fixture("deploy_failed.json"), root);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].line_text, "ApexClass ZedHello  3:9  Illegal conversion from Integer to String");
        assert_eq!(links[0].path, root.join("force-app/main/default/classes/ZedHello.cls"));
        assert_eq!((links[0].row, links[0].column), (3, 9));
    }

    #[test]
    fn successful_deploy_lists_files() {
        let (success, text) = render_result("t", &fixture("deploy_ok.json"), Path::new("/Users/apytel/Projects/scratch/zed-sf-playground"));
        assert!(success);
        assert!(text.contains("Created   ApexClass ZedHello  force-app/main/default/classes/ZedHello.cls\n"));
        assert_eq!(text.matches("ApexClass ZedHello").count(), 1);
        assert!(!text.contains("/Users/"));
        assert!(!text.contains("Failures"));
    }

    #[test]
    fn error_without_result_shows_message() {
        let envelope = serde_json::json!({"status": 1, "message": "No authorization"});
        assert_eq!(render_result("t", &envelope, Path::new("/")), (false, "t\nError: No authorization".to_string()));
    }

    #[test]
    fn retrieve_files_and_relocation() {
        let files = result_files(&fixture("retrieve_ok.json"));
        assert_eq!(files.len(), 2);
        let root = Path::new("/p");
        let moved = relocated(Path::new("/p/force-app/main/default/classes/X.cls"), root, "force-app", "other").unwrap();
        assert_eq!(moved, Path::new("/p/other/main/default/classes/X.cls"));
        assert!(relocated(Path::new("/p/force-app/a"), root, "force-app", "force-app").is_none());
    }

    #[test]
    fn merge_plan_diffs_changed_and_adds_unmatched() {
        let root = std::env::temp_dir().join(format!("zed-sf-merge-{}", std::process::id()));
        let local_dir = root.join("force-app/main/default/classes");
        let out = root.join(".sf/zed-merge/classes");
        std::fs::create_dir_all(&local_dir).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(local_dir.join("A.cls"), "old").unwrap();
        std::fs::write(local_dir.join("S.cls"), "same").unwrap();
        for (name, body) in [("A.cls", "new"), ("S.cls", "same"), ("N.cls", "n")] {
            std::fs::write(out.join(name), body).unwrap();
        }
        let retrieved: Vec<PathBuf> = ["A.cls", "S.cls", "N.cls"].iter().map(|n| out.join(n)).collect();
        let plan = plan_merge(&root, &["force-app".into()], &root.join(".sf/zed-merge"), &retrieved, "force-app");
        let added_exists = root.join("force-app/main/default/classes/N.cls").exists();
        std::fs::remove_dir_all(&root).ok();
        assert_eq!(plan.diffs.len(), 1);
        assert_eq!(plan.unchanged, 1);
        assert_eq!(plan.added.len(), 1);
        assert!(added_exists);
    }

    #[test]
    fn compare_tells_a_missing_component_from_unmatched_files() {
        let root = std::env::temp_dir().join(format!("zed-sf-compare-{}", std::process::id()));
        let output = root.join(".sf/zed-merge");
        let local = root.join("force-app/main/default/classes/A.cls");
        let server = output.join("classes/A.cls");
        for (file, body) in [(&local, "same"), (&server, "same")] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, body).unwrap();
        }
        let missing = compare_retrieved(&local, &output, Vec::new());
        let identical = compare_retrieved(&local, &output, vec![server.clone()]);
        std::fs::write(&server, "changed").unwrap();
        let differs = compare_retrieved(&local, &output, vec![server.clone()]);
        let other = root.join("force-app/main/default/classes/B.cls");
        let unmatched = compare_retrieved(&other, &output, vec![server]);
        std::fs::remove_dir_all(&root).ok();
        assert!(matches!(missing, Ok(Comparison::NotOnServer)));
        assert!(matches!(identical, Ok(Comparison::Identical)));
        assert!(matches!(differs, Ok(Comparison::Differs(..))));
        let error = unmatched.err().unwrap().to_string();
        assert!(error.starts_with("Retrieved files do not match") && error.contains("B.cls"), "{error}");
    }
}
