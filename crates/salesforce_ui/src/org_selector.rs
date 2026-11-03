use crate::org::{Org, load_orgs};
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
        let mut this = Self {
            id,
            project,
            orgs: Vec::new(),
            selected: None,
            menu,
        };
        this.reload(window, cx);
        this
    }

    pub fn selected(&self) -> Option<&Org> {
        self.selected.and_then(|index| self.orgs.get(index))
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
