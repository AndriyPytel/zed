use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use futures::{StreamExt as _, channel::mpsc};
use gpui::{App, Bounds, ElementId, Entity, Pixels, Task, Window, px};
use block2::RcBlock;
use objc2::{class, msg_send, rc::Retained, runtime::AnyObject, sel};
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

const PAGE_SCRIPT: &str = "(function(){var st=document.createElement('style');st.textContent='html,body{overscroll-behavior:none}';document.documentElement.appendChild(st);if(window.top!==window)return;addEventListener('click',function(e){var a=e.target.closest&&e.target.closest('a[href]');if(e.defaultPrevented||!a)return;var u=new URL(a.href,location.href);if(u.protocol==='mailto:'||/^https?:$/.test(u.protocol)&&u.origin!==location.origin){e.preventDefault();window.ipc.postMessage('o'+u.href)}});var hover=null,last='';var bits=function(e,x,y){var m=0;if(y){if(e.scrollTop>0)m|=1;if(e.scrollTop+e.clientHeight<e.scrollHeight-1)m|=2}if(x){if(e.scrollLeft>0)m|=4;if(e.scrollLeft+e.clientWidth<e.scrollWidth-1)m|=8}return m};var r=function(){var s=document.scrollingElement||document.documentElement;var m=bits(s,1,1);for(var e=hover;e&&e!==s&&e.nodeType===1;e=e.parentElement){var c=getComputedStyle(e);m|=bits(e,/auto|scroll/.test(c.overflowX),/auto|scroll/.test(c.overflowY))}var t='s'+m;if(t!==last){last=t;window.ipc.postMessage(t)}};addEventListener('mousemove',function(e){if(e.target!==hover){hover=e.target;r()}},true);addEventListener('load',r);addEventListener('scroll',r,true);addEventListener('resize',r);addEventListener('DOMContentLoaded',function(){new ResizeObserver(r).observe(document.documentElement);r()})})();";

const CAN_UP: u8 = 1;
const CAN_DOWN: u8 = 2;
const CAN_LEFT: u8 = 4;
const CAN_RIGHT: u8 = 8;

const LEFT_MOUSE_DOWN: usize = 1;
const RIGHT_MOUSE_DOWN: usize = 3;
const KEY_DOWN: usize = 10;
const SCROLL_WHEEL: usize = 22;
const OTHER_MOUSE_DOWN: usize = 25;

const PHASE_BEGAN: usize = 1;
const PHASE_ENDED: usize = 8;
const PHASE_CANCELLED: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrollTarget {
    WebView,
    Gpui,
}

/// Decides who gets a scroll wheel event that is over a web view. A trackpad gesture (and its
/// momentum) keeps the target chosen when it started; a classic wheel event decides each time.
fn route_scroll(
    latch: &mut Option<ScrollTarget>,
    phase: usize,
    momentum_phase: usize,
    delta: (f64, f64),
    can_scroll: u8,
) -> ScrollTarget {
    let (dx, dy) = delta;
    if phase == 0 && momentum_phase == 0 {
        *latch = None;
        return decide(dx, dy, can_scroll).unwrap_or(ScrollTarget::WebView);
    }
    if phase & PHASE_BEGAN != 0 {
        *latch = None;
    }
    let target = match *latch {
        Some(target) => target,
        None => match decide(dx, dy, can_scroll) {
            Some(target) => {
                *latch = Some(target);
                target
            }
            None => return ScrollTarget::WebView,
        },
    };
    let momentum_over = momentum_phase & (PHASE_ENDED | PHASE_CANCELLED) != 0;
    if momentum_over {
        *latch = None;
    }
    target
}

fn decide(dx: f64, dy: f64, can_scroll: u8) -> Option<ScrollTarget> {
    let needed = if dx == 0. && dy == 0. {
        return None;
    } else if dx.abs() > dy.abs() {
        if dx > 0. { CAN_LEFT } else { CAN_RIGHT }
    } else if dy > 0. {
        CAN_UP
    } else {
        CAN_DOWN
    };
    Some(if can_scroll & needed != 0 {
        ScrollTarget::WebView
    } else {
        ScrollTarget::Gpui
    })
}

