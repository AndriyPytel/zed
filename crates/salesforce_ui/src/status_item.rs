use crate::open_org::open_org_page;
use crate::org::{Org, OrgBroadcast, load_orgs, org_broadcast};
use crate::panel_kit::working_directory;
use crate::sf::run_sf;
use gpui::{App, Context, Entity, IntoElement, Render, WeakEntity, Window};
use project::Project;
use ui::{
    Button, ButtonCommon, ButtonStyle, ContextMenu, IconPosition, PopoverMenu, PopoverMenuHandle,
    Tooltip, prelude::*,
};
use util::{ResultExt, rel_path::RelPath};
use workspace::{HideStatusItem, StatusItemView, Workspace, item::ItemHandle};

pub struct SalesforceStatusItem {
    project: Entity<Project>,
    workspace: WeakEntity<Workspace>,
    orgs: Vec<Org>,
    default: Option<usize>,
    menu: Entity<ContextMenu>,
    handle: PopoverMenuHandle<ContextMenu>,
    loading: bool,
    loaded: bool,
}

impl SalesforceStatusItem {
    pub fn new(project: Entity<Project>, workspace: WeakEntity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let menu = ContextMenu::build(window, cx, |menu, _, _| menu);
        Self {
            project,
            workspace,
            orgs: Vec::new(),
            default: None,
            menu,
            handle: PopoverMenuHandle::default(),
            loading: false,
            loaded: false,
        }
    }

    fn is_sfdx_project(&self, cx: &App) -> bool {
        self.project.read(cx).visible_worktrees(cx).any(|worktree| {
            worktree
                .read(cx)
                .entry_for_path(RelPath::from_unix_str("sfdx-project.json").unwrap())
                .is_some()
        })
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        let cwd = working_directory(&self.project, cx);
        cx.spawn_in(window, async move |this, cx| {
            let listed = cx.background_spawn(async move { load_orgs(&cwd).await }).await;
            this.update_in(cx, |this, window, cx| {
                this.loading = false;
                this.loaded = true;
                if let Some(list) = listed.log_err() {
                    this.orgs = list.orgs;
                    this.default = list.default;
                }
                this.rebuild_menu(window, cx);
            })
            .log_err();
        })
        .detach();
    }

    fn make_default(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(org) = self.orgs.get(index).cloned() else {
            return;
        };
        let name = org.alias.clone().unwrap_or_else(|| org.username.clone());
        let cwd = working_directory(&self.project, cx);
        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_spawn(async move { run_sf(&["config", "set", "target-org", &name], &cwd).await })
                .await;
            this.update_in(cx, |this, window, cx| {
                if outcome.log_err().is_some() {
                    this.default = Some(index);
                    org_broadcast(cx).update(cx, |_, cx| cx.emit(OrgBroadcast::DefaultChanged(org.username.clone())));
                }
                this.rebuild_menu(window, cx);
            })
            .log_err();
        })
        .detach();
    }

    fn open_in_browser(&self, index: usize, cx: &mut App) {
        if let Some(org) = self.orgs.get(index) {
            let cwd = working_directory(&self.project, cx);
            open_org_page(org.clone(), "/lightning/page/home".into(), cwd, self.workspace.clone(), cx);
        }
    }

    fn rebuild_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let orgs = self.orgs.clone();
        let default = self.default;
        self.menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
            if let Some(index) = default {
                let name = orgs[index].alias.clone().unwrap_or_else(|| orgs[index].username.clone());
                let weak = this.clone();
                menu = menu
                    .entry(format!("Open {name} in Browser"), None, move |_, cx| {
                        weak.update(cx, |this, cx| this.open_in_browser(index, cx)).ok();
                    })
                    .separator();
            }
            for (index, org) in orgs.iter().enumerate() {
                let weak = this.clone();
                menu = menu.toggleable_entry(
                    org.label(),
                    default == Some(index),
                    IconPosition::Start,
                    None,
                    move |window, cx| {
                        weak.update(cx, |this, cx| this.make_default(index, window, cx)).ok();
                    },
                );
            }
            let weak = this.clone();
            let browser_orgs = orgs.clone();
            menu = menu.separator().submenu("Open in Browser", move |mut submenu, _, _| {
                for (index, org) in browser_orgs.iter().enumerate() {
                    let weak: WeakEntity<Self> = weak.clone();
                    submenu = submenu.entry(org.label(), None, move |_, cx| {
                        weak.update(cx, |this, cx| this.open_in_browser(index, cx)).ok();
                    });
                }
                submenu
            });
            let weak = this.clone();
            menu.separator()
                .action("Configure Logging…", Box::new(crate::ConfigureLogging))
                .entry("Refresh", None, move |window, cx| {
                weak.update(cx, |this, cx| this.reload(window, cx)).ok();
            })
        });
        cx.notify();
    }
}

impl Render for SalesforceStatusItem {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_sfdx_project(cx) {
            return div().into_any_element();
        }
        if !self.loaded && !self.loading {
            self.reload(window, cx);
        }
        let label = self
            .default
            .and_then(|index| self.orgs.get(index))
            .map(|org| org.alias.clone().unwrap_or_else(|| org.username.clone()))
            .unwrap_or_else(|| "<no org>".to_string());
        let menu = self.menu.clone();
        PopoverMenu::new("salesforce-org-menu")
            .menu(move |_, _| Some(menu.clone()))
            .anchor(gpui::Anchor::BottomLeft)
            .with_handle(self.handle.clone())
            .trigger_with_tooltip(
                Button::new("salesforce-org", label)
                    .start_icon(Icon::new(IconName::Server).size(IconSize::Small))
                    .label_size(LabelSize::Small)
                    .style(ButtonStyle::Subtle),
                Tooltip::text("Salesforce Org"),
            )
            .into_any_element()
    }
}

impl StatusItemView for SalesforceStatusItem {
    fn set_active_pane_item(&mut self, _: Option<&dyn ItemHandle>, _: &mut Window, _: &mut Context<Self>) {}

    fn hide_setting(&self, _: &App) -> Option<HideStatusItem> {
        None
    }
}
