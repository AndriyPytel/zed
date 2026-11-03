mod generics;
mod items;
mod provider;
mod schema;
mod soql;

use editor::Editor;
use gpui::{App, actions};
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
