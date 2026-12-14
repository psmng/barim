//! NSApplication 시작, 앱 델리게이트, 메인 창, 파일 열기.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::time::Instant;

use barim::text::Buffer;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAlert, NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSBackingStoreType, NSColor, NSModalResponseOK, NSOpenPanel, NSScrollView, NSWindow,
    NSWindowStyleMask,
};
use objc2_foundation::{
    NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, ns_string,
};

use super::editor_view::EditorView;
use super::menu;

/// 첫 창의 기본 크기 (포인트 단위).
const INITIAL_WIDTH: f64 = 900.0;
const INITIAL_HEIGHT: f64 = 640.0;

#[derive(Default)]
struct Ivars {
    /// 메인 창과 그 안의 텍스트 뷰. 델리게이트가 소유해서 살아 있게 한다.
    window: OnceCell<Retained<NSWindow>>,
    editor: OnceCell<Retained<EditorView>>,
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
            let (window, editor) = new_main_window(mtm);
            let _ = self.ivars().window.set(window);
            let _ = self.ivars().editor.set(editor);

            // `barim 파일경로` 로 실행하면 그 파일을 연다. (-로 시작하는 건 시스템 인자)
            if let Some(path) = std::env::args_os().skip(1).find(|a| !a.to_string_lossy().starts_with('-')) {
                self.open_path(Path::new(&path));
            }

            let window = self.ivars().window.get().unwrap();
            window.makeKeyAndOrderFront(None);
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

    impl AppDelegate {
        /// 파일 > 열기 (⌘O). 응답 체인 끝의 앱 델리게이트가 받는다.
        #[unsafe(method(openDocument:))]
        fn open_document(&self, _sender: Option<&AnyObject>) {
            let panel = NSOpenPanel::openPanel(self.mtm());
            panel.setCanChooseFiles(true);
            panel.setCanChooseDirectories(false);
            panel.setAllowsMultipleSelection(false);
            if panel.runModal() != NSModalResponseOK {
                return;
            }
            let path = panel.URLs().firstObject().and_then(|url| url.path());
            if let Some(path) = path {
                self.open_path(Path::new(&path.to_string()));
            }
        }
    }
);

impl AppDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars::default());
        // SAFETY: NSObject의 기본 init 호출.
        unsafe { msg_send![super(this), init] }
    }

    fn open_path(&self, path: &Path) {
        let started = Instant::now();
        let buffer = match load_file(path) {
            Ok(buffer) => buffer,
            Err(err) => {
                show_error(
                    self.mtm(),
                    &format!("“{}”을(를) 열 수 없습니다.", path.display()),
                    &err.to_string(),
                );
                return;
            }
        };
        let loaded = started.elapsed();
        let (Some(window), Some(editor)) = (self.ivars().window.get(), self.ivars().editor.get())
        else {
            return;
        };
        let lines = buffer.line_count();
        editor.set_buffer(buffer);
        let absolute = std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
        window.setTitleWithRepresentedFilename(&NSString::from_str(&absolute.to_string_lossy()));

        // 측정용: BARIM_TIMING이 있으면 여는 데 걸린 시간을 표준 오류로 찍는다.
        if std::env::var_os("BARIM_TIMING").is_some() {
            eprintln!(
                "barim: {} 열기 — 읽기+색인 {:?}, 뷰 준비까지 {:?}, {lines}줄",
                path.display(),
                loaded,
                started.elapsed()
            );
        }
    }
}

/// 파일을 읽어 버퍼로 만든다. UTF-8이 아니면 깨진 바이트를 �로 바꾼다.
/// (다른 인코딩 지원은 이후 단계)
fn load_file(path: &Path) -> std::io::Result<Buffer> {
    let bytes = std::fs::read(path)?;
    let bytes = match String::from_utf8(bytes) {
        Ok(text) => text.into_bytes(),
        Err(err) => String::from_utf8_lossy(err.as_bytes())
            .into_owned()
            .into_bytes(),
    };
    Ok(Buffer::from_bytes(bytes))
}

fn show_error(mtm: MainThreadMarker, message: &str, detail: &str) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(message));
    alert.setInformativeText(&NSString::from_str(detail));
    alert.runModal();
}

fn new_main_window(mtm: MainThreadMarker) -> (Retained<NSWindow>, Retained<EditorView>) {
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

    let scroll = NSScrollView::new(mtm);
    scroll.setHasVerticalScroller(true);
    scroll.setHasHorizontalScroller(true);
    scroll.setAutohidesScrollers(true);
    // 문서가 창보다 작을 때 남는 부분도 텍스트 배경색으로 보이게 한다.
    scroll.setDrawsBackground(true);
    scroll.setBackgroundColor(&NSColor::textBackgroundColor());

    let editor = EditorView::new(mtm);
    scroll.setDocumentView(Some(&editor));
    window.setContentView(Some(&scroll));
    window.makeFirstResponder(Some(&editor));
    window.center();
    (window, editor)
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
