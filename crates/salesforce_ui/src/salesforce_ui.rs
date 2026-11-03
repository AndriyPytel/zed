mod anonymous_apex;
pub mod apex_soap;
pub mod log_parser;
pub mod log_view;
pub mod org;
pub mod sf;

pub use anonymous_apex::AnonymousApexPanel;

use gpui::{App, actions};
use workspace::Workspace;

actions!(
    salesforce,
    [
        /// Toggles the Anonymous Apex panel.
        ToggleAnonymousApex,
        /// Runs the selection, or the whole buffer, in the Anonymous Apex panel.
        RunAnonymousApex
    ]
);

pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(|workspace, _: &ToggleAnonymousApex, window, cx| {
            workspace.toggle_panel_focus::<AnonymousApexPanel>(window, cx);
        });
    })
    .detach();
}
