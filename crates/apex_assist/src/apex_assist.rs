mod apex;
mod generics;
mod items;
mod provider;
mod rank;
mod schema;
mod soql;

use editor::Editor;
use gpui::{App, actions};
use gpui::Entity;
use project::Project;
pub use provider::Flavour;
use provider::ApexAssistProvider;
use std::rc::Rc;

actions!(
    apex_assist,
    [
        /// Drops the cached object descriptions used for SOQL completion.
        RefreshSchema,
    ]
);

pub fn init(cx: &mut App) {
    cx.on_action(|_: &RefreshSchema, _| schema::refresh());
    cx.observe_new(|editor: &mut Editor, _, _| {
        if !editor.mode().is_full() {
            return;
        }
        if let Some(project) = editor.project().cloned() {
            editor.set_completion_provider(Some(Rc::new(ApexAssistProvider::new(project))));
        }
    })
    .detach();
}

/// Installs the provider after the global observer, which sets its own at the end of the same update.
pub fn attach(
    editor: &Entity<Editor>,
    project: Entity<Project>,
    flavour: Flavour,
    org: impl Fn(&App) -> Option<String> + 'static,
    cx: &mut App,
) {
    let editor = editor.clone();
    let org: provider::OrgSource = Rc::new(org);
    cx.defer(move |cx| {
        editor.update(cx, |editor, _| {
            editor.set_completion_provider(Some(Rc::new(ApexAssistProvider::forced(project, flavour, org))));
        });
    });
}
