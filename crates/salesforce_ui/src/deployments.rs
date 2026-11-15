pub mod store;
mod panel;

pub use panel::DeploymentsPanel;

use crate::inventory::{changed_since, now_secs, package_dirs};
use crate::scope_modal::{JobDone, TEST_LEVELS, start_job_then};
use crate::transfer::{DeployOptions, Job, JobOutput};
use gpui::{App, AppContext, Entity, EventEmitter, Global, Window};
use std::path::{Path, PathBuf};
use store::{Definition, HistoryEntry};
use util::ResultExt;
use workspace::{Toast, Workspace, notifications::NotificationId};
use gpui::WeakEntity;

pub struct DeploymentsChanged;

pub struct DeploymentsBroadcaster;

impl EventEmitter<DeploymentsChanged> for DeploymentsBroadcaster {}

struct GlobalBroadcaster(Entity<DeploymentsBroadcaster>);

impl Global for GlobalBroadcaster {}

struct DeploymentToast;

pub fn deployments_broadcast(cx: &mut App) -> Entity<DeploymentsBroadcaster> {
    if let Some(global) = cx.try_global::<GlobalBroadcaster>() {
        return global.0.clone();
    }
    let entity = cx.new(|_| DeploymentsBroadcaster);
    cx.set_global(GlobalBroadcaster(entity.clone()));
    entity
}

pub fn notify_changed(cx: &mut App) {
    deployments_broadcast(cx).update(cx, |_, cx| cx.emit(DeploymentsChanged));
}

fn toast(workspace: &WeakEntity<Workspace>, message: String, cx: &mut App) {
    workspace
        .update(cx, |workspace, cx| {
            workspace.show_toast(Toast::new(NotificationId::unique::<DeploymentToast>(), message), cx)
        })
        .log_err();
}

fn history_entry(
    definition: String,
    org: String,
    check_only: bool,
    started: u64,
    finished: u64,
    output: &JobOutput,
) -> HistoryEntry {
    let summary = output.summary.clone().unwrap_or_default();
    HistoryEntry {
        definition,
        org,
        started,
        finished,
        succeeded: summary.success,
        check_only,
        deploy_id: summary.deploy_id,
        components: summary.components,
        tests: summary.tests,
        failures: summary.failures,
        output: output.text.clone(),
    }
}

pub fn record_run(
    root: &Path,
    definition: String,
    org: String,
    check_only: bool,
    started: u64,
    output: &JobOutput,
    cx: &mut App,
) {
    let entry = history_entry(definition, org, check_only, started, now_secs(), output);
    store::append_history(root, entry).log_err();
    notify_changed(cx);
}

/// Appends the finished run to the history file and shows the definition's note after a real deploy succeeds.
pub fn history_recorder(
    workspace: WeakEntity<Workspace>,
    root: PathBuf,
    name: String,
    org: String,
    check_only: bool,
    note: Option<String>,
) -> JobDone {
    let started = now_secs();
    Box::new(move |output, cx| {
        record_run(&root, name.clone(), org, check_only, started, output, cx);
        let succeeded = output.summary.as_ref().is_some_and(|summary| summary.success);
        if let Some(note) = note.filter(|_| succeeded && !check_only) {
            toast(&workspace, format!("{name}: {note}"), cx);
        }
    })
}

pub fn deploy_options(definition: &Definition, validate: bool) -> DeployOptions {
    DeployOptions {
        ignore_errors: definition.options.ignore_errors,
        ignore_warnings: definition.options.ignore_warnings,
        check_only: validate || definition.options.check_only,
        test_level: definition
            .options
            .test_level
            .as_deref()
            .and_then(|level| TEST_LEVELS[1..].iter().copied().find(|candidate| *candidate == level)),
        tests: definition.options.tests.clone(),
    }
}

async fn resolve_keys(root: &Path, definition: &Definition) -> anyhow::Result<Vec<crate::scope::Key>> {
    match &definition.source {
        store::Source::Fixed => Ok(definition.keys()),
        store::Source::GitDiff { since } => changed_since(root, &package_dirs(root)?, since).await,
    }
}

pub fn run_definition(
    workspace: WeakEntity<Workspace>,
    root: PathBuf,
    definition: Definition,
    validate: bool,
    window: &mut Window,
    cx: &mut App,
) {
    window
        .spawn(cx, async move |cx| {
            let keys = {
                let (root, definition) = (root.clone(), definition.clone());
                cx.background_spawn(async move { resolve_keys(&root, &definition).await }).await
            };
            cx.update(|window, cx| match keys {
                Ok(keys) if !keys.is_empty() => {
                    let options = deploy_options(&definition, validate);
                    let title = if options.check_only { "Salesforce: Validate" } else { "Salesforce: Deploy" };
                    let on_done = history_recorder(
                        workspace.clone(),
                        root.clone(),
                        definition.name.clone(),
                        definition.org.clone(),
                        options.check_only,
                        definition.note.clone(),
                    );
                    let job = Job::Deploy { keys, options, username: definition.org.clone() };
                    start_job_then(workspace, root, title, job, Some(on_done), window, cx);
                }
                Ok(_) => toast(&workspace, format!("{}: no components to deploy", definition.name), cx),
                Err(error) => toast(&workspace, format!("{}: {error}", definition.name), cx),
            })
            .log_err();
        })
        .detach();
}

pub fn quick_deploy(
    workspace: WeakEntity<Workspace>,
    root: PathBuf,
    entry: &HistoryEntry,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(job_id) = entry.deploy_id.clone() else {
        return;
    };
    let on_done = history_recorder(workspace.clone(), root.clone(), entry.definition.clone(), entry.org.clone(), false, None);
    let job = Job::QuickDeploy { job_id, username: entry.org.clone() };
    start_job_then(workspace, root, "Salesforce: Quick Deploy", job, Some(on_done), window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::RunSummary;

    #[test]
    fn a_deploy_on_save_run_is_recorded_under_the_deploy_on_save_definition() {
        let output = JobOutput {
            text: "Deployed".into(),
            summary: Some(RunSummary { success: true, deploy_id: Some("0Af1".into()), components: 1, ..Default::default() }),
            ..Default::default()
        };
        let entry = history_entry(store::DEPLOY_ON_SAVE.to_string(), "dev".into(), false, 100, 104, &output);
        assert_eq!(store::DEPLOY_ON_SAVE, "Deploy on save");
        assert_eq!(entry.definition, "Deploy on save");
        assert_eq!(entry.org, "dev");
        assert!(entry.succeeded);
        assert_eq!(entry.deploy_id.as_deref(), Some("0Af1"));
        assert_eq!(entry.components, 1);
        assert_eq!(entry.output, "Deployed");
        assert_eq!(entry.duration_secs(), 4);
    }

    #[test]
    fn a_failed_deploy_on_save_run_keeps_the_failure_and_the_output() {
        let output = JobOutput {
            text: "compile error".into(),
            summary: Some(RunSummary { failures: "Foo: bad".into(), ..Default::default() }),
            ..Default::default()
        };
        let entry = history_entry(store::DEPLOY_ON_SAVE.to_string(), "dev".into(), false, 1, 2, &output);
        assert!(!entry.succeeded);
        assert_eq!(entry.failures, "Foo: bad");
        assert_eq!(entry.output, "compile error");
    }
}
