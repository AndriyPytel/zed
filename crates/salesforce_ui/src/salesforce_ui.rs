mod anonymous_apex;
pub mod coverage;
pub mod apex_tests;
pub mod apex_soap;
mod deployments;
pub mod inventory;
pub mod levels;
pub mod log_analyzer;
pub mod logging;
pub mod logging_modal;
mod login_modal;
pub mod log_parser;
pub mod log_view;
pub mod org;
pub mod org_selector;
pub mod panel_kit;
pub mod open_org;
pub mod query_result;
pub mod record_id;
pub mod scope;
mod new_component;
mod output_links;
mod scope_modal;
pub mod results_table;
pub mod sf;
pub mod status_item;
pub mod soql_panel;
pub mod transfer;

pub use anonymous_apex::AnonymousApexPanel;
pub use apex_tests::TestsPanel;
pub use deployments::DeploymentsPanel;
pub use log_analyzer::LogAnalyzerPanel;
pub use status_item::SalesforceStatusItem;
pub use soql_panel::SoqlQueryPanel;

use editor::{Editor, EditorEvent};
use gpui::{App, Context, Window, actions};
use settings::{DeployOnSave, RegisterSetting, Settings};
use scope_modal::{Contents, Mode, ScopeRequest};
use std::path::PathBuf;
use transfer::Job;
use workspace::{Toast, Workspace, notifications::NotificationId};

struct OpenInOrgToast;

actions!(
    salesforce,
    [
        /// Toggles the Anonymous Apex panel.
        ToggleAnonymousApex,
        /// Runs the selection, or the whole buffer, in the Anonymous Apex panel.
        RunAnonymousApex,
        /// Copies the selected cell of a Salesforce results table.
        CopyCell,
        /// Toggles the SOQL Query panel.
        ToggleSoqlQuery,
        /// Toggles the Log Analyzer panel.
        ToggleLogAnalyzer,
        /// Toggles the Deployments panel.
        ToggleDeployments,
        /// Toggles the Tests panel.
        ToggleTests,
        /// Shows or hides the Apex code coverage in the project panel and editor gutters.
        ToggleCoverage,
        /// Removes all stored Apex code coverage.
        ClearCoverage,
        /// Runs the query in the SOQL Query panel.
        RunSoqlQuery,
        /// Opens the deployment scope with the locally modified components checked.
        DeployModified,
        /// Opens the deployment scope with every component checked.
        DeployAll,
        /// Opens the retrieval scope.
        Retrieve,
        /// Deploys the changes tracked by the default org.
        PushMetadata,
        /// Retrieves the changes tracked by the default org.
        PullMetadata,
        /// Opens the debug level and trace flag editor for the default org.
        ConfigureLogging
    ]
);

#[derive(Clone, Copy, PartialEq, RegisterSetting)]
struct SalesforceSettings {
    deploy_on_save: DeployOnSave,
}

impl Settings for SalesforceSettings {
    fn from_settings(content: &settings::SettingsContent) -> Self {
        let deploy_on_save = content.salesforce.as_ref().and_then(|salesforce| salesforce.deploy_on_save);
        Self { deploy_on_save: deploy_on_save.unwrap_or_default() }
    }
}

