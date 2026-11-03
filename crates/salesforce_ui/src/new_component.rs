use crate::inventory::package_dirs;
use crate::panel_kit::working_directory;
use crate::sf::run_sf;
use editor::Editor;
use gpui::{
    Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render,
    SharedString, WeakEntity, Window, px,
};
use std::path::{Path, PathBuf};
use ui::{Checkbox, ToggleState, prelude::*};
use util::ResultExt;
use workspace::{ModalView, OpenOptions, Workspace};

const TRIGGER_EVENTS: [&str; 7] = [
    "before insert",
    "before update",
    "before delete",
    "after insert",
    "after update",
    "after delete",
    "after undelete",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    ApexClass,
    ApexTrigger,
    ApexTestClass,
    Lwc,
    Aura,
    VisualforcePage,
    VisualforceComponent,
    StaticResource,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Kind::ApexClass => "New Apex Class",
            Kind::ApexTrigger => "New Apex Trigger",
            Kind::ApexTestClass => "New Apex Test Class",
            Kind::Lwc => "New Lightning Web Component",
            Kind::Aura => "New Aura Component",
            Kind::VisualforcePage => "New Visualforce Page",
            Kind::VisualforceComponent => "New Visualforce Component",
            Kind::StaticResource => "New Static Resource",
        }
    }

    fn folder(self) -> &'static str {
        match self {
            Kind::ApexClass | Kind::ApexTestClass => "classes",
            Kind::ApexTrigger => "triggers",
            Kind::Lwc => "lwc",
            Kind::Aura => "aura",
            Kind::VisualforcePage => "pages",
            Kind::VisualforceComponent => "components",
            Kind::StaticResource => "staticresources",
        }
    }

    fn generator(self, name: &str, sobject: &str, events: &[&str], output_dir: &str) -> Vec<String> {
        let mut args: Vec<String> = match self {
            Kind::ApexClass => vec!["apex", "class"],
            Kind::ApexTestClass => vec!["apex", "class", "--template", "ApexUnitTest"],
            Kind::ApexTrigger => vec!["apex", "trigger", "--sobject", sobject],
            Kind::Lwc => vec!["lightning", "component", "--type", "lwc"],
            Kind::Aura => vec!["lightning", "component", "--type", "aura"],
            Kind::VisualforcePage => vec!["visualforce", "page", "--label", name],
            Kind::VisualforceComponent => vec!["visualforce", "component", "--label", name],
            Kind::StaticResource => vec!["static-resource"],
        }
        .into_iter()
        .map(String::from)
        .collect();
        args.splice(0..0, ["template", "generate"].map(String::from));
        for event in events.iter().filter(|_| self == Kind::ApexTrigger) {
            args.extend(["--event".to_string(), (*event).to_string()]);
        }
        args.extend(["--name", name, "--output-dir", output_dir, "--json"].map(String::from));
        args
    }
}

pub fn validate_name(kind: Kind, name: &str) -> Result<(), &'static str> {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err("Name is required");
    };
    if !first.is_ascii_alphabetic() {
        return Err("Name must start with a letter");
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("Only letters, digits and underscores are allowed");
    }
    if name.ends_with('_') || name.contains("__") {
        return Err("No trailing or double underscores");
    }
    if kind == Kind::Lwc && !first.is_ascii_lowercase() {
        return Err("LWC names are camelCase and start lowercase");
    }
    if kind == Kind::Lwc && name.contains('_') {
        return Err("LWC names are camelCase: no underscores");
    }
    if name.len() > 40 {
        return Err("Name is longer than 40 characters");
    }
    Ok(())
}

pub fn target_dir(root: &Path, package_dirs: &[String], directory: &Path, kind: Kind) -> Option<PathBuf> {
    if directory.file_name().is_some_and(|name| name == kind.folder()) {
        return Some(directory.to_path_buf());
    }
    let package = package_dirs
        .iter()
        .find(|package| directory.starts_with(root.join(package)))?;
    Some(root.join(package).join("main").join("default").join(kind.folder()))
}

