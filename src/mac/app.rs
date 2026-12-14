//! NSApplication 시작, 앱 델리게이트, 메인 창.

use std::cell::OnceCell;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSBackingStoreType,
    NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, ns_string,
};

use super::menu;

/// 첫 창의 기본 크기 (포인트 단위).
const INITIAL_WIDTH: f64 = 900.0;
const INITIAL_HEIGHT: f64 = 640.0;

#[derive(Debug, Default)]
struct Ivars {
    /// 메인 창. 델리게이트가 소유해서 창이 살아 있도록 한다.
    window: OnceCell<Retained<NSWindow>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BarimAppDelegate"]
    #[ivars = Ivars]
    struct AppDelegate;

    unsafe impl NSObjectProtocol for AppDelegate {}

    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            let mtm = self.mtm();
            let window = new_main_window(mtm);
            window.makeKeyAndOrderFront(None);
            let _ = self.ivars().window.set(window);

            let app = NSApplication::sharedApplication(mtm);
            #[allow(deprecated)] // activate()는 macOS 14 이상이라 하위 호환용으로 유지
            app.activateIgnoringOtherApps(true);

            // 측정용: BARIM_EXIT_AFTER_LAUNCH가 있으면 첫 창을 띄운 직후 종료한다.
            if std::env::var_os("BARIM_EXIT_AFTER_LAUNCH").is_some() {
                app.terminate(None);
            }
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn should_terminate_after_last_window_closed(&self, _app: &NSApplication) -> bool {
            true
        }
    }
);

impl AppDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars::default());
        // SAFETY: NSObject의 기본 init 호출.
        unsafe { msg_send![super(this), init] }
    }
}

fn new_main_window(mtm: MainThreadMarker) -> Retained<NSWindow> {
    let rect = NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(INITIAL_WIDTH, INITIAL_HEIGHT),
    );
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;

    // SAFETY: 메인 스레드에서 표준 인자로 창을 만든다.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect,
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // 창 수명은 Retained가 관리하므로 닫을 때 AppKit이 해제하지 않게 한다.
    // SAFETY: Retained로 소유 중이라 안전하다.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(ns_string!("제목 없음 — barim"));
    window.center();
    window
}

/// 앱을 시작하고 이벤트 루프를 돈다. 반환하지 않는다.
pub fn run() {
    let mtm = MainThreadMarker::new().expect("barim은 메인 스레드에서 시작해야 합니다");
    let app = NSApplication::sharedApplication(mtm);
    // .app 번들 없이 실행해도 Dock 아이콘과 메뉴바가 나오도록 한다.
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    menu::install(&app, mtm);

    let delegate = AppDelegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}