pub fn init(cx: &mut App) {
    coverage::init(cx);
    cx.observe_new(|editor: &mut Editor, window, cx| {
        let Some(window) = window else {
            return;
        };
        cx.observe_global::<coverage::CoverageCache>(coverage::refresh_gutter).detach();
        coverage::refresh_gutter(editor, cx);
        cx.subscribe_in(&cx.entity(), window, |editor, _, event: &EditorEvent, window, cx| {
            if !matches!(event, EditorEvent::Saved) {
                return;
            }
            let Some(path) = editor.buffer().read(cx).as_singleton().and_then(|buffer| {
                buffer.read(cx).file().and_then(|file| file.as_local()).map(|file| file.abs_path(cx))
            }) else {
                return;
            };
            if !zed_actions::salesforce::is_package_file(&path) {
                return;
            }
            let deploy = SalesforceSettings::get_global(cx).deploy_on_save == DeployOnSave::File;
            let Some(workspace) = editor.workspace() else {
                return;
            };
            let workspace = workspace.downgrade();
            window.defer(cx, move |window, cx| {
                workspace
                    .update(cx, |workspace, cx| {
                        apex_tests::file_saved(workspace, path.clone(), window, cx);
                        if deploy {
                            scope_modal::deploy_saved_file(workspace, path, window, cx);
                        }
                    })
                    .ok();
            });
        })
        .detach();
    })
    .detach();
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(|workspace, _: &ToggleAnonymousApex, window, cx| {
            workspace.toggle_panel_focus::<AnonymousApexPanel>(window, cx);
        });
        workspace.register_action(|workspace, _: &ToggleSoqlQuery, window, cx| {
            workspace.toggle_panel_focus::<SoqlQueryPanel>(window, cx);
        });
        workspace.register_action(|workspace, _: &ToggleLogAnalyzer, window, cx| {
            workspace.toggle_panel_focus::<LogAnalyzerPanel>(window, cx);
        });
        workspace.register_action(|workspace, _: &ConfigureLogging, window, cx| {
            logging_modal::open(workspace, None, window, cx);
        });
        workspace.register_action(|workspace, _: &ToggleDeployments, window, cx| {
            workspace.toggle_panel_focus::<DeploymentsPanel>(window, cx);
        });
        workspace.register_action(|workspace, _: &ToggleTests, window, cx| {
            workspace.toggle_panel_focus::<TestsPanel>(window, cx);
        });
        workspace.register_action(|workspace, _: &ToggleCoverage, _, cx| {
            let root = panel_kit::working_directory(workspace.project(), cx);
            if let Err(error) = coverage::toggle(&root, cx) {
                workspace.show_toast(Toast::new(NotificationId::unique::<coverage::CoverageToast>(), error.to_string()), cx);
            }
        });
        workspace.register_action(|workspace, _: &ClearCoverage, _, cx| {
            let root = panel_kit::working_directory(workspace.project(), cx);
            if let Err(error) = coverage::clear(&root, cx) {
                workspace.show_toast(Toast::new(NotificationId::unique::<coverage::CoverageToast>(), error.to_string()), cx);
            }
        });
        workspace.register_action(|workspace, action: &zed_actions::salesforce::RunTests, window, cx| {
            apex_tests::start(workspace, action.tests.clone(), action.coverage, action.profile, action.debug, window, cx);
        });
        workspace.register_action(|workspace, action: &zed_actions::salesforce::RunTestsPaths, window, cx| {
            let paths: Vec<PathBuf> = action.paths.iter().map(PathBuf::from).collect();
            apex_tests::start(workspace, apex_tests::tests_from_paths(&paths), false, false, false, window, cx);
        });
        workspace.register_action(|workspace, action: &zed_actions::salesforce::ModifyRunConfiguration, window, cx| {
            apex_tests::modify_run_configuration(workspace, action.tests.clone(), window, cx);
        });
        workspace.register_action(|workspace, action: &zed_actions::salesforce::WatchTests, window, cx| {
            apex_tests::watch(workspace, apex_tests::store::SavedRun::ad_hoc(action.tests.clone(), false), window, cx);
        });
        workspace.register_action(|workspace, _: &zed_actions::salesforce::RerunLastTests, window, cx| {
            apex_tests::rerun_last(workspace, window, cx);
        });
        workspace.register_action(|workspace, _: &zed_actions::salesforce::RunTestsContext, window, cx| {
            apex_tests::start_at_cursor(workspace, window, cx);
        });
        register_transfer_actions(workspace);
    })
    .detach();
}