pub fn main_file(root: &Path, created: &[String]) -> Option<PathBuf> {
    created
        .iter()
        .find(|path| !path.ends_with("-meta.xml") && !path.contains("__tests__"))
        .map(|path| root.join(path))
}

pub fn open(workspace: &mut Workspace, kind: Kind, directory: PathBuf, window: &mut Window, cx: &mut Context<Workspace>) {
    let weak = cx.entity().downgrade();
    let root = working_directory(workspace.project(), cx);
    workspace.toggle_modal(window, cx, move |window, cx| {
        NewComponentModal::new(weak, root, kind, directory, window, cx)
    });
}

struct NewComponentModal {
    kind: Kind,
    workspace: WeakEntity<Workspace>,
    root: PathBuf,
    directory: PathBuf,
    name: Entity<Editor>,
    sobject: Entity<Editor>,
    events: [bool; 7],
    error: Option<SharedString>,
    busy: bool,
    focus_handle: FocusHandle,
}

impl NewComponentModal {
    fn new(
        workspace: WeakEntity<Workspace>,
        root: PathBuf,
        kind: Kind,
        directory: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text("Name", window, cx);
            editor
        });
        let sobject = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text("sObject, e.g. Account", window, cx);
            editor
        });
        let focus_handle = name.focus_handle(cx);
        window.focus(&focus_handle, cx);
        let mut events = [false; 7];
        events[0] = true;
        Self { kind, workspace, root, directory, name, sobject, events, error: None, busy: false, focus_handle }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let name = self.name.read(cx).text(cx).trim().to_string();
        let sobject = self.sobject.read(cx).text(cx).trim().to_string();
        let events: Vec<&str> = TRIGGER_EVENTS.iter().zip(self.events).filter(|(_, on)| *on).map(|(event, _)| *event).collect();
        let kind = self.kind;
        if let Err(message) = validate_name(kind, &name) {
            self.error = Some(message.into());
            cx.notify();
            return;
        }
        if kind == Kind::ApexTrigger {
            if sobject.is_empty() || !sobject.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                self.error = Some("sObject name is not valid".into());
                cx.notify();
                return;
            }
            if events.is_empty() {
                self.error = Some("Pick at least one event".into());
                cx.notify();
                return;
            }
        }
        let package_dirs = package_dirs(&self.root).unwrap_or_default();
        let Some(output_dir) = target_dir(&self.root, &package_dirs, &self.directory, kind) else {
            self.error = Some("Not inside a package directory".into());
            cx.notify();
            return;
        };
        let args = kind.generator(&name, &sobject, &events, &output_dir.to_string_lossy());
        let root = self.root.clone();
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    std::fs::create_dir_all(&output_dir)?;
                    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                    let result = run_sf(&refs, &root).await?;
                    let created: Vec<String> = result["created"]
                        .as_array()
                        .map(|files| files.iter().filter_map(|file| file.as_str().map(String::from)).collect())
                        .unwrap_or_default();
                    anyhow::Ok(main_file(&root, &created))
                })
                .await;
            this.update_in(cx, |this, window, cx| match outcome {
                Ok(file) => {
                    cx.emit(DismissEvent);
                    if let Some(file) = file {
                        this.workspace
                            .update(cx, |workspace, cx| {
                                workspace.open_abs_path(file, OpenOptions::default(), window, cx).detach_and_log_err(cx);
                            })
                            .log_err();
                    }
                }
                Err(error) => {
                    this.busy = false;
                    this.error = Some(error.to_string().into());
                    cx.notify();
                }
            })
            .log_err();
        })
        .detach();
    }
}

impl EventEmitter<DismissEvent> for NewComponentModal {}
impl ModalView for NewComponentModal {}