struct ScrollEntry {
    container: *mut AnyObject,
    parent: *mut AnyObject,
    can_scroll: Arc<AtomicU8>,
}

thread_local! {
    static SCROLL_ENTRIES: RefCell<Vec<ScrollEntry>> = const { RefCell::new(Vec::new()) };
    static SCROLL_LATCH: Cell<Option<ScrollTarget>> = const { Cell::new(None) };
    static MONITOR_INSTALLED: Cell<bool> = const { Cell::new(false) };
}

fn install_scroll_monitor() {
    if MONITOR_INSTALLED.replace(true) {
        return;
    }
    let handler = RcBlock::new(|event: *mut AnyObject| -> *mut AnyObject {
        let event_type: usize = unsafe { msg_send![event, type] };
        if event_type == KEY_DOWN {
            if send_edit_action_to_web_view(event) {
                std::ptr::null_mut()
            } else {
                event
            }
        } else if event_type != SCROLL_WHEEL {
            reclaim_keyboard(event);
            event
        } else if forward_to_gpui(event) {
            std::ptr::null_mut()
        } else {
            event
        }
    });
    let mask: u64 = [SCROLL_WHEEL, LEFT_MOUSE_DOWN, RIGHT_MOUSE_DOWN, OTHER_MOUSE_DOWN, KEY_DOWN]
        .iter()
        .fold(0, |mask, event_type| mask | 1 << event_type);
    unsafe {
        let _: *mut AnyObject = msg_send![
            class!(NSEvent),
            addLocalMonitorForEventsMatchingMask: mask,
            handler: &*handler
        ];
    }
    std::mem::forget(handler);
}

/// Finds the visible web view under the event and returns its GPUI parent view and scroll flags.
fn web_view_under(event: *mut AnyObject) -> Option<(*mut AnyObject, u8)> {
    unsafe {
        let window: *mut AnyObject = msg_send![event, window];
        let location: NSPoint = msg_send![event, locationInWindow];
        SCROLL_ENTRIES.with_borrow(|entries| {
            entries.iter().find_map(|entry| {
                let hidden: bool = msg_send![entry.container, isHidden];
                let entry_window: *mut AnyObject = msg_send![entry.container, window];
                if hidden || entry_window != window {
                    return None;
                }
                let local: NSPoint = msg_send![entry.container, convertPoint: location, fromView: std::ptr::null::<AnyObject>()];
                let bounds: NSRect = msg_send![entry.container, bounds];
                let inside = local.x >= 0.
                    && local.y >= 0.
                    && local.x < bounds.size.width
                    && local.y < bounds.size.height;
                inside.then(|| (entry.parent, entry.can_scroll.load(Ordering::Relaxed)))
            })
        })
    }
}

/// A click in a web view makes it the window's first responder, and the GPUI view never takes
/// it back on its own, so keys keep going to the page (a video player eats space). A click
/// anywhere outside the web views returns the keyboard to the GPUI view.
fn reclaim_keyboard(event: *mut AnyObject) {
    if web_view_under(event).is_some() {
        return;
    }
    unsafe {
        let window: *mut AnyObject = msg_send![event, window];
        let parent = SCROLL_ENTRIES.with_borrow(|entries| {
            entries.iter().find_map(|entry| {
                let entry_window: *mut AnyObject = msg_send![entry.container, window];
                (entry_window == window).then_some(entry.parent)
            })
        });
        let Some(parent) = parent else {
            return;
        };
        let responder: *mut AnyObject = msg_send![window, firstResponder];
        if responder != parent {
            let _: bool = msg_send![window, makeFirstResponder: parent];
        }
    }
}

