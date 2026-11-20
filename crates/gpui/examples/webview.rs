//! Spike: embed a live WKWebView (via wry) in a GPUI scroll container on macOS.
//! Env: WEBVIEW_VARIANT=video (local <video>), SCROLL_Y=<px> initial scroll.

use std::{cell::RefCell, rc::Rc};

use gpui::{
    App, Bounds, Context, Pixels, ScrollHandle, Window, WindowBounds, WindowOptions, canvas, div,
    point, prelude::*, px, size,
};
use gpui_platform::application;

#[cfg(target_os = "macos")]
mod host {
    use gpui::{Bounds, Pixels, Window};
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use raw_window_handle::{
        AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle,
    };
    use std::ptr::NonNull;

    struct Container(NonNull<std::ffi::c_void>);

    impl HasWindowHandle for Container {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let raw = RawWindowHandle::AppKit(AppKitWindowHandle::new(self.0));
            Ok(unsafe { WindowHandle::borrow_raw(raw) })
        }
    }

    pub struct WebSlot {
        parent: *mut AnyObject,
        container: Retained<AnyObject>,
        webview: wry::WebView,
    }

    impl WebSlot {
        pub fn new(window: &Window, url: Option<&str>, html: Option<&str>) -> Self {
            let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).unwrap().as_raw() else {
                panic!("not AppKit");
            };
            let parent = handle.ns_view.as_ptr() as *mut AnyObject;
            let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1., 1.));
            let container: Retained<AnyObject> = unsafe {
                let alloc: *mut AnyObject = msg_send![class!(NSView), alloc];
                let view: *mut AnyObject = msg_send![alloc, initWithFrame: frame];
                Retained::from_raw(view).unwrap()
            };
            unsafe {
                let _: () = msg_send![&*container, setWantsLayer: true];
                let layer: *mut AnyObject = msg_send![&*container, layer];
                let _: () = msg_send![layer, setMasksToBounds: true];
                let _: () = msg_send![parent, addSubview: &*container];
            }
            let ptr = NonNull::new(Retained::as_ptr(&container) as *mut _).unwrap();
            let mut builder = wry::WebViewBuilder::new();
            builder = match (url, html) {
                (_, Some(html)) => builder.with_html(html),
                (Some(url), _) => builder.with_url(url),
                _ => builder,
            };
            let webview = builder.build_as_child(&Container(ptr)).unwrap();
            Self { parent, container, webview }
        }


        pub fn snapshot(&self, path: &str) {
            #[repr(C)]
            struct CGRect { x: f64, y: f64, w: f64, h: f64 }
            #[link(name = "CoreGraphics", kind = "framework")]
            unsafe extern "C" {
                fn CGWindowListCreateImage(r: CGRect, opt: u32, wid: u32, img: u32) -> *mut AnyObject;
            }
            unsafe {
                let win: *mut AnyObject = msg_send![self.parent, window];
                let wid: isize = msg_send![win, windowNumber];
                let img = CGWindowListCreateImage(CGRect { x: f64::INFINITY, y: f64::INFINITY, w: 0., h: 0. }, 8, wid as u32, 1);
                if img.is_null() { eprintln!("snapshot: null image"); return; }
                let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), alloc];
                let rep: *mut AnyObject = msg_send![rep, initWithCGImage: img];
                let data: *mut AnyObject = msg_send![rep, representationUsingType: 4usize, properties: std::ptr::null::<AnyObject>()];
                let cpath = std::ffi::CString::new(path).unwrap();
                let ns: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: cpath.as_ptr()];
                let _: bool = msg_send![data, writeToFile: ns, atomically: true];
            }
        }

        /// `rect` = full slot, `clip` = visible part, both window-relative logical px.
        pub fn place(&self, rect: Bounds<Pixels>, clip: Option<Bounds<Pixels>>) {
            let Some(clip) = clip else {
                unsafe { let _: () = msg_send![&*self.container, setHidden: true]; }
                return;
            };
            let parent_bounds: NSRect = unsafe { msg_send![self.parent, bounds] };
            let flipped: bool = unsafe { msg_send![self.parent, isFlipped] };
            let (x, y) = (f32::from(clip.origin.x) as f64, f32::from(clip.origin.y) as f64);
            let (w, h) = (f32::from(clip.size.width) as f64, f32::from(clip.size.height) as f64);
            let y = if flipped { y } else { parent_bounds.size.height - (y + h) };
            unsafe {
                let _: () = msg_send![&*self.container, setFrame: NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))];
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
}

const VIDEO_HTML: &str = "<body style='margin:0;background:#222'><video src='http://localhost:8799/demo.mp4' controls autoplay muted style='width:100%'></video><p style='color:white'>inline html variant</p></body>";

struct Webview {
    scroll: ScrollHandle,
    slot: Rc<RefCell<Option<host::WebSlot>>>,
}

impl Render for Webview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if std::env::var("SCROLL_Y").is_ok() {
            let y: f32 = std::env::var("SCROLL_Y").ok().and_then(|v| v.parse().ok()).unwrap_or(0.);
            self.scroll.set_offset(point(px(0.), px(-y)));
        }
        let slot = self.slot.clone();
        let video = std::env::var("WEBVIEW_VARIANT").is_ok_and(|v| v == "video");
        div()
            .size_full()
            .bg(gpui::white())
            .id("list")
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children((0..10).map(|i| div().h(px(28.)).px_2().child(format!("row {i} above"))))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds: Bounds<Pixels>, _, window, _| {
                        let mut slot = slot.borrow_mut();
                        let slot = slot.get_or_insert_with(|| {
                            if video {
                                host::WebSlot::new(window, None, Some(VIDEO_HTML))
                            } else {
                                host::WebSlot::new(window, Some("https://example.com"), None)
                            }
                        });
                        let mask = window.content_mask().bounds;
                        let clip = bounds.intersect(&mask);
                        let visible = clip.size.width > px(0.) && clip.size.height > px(0.);
                        slot.place(bounds, visible.then_some(clip));
                        if let Ok(path) = std::env::var("SNAPSHOT") {
                            static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
                            static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                            let t = START.get_or_init(std::time::Instant::now);
                            if t.elapsed().as_secs() >= 5 && !DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
                                slot.snapshot(&path);
                            }
                            window.request_animation_frame();
                        }
                    },
                )
                .h(px(320.))
                .w_full(),
            )
            .children((0..20).map(|i| div().h(px(28.)).px_2().child(format!("row {i} below"))))
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(700.), px(400.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Webview {
                    scroll: ScrollHandle::new(),
                    slot: Rc::new(RefCell::new(None)),
                })
            },
        )
        .unwrap();
        cx.activate(true);
    });
}
