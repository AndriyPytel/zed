use crate::inventory::{
    Cache, load_cache, local_components, modified_components, now_secs, package_dirs, save_cache,
    server_components, state_dir, age_label, components_for_paths, changed_since,
};
use crate::org::{finish_activity, load_orgs, start_activity};
use crate::org_selector::{OrgSelector, OrgSelectorEvent};
use crate::scope::{Check, Filters, Key, NodeKind, Status, Tree, classify};
use crate::panel_kit::working_directory;
use crate::deployments::{self, store};
use crate::transfer::{Comparison, DeployOptions, Job, JobOutput, run_job};
use collections::HashSet;
use editor::Editor;
use git_ui_core::file_diff_view::FileDiffView;
use gpui::{
    App, Context, DismissEvent, PromptLevel, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render,
    SharedString, UniformListScrollHandle, WeakEntity, Window, px, uniform_list,
};
use std::ops::Range;
use std::path::PathBuf;
use ui::{
    ButtonSize, Checkbox, ContextMenu, DropdownMenu, DropdownStyle, IconPosition, ToggleState,
    Tooltip, prelude::*,
};
use project::Project;
use util::ResultExt;
use workspace::{ModalView, Toast, Workspace, notifications::NotificationId};

pub const TEST_LEVELS: [&str; 5] = ["<Default>", "NoTestRun", "RunSpecifiedTests", "RunLocalTests", "RunAllTestsInOrg"];
const SPECIFIED_TESTS_LEVEL: usize = 2;
const DISCLOSURE_WIDTH: f32 = 16.;
const ROW_HEIGHT: f32 = 20.;
const DIALOG_WIDTH: f32 = 860.;
const CONTENTS: [&str; 4] = ["Custom", "Modified", "All", "Git diff since…"];
const ALL_CONTENTS: [Contents; 4] = [Contents::Custom, Contents::Modified, Contents::All, Contents::GitDiff];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Deploy,
    Retrieve,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Contents {
    Custom,
    Modified,
    All,
    GitDiff,
}

pub struct ScopeRequest {
    pub mode: Mode,
    pub contents: Contents,
    pub paths: Vec<PathBuf>,
    pub org: Option<String>,
}

pub fn open(workspace: &mut Workspace, request: ScopeRequest, window: &mut Window, cx: &mut Context<Workspace>) {
    let weak = cx.entity().downgrade();
    let project = workspace.project().clone();
    workspace.toggle_modal(window, cx, move |window, cx| {
        ScopeModal::new(weak, project, request, None, window, cx)
    });
}

pub fn open_definition(
    workspace: &mut Workspace,
    definition: store::Definition,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let weak = cx.entity().downgrade();
    let project = workspace.project().clone();
    let request = ScopeRequest { mode: Mode::Deploy, contents: Contents::Custom, paths: Vec::new(), org: None };
    workspace.toggle_modal(window, cx, move |window, cx| {
        ScopeModal::new(weak, project, request, Some(definition), window, cx)
    });
}