impl Focusable for NewComponentModal {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for NewComponentModal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().colors().border;
        let field = |editor: &Entity<Editor>| {
            div().w_full().px_2().py_1().border_1().border_color(border).rounded_sm().child(editor.clone())
        };
        let mut modal = v_flex()
            .key_context("SalesforceNewComponent")
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| this.confirm(window, cx)))
            .elevation_3(cx)
            .w(px(460.))
            .p_3()
            .gap_2()
            .child(Headline::new(self.kind.title()).size(HeadlineSize::Small))
            .child(Label::new(format!("Folder: {}", self.directory.display())).color(Color::Muted).size(LabelSize::Small))
            .child(field(&self.name));
        if self.kind == Kind::ApexTrigger {
            modal = modal.child(field(&self.sobject)).child(
                h_flex().flex_wrap().gap_x_3().children(TRIGGER_EVENTS.iter().enumerate().map(|(index, event)| {
                    Checkbox::new(
                        ("sf-trigger-event", index),
                        if self.events[index] { ToggleState::Selected } else { ToggleState::Unselected },
                    )
                    .label(*event)
                    .on_click(cx.listener(move |this, state: &ToggleState, _, cx| {
                        this.events[index] = state.selected();
                        cx.notify();
                    }))
                })),
            );
        }
        if let Some(error) = &self.error {
            modal = modal.child(Label::new(error.clone()).color(Color::Error));
        }
        modal.child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(Button::new("sf-new-cancel", "Cancel").on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))))
                .child(
                    Button::new("sf-new-create", if self.busy { "Creating…" } else { "Create" })
                        .style(ButtonStyle::Filled)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(validate_name(Kind::ApexClass, "AccountService").is_ok());
        assert!(validate_name(Kind::ApexClass, "1Bad").is_err());
        assert!(validate_name(Kind::ApexClass, "Bad__x").is_err());
        assert!(validate_name(Kind::ApexClass, "Bad_").is_err());
        assert!(validate_name(Kind::ApexClass, "Bad-Name").is_err());
        assert!(validate_name(Kind::Lwc, "myCard").is_ok());
        assert!(validate_name(Kind::Lwc, "MyCard").is_err());
        assert!(validate_name(Kind::Lwc, "my_card").is_err());
        assert!(validate_name(Kind::Aura, "MyCard").is_ok());
        assert!(validate_name(Kind::Aura, "").is_err());
    }

    #[test]
    fn target_dirs() {
        let root = Path::new("/p");
        let packages = vec!["force-app".to_string()];
        let target = |directory: &str, kind| target_dir(root, &packages, Path::new(directory), kind);
        assert_eq!(target("/p/force-app/main/default/classes", Kind::ApexClass), Some("/p/force-app/main/default/classes".into()));
        assert_eq!(target("/p/force-app", Kind::Lwc), Some("/p/force-app/main/default/lwc".into()));
        assert_eq!(target("/p/force-app/main/default", Kind::ApexTrigger), Some("/p/force-app/main/default/triggers".into()));
        assert_eq!(target("/p/docs", Kind::Lwc), None);
    }

    #[test]
    fn generator_args() {
        let args = Kind::ApexTrigger.generator("T", "Account", &["before insert", "after update"], "/o");
        assert_eq!(
            args.join(" "),
            "template generate apex trigger --sobject Account --event before insert --event after update --name T --output-dir /o --json"
        );
        let class = Kind::ApexClass.generator("C", "", &["before insert"], "/o").join(" ");
        assert_eq!(class, "template generate apex class --name C --output-dir /o --json");
        let page = Kind::VisualforcePage.generator("P", "", &[], "/o").join(" ");
        assert_eq!(page, "template generate visualforce page --label P --name P --output-dir /o --json");
    }

    #[test]
    fn main_file_skips_meta_and_tests() {
        let created = vec!["a/x.js".to_string(), "a/x.js-meta.xml".to_string()];
        assert_eq!(main_file(Path::new("/r"), &created), Some("/r/a/x.js".into()));
        let created = vec!["a/__tests__/x.test.js".to_string(), "a/x.cls".to_string()];
        assert_eq!(main_file(Path::new("/r"), &created), Some("/r/a/x.cls".into()));
    }
}
