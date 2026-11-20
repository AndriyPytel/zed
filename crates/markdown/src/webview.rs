use std::collections::HashMap;
use std::ptr::NonNull;

use gpui::{Bounds, Entity, Pixels, Window, px};
use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use raw_window_handle::{
    AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle,
};

use crate::Markdown;
use crate::html::html_parser::WebViewContent;

struct Container(NonNull<std::ffi::c_void>);

impl HasWindowHandle for Container {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let raw = RawWindowHandle::AppKit(AppKitWindowHandle::new(self.0));
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

/// A WKWebView inside a clipping container view that is a subview of the window's content view.
struct NativeWebView {
    parent: *mut AnyObject,
    container: Retained<AnyObject>,
    webview: wry::WebView,
}

impl NativeWebView {
    fn new(window: &Window, content: &WebViewContent) -> Option<Self> {
        let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
            return None;
        };
        let parent = handle.ns_view.as_ptr() as *mut AnyObject;
        let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1., 1.));
        let container: Retained<AnyObject> = unsafe {
            let alloc: *mut AnyObject = msg_send![class!(NSView), alloc];
            let view: *mut AnyObject = msg_send![alloc, initWithFrame: frame];
            Retained::from_raw(view)?
        };
        unsafe {
            let _: () = msg_send![&*container, setWantsLayer: true];
            let layer: *mut AnyObject = msg_send![&*container, layer];
            let _: () = msg_send![layer, setMasksToBounds: true];
            let _: () = msg_send![parent, addSubview: &*container];
        }
        let ptr = NonNull::new(Retained::as_ptr(&container) as *mut _)?;
        let builder = wry::WebViewBuilder::new();
        let builder = match content {
            WebViewContent::Url(url) => builder.with_url(url.as_ref()),
            WebViewContent::InlineHtml(html) => builder.with_html(html.as_ref()),
        };
        let webview = match builder.build_as_child(&Container(ptr)) {
            Ok(webview) => webview,
            Err(error) => {
                log::error!("failed to create webview: {error}");
                unsafe {
                    let _: () = msg_send![&*container, removeFromSuperview];
                }
                return None;
            }
        };
        Some(Self {
            parent,
            container,
            webview,
        })
    }

    fn hide(&self) {
        unsafe {
            let _: () = msg_send![&*self.container, setHidden: true];
        }
    }

    /// `rect` is the full element, `clip` its visible part; both window-relative logical pixels.
    fn place(&self, rect: Bounds<Pixels>, clip: Bounds<Pixels>) {
        let parent_bounds: NSRect = unsafe { msg_send![self.parent, bounds] };
        let flipped: bool = unsafe { msg_send![self.parent, isFlipped] };
        let (x, y) = (f32::from(clip.origin.x) as f64, f32::from(clip.origin.y) as f64);
        let (w, h) = (
            f32::from(clip.size.width) as f64,
            f32::from(clip.size.height) as f64,
        );
        let y = if flipped {
            y
        } else {
            parent_bounds.size.height - (y + h)
        };
        unsafe {
            let frame = NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
            let _: () = msg_send![&*self.container, setFrame: frame];
            let _: () = msg_send![&*self.container, setHidden: false];
        }
        let dx = f32::from(clip.origin.x - rect.origin.x) as f64;
        let dy = f32::from(clip.origin.y - rect.origin.y) as f64;
        let _ = self.webview.set_bounds(wry::Rect {
            position: wry::dpi::LogicalPosition::new(-dx, -dy).into(),
            size: wry::dpi::LogicalSize::new(
                f32::from(rect.size.width) as f64,
                f32::from(rect.size.height) as f64,
            )
            .into(),
        });
    }
}

impl Drop for NativeWebView {
    fn drop(&mut self) {
        unsafe {
            let _: () = msg_send![&*self.container, removeFromSuperview];
        }
    }
}

struct Slot {
    native: NativeWebView,
    painted_draw: u64,
    visible: bool,
}

/// Native web views of one `Markdown`, keyed by the source offset of their element.
#[derive(Default)]
pub(crate) struct WebViews {
    slots: HashMap<usize, Slot>,
    sweep_armed: bool,
}

impl WebViews {
    /// Returns true when the caller must arm the sweep (see [`arm_sweep`]).
    pub(crate) fn place(
        &mut self,
        key: usize,
        content: &WebViewContent,
        window: &Window,
        bounds: Bounds<Pixels>,
    ) -> bool {
        if !self.slots.contains_key(&key) {
            let Some(native) = NativeWebView::new(window, content) else {
                return false;
            };
            self.slots.insert(
                key,
                Slot {
                    native,
                    painted_draw: 0,
                    visible: false,
                },
            );
        }
        let slot = self.slots.get_mut(&key).expect("inserted above");
        slot.painted_draw = window.draw_count();
        let clip = bounds.intersect(&window.content_mask().bounds);
        slot.visible = clip.size.width > px(0.) && clip.size.height > px(0.);
        if slot.visible {
            slot.native.place(bounds, clip);
        } else {
            slot.native.hide();
        }
        !std::mem::replace(&mut self.sweep_armed, true)
    }

    /// Hides web views that were not painted in the latest completed draw. Returns whether any
    /// remain visible.
    fn sweep(&mut self, window: &Window) -> bool {
        let last_draw = window.draw_count();
        let mut any_visible = false;
        for slot in self.slots.values_mut() {
            if slot.visible && slot.painted_draw != last_draw {
                slot.native.hide();
                slot.visible = false;
            }
            any_visible |= slot.visible;
        }
        self.sweep_armed = any_visible;
        any_visible
    }
}

/// Re-runs before every frame while a web view is visible. Unmounted elements are never
/// painted, so only a check after a draw can notice that one disappeared.
pub(crate) fn arm_sweep(markdown: Entity<Markdown>, window: &Window) {
    let markdown = markdown.downgrade();
    window.on_next_frame(move |window, cx| {
        let Some(markdown) = markdown.upgrade() else {
            return;
        };
        let any_visible = markdown.update(cx, |markdown, _| markdown.webviews.sweep(window));
        if any_visible {
            arm_sweep(markdown, window);
        }
    });
}
