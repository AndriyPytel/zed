use std::collections::HashMap;

use gpui::{App, Global, SharedString, SystemNotification};

#[derive(Default)]
struct SystemNotificationRegistry {
    on_click: HashMap<SharedString, Box<dyn FnOnce(&mut App)>>,
}

impl Global for SystemNotificationRegistry {}

pub fn init(cx: &mut App) {
    cx.default_global::<SystemNotificationRegistry>();
    cx.on_system_notification_response(|response, cx| {
        let on_click = cx
            .default_global::<SystemNotificationRegistry>()
            .on_click
            .remove(&response.tag);
        if let Some(on_click) = on_click {
            on_click(cx);
        }
    });
}

pub fn show(
    tag: SharedString,
    title: SharedString,
    body: SharedString,
    on_click: impl FnOnce(&mut App) + 'static,
    cx: &mut App,
) {
    cx.default_global::<SystemNotificationRegistry>()
        .on_click
        .insert(tag.clone(), Box::new(on_click));
    cx.show_system_notification(SystemNotification {
        tag,
        title,
        body,
        actions: Vec::new(),
    });
}

pub fn dismiss(tag: &SharedString, cx: &mut App) {
    cx.default_global::<SystemNotificationRegistry>()
        .on_click
        .remove(tag);
    cx.dismiss_system_notification(tag);
}