fn open_output_tab(
    workspace: &WeakEntity<Workspace>,
    title: &str,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<Editor>> {
    let entity = workspace.upgrade()?;
    Some(entity.update(cx, |workspace, cx| {
        let editor = cx.new(|cx| {
            let mut editor = Editor::multi_line(window, cx);
            editor.set_read_only(true);
            editor.set_show_line_numbers(false, cx);
            editor
        });
        editor.update(cx, |editor, cx| {
            editor.buffer().update(cx, |buffer, cx| buffer.set_title(title.to_string(), cx));
        });
        workspace.add_item_to_active_pane(Box::new(editor.clone()), None, true, window, cx);
        editor
    }))
}

pub fn show_output(workspace: &WeakEntity<Workspace>, title: &str, text: String, window: &mut Window, cx: &mut App) {
    if let Some(editor) = open_output_tab(workspace, title, window, cx) {
        write_output(&editor, text, window, cx);
    }
}

pub type JobDone = Box<dyn FnOnce(&JobOutput, &mut App)>;

pub fn start_job(
    workspace: WeakEntity<Workspace>,
    root: PathBuf,
    title: &str,
    job: Job,
    window: &mut Window,
    cx: &mut App,
) {
    start_job_then(workspace, root, title, job, None, window, cx);
}

pub fn start_job_then(
    workspace: WeakEntity<Workspace>,
    root: PathBuf,
    title: &str,
    job: Job,
    on_done: Option<JobDone>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(editor) = open_output_tab(&workspace, title, window, cx) else {
        return;
    };
    write_output(&editor, format!("{title}…"), window, cx);
    window
        .spawn(cx, async move |cx| {
            let output = cx.background_spawn(run_job(job, root)).await;
            if let Some(on_done) = on_done {
                cx.update(|_, cx| on_done(&output, cx)).log_err();
            }
            editor
                .update_in(cx, |editor, window, cx| {
                    editor.set_read_only(false);
                    editor.set_text(output.text, window, cx);
                    editor.set_read_only(true);
                })
                .log_err();
            let (links, link_workspace, link_editor) = (output.links, workspace.clone(), editor.clone());
            cx.update(|window, cx| crate::output_links::install(&link_editor, link_workspace, links, window, cx))
                .log_err();
            for (local, retrieved) in output.diffs {
                let weak = workspace.clone();
                workspace
                    .update_in(cx, |_, window, cx| {
                        FileDiffView::open(retrieved, local, None, weak, window, cx).detach_and_log_err(cx);
                    })
                    .log_err();
            }
        })
        .detach();
}

struct CompareToast;

pub fn compare_active_file(workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    match active_file_path(workspace, cx) {
        Some(path) => compare_with_server(workspace, path, window, cx),
        None => workspace.show_toast(Toast::new(NotificationId::unique::<CompareToast>(), "Open a file to compare"), cx),
    }
}

fn open_diff(server: PathBuf, local: PathBuf, window: &mut Window, cx: &mut Context<Workspace>) {
    let weak = cx.entity().downgrade();
    let opened = FileDiffView::open(server, local, None, weak, window, cx);
    cx.spawn(async move |workspace, cx| {
        if let Err(error) = opened.await {
            workspace
                .update(cx, |workspace, cx| {
                    workspace.show_toast(Toast::new(NotificationId::unique::<CompareToast>(), error.to_string()), cx)
                })
                .log_err();
        }
    })
    .detach();
}

pub fn compare_with_server(workspace: &mut Workspace, path: PathBuf, window: &mut Window, cx: &mut Context<Workspace>) {
    let root = working_directory(workspace.project(), cx);
    let weak = cx.entity().downgrade();
    let file = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let activity = start_activity(format!("Comparing {file}"), cx);
    cx.spawn_in(window, async move |_, cx| {
        let outcome = cx
            .background_spawn(async move { crate::transfer::compare_with_server(&root, &path).await })
            .await;
        weak.update_in(cx, |workspace, window, cx| {
            finish_activity(activity, cx);
            let (message, autohide) = match outcome {
                Ok(Comparison::Differs(local, server)) => {
                    open_diff(server, local, window, cx);
                    return;
                }
                Ok(Comparison::Identical) => ("Identical to server".to_string(), true),
                Ok(Comparison::NotOnServer) => ("Not on server".to_string(), true),
                Err(error) => (error.to_string(), false),
            };
            let toast = Toast::new(NotificationId::unique::<CompareToast>(), message);
            workspace.show_toast(if autohide { toast.autohide() } else { toast }, cx);
        })
        .log_err();
    })
    .detach();
}

async fn lookup_component(root: &std::path::Path, path: PathBuf) -> anyhow::Result<(Vec<crate::scope::Key>, String)> {
    let keys = components_for_paths(root, &[path]).await?;
    anyhow::ensure!(!keys.is_empty(), "Not a Salesforce component");
    let orgs = load_orgs(root).await?;
    let org = orgs
        .default
        .and_then(|index| orgs.orgs.get(index).cloned())
        .ok_or_else(|| anyhow::anyhow!("No default org"))?;
    Ok((keys, org.username))
}

fn source_root_of(root: &std::path::Path, path: &std::path::Path) -> String {
    package_dirs(root)
        .unwrap_or_default()
        .into_iter()
        .find(|dir| path.starts_with(root.join(dir)))
        .unwrap_or_default()
}

pub fn deploy_file(workspace: &mut Workspace, path: PathBuf, window: &mut Window, cx: &mut Context<Workspace>) {
    let root = working_directory(workspace.project(), cx);
    let weak = cx.entity().downgrade();
    cx.spawn_in(window, async move |_, cx| {
        let lookup = {
            let (root, path) = (root.clone(), path);
            cx.background_spawn(async move { lookup_component(&root, path).await }).await
        };
        weak.update_in(cx, |workspace, window, cx| match lookup {
            Ok((keys, username)) => {
                let job = Job::Deploy { keys, options: DeployOptions::default(), username };
                start_job(cx.entity().downgrade(), root, "Salesforce: Deploy", job, window, cx);
            }
            Err(error) => workspace
                .show_toast(Toast::new(NotificationId::unique::<CompareToast>(), error.to_string()), cx),
        })
        .log_err();
    })
    .detach();
}

pub fn active_file_path(workspace: &Workspace, cx: &App) -> Option<PathBuf> {
    let project_path = workspace.active_item(cx)?.project_path(cx)?;
    workspace.project().read(cx).absolute_path(&project_path, cx)
}

pub fn deploy_paths(workspace: &mut Workspace, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Workspace>) {
    match paths.as_slice() {
        [path] if path.is_file() => deploy_file(workspace, path.clone(), window, cx),
        _ => open(workspace, ScopeRequest { mode: Mode::Deploy, contents: Contents::Custom, paths, org: None }, window, cx),
    }
}

pub fn retrieve_paths(workspace: &mut Workspace, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Workspace>) {
    match paths.as_slice() {
        [path] if path.is_file() => retrieve_file(workspace, path.clone(), window, cx),
        _ => open(workspace, ScopeRequest { mode: Mode::Retrieve, contents: Contents::Custom, paths, org: None }, window, cx),
    }
}

struct DeployOnSaveToast;

pub fn deploy_saved_file(workspace: &mut Workspace, path: PathBuf, window: &mut Window, cx: &mut Context<Workspace>) {
    let root = working_directory(workspace.project(), cx);
    let weak = cx.entity().downgrade();
    let activity = start_activity(format!("Deploying {}", component_label(&path)), cx);
    let started_at = now_secs();
    cx.spawn_in(window, async move |_, cx| {
        let started = std::time::Instant::now();
        let outcome = {
            let root = root.clone();
            cx.background_spawn(async move {
                let (keys, username) = lookup_component(&root, path).await?;
                let name = keys.first().map(|(_, name)| name.clone()).unwrap_or_default();
                let job = Job::Deploy { keys, options: DeployOptions::default(), username: username.clone() };
                anyhow::Ok((name, username, run_job(job, root).await))
            })
            .await
        };
        let id = NotificationId::unique::<DeployOnSaveToast>();
        weak.update(cx, |workspace, cx| {
            finish_activity(activity, cx);
            match outcome {
                Ok((name, username, output)) => {
                    deployments::record_run(&root, store::DEPLOY_ON_SAVE.to_string(), username, false, started_at, &output, cx);
                    if output.summary.as_ref().is_some_and(|summary| summary.success) {
                        let message = format!("Deployed {name} ({:.1}s)", started.elapsed().as_secs_f32());
                        workspace.show_toast(Toast::new(id, message).autohide(), cx);
                        return;
                    }
                    let problem = output
                        .summary
                        .as_ref()
                        .map(|summary| summary.failures.clone())
                        .filter(|failures| !failures.is_empty())
                        .unwrap_or_else(|| "see output".to_string());
                    let text = output.text;
                    let opener = cx.entity().downgrade();
                    workspace.show_toast(
                        Toast::new(id, format!("Deploy of {name} failed: {problem}")).on_click("Open output", move |window, cx| {
                            show_output(&opener, "Salesforce: Deploy", text.clone(), window, cx);
                        }),
                        cx,
                    );
                }
                Err(error) => workspace.show_toast(Toast::new(id, error.to_string()), cx),
            }
        })
        .log_err();
    })
    .detach();
}

fn component_label(path: &std::path::Path) -> String {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    name.split('.').next().unwrap_or_default().to_string()
}

pub fn retrieve_file(workspace: &mut Workspace, path: PathBuf, window: &mut Window, cx: &mut Context<Workspace>) {
    let root = working_directory(workspace.project(), cx);
    let weak = cx.entity().downgrade();
    cx.spawn_in(window, async move |_, cx| {
        let source_root = source_root_of(&root, &path);
        let lookup = {
            let (root, path) = (root.clone(), path);
            cx.background_spawn(async move { lookup_component(&root, path).await }).await
        };
        let (keys, username) = match lookup {
            Ok(found) => found,
            Err(error) => {
                weak.update(cx, |workspace, cx| {
                    workspace.show_toast(Toast::new(NotificationId::unique::<CompareToast>(), error.to_string()), cx)
                })
                .log_err();
                return;
            }
        };
        let detail = keys.iter().map(|(kind, name)| format!("{kind}: {name}")).collect::<Vec<_>>().join("\n");
        let answer = weak
            .update_in(cx, |_, window, cx| {
                window.prompt(
                    PromptLevel::Warning,
                    &format!("Retrieve from {username} and overwrite local files?"),
                    Some(&detail),
                    &["Retrieve", "Cancel"],
                    cx,
                )
            })
            .log_err();
        if let Some(answer) = answer
            && answer.await.log_err() == Some(0)
        {
            weak.update_in(cx, |_, window, cx| {
                let job = Job::Retrieve { keys, username, source_root };
                start_job(cx.entity().downgrade(), root, "Salesforce: Retrieve", job, window, cx);
            })
            .log_err();
        }
    })
    .detach();
}

pub fn delete_from_server(workspace: &mut Workspace, path: PathBuf, window: &mut Window, cx: &mut Context<Workspace>) {
    let root = working_directory(workspace.project(), cx);
    let weak = cx.entity().downgrade();
    cx.spawn_in(window, async move |_, cx| {
        let lookup = {
            let (root, path) = (root.clone(), path);
            cx.background_spawn(async move { lookup_component(&root, path).await }).await
        };
        let (keys, username) = match lookup {
            Ok(found) => found,
            Err(error) => {
                weak.update(cx, |workspace, cx| {
                    workspace.show_toast(Toast::new(NotificationId::unique::<CompareToast>(), error.to_string()), cx)
                })
                .log_err();
                return;
            }
        };
        let listing = keys.iter().take(20).map(|(kind, name)| format!("{kind}: {name}")).collect::<Vec<_>>().join("\n");
        let more = keys.len().saturating_sub(20);
        let detail = if more > 0 { format!("{listing}\n… and {more} more") } else { listing };
        let answer = weak
            .update_in(cx, |_, window, cx| {
                window.prompt(
                    PromptLevel::Warning,
                    &format!("Delete {} components from {username}?", keys.len()),
                    Some(&detail),
                    &["Delete", "Cancel"],
                    cx,
                )
            })
            .log_err();
        if let Some(answer) = answer
            && answer.await.log_err() == Some(0)
        {
            weak.update_in(cx, |_, window, cx| {
                let job = Job::Delete { keys, username, check_only: false };
                start_job(cx.entity().downgrade(), root, "Salesforce: Delete", job, window, cx);
            })
            .log_err();
        }
    })
    .detach();
}

fn write_output(editor: &Entity<Editor>, text: String, window: &mut Window, cx: &mut App) {
    editor.update(cx, |editor, cx| {
        editor.set_read_only(false);
        editor.set_text(text, window, cx);
        editor.set_read_only(true);
    });
}

pub struct ScopeModal {
    mode: Mode,
    workspace: WeakEntity<Workspace>,
    root: PathBuf,
    org: Entity<OrgSelector>,
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
    package_dirs: Vec<String>,
    source_root: usize,
    local: Option<Vec<Key>>,
    modified: Vec<Key>,
    server: Option<Vec<Key>>,
    fetched_at: u64,
    from_cache: bool,
    loading_server: bool,
    error: Option<String>,
    tree: Tree,
    rows: Vec<usize>,
    filters: Filters,
    contents: Contents,
    preselect: Vec<Key>,
    preselect_pending: bool,
    ignore_errors: bool,
    ignore_warnings: bool,
    check_only: bool,
    test_level: usize,
    contents_menu: Entity<ContextMenu>,
    test_menu: Entity<ContextMenu>,
    source_menu: Entity<ContextMenu>,
    saved_menu: Entity<ContextMenu>,
    loaded_git: bool,
    saved: Vec<store::Definition>,
    loaded_name: Option<String>,
    loaded_note: Option<String>,
    pending_org: Option<String>,
    tests: Entity<Editor>,
    git_ref: Entity<Editor>,
    naming: Option<Naming>,
    _org_subscription: gpui::Subscription,
}

struct Naming {
    name: Entity<Editor>,
    note: Entity<Editor>,
}

fn text_field(placeholder: &'static str, window: &mut Window, cx: &mut App) -> Entity<Editor> {
    cx.new(|cx| {
        let mut editor = Editor::single_line(window, cx);
        editor.set_placeholder_text(placeholder, window, cx);
        editor
    })
}

fn set_field(editor: &Entity<Editor>, text: &str, window: &mut Window, cx: &mut App) {
    editor.update(cx, |editor, cx| editor.set_text(text, window, cx));
}

impl EventEmitter<DismissEvent> for ScopeModal {}
impl ModalView for ScopeModal {}

impl Focusable for ScopeModal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn status_color(status: Status) -> Color {
    match status {
        Status::LocalOnly => Color::Created,
        Status::Both => Color::Info,
        Status::ServerOnly => Color::Deleted,
    }
}

fn to_toggle(check: Check) -> ToggleState {
    match check {
        Check::None => ToggleState::Unselected,
        Check::Some => ToggleState::Indeterminate,
        Check::All => ToggleState::Selected,
    }
}

impl ScopeModal {
    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        request: ScopeRequest,
        definition: Option<store::Definition>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let root = crate::panel_kit::working_directory(&project, cx);
        let org = cx.new(|cx| OrgSelector::new("sf-scope-org", project, window, cx));
        let org_subscription = cx.subscribe_in(&org, window, |this, _, event, window, cx| match event {
            OrgSelectorEvent::Changed => {
                if let Some(name) = this.pending_org.take() {
                    let selected = this.org.update(cx, |org, cx| org.select(&name, window, cx));
                    if selected {
                        return;
                    }
                }
                this.load_server(false, cx)
            }
            OrgSelectorEvent::LoadFailed(message) => {
                this.error = Some(message.clone());
                cx.notify();
            }
        });
        let filters = match request.mode {
            Mode::Deploy => Filters { local_only: true, both: true, server_only: false },
            Mode::Retrieve => Filters { local_only: false, both: true, server_only: true },
        };
        let package_dirs = package_dirs(&root).unwrap_or_default();
        let blank = ContextMenu::build(window, cx, |menu, _, _| menu);
        let root_for_saved = root.clone();
        let mut this = Self {
            mode: request.mode,
            workspace,
            root,
            org,
            focus_handle: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            package_dirs,
            source_root: 0,
            local: None,
            modified: Vec::new(),
            server: None,
            fetched_at: 0,
            from_cache: false,
            loading_server: false,
            error: None,
            tree: Tree::new("", Vec::new()),
            rows: Vec::new(),
            filters,
            contents: request.contents,
            preselect: Vec::new(),
            preselect_pending: false,
            ignore_errors: false,
            ignore_warnings: false,
            check_only: false,
            test_level: 0,
            contents_menu: blank.clone(),
            test_menu: blank.clone(),
            source_menu: blank.clone(),
            saved_menu: blank,
            loaded_git: false,
            saved: store::load_definitions(&root_for_saved).unwrap_or_default(),
            loaded_name: None,
            loaded_note: None,
            pending_org: None,
            tests: text_field("Comma-separated test classes", window, cx),
            git_ref: text_field("Git ref, e.g. main", window, cx),
            naming: None,
            _org_subscription: org_subscription,
        };
        this.load_local(request.paths, cx);
        if let Some(org) = request.org {
            this.apply_org(org, window, cx);
        }
        if let Some(definition) = definition {
            this.apply_definition(definition, window, cx);
        }
        this.rebuild_menus(window, cx);
        this
    }

    fn load_local(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let dirs = self.package_dirs.clone();
        self.preselect_pending = !paths.is_empty();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let local = local_components(&root, &dirs).await?;
                    let modified = modified_components(&root, &dirs).await.unwrap_or_default();
                    let selected = if paths.is_empty() { Vec::new() } else { components_for_paths(&root, &paths).await? };
                    anyhow::Ok((local, modified, selected))
                })
                .await;
            this.update(cx, |this, cx| {
                match loaded {
                    Ok((local, modified, selected)) => {
                        this.local = Some(local);
                        this.modified = modified;
                        if this.preselect_pending && !selected.is_empty() {
                            this.preselect = selected;
                        }
                        this.rebuild_tree(cx);
                        this.load_server(false, cx);
                    }
                    Err(error) => this.error = Some(format!("{error}")),
                }
                cx.notify();
            })
            .log_err();
        })
        .detach();
    }

    fn selected_org(&self, cx: &App) -> Option<crate::org::Org> {
        self.org.read(cx).selected().cloned()
    }

    fn load_server(&mut self, force: bool, cx: &mut Context<Self>) {
        let (Some(org), Some(local)) = (self.selected_org(cx), self.local.clone()) else {
            return;
        };
        let state = state_dir();
        if !force && let Some(cache) = load_cache(&state, &org.username) {
            self.server = Some(cache.components);
            self.fetched_at = cache.fetched_at;
            self.from_cache = true;
            self.loading_server = false;
            self.rebuild_tree(cx);
            return;
        }
        self.loading_server = true;
        self.error = None;
        cx.notify();
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let username = org.username.clone();
            let fetched = cx
                .background_spawn(async move { server_components(&username, &root, &local).await })
                .await;
            this.update(cx, |this, cx| {
                this.loading_server = false;
                match fetched {
                    Ok(components) => {
                        let cache = Cache { fetched_at: now_secs(), components };
                        save_cache(&state, &org.username, &cache).log_err();
                        this.server = Some(cache.components);
                        this.fetched_at = cache.fetched_at;
                        this.from_cache = false;
                        this.rebuild_tree(cx);
                    }
                    Err(error) => this.error = Some(format!("{error}")),
                }
                cx.notify();
            })
            .log_err();
        })
        .detach();
    }

    fn rebuild_tree(&mut self, cx: &mut Context<Self>) {
        let local = self.local.clone().unwrap_or_default();
        let server = self.server.clone().unwrap_or_default();
        let checked: HashSet<Key> = self
            .tree
            .nodes
            .iter()
            .filter(|node| node.checked)
            .filter_map(|node| match &node.kind {
                NodeKind::Component { key, .. } => Some(key.clone()),
                _ => None,
            })
            .collect();
        let expanded: HashSet<String> = self
            .tree
            .nodes
            .iter()
            .filter(|node| node.expanded && matches!(node.kind, NodeKind::Type))
            .map(|node| node.label.clone())
            .collect();
        let root_name = self.root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        self.tree = Tree::new(&root_name, classify(&local, &server));
        for node in &mut self.tree.nodes {
            if matches!(node.kind, NodeKind::Type) && expanded.contains(&node.label) {
                node.expanded = true;
            }
        }
        self.tree.check_where(|key, _| checked.contains(key));
        if self.preselect_pending {
            self.preselect_pending = false;
            let preselect: HashSet<Key> = self.preselect.iter().cloned().collect();
            let types: HashSet<String> = preselect.iter().map(|key| key.0.clone()).collect();
            self.tree.check_where(|key, _| preselect.contains(key));
            for node in &mut self.tree.nodes {
                if matches!(node.kind, NodeKind::Type) && types.contains(&node.label) {
                    node.expanded = true;
                }
            }
            self.tree.reveal_checked(&mut self.filters);
            self.contents = if self.git_source() { Contents::GitDiff } else { Contents::Custom };
        }
        self.apply_contents();
        self.refresh_rows(cx);
    }

    fn apply_contents(&mut self) {
        match self.contents {
            Contents::Custom => {}
            Contents::Modified => {
                let modified: HashSet<Key> = self.modified.iter().cloned().collect();
                self.tree.check_where(|key, status| status != Status::ServerOnly && modified.contains(key));
            }
            Contents::GitDiff => {}
            Contents::All => {
                self.tree.clear_all();
                self.tree.set_all(true, &self.filters);
            }
        }
    }

    fn refresh_rows(&mut self, cx: &mut Context<Self>) {
        self.rows = self.tree.rows(&self.filters);
        cx.notify();
    }

    fn set_contents(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.contents = ALL_CONTENTS[index];
        self.apply_contents();
        self.rebuild_menus(window, cx);
        self.refresh_rows(cx);
    }

    fn rebuild_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let contents = ALL_CONTENTS.iter().position(|candidate| *candidate == self.contents).unwrap_or(0);
        self.contents_menu = Self::choice_menu(
            cx.entity().downgrade(),
            CONTENTS.iter().map(|label| label.to_string()).collect(),
            contents,
            Self::set_contents,
            window,
            cx,
        );
        self.test_menu = Self::choice_menu(
            cx.entity().downgrade(),
            TEST_LEVELS.iter().map(|label| label.to_string()).collect(),
            self.test_level,
            |this, index, window, cx| {
                this.test_level = index;
                this.rebuild_menus(window, cx);
            },
            window,
            cx,
        );
        self.saved_menu = Self::choice_menu(
            cx.entity().downgrade(),
            self.saved.iter().map(|definition| definition.name.clone()).collect(),
            self.saved.iter().position(|definition| Some(&definition.name) == self.loaded_name.as_ref()).unwrap_or(usize::MAX),
            Self::load_saved,
            window,
            cx,
        );
        self.source_menu = Self::choice_menu(
            cx.entity().downgrade(),
            self.package_dirs.clone(),
            self.source_root,
            |this, index, window, cx| {
                this.source_root = index;
                this.rebuild_menus(window, cx);
            },
            window,
            cx,
        );
        cx.notify();
    }

    fn choice_menu(
        this: WeakEntity<Self>,
        labels: Vec<String>,
        selected: usize,
        set: fn(&mut Self, usize, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ContextMenu> {
        ContextMenu::build(window, cx, move |mut menu, _, _| {
            for (index, label) in labels.iter().enumerate() {
                let this = this.clone();
                menu = menu.toggleable_entry(label.clone(), index == selected, IconPosition::Start, None, move |window, cx| {
                    this.update(cx, |this, cx| set(this, index, window, cx)).ok();
                });
            }
            menu
        })
    }

    fn confirm(&mut self, merge: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(org) = self.selected_org(cx) else {
            return;
        };
        let keys = self.tree.selected(&self.filters);
        if keys.is_empty() {
            return;
        }
        let source_root = self.package_dirs.get(self.source_root).cloned().unwrap_or_default();
        let mut on_done = None;
        let (title, job) = match (self.mode, merge) {
            (Mode::Deploy, _) => (
                if self.check_only { "Salesforce: Validate" } else { "Salesforce: Deploy" },
                Job::Deploy {
                    keys,
                    options: DeployOptions {
                        ignore_errors: self.ignore_errors,
                        ignore_warnings: self.ignore_warnings,
                        check_only: self.check_only,
                        test_level: (self.test_level > 0).then(|| TEST_LEVELS[self.test_level]),
                        tests: store::split_tests(&self.tests.read(cx).text(cx)),
                    },
                    username: org.username.clone(),
                },
            ),
            (Mode::Retrieve, false) => ("Salesforce: Retrieve", Job::Retrieve { keys, username: org.username.clone(), source_root }),
            (Mode::Retrieve, true) => ("Salesforce: Retrieve for Merge", Job::RetrieveForMerge { keys, username: org.username.clone(), source_root }),
        };
        if self.mode == Mode::Deploy {
            let name = self.loaded_name.clone().unwrap_or_else(|| store::AD_HOC.to_string());
            let org_name = org.alias.clone().unwrap_or_else(|| org.username.clone());
            on_done = Some(deployments::history_recorder(
                self.workspace.clone(),
                self.root.clone(),
                name,
                org_name,
                self.check_only,
                self.loaded_note.clone(),
            ));
        }
        start_job_then(self.workspace.clone(), self.root.clone(), title, job, on_done, window, cx);
        cx.emit(DismissEvent);
    }

    fn git_source(&self) -> bool {
        self.loaded_git
    }

    fn apply_org(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.org.update(cx, |org, cx| org.select(&name, window, cx));
        self.pending_org = (!selected).then_some(name);
    }

    fn apply_definition(&mut self, definition: store::Definition, window: &mut Window, cx: &mut Context<Self>) {
        self.ignore_errors = definition.options.ignore_errors;
        self.ignore_warnings = definition.options.ignore_warnings;
        self.check_only = definition.options.check_only;
        self.test_level = definition
            .options
            .test_level
            .as_deref()
            .and_then(|level| TEST_LEVELS.iter().position(|candidate| *candidate == level))
            .unwrap_or(0);
        set_field(&self.tests, &definition.options.tests.join(", "), window, cx);
        let since = match &definition.source {
            store::Source::GitDiff { since } => Some(since.clone()),
            store::Source::Fixed => None,
        };
        self.loaded_git = since.is_some();
        set_field(&self.git_ref, since.as_deref().unwrap_or_default(), window, cx);
        self.apply_org(definition.org.clone(), window, cx);
        self.preselect = definition.keys();
        self.preselect_pending = true;
        self.loaded_name = Some(definition.name.clone());
        self.loaded_note = definition.note.clone();
        if self.local.is_some() {
            self.rebuild_tree(cx);
        }
        self.rebuild_menus(window, cx);
    }

    fn load_saved(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(definition) = self.saved.get(index).cloned() {
            self.apply_definition(definition, window, cx);
        }
    }

    fn current_definition(&self, name: String, note: String, cx: &App) -> Option<store::Definition> {
        let org = self.selected_org(cx)?;
        let git_ref = self.git_ref.read(cx).text(cx).trim().to_string();
        let level = (self.test_level > 0).then(|| TEST_LEVELS[self.test_level].to_string());
        Some(store::Definition {
            name,
            org: org.alias.unwrap_or(org.username),
            components: self.tree.selected(&self.filters).iter().map(store::key_text).collect(),
            options: store::Options {
                ignore_errors: self.ignore_errors,
                ignore_warnings: self.ignore_warnings,
                check_only: self.check_only,
                test_level: level,
                tests: store::split_tests(&self.tests.read(cx).text(cx)),
            },
            source: if self.contents == Contents::GitDiff && !git_ref.is_empty() {
                store::Source::GitDiff { since: git_ref }
            } else {
                store::Source::Fixed
            },
            note: (!note.trim().is_empty()).then(|| note.trim().to_string()),
        })
    }

    fn start_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = text_field("Deployment name", window, cx);
        let note = text_field("Note after deploy (optional)", window, cx);
        set_field(&name, self.loaded_name.as_deref().unwrap_or_default(), window, cx);
        set_field(&note, self.loaded_note.as_deref().unwrap_or_default(), window, cx);
        window.focus(&name.focus_handle(cx), cx);
        self.naming = Some(Naming { name, note });
        cx.notify();
    }

    fn commit_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(naming) = &self.naming else {
            return;
        };
        let name = naming.name.read(cx).text(cx).trim().to_string();
        let note = naming.note.read(cx).text(cx);
        if name.is_empty() {
            return;
        }
        let Some(definition) = self.current_definition(name.clone(), note, cx) else {
            return;
        };
        let existing = store::load_definitions(&self.root).unwrap_or_default();
        if !store::exists(&existing, &name) {
            self.write_definition(definition, window, cx);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Overwrite saved deployment '{name}'?"),
            None,
            &["Overwrite", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.log_err() == Some(0) {
                this.update_in(cx, |this, window, cx| this.write_definition(definition, window, cx)).log_err();
            }
        })
        .detach();
    }

    fn write_definition(&mut self, definition: store::Definition, window: &mut Window, cx: &mut Context<Self>) {
        let mut all = store::load_definitions(&self.root).unwrap_or_default();
        self.loaded_name = Some(definition.name.clone());
        self.loaded_note = definition.note.clone();
        store::upsert(&mut all, definition);
        match store::save_definitions(&self.root, &all) {
            Ok(()) => {
                self.saved = store::load_definitions(&self.root).unwrap_or_default();
                self.naming = None;
                self.error = None;
                deployments::notify_changed(cx);
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        self.rebuild_menus(window, cx);
    }

    fn resolve_git(&mut self, cx: &mut Context<Self>) {
        let since = self.git_ref.read(cx).text(cx).trim().to_string();
        if since.is_empty() {
            return;
        }
        self.loaded_git = true;
        let (root, dirs) = (self.root.clone(), self.package_dirs.clone());
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move { changed_since(&root, &dirs, &since).await }).await;
            this.update(cx, |this, cx| {
                match found {
                    Ok(keys) => {
                        let changed: HashSet<Key> = keys.into_iter().collect();
                        this.tree.check_where(|key, status| status != Status::ServerOnly && changed.contains(key));
                        this.error = None;
                        this.refresh_rows(cx);
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            })
            .log_err();
        })
        .detach();
    }

    fn toggle_filter(&mut self, which: Status, cx: &mut Context<Self>) {
        match which {
            Status::LocalOnly => self.filters.local_only = !self.filters.local_only,
            Status::Both => self.filters.both = !self.filters.both,
            Status::ServerOnly => self.filters.server_only = !self.filters.server_only,
        }
        self.refresh_rows(cx);
    }

    fn render_row(&self, row: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let index = self.rows[row];
        let node = &self.tree.nodes[index];
        let state = to_toggle(self.tree.check_state(index, &self.filters));
        let (icon, color, is_leaf) = match &node.kind {
            NodeKind::Component { status, .. } => (IconName::File, status_color(*status), true),
            NodeKind::Type => (if node.expanded { IconName::FolderOpen } else { IconName::Folder }, Color::Default, false),
            NodeKind::Root => (IconName::FolderOpen, Color::Default, false),
        };
        let disclosure = if is_leaf {
            div().into_any_element()
        } else {
            IconButton::new(("sf-toggle", index), if node.expanded { IconName::ChevronDown } else { IconName::ChevronRight })
                .icon_size(IconSize::XSmall)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tree.toggle_expanded(index);
                    this.refresh_rows(cx);
                }))
                .into_any_element()
        };
        h_flex()
            .id(("sf-row", index))
            .h(px(ROW_HEIGHT))
            .w_full()
            .pl(px(row_indent(node.depth)))
            .gap_1()
            .items_center()
            .child(h_flex().w(px(DISCLOSURE_WIDTH)).flex_none().justify_center().child(disclosure))
            .child(Checkbox::new(("sf-check", index), state).on_click(cx.listener(move |this, _, _, cx| {
                this.tree.toggle(index, &this.filters);
                this.contents = Contents::Custom;
                cx.notify();
            })))
            .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
            .child(Label::new(node.label.clone()).color(color))
            .into_any_element()
    }

    fn filter_checkbox(&self, id: &'static str, label: &'static str, status: Status, cx: &mut Context<Self>) -> impl IntoElement {
        let on = match status {
            Status::LocalOnly => self.filters.local_only,
            Status::Both => self.filters.both,
            Status::ServerOnly => self.filters.server_only,
        };
        Checkbox::new(id, if on { ToggleState::Selected } else { ToggleState::Unselected })
            .label(label)
            .label_color(status_color(status))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_filter(status, cx)))
    }

    fn option_checkbox(
        id: &'static str,
        label: &'static str,
        on: bool,
        set: fn(&mut Self, bool),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Checkbox::new(id, if on { ToggleState::Selected } else { ToggleState::Unselected })
            .label(label)
            .on_click(cx.listener(move |this, state: &ToggleState, _, cx| {
                set(this, state.selected());
                cx.notify();
            }))
    }

    fn footer_note(&self, cx: &App) -> SharedString {
        let alias = self
            .selected_org(cx)
            .map(|org| org.alias.unwrap_or(org.username))
            .unwrap_or_default();
        if let Some(error) = &self.error {
            error.clone().into()
        } else if self.loading_server {
            format!("Loading server metadata for connection '{alias}'…").into()
        } else if self.server.is_none() {
            "Select a connection to compare with the server.".into()
        } else {
            let age = age_label(now_secs(), self.fetched_at);
            let prefix = if self.from_cache { "Using cached metadata" } else { "Fetched metadata" };
            format!("{prefix} for connection '{alias}' from {age}.").into()
        }
    }
}

