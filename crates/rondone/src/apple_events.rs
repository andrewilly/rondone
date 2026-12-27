//! macOS URL open events (Apple Events).
//!
//! When Rondone is the default browser, clicking a link in another app (or
//! choosing *Open With → Rondone* in Finder) does not pass the URL on the
//! command line: macOS delivers Apple Events instead.
//!
//! - Web links arrive as `kAEGetURL` (`GURL`/`GURL`); a handler registered
//!   with the shared `NSAppleEventManager` reads the direct object and queues
//!   the URL.
//! - Files from Finder arrive as `kAEOpenDocuments`, which AppKit forwards to
//!   the application delegate's `application:openURLs:` method. winit's
//!   delegate does not implement it, so the method is added to the delegate
//!   class once at startup.
//!
//! Both paths funnel URLs into [`UserEvent::OpenUrl`]. The events can arrive
//! before the event loop is running (the app is launched by the event), so
//! URLs are queued until [`mark_running`] drains them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use objc2::ffi::{class_addMethod, object_getClass};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObject, Sel};
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSArray, NSURL};
use winit::event_loop::EventLoopProxy;

use crate::app::UserEvent;

/// Four-character code as used by the Apple Event Manager headers.
const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

const INTERNET_EVENT_CLASS: u32 = fourcc(b"GURL");
const GET_URL: u32 = fourcc(b"GURL");
/// `keyDirectObject` (`----`): the parameter carrying the URL.
const KEY_DIRECT_OBJECT: u32 = fourcc(b"----");

struct ProxySlot(Mutex<Option<EventLoopProxy<UserEvent>>>);

static PROXY: OnceLock<ProxySlot> = OnceLock::new();
static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());
static RUNNING: AtomicBool = AtomicBool::new(false);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ()]
    struct GetUrlHandler;

    impl GetUrlHandler {
        #[unsafe(method(handleGetURL:withReplyEvent:))]
        fn handle_get_url(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            if let Some(url) = direct_string(event) {
                deliver(url);
            }
        }
    }
);

/// The URL of a `kAEGetURL` event (the direct object is a string).
fn direct_string(event: &NSAppleEventDescriptor) -> Option<String> {
    let direct = event.paramDescriptorForKeyword(KEY_DIRECT_OBJECT)?;
    let text = direct.stringValue()?.to_string();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// `- (void)application:(NSApplication *)application openURLs:(NSArray<NSURL *> *)urls`
///
/// AppKit handles `kAEOpenDocuments` itself and calls this delegate method
/// instead of the Apple Event manager. winit's delegate does not implement it,
/// so the method is added to the delegate's class at runtime when missing.
///
/// # Safety
///
/// Called by AppKit on the main thread with a live `NSApplication` and a live
/// `NSArray<NSURL>`.
unsafe extern "C-unwind" fn application_open_urls(
    _this: *mut AnyObject,
    _cmd: Sel,
    _application: *mut AnyObject,
    urls: *const NSArray<NSURL>,
) {
    if urls.is_null() {
        return;
    }
    let urls = unsafe { &*urls };
    let count = urls.count();
    for index in 0..count {
        let url = urls.objectAtIndex(index);
        if let Some(text) = url.absoluteString() {
            let text = text.to_string();
            if !text.is_empty() {
                deliver(text);
            }
        }
    }
}

fn install_open_urls_hook(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let Some(delegate) = app.delegate() else {
        return;
    };
    let delegate_object: &AnyObject = delegate.as_ref();
    // SAFETY: the delegate is a live Objective-C object on the main thread.
    let class = unsafe { object_getClass(delegate_object) } as *mut AnyClass;
    let selector = sel!(application:openURLs:);
    // Type encoding: void, self (@), selector (:), NSApplication (@), NSArray (@).
    let types = c"v@:@@";
    let imp: Imp = unsafe {
        std::mem::transmute::<
            unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *const NSArray<NSURL>),
            Imp,
        >(application_open_urls)
    };
    // SAFETY: selector, IMP signature and encoding match the AppKit method.
    // Returns false when the method already exists (e.g. a future winit).
    let _added = unsafe { class_addMethod(class, selector, imp, types.as_ptr()) };
}

/// Hand a URL to the UI thread: straight to the event loop when it is
/// running, otherwise in the pending queue drained at startup.
fn deliver(url: String) {
    if RUNNING.load(Ordering::SeqCst) {
        if let Some(slot) = PROXY.get() {
            if let Ok(guard) = slot.0.lock() {
                if let Some(proxy) = guard.as_ref() {
                    if proxy.send_event(UserEvent::OpenUrl(url.clone())).is_ok() {
                        return;
                    }
                }
            }
        }
    }
    if let Ok(mut pending) = PENDING.lock() {
        pending.push(url);
    }
}

/// Register the URL-event paths. Must run on the main thread after the
/// application object exists and before the event loop starts.
pub fn register() {
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("rondone: Apple Events unavailable outside the main thread");
        return;
    };
    // SAFETY: `NSObject`'s `init` is the designated initializer of this plain
    // subclass; the object has no invariants to set up.
    let handler: Retained<GetUrlHandler> = unsafe { msg_send![mtm.alloc::<GetUrlHandler>(), init] };
    let any: &AnyObject = &handler;
    let manager = NSAppleEventManager::sharedAppleEventManager();
    // SAFETY: the selector matches the `#[unsafe(method(...))]` method defined
    // on `GetUrlHandler`, and the class/event constants are the documented ones.
    unsafe {
        manager.setEventHandler_andSelector_forEventClass_andEventID(
            any,
            sel!(handleGetURL:withReplyEvent:),
            INTERNET_EVENT_CLASS,
            GET_URL,
        );
    }
    // The Apple event manager does not retain the handler object.
    std::mem::forget(handler);
    install_open_urls_hook(mtm);
}

/// Let the handler send events to the event loop.
pub fn install(proxy: EventLoopProxy<UserEvent>) {
    let _ = PROXY.set(ProxySlot(Mutex::new(Some(proxy))));
}

/// Mark the event loop as running and return the URLs queued before it started.
pub fn mark_running() -> Vec<String> {
    RUNNING.store(true, Ordering::SeqCst);
    PENDING
        .lock()
        .map(|mut pending| std::mem::take(&mut *pending))
        .unwrap_or_default()
}
