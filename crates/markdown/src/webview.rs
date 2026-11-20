use std::ptr::NonNull;

use std::path::PathBuf;

use futures::{StreamExt as _, channel::mpsc};
use gpui::{App, Bounds, ElementId, Entity, Pixels, Task, Window, px};
use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use raw_window_handle::{
    AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle,
};

use crate::{
    Markdown,
    html::html_parser::{HtmlWebView, WebViewContent},
    local_files,
};

const REPORT_HEIGHT_SCRIPT: &str = "(function(){var p=function(){window.ipc.postMessage(''+Math.ceil(document.documentElement.getBoundingClientRect().height))};addEventListener('load',p);addEventListener('DOMContentLoaded',function(){new ResizeObserver(p).observe(document.documentElement);p()})})();";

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
    _height_task: Option<Task<()>>,
}

impl NativeWebView {
    fn new(
        window: &Window,
        cx: &App,
        markdown: &Entity<Markdown>,
        key: usize,
        web_view: &HtmlWebView,
    ) -> Option<Self> {
        let content = &web_view.content;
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
        let mut builder = wry::WebViewBuilder::new();
        builder = match content {
            WebViewContent::Url(url) => builder.with_url(url.as_ref()),
            WebViewContent::InlineHtml(html) => builder.with_html(html.as_ref()),
            WebViewContent::LocalFile { .. } => return None,
        };
        if let Some(root) = web_view.local_root.clone() {
            builder = builder.with_custom_protocol(local_files::SCHEME.into(), move |_, request| {
                serve_local_file(&root, &request)
            });
        }
        let mut height_task = None;
        if web_view.auto_height {
            let (sender, mut receiver) = mpsc::unbounded::<f32>();
            builder = builder
                .with_initialization_script(REPORT_HEIGHT_SCRIPT)
                .with_ipc_handler(move |request| {
                    if let Ok(height) = request.body().trim().parse::<f32>() {
                        sender.unbounded_send(height).ok();
                    }
                });
            let markdown = markdown.downgrade();
            height_task = Some(window.spawn(cx, async move |cx| {
                while let Some(height) = receiver.next().await {
                    if markdown
                        .update(cx, |markdown, cx| markdown.set_web_view_height(key, height, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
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
            _height_task: height_task,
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

fn serve_local_file(
    root: &PathBuf,
    request: &wry::http::Request<Vec<u8>>,
) -> wry::http::Response<std::borrow::Cow<'static, [u8]>> {
    let range = request
        .headers()
        .get("range")
        .and_then(|value| value.to_str().ok());
    let served = local_files::respond(root, request.uri().path(), range);
    let mut response = wry::http::Response::builder().status(served.status);
    for (name, value) in served.headers {
        response = response.header(name, value);
    }
    response
        .body(served.body.into())
        .unwrap_or_else(|_| wry::http::Response::new(Default::default()))
}

impl Drop for NativeWebView {
    fn drop(&mut self) {
        unsafe {
            let _: () = msg_send![&*self.container, removeFromSuperview];
        }
    }
}

/// Paints (and lazily creates) the native web view for one element. The view lives in the
/// element state, so it is dropped (and removed from the window) as soon as a frame no longer
/// accesses it; frames that replay a cached view's paint keep it alive.
pub(crate) fn paint_web_view(
    markdown: &Entity<Markdown>,
    key: usize,
    web_view: &HtmlWebView,
    window: &mut Window,
    cx: &App,
    bounds: Bounds<Pixels>,
) {
    let clip = bounds.intersect(&window.content_mask().bounds);
    window.with_id(markdown.entity_id().as_u64(), |window| {
        window.with_global_id(ElementId::from(("markdown-web-view", key)), |id, window| {
            window.with_element_state::<Option<NativeWebView>, _>(id, |state, window| {
                let native = state
                    .flatten()
                    .or_else(|| NativeWebView::new(window, cx, markdown, key, web_view));
                if let Some(native) = &native {
                    if clip.size.width > px(0.) && clip.size.height > px(0.) {
                        native.place(bounds, clip);
                    } else {
                        native.hide();
                    }
                }
                ((), native)
            })
        })
    })
}