fn row_indent(depth: usize) -> f32 {
    8. + depth as f32 * DISCLOSURE_WIDTH
}

fn tree_box_height(row_count: usize, window_height: f32) -> f32 {
    (row_count.max(3) as f32 * ROW_HEIGHT + 2.).min(window_height * 0.6)
}

impl Render for ScopeModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.mode;
        let tree_height = tree_box_height(self.rows.len(), f32::from(window.viewport_size().height));
        let (title, confirm_label) = match mode {
            Mode::Deploy => ("Select Deployment Scope", "Deploy"),
            Mode::Retrieve => ("Select Retrieval Scope", "Retrieve"),
        };
        let border = cx.theme().colors().border;
        let contents_label = CONTENTS[ALL_CONTENTS.iter().position(|candidate| *candidate == self.contents).unwrap_or(0)];
        let can_confirm = self.selected_org(cx).is_some() && !self.tree.selected(&self.filters).is_empty();
        let labeled = |label: &'static str, control: gpui::AnyElement| {
            h_flex().gap_2().items_center().child(div().min_w(px(90.)).child(Label::new(label).color(Color::Muted))).child(control)
        };
        let border_color = border;
        let field = |editor: &Entity<Editor>, width: f32| {
            div().w(px(width)).px_2().py_0p5().border_1().border_color(border_color).rounded_sm().child(editor.clone())
        };
        let mut options = h_flex().gap_4().items_center();
        if mode == Mode::Deploy {
            options = options
                .child(Self::option_checkbox("sf-ignore-errors", "Ignore Errors", self.ignore_errors, |this, on| this.ignore_errors = on, cx))
                .child(Self::option_checkbox("sf-ignore-warnings", "Ignore Warnings", self.ignore_warnings, |this, on| this.ignore_warnings = on, cx))
                .child(Self::option_checkbox("sf-check-only", "Check Only", self.check_only, |this, on| this.check_only = on, cx));
        } else {
            options = options
                .child(Label::new("Source root for unmatched retrieved files:").color(Color::Muted))
                .child(
                    DropdownMenu::new(
                        "sf-source-root",
                        self.package_dirs.get(self.source_root).cloned().unwrap_or_default(),
                        self.source_menu.clone(),
                    )
                    .style(DropdownStyle::Outlined)
                    .trigger_size(ButtonSize::Compact),
                );
        }
        let toolbar = h_flex()
            .gap_1()
            .items_center()
            .child(IconButton::new("sf-refresh", IconName::ArrowCircle).tooltip(Tooltip::text("Refresh")).on_click(cx.listener(
                |this, _, _, cx| {
                    let paths = Vec::new();
                    this.load_local(paths, cx);
                },
            )))
            .child(IconButton::new("sf-expand", IconName::ExpandVertical).tooltip(Tooltip::text("Expand all")).on_click(cx.listener(
                |this, _, _, cx| {
                    this.tree.set_expanded_all(true);
                    this.refresh_rows(cx);
                },
            )))
            .child(IconButton::new("sf-collapse", IconName::ChevronDownUp).tooltip(Tooltip::text("Collapse all")).on_click(cx.listener(
                |this, _, _, cx| {
                    this.tree.set_expanded_all(false);
                    this.refresh_rows(cx);
                },
            )))
            .child(IconButton::new("sf-all", IconName::CheckDouble).tooltip(Tooltip::text("Select all")).on_click(cx.listener(
                |this, _, _, cx| {
                    this.tree.set_all(true, &this.filters);
                    this.contents = Contents::Custom;
                    cx.notify();
                },
            )))
            .child(IconButton::new("sf-none", IconName::XCircle).tooltip(Tooltip::text("Select none")).on_click(cx.listener(
                |this, _, _, cx| {
                    this.tree.set_all(false, &this.filters);
                    this.contents = Contents::Custom;
                    cx.notify();
                },
            )))
            .child(div().w(px(16.)))
            .child(self.filter_checkbox("sf-f-local", "Local Only", Status::LocalOnly, cx))
            .child(self.filter_checkbox("sf-f-both", "Local + Server", Status::Both, cx))
            .child(self.filter_checkbox("sf-f-server", "Server Only", Status::ServerOnly, cx));
        let tree = uniform_list(
            "sf-scope-tree",
            self.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| range.map(|row| this.render_row(row, cx)).collect::<Vec<_>>()),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let buttons = match mode {
            Mode::Deploy => h_flex().gap_2().child(
                Button::new("sf-confirm", confirm_label)
                    .style(ButtonStyle::Filled)
                    .disabled(!can_confirm)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm(false, window, cx))),
            ),
            Mode::Retrieve => h_flex()
                .gap_2()
                .child(
                    Button::new("sf-confirm", confirm_label)
                        .disabled(!can_confirm)
                        .on_click(cx.listener(|this, _, window, cx| this.confirm(false, window, cx))),
                )
                .child(
                    Button::new("sf-merge", "Retrieve for Merge")
                        .style(ButtonStyle::Filled)
                        .disabled(!can_confirm)
                        .on_click(cx.listener(|this, _, window, cx| this.confirm(true, window, cx))),
                ),
        };
        v_flex()
            .key_context("SalesforceScope")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .elevation_3(cx)
            .w(px(DIALOG_WIDTH))
            .max_w(gpui::relative(0.95))
            .p_3()
            .gap_1()
            .child(Headline::new(title).size(HeadlineSize::Small))
            .child(labeled("Connection:", div().w(px(520.)).child(self.org.clone()).into_any_element()))
            .children((mode == Mode::Deploy).then(|| {
                let can_save = self.selected_org(cx).is_some()
                    && (self.contents == Contents::GitDiff || !self.tree.selected(&self.filters).is_empty());
                labeled(
                    "Saved:",
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            DropdownMenu::new(
                                "sf-saved",
                                self.loaded_name.clone().unwrap_or_else(|| "<None>".to_string()),
                                self.saved_menu.clone(),
                            )
                            .style(DropdownStyle::Outlined)
                            .trigger_size(ButtonSize::Compact),
                        )
                        .child(
                            Button::new("sf-save-as", "Save as…")
                                .disabled(!can_save)
                                .on_click(cx.listener(|this, _, window, cx| this.start_naming(window, cx))),
                        )
                        .into_any_element(),
                )
            }))
            .children(self.naming.as_ref().map(|naming| {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().min_w(px(90.)).child(Label::new("Save as:").color(Color::Muted)))
                    .child(field(&naming.name, 240.))
                    .child(field(&naming.note, 300.))
                    .child(
                        Button::new("sf-save-commit", "Save")
                            .style(ButtonStyle::Filled)
                            .on_click(cx.listener(|this, _, window, cx| this.commit_save(window, cx))),
                    )
                    .child(Button::new("sf-save-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                        this.naming = None;
                        cx.notify();
                    })))
            }))
            .child(labeled(
                "Contents:",
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        DropdownMenu::new("sf-contents", contents_label, self.contents_menu.clone())
                            .style(DropdownStyle::Outlined)
                            .trigger_size(ButtonSize::Compact),
                    )
                    .children((self.contents == Contents::GitDiff).then(|| field(&self.git_ref, 200.)))
                    .children((self.contents == Contents::GitDiff).then(|| {
                        Button::new("sf-resolve", "Resolve").on_click(cx.listener(|this, _, _, cx| this.resolve_git(cx)))
                    }))
                    .into_any_element(),
            ))
            .child(options)
            .children((mode == Mode::Deploy).then(|| {
                v_flex()
                    .gap_1()
                    .child(labeled(
                        "Test Level",
                        DropdownMenu::new("sf-test-level", TEST_LEVELS[self.test_level], self.test_menu.clone())
                            .style(DropdownStyle::Outlined)
                            .trigger_size(ButtonSize::Compact)
                            .into_any_element(),
                    ))
                    .children((self.test_level == SPECIFIED_TESTS_LEVEL).then(|| {
                        div()
                            .w_full()
                            .px_2()
                            .py_0p5()
                            .border_1()
                            .border_color(border_color)
                            .rounded_sm()
                            .child(self.tests.clone())
                    }))
            }))
            .child(toolbar)
            .child(div().h(px(tree_height)).border_1().border_color(border).rounded_sm().child(tree))
            .child(
                h_flex()
                    .gap_3()
                    .child(Label::new("Legend").color(Color::Muted))
                    .child(Label::new("Local Only").color(Color::Created))
                    .child(Label::new("Local + Server").color(Color::Info))
                    .child(Label::new("Server Only").color(Color::Deleted)),
            )
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Label::new(self.footer_note(cx)).color(Color::Muted).size(LabelSize::Small))
                            .child(
                                Button::new("sf-update", "⟳ Update now")
                                    .style(ButtonStyle::Subtle)
                                    .label_size(LabelSize::Small)
                                    .disabled(self.loading_server)
                                    .on_click(cx.listener(|this, _, _, cx| this.load_server(true, cx))),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Button::new("sf-cancel", "Cancel").on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))))
                            .child(buttons),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_deploy_on_save_label_names_the_component_without_extensions() {
        assert_eq!(component_label(std::path::Path::new("/p/classes/Foo.cls")), "Foo");
        assert_eq!(component_label(std::path::Path::new("/p/classes/Foo.cls-meta.xml")), "Foo");
        assert_eq!(component_label(std::path::Path::new("/p/lwc/bar/bar.js")), "bar");
    }

    #[test]
    fn a_tree_row_is_20px_high_and_each_level_indents_16px() {
        assert_eq!(ROW_HEIGHT, 20.);
        assert_eq!(DISCLOSURE_WIDTH, 16.);
        assert_eq!(row_indent(0), 8.);
        assert_eq!(row_indent(2), 40.);
    }

    #[test]
    fn the_dialog_is_no_wider_than_860px() {
        assert!(DIALOG_WIDTH <= 860.);
    }

    #[test]
    fn the_tree_box_follows_the_row_count_with_the_row_height() {
        assert_eq!(tree_box_height(10, 2000.), 10. * ROW_HEIGHT + 2.);
        assert_eq!(tree_box_height(0, 2000.), 3. * ROW_HEIGHT + 2.);
    }

    #[test]
    fn the_tree_box_is_capped_at_60_percent_of_the_window() {
        assert_eq!(tree_box_height(1000, 500.), 300.);
    }

    #[test]
    fn the_same_window_shows_more_rows_than_with_the_old_24px_rows() {
        let rows_shown = |row_height: f32| (tree_box_height(1000, 800.) - 2.) / row_height;
        assert!(rows_shown(ROW_HEIGHT) > rows_shown(24.));
    }
}
