use crate::open_org::open_org_page;
use crate::org::{Org, OrgBroadcast, load_orgs, org_broadcast};
use crate::panel_kit::working_directory;
use crate::sf::run_sf;
use gpui::{App, Context, Entity, IntoElement, Render, WeakEntity, Window};
use project::Project;
use ui::{
    Button, ButtonCommon, ButtonStyle, ContextMenu, ContextMenuEntry, PopoverMenu, PopoverMenuHandle,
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
        let submenus = org_submenus(&self.orgs, self.default);
        let orgs = self.orgs.clone();
        self.menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
            for (index, submenu) in submenus.iter().cloned().enumerate() {
                let this = this.clone();
                let username = orgs[index].username.clone();
                let label = submenu.label.clone();
                let icon = submenu.icon;
                let build = move |mut submenu_menu: ContextMenu, _: &mut Window, _: &mut Context<ContextMenu>| {
                    for entry in submenu.entries.iter() {
                        let this = this.clone();
                        let username = username.clone();
                        let action = entry.action;
                        let item = ContextMenuEntry::new(entry.label.clone())
                            .icon(entry.icon)
                            .icon_color(if entry.checked { Color::Accent } else { Color::Muted })
                            .handler(move |window, cx| match action {
                                OrgAction::SetDefault => {
                                    this.update(cx, |this, cx| this.make_default(index, window, cx)).ok();
                                }
                                OrgAction::OpenInBrowser => {
                                    this.update(cx, |this, cx| this.open_in_browser(index, cx)).ok();
                                }
                                OrgAction::Retrieve => window.dispatch_action(
                                    Box::new(zed_actions::salesforce::RetrieveFromOrg { org: username.clone() }),
                                    cx,
                                ),
                                OrgAction::Deploy => window.dispatch_action(
                                    Box::new(zed_actions::salesforce::DeployToOrg { org: username.clone() }),
                                    cx,
                                ),
                            });
                        submenu_menu = submenu_menu.item(item);
                    }
                    submenu_menu
                };
                menu = match icon {
                    Some(icon) => menu.submenu_with_icon(label, icon, build),
                    None => menu.submenu(label, build),
                };
            }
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum OrgAction {
    SetDefault,
    OpenInBrowser,
    Retrieve,
    Deploy,
}

#[derive(Clone, Debug, PartialEq)]
struct OrgEntry {
    action: OrgAction,
    label: String,
    icon: IconName,
    checked: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct OrgSubmenu {
    label: String,
    icon: Option<IconName>,
    entries: Vec<OrgEntry>,
}

fn org_submenus(orgs: &[Org], default: Option<usize>) -> Vec<OrgSubmenu> {
    orgs.iter()
        .enumerate()
        .map(|(index, org)| {
            let is_default = default == Some(index);
            let name = org.alias.clone().unwrap_or_else(|| org.username.clone());
            let entry = |action, label: String, icon| OrgEntry { action, label, icon, checked: false };
            OrgSubmenu {
                label: org.label(),
                icon: is_default.then_some(IconName::Check),
                entries: vec![
                    OrgEntry {
                        checked: is_default,
                        ..entry(OrgAction::SetDefault, "Set as Default".into(), IconName::Check)
                    },
                    entry(OrgAction::OpenInBrowser, "Open in Browser".into(), IconName::ArrowUpRight),
                    entry(OrgAction::Retrieve, format!("Retrieve from {name}…"), IconName::Download),
                    entry(OrgAction::Deploy, format!("Deploy to {name}…"), IconName::ArrowUp),
                ],
            }
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn org(alias: Option<&str>, username: &str) -> Org {
        Org { alias: alias.map(str::to_string), username: username.to_string(), instance_url: None }
    }

    fn two_orgs() -> Vec<Org> {
        vec![org(Some("dev"), "dev@example.com"), org(None, "qa@example.com")]
    }

    #[test]
    fn every_org_gets_one_submenu_with_four_entries_that_each_have_an_icon() {
        let submenus = org_submenus(&two_orgs(), Some(0));
        assert_eq!(submenus.len(), 2);
        assert_eq!(submenus[0].label, "DX dev (dev@example.com)");
        for submenu in &submenus {
            let labels: Vec<&str> = submenu.entries.iter().map(|entry| entry.label.as_str()).collect();
            let name = if submenu.label.contains("dev") { "dev" } else { "qa@example.com" };
            assert_eq!(
                labels,
                ["Set as Default", "Open in Browser", &format!("Retrieve from {name}…"), &format!("Deploy to {name}…")]
            );
            let actions: Vec<OrgAction> = submenu.entries.iter().map(|entry| entry.action).collect();
            assert_eq!(
                actions,
                [OrgAction::SetDefault, OrgAction::OpenInBrowser, OrgAction::Retrieve, OrgAction::Deploy]
            );
        }
    }

    #[test]
    fn only_the_default_org_carries_a_check_icon_and_a_checked_set_as_default() {
        let submenus = org_submenus(&two_orgs(), Some(1));
        assert_eq!(submenus[0].icon, None);
        assert_eq!(submenus[1].icon, Some(IconName::Check));
        assert!(!submenus[0].entries[0].checked);
        assert!(submenus[1].entries[0].checked);
        assert!(submenus.iter().flat_map(|submenu| &submenu.entries).skip(1).step_by(4).all(|entry| !entry.checked));
    }

    #[test]
    fn without_a_default_no_submenu_is_marked() {
        let submenus = org_submenus(&two_orgs(), None);
        assert!(submenus.iter().all(|submenu| submenu.icon.is_none()));
        assert!(submenus.iter().flat_map(|submenu| &submenu.entries).all(|entry| !entry.checked));
    }
}
