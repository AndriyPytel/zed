use std::collections::HashMap;

use gpui::{App, Global, SharedString, SystemNotification};
use util::ResultExt as _;
use workspace::{MultiWorkspace, Toast, notifications::NotificationId};

pub(crate) struct AuthorizationDeniedToast;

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
    cx.on_system_notification_authorization_denied(show_authorization_denied_toast);
}

fn show_authorization_denied_toast(cx: &mut App) {
    let window = cx
        .active_window()
        .and_then(|window| window.downcast::<MultiWorkspace>())
        .or_else(|| {
            cx.windows()
                .into_iter()
                .find_map(|window| window.downcast::<MultiWorkspace>())
        });
    let Some(window) = window else {
        return;
    };
    window
        .update(cx, |multi_workspace, _window, cx| {
            multi_workspace.workspace().update(cx, |workspace, cx| {
                workspace.show_toast(
                    Toast::new(
                        NotificationId::unique::<AuthorizationDeniedToast>(),
                        "System notifications are off for Zed: allow them in System Settings > Notifications",
                    ),
                    cx,
                );
            });
        })
        .log_err();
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