/// WKWebView copies, pastes and selects only through the responder-chain actions that an Edit
/// menu sends; GPUI's menu binds its own actions, so cmd-c over a focused web view did nothing.
fn send_edit_action_to_web_view(event: *mut AnyObject) -> bool {
    const SHIFT: usize = 1 << 17;
    const CONTROL: usize = 1 << 18;
    const OPTION: usize = 1 << 19;
    const COMMAND: usize = 1 << 20;
    unsafe {
        let flags: usize = msg_send![event, modifierFlags];
        if flags & (COMMAND | CONTROL | OPTION) != COMMAND {
            return false;
        }
        let key_code: u16 = msg_send![event, keyCode];
        let Some(action) = edit_action(edit_key(event, key_code), flags & SHIFT != 0) else {
            return false;
        };
        let window: *mut AnyObject = msg_send![event, window];
        if window.is_null() {
            return false;
        }
        let responder: *mut AnyObject = msg_send![window, firstResponder];
        let in_web_view = !responder.is_null()
            && msg_send![responder, isKindOfClass: class!(NSView)]
            && SCROLL_ENTRIES.with_borrow(|entries| {
                entries.iter().any(|entry| {
                    let inside: bool = msg_send![responder, isDescendantOf: entry.container];
                    inside
                })
            });
        if !in_web_view {
            return false;
        }
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: bool = msg_send![app, sendAction: action, to: std::ptr::null::<AnyObject>(), from: std::ptr::null::<AnyObject>()];
        true
    }
}

/// The Latin letter of a shortcut key. Under a non-Latin layout (Ukrainian) the characters are
/// Cyrillic, so fall back to the ANSI key position, as AppKit menus do.
unsafe fn edit_key(event: *mut AnyObject, key_code: u16) -> Option<u8> {
    let characters: *mut AnyObject = unsafe { msg_send![event, charactersIgnoringModifiers] };
    if !characters.is_null() {
        let utf8: *const std::ffi::c_char = unsafe { msg_send![characters, UTF8String] };
        if let [letter] = unsafe { std::ffi::CStr::from_ptr(utf8) }.to_bytes()
            && letter.is_ascii_alphabetic()
        {
            return Some(letter.to_ascii_lowercase());
        }
    }
    match key_code {
        0 => Some(b'a'),
        6 => Some(b'z'),
        7 => Some(b'x'),
        8 => Some(b'c'),
        9 => Some(b'v'),
        _ => None,
    }
}

fn edit_action(key: Option<u8>, shift: bool) -> Option<objc2::runtime::Sel> {
    Some(match (key?, shift) {
        (b'c', false) => sel!(copy:),
        (b'x', false) => sel!(cut:),
        (b'v', false) => sel!(paste:),
        (b'a', false) => sel!(selectAll:),
        (b'z', false) => sel!(undo:),
        (b'z', true) => sel!(redo:),
        _ => return None,
    })
}

