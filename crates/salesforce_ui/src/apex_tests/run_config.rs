use super::TestsPanel;
use super::store::{SavedRun, load_saved, save_saved, split_tests, upsert, validate_name};
use crate::panel_kit::working_directory;
use editor::Editor;
use gpui::{Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString, WeakEntity, Window, px};
use std::path::PathBuf;
use ui::{Checkbox, ToggleState, prelude::*};
use workspace::{ModalView, Workspace};

/// Opens the editor for `run`; `replacing` is the name of the saved run being edited.
pub fn open(workspace: &mut Workspace, run: SavedRun, replacing: Option<String>, window: &mut Window, cx: &mut Context<Workspace>) {
    let weak = cx.entity().downgrade();
    let root = working_directory(workspace.project(), cx);
    workspace.toggle_modal(window, cx, move |window, cx| RunConfigModal::new(weak, root, run, replacing, window, cx));
}

struct RunConfigModal {
    workspace: WeakEntity<Workspace>,
    root: PathBuf,
    replacing: Option<String>,
    name: Entity<Editor>,
    org: Entity<Editor>,
    tests: Entity<Editor>,
    all_tests: bool,
    coverage: bool,
    error: Option<SharedString>,
    focus_handle: FocusHandle,
}

impl RunConfigModal {
    fn new(
        workspace: WeakEntity<Workspace>,
        root: PathBuf,
        run: SavedRun,
        replacing: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |text: String, placeholder: &str, multi_line: bool, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut editor = if multi_line { Editor::multi_line(window, cx) } else { Editor::single_line(window, cx) };
                editor.set_placeholder_text(placeholder, window, cx);
                editor.set_text(text, window, cx);
                editor
            })
        };
        let name = field(if run.is_ad_hoc() { String::new() } else { run.name.clone() }, "Name", false, window, cx);
        let org = field(run.org.clone().unwrap_or_default(), "Org alias or username (empty: default org)", false, window, cx);
        let tests = field(run.tests.join("\n"), "One Class or Class.method per line", true, window, cx);
        let focus_handle = name.focus_handle(cx);
        window.focus(&focus_handle, cx);
        Self { workspace, root, replacing, name, org, tests, all_tests: run.tests.is_empty(), coverage: run.coverage, error: None, focus_handle }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text(cx).trim().to_string();
        let org = self.org.read(cx).text(cx).trim().to_string();
        let tests_text = self.tests.read(cx).text(cx);
        let outcome = load_saved(&self.root).map_err(|error| error.to_string()).and_then(|mut runs| {
            validate_name(&runs, &name, self.replacing.as_deref())?;
            let tests = selected_tests(self.all_tests, &tests_text)?;
            let run = SavedRun { name, org: (!org.is_empty()).then_some(org), tests, coverage: self.coverage };
            upsert(&mut runs, run, self.replacing.as_deref()).map_err(|error| error.to_string())?;
            save_saved(&self.root, &runs).map_err(|error| error.to_string())
        });
        match outcome {
            Ok(()) => {
                self.workspace
                    .update(cx, |workspace, cx| {
                        if let Some(panel) = workspace.panel::<TestsPanel>(cx) {
                            panel.update(cx, |panel, cx| panel.reload_saved(cx));
                        }
                    })
                    .ok();
                cx.emit(DismissEvent);
            }
            Err(message) => {
                self.error = Some(message.into());
                cx.notify();
            }
        }
    }
}

/// An empty list means all tests.
fn selected_tests(all_tests: bool, text: &str) -> Result<Vec<String>, String> {
    if all_tests {
        return Ok(Vec::new());
    }
    let tests = split_tests(text);
    if tests.is_empty() {
        return Err("Add at least one test".to_string());
    }
    Ok(tests)
}

impl EventEmitter<DismissEvent> for RunConfigModal {}
impl ModalView for RunConfigModal {}

impl Focusable for RunConfigModal {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for RunConfigModal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().colors().border;
        let field = |editor: &Entity<Editor>| div().w_full().px_2().py_1().border_1().border_color(border).rounded_sm().child(editor.clone());
        let mut modal = v_flex()
            .key_context("SalesforceRunConfiguration")
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(|this, _: &menu::Confirm, _, cx| this.confirm(cx)))
            .elevation_3(cx)
            .w(px(460.))
            .p_3()
            .gap_2()
            .child(Headline::new("Run Configuration").size(HeadlineSize::Small))
            .child(field(&self.name))
            .child(field(&self.org))
            .child(
                Checkbox::new("sf-run-config-all-tests", if self.all_tests { ToggleState::Selected } else { ToggleState::Unselected })
                    .label("All tests")
                    .on_click(cx.listener(|this, state: &ToggleState, _, cx| {
                        this.all_tests = state.selected();
                        cx.notify();
                    })),
            )
            .when(!self.all_tests, |modal| modal.child(div().h(px(140.)).child(field(&self.tests))))
            .child(
                Checkbox::new("sf-run-config-coverage", if self.coverage { ToggleState::Selected } else { ToggleState::Unselected })
                    .label("Code coverage")
                    .on_click(cx.listener(|this, state: &ToggleState, _, cx| {
                        this.coverage = state.selected();
                        cx.notify();
                    })),
            );
        if let Some(error) = &self.error {
            modal = modal.child(Label::new(error.clone()).color(Color::Error));
        }
        modal.child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(Button::new("sf-run-config-cancel", "Cancel").on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))))
                .child(
                    Button::new("sf-run-config-save", "Save")
                        .style(ButtonStyle::Filled)
                        .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_tests_saves_an_empty_list_whatever_the_editor_holds() {
        assert_eq!(selected_tests(true, "AccountTest"), Ok(Vec::new()));
        assert_eq!(selected_tests(true, ""), Ok(Vec::new()));
    }

    #[test]
    fn specific_tests_need_at_least_one_entry() {
        assert_eq!(selected_tests(false, " \n"), Err("Add at least one test".to_string()));
        assert_eq!(selected_tests(false, "A\nB.m"), Ok(vec!["A".to_string(), "B.m".to_string()]));
    }
}
