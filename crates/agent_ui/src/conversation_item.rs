use crate::{AgentPanel, ConversationView, ThreadId, conversation_view::RootThreadUpdated};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString,
    Subscription, WeakEntity, Window,
};
use ui::{Icon, IconName, prelude::*};
use workspace::item::{Item, ItemEvent};

pub struct ConversationItem {
    conversation_view: Entity<ConversationView>,
    panel: WeakEntity<AgentPanel>,
    _subscriptions: [Subscription; 2],
}

impl ConversationItem {
    pub fn new(
        conversation_view: Entity<ConversationView>,
        panel: WeakEntity<AgentPanel>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.subscribe(&conversation_view, |_, _, _: &RootThreadUpdated, cx| {
                cx.emit(ItemEvent::UpdateTab);
            }),
            cx.observe(&conversation_view, |_, _, cx| {
                cx.emit(ItemEvent::UpdateTab);
                cx.notify();
            }),
        ];
        Self {
            conversation_view,
            panel,
            _subscriptions: subscriptions,
        }
    }

    pub fn thread_id(&self, cx: &App) -> ThreadId {
        self.conversation_view.read(cx).thread_id
    }

    pub fn conversation_view(&self) -> &Entity<ConversationView> {
        &self.conversation_view
    }
}

impl EventEmitter<ItemEvent> for ConversationItem {}

impl Focusable for ConversationItem {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.conversation_view.read(cx).focus_handle(cx)
    }
}

impl Item for ConversationItem {
    type Event = ItemEvent;

    fn to_item_events(event: &ItemEvent, f: &mut dyn FnMut(ItemEvent)) {
        f(*event)
    }

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        util::truncate_and_trailoff(&self.conversation_view.read(cx).title(cx), 30).into()
    }

    fn tab_tooltip_text(&self, cx: &App) -> Option<SharedString> {
        Some(self.conversation_view.read(cx).title(cx))
    }

    fn tab_icon(&self, _window: &Window, _cx: &App) -> Option<Icon> {
        Some(Icon::new(IconName::ZedAssistant))
    }

    fn include_in_nav_history() -> bool {
        false
    }

    fn can_split(&self) -> bool {
        false
    }

    fn on_removed(&self, cx: &mut Context<Self>) {
        let thread_id = self.thread_id(cx);
        self.panel
            .update(cx, |panel, cx| panel.release_hosted_thread(thread_id, cx))
            .ok();
    }
}

impl Render for ConversationItem {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title_editor = self
            .conversation_view
            .read(cx)
            .active_thread()
            .map(|thread| thread.read(cx).title_editor.clone());

        v_flex()
            .size_full()
            .key_context("AgentPanel")
            .children(title_editor)
            .child(self.conversation_view.clone())
    }
}
