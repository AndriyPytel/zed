mod anonymous_apex;
pub mod apex_soap;
pub mod log_analyzer;
pub mod log_parser;
pub mod log_view;
pub mod org;
pub mod org_selector;
pub mod panel_kit;
pub mod query_result;
pub mod results_table;
pub mod sf;
pub mod soql_panel;

pub use anonymous_apex::AnonymousApexPanel;
pub use log_analyzer::LogAnalyzerPanel;
pub use soql_panel::SoqlQueryPanel;

use gpui::{App, actions};
use workspace::Workspace;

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
        /// Runs the query in the SOQL Query panel.
        RunSoqlQuery
    ]
);

pub fn init(cx: &mut App) {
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
    })
    .detach();
}