fn register_transfer_actions(workspace: &mut Workspace) {
    fn open_scope(
        workspace: &mut Workspace,
        mode: Mode,
        contents: Contents,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        scope_modal::open(workspace, ScopeRequest { mode, contents, paths, org: None }, window, cx);
    }
    workspace.register_action(|workspace, _: &DeployModified, window, cx| {
        open_scope(workspace, Mode::Deploy, Contents::Modified, Vec::new(), window, cx);
    });
    workspace.register_action(|workspace, _: &DeployAll, window, cx| {
        open_scope(workspace, Mode::Deploy, Contents::All, Vec::new(), window, cx);
    });
    workspace.register_action(|workspace, _: &Retrieve, window, cx| {
        open_scope(workspace, Mode::Retrieve, Contents::Custom, Vec::new(), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::RetrieveFromOrg, window, cx| {
        let request = ScopeRequest {
            mode: Mode::Retrieve,
            contents: Contents::Custom,
            paths: Vec::new(),
            org: Some(action.org.clone()),
        };
        scope_modal::open(workspace, request, window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::DeployToOrg, window, cx| {
        let request = ScopeRequest {
            mode: Mode::Deploy,
            contents: Contents::Modified,
            paths: Vec::new(),
            org: Some(action.org.clone()),
        };
        scope_modal::open(workspace, request, window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::DeployPath, window, cx| {
        open_scope(workspace, Mode::Deploy, Contents::Custom, vec![PathBuf::from(&action.path)], window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::RetrievePath, window, cx| {
        open_scope(workspace, Mode::Retrieve, Contents::Custom, vec![PathBuf::from(&action.path)], window, cx);
    });
    workspace.register_action(|workspace, _: &zed_actions::salesforce::DeployContext, window, cx| {
        if let Some(path) = scope_modal::active_file_path(workspace, cx) {
            scope_modal::deploy_paths(workspace, vec![path], window, cx);
        }
    });
    workspace.register_action(|workspace, _: &zed_actions::salesforce::RetrieveContext, window, cx| {
        if let Some(path) = scope_modal::active_file_path(workspace, cx) {
            scope_modal::retrieve_paths(workspace, vec![path], window, cx);
        }
    });
    workspace.register_action(|workspace, _: &zed_actions::salesforce::CompareContext, window, cx| {
        scope_modal::compare_active_file(workspace, window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::DeployPaths, window, cx| {
        scope_modal::deploy_paths(workspace, action.paths.iter().map(PathBuf::from).collect(), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::RetrievePaths, window, cx| {
        scope_modal::retrieve_paths(workspace, action.paths.iter().map(PathBuf::from).collect(), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::ComparePath, window, cx| {
        scope_modal::compare_with_server(workspace, PathBuf::from(&action.path), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::DeployFile, window, cx| {
        scope_modal::deploy_file(workspace, PathBuf::from(&action.path), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::RetrieveFile, window, cx| {
        scope_modal::retrieve_file(workspace, PathBuf::from(&action.path), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::DeletePath, window, cx| {
        scope_modal::delete_from_server(workspace, PathBuf::from(&action.path), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::OpenInOrg, window, cx| {
        let root = panel_kit::working_directory(workspace.project(), cx);
        let task = open_org::open_file_in_org(PathBuf::from(&action.path), root, cx);
        cx.spawn_in(window, async move |workspace, cx| {
            if let Err(error) = task.await {
                workspace
                    .update(cx, |workspace, cx| {
                        workspace.show_toast(Toast::new(NotificationId::unique::<OpenInOrgToast>(), error.to_string()), cx)
                    })
                    .ok();
            }
        })
        .detach();
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::NewApexClass, window, cx| {
        new_component::open(workspace, new_component::Kind::ApexClass, action.directory.clone(), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::NewApexTrigger, window, cx| {
        new_component::open(workspace, new_component::Kind::ApexTrigger, action.directory.clone(), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::NewLwc, window, cx| {
        new_component::open(workspace, new_component::Kind::Lwc, action.directory.clone(), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::NewAuraComponent, window, cx| {
        new_component::open(workspace, new_component::Kind::Aura, action.directory.clone(), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::NewVisualforcePage, window, cx| {
        new_component::open(workspace, new_component::Kind::VisualforcePage, action.directory.clone(), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::NewVisualforceComponent, window, cx| {
        new_component::open(workspace, new_component::Kind::VisualforceComponent, action.directory.clone(), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::NewStaticResource, window, cx| {
        new_component::open(workspace, new_component::Kind::StaticResource, action.directory.clone(), window, cx);
    });
    workspace.register_action(|workspace, action: &zed_actions::salesforce::NewApexTestClass, window, cx| {
        new_component::open(workspace, new_component::Kind::ApexTestClass, action.directory.clone(), window, cx);
    });
    workspace.register_action(|workspace, _: &PushMetadata, window, cx| {
        let root = panel_kit::working_directory(workspace.project(), cx);
        scope_modal::start_job(cx.entity().downgrade(), root, "Salesforce: Push", Job::Push { username: None }, window, cx);
    });
    workspace.register_action(|workspace, _: &PullMetadata, window, cx| {
        let root = panel_kit::working_directory(workspace.project(), cx);
        scope_modal::start_job(cx.entity().downgrade(), root, "Salesforce: Pull", Job::Pull { username: None }, window, cx);
    });
}
