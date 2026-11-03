use crate::org::{Org, OrgBroadcast, load_orgs, org_broadcast};
use crate::panel_kit::working_directory;
use gpui::{Context, Entity, EventEmitter, IntoElement, Render, Window};
use project::Project;
use ui::{ButtonSize, ContextMenu, DropdownMenu, DropdownStyle, IconPosition, prelude::*};
use util::ResultExt;

pub enum OrgSelectorEvent {
    LoadFailed(String),
    Changed,
}

pub struct OrgSelector {
    id: &'static str,
    project: Entity<Project>,
    orgs: Vec<Org>,
    selected: Option<usize>,
    menu: Entity<ContextMenu>,
    _default_subscription: gpui::Subscription,
}

impl EventEmitter<OrgSelectorEvent> for OrgSelector {}

impl OrgSelector {
    pub fn new(
        id: &'static str,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let menu = ContextMenu::build(window, cx, |menu, _, _| menu);
        let broadcaster = org_broadcast(cx);
        let default_subscription = cx.subscribe_in(&broadcaster, window, |this, _, event, window, cx| {
            let OrgBroadcast::DefaultChanged(username) = event else {
                return;
            };
            if let Some(index) = this.orgs.iter().position(|org| &org.username == username) {
                this.selected = Some(index);
                this.rebuild_menu(window, cx);
                cx.emit(OrgSelectorEvent::Changed);
            }
        });
        let mut this = Self {
            id,
            project,
            orgs: Vec::new(),
            selected: None,
            menu,
            _default_subscription: default_subscription,
        };
        this.reload(window, cx);
        this
    }

    pub fn selected(&self) -> Option<&Org> {
        self.selected.and_then(|index| self.orgs.get(index))
    }

    pub fn select(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(index) = self
            .orgs
            .iter()
            .position(|org| org.username == name || org.alias.as_deref() == Some(name))
        else {
            return false;
        };
        self.selected = Some(index);
        self.rebuild_menu(window, cx);
        cx.emit(OrgSelectorEvent::Changed);
        true
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = working_directory(&self.project, cx);
        cx.spawn_in(window, async move |this, cx| {
            let listed = cx.background_spawn(async move { load_orgs(&cwd).await }).await;
            this.update_in(cx, |this, window, cx| match listed {
                Ok(list) => {
                    this.orgs = list.orgs;
                    this.selected = list.default;
                    this.rebuild_menu(window, cx);
                    cx.emit(OrgSelectorEvent::Changed);
                }
                Err(error) => cx.emit(OrgSelectorEvent::LoadFailed(format!(
                    "Could not list orgs: {error}"
                ))),
            })
            .log_err();
        })
        .detach();
    }

    fn rebuild_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let selected = self.selected;
        let orgs = self.orgs.clone();
        self.menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
            for (index, org) in orgs.iter().enumerate() {
                let this = this.clone();
                menu = menu.toggleable_entry(
                    org.label(),
                    selected == Some(index),
                    IconPosition::Start,
                    None,
                    move |window, cx| {
                        this.update(cx, |this, cx| {
                            this.selected = Some(index);
                            this.rebuild_menu(window, cx);
                            cx.emit(OrgSelectorEvent::Changed);
                        })
                        .ok();
                    },
                );
            }
            menu
        });
        cx.notify();
    }
}

impl Render for OrgSelector {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let label = self
            .selected()
            .map(Org::label)
            .unwrap_or_else(|| "<Select org>".to_string());
        h_flex().w_full().px_2().py_1().child(
            DropdownMenu::new(self.id, label, self.menu.clone())
                .style(DropdownStyle::Outlined)
                .trigger_size(ButtonSize::Compact)
                .full_width(true),
        )
    }
}