/// Returns true when the event was re-dispatched to the GPUI view and must be swallowed.
fn forward_to_gpui(event: *mut AnyObject) -> bool {
    unsafe {
        let Some((parent, can_scroll)) = web_view_under(event) else {
            SCROLL_LATCH.set(None);
            return false;
        };
        let phase: usize = msg_send![event, phase];
        let momentum_phase: usize = msg_send![event, momentumPhase];
        let dx: f64 = msg_send![event, scrollingDeltaX];
        let dy: f64 = msg_send![event, scrollingDeltaY];
        let mut latch = SCROLL_LATCH.get();
        let target = route_scroll(&mut latch, phase, momentum_phase, (dx, dy), can_scroll);
        SCROLL_LATCH.set(latch);
        if target == ScrollTarget::Gpui {
            let _: () = msg_send![parent, scrollWheel: event];
            return true;
        }
        false
    }
}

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
    can_scroll: Arc<AtomicU8>,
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
        let can_scroll = Arc::new(AtomicU8::new(0));
        let (sender, mut receiver) = mpsc::unbounded::<f32>();
        builder = builder
            .with_initialization_script(PAGE_SCRIPT)
            .with_new_window_req_handler(|url, _| {
                open_in_browser(&url);
                wry::NewWindowResponse::Deny
            })
            .with_ipc_handler({
                let can_scroll = can_scroll.clone();
                let auto_height = web_view.auto_height;
                move |request| {
                    let body = request.body().trim();
                    if let Some(flags) = body.strip_prefix('s') {
                        can_scroll.store(flags.parse().unwrap_or(0), Ordering::Relaxed);
                    } else if let Some(url) = body.strip_prefix('o') {
                        open_in_browser(url);
                    } else if auto_height && let Ok(height) = body.parse::<f32>() {
                        sender.unbounded_send(height).ok();
                    }
                }
            });
        let mut height_task = None;
        if web_view.auto_height {
            builder = builder.with_initialization_script(REPORT_HEIGHT_SCRIPT);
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
        install_scroll_monitor();
        SCROLL_ENTRIES.with_borrow_mut(|entries| {
            entries.push(ScrollEntry {
                container: Retained::as_ptr(&container) as *mut AnyObject,
                parent,
                can_scroll: can_scroll.clone(),
            })
        });
        Some(Self {
            parent,
            can_scroll,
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

fn open_in_browser(url: &str) {
    let Ok(url) = std::ffi::CString::new(url) else {
        return;
    };
    unsafe {
        let string: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: url.as_ptr()];
        let url: *mut AnyObject = msg_send![class!(NSURL), URLWithString: string];
        if url.is_null() {
            return;
        }
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let _: bool = msg_send![workspace, openURL: url];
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
        let container = Retained::as_ptr(&self.container) as *mut AnyObject;
        SCROLL_ENTRIES.with_borrow_mut(|entries| entries.retain(|entry| entry.container != container));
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

#[cfg(test)]
mod tests {
    use super::*;

    const DOWN: (f64, f64) = (0., -5.);
    const UP: (f64, f64) = (0., 5.);

    #[test]
    fn classic_wheel_decides_every_event() {
        let mut latch = None;
        assert_eq!(route_scroll(&mut latch, 0, 0, DOWN, CAN_DOWN), ScrollTarget::WebView);
        assert_eq!(route_scroll(&mut latch, 0, 0, DOWN, CAN_UP), ScrollTarget::Gpui);
        assert_eq!(latch, None);
    }

    #[test]
    fn unscrollable_page_goes_to_gpui() {
        let mut latch = None;
        assert_eq!(route_scroll(&mut latch, PHASE_BEGAN, 0, DOWN, 0), ScrollTarget::Gpui);
    }

    #[test]
    fn horizontal_uses_dominant_axis() {
        let mut latch = None;
        assert_eq!(route_scroll(&mut latch, 0, 0, (-9., 2.), CAN_RIGHT), ScrollTarget::WebView);
        assert_eq!(route_scroll(&mut latch, 0, 0, (-9., 2.), CAN_DOWN), ScrollTarget::Gpui);
    }

    #[test]
    fn gesture_keeps_target_through_momentum() {
        let mut latch = None;
        assert_eq!(route_scroll(&mut latch, PHASE_BEGAN, 0, DOWN, 0), ScrollTarget::Gpui);
        assert_eq!(route_scroll(&mut latch, 4, 0, DOWN, CAN_DOWN), ScrollTarget::Gpui);
        assert_eq!(route_scroll(&mut latch, PHASE_ENDED, 0, (0., 0.), CAN_DOWN), ScrollTarget::Gpui);
        assert_eq!(route_scroll(&mut latch, 0, PHASE_BEGAN, DOWN, CAN_DOWN), ScrollTarget::Gpui);
        assert_eq!(route_scroll(&mut latch, 0, 4, DOWN, CAN_DOWN), ScrollTarget::Gpui);
        assert_eq!(route_scroll(&mut latch, 0, PHASE_ENDED, (0., 0.), CAN_DOWN), ScrollTarget::Gpui);
        assert_eq!(latch, None);
    }

    #[test]
    fn webview_target_stays_when_it_hits_the_edge() {
        let mut latch = None;
        assert_eq!(route_scroll(&mut latch, PHASE_BEGAN, 0, DOWN, CAN_DOWN), ScrollTarget::WebView);
        assert_eq!(route_scroll(&mut latch, 4, 0, DOWN, 0), ScrollTarget::WebView);
        assert_eq!(route_scroll(&mut latch, PHASE_BEGAN, 0, UP, 0), ScrollTarget::Gpui);
    }

    #[test]
    fn zero_delta_start_does_not_latch() {
        let mut latch = None;
        assert_eq!(route_scroll(&mut latch, PHASE_BEGAN, 0, (0., 0.), 0), ScrollTarget::WebView);
        assert_eq!(latch, None);
        assert_eq!(route_scroll(&mut latch, 4, 0, DOWN, 0), ScrollTarget::Gpui);
        assert_eq!(latch, Some(ScrollTarget::Gpui));
    }
}
