//! NSApplication 시작, 앱 델리게이트, 메인 창, 파일 열기·저장.
//!
//! 지금은 창 하나에 문서 하나다 (탭/여러 문서는 7단계). 파일 메뉴 명령은
//! 응답 체인 끝의 앱 델리게이트가 받는다.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::time::Instant;

use barim::text::{Buffer, file};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSApplication,
    NSApplicationActivationPolicy, NSApplicationDelegate, NSApplicationTerminateReply,
    NSBackingStoreType, NSColor, NSModalResponseOK, NSOpenPanel, NSSavePanel, NSScrollView,
    NSWindow, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{
    NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, ns_string,
};

use super::editor_view::EditorView;
use super::find_panel::FindPanel;
use super::line_numbers::LineNumberRuler;
use super::menu;

/// 첫 창의 기본 크기 (포인트 단위).
const INITIAL_WIDTH: f64 = 900.0;
const INITIAL_HEIGHT: f64 = 640.0;
const UNTITLED: &str = "제목 없음";

#[derive(Default)]
struct Ivars {
    /// 메인 창과 그 안의 텍스트 뷰. 델리게이트가 소유해서 살아 있게 한다.
    window: OnceCell<Retained<NSWindow>>,
    editor: OnceCell<Retained<EditorView>>,
    /// 찾기 창. 시작을 가볍게 하려고 처음 찾을 때 만든다.
    find: OnceCell<Retained<FindPanel>>,
    /// 지금 문서의 파일 경로. 새 문서면 없음.
    path: RefCell<Option<PathBuf>>,
    /// 열 때 UTF-8이 아니어서 글자를 바꿔 읽었는지.
    lossy: Cell<bool>,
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
            window.setDelegate(Some(ProtocolObject::from_ref(self)));
            let _ = self.ivars().window.set(window);
            let _ = self.ivars().editor.set(editor);
            self.update_title();

            // `barim 파일경로` 로 실행하면 그 파일을 연다. (-로 시작하는 건 시스템 인자)
            let arg = std::env::args_os().skip(1).find(|a| !a.to_string_lossy().starts_with('-'));
            if let Some(path) = arg {
                self.open_path(Path::new(&path));
            }

            self.window().makeKeyAndOrderFront(None);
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

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            if self.confirm_discard() {
                NSApplicationTerminateReply::TerminateNow
            } else {
                NSApplicationTerminateReply::TerminateCancel
            }
        }
    }

    unsafe impl NSWindowDelegate for AppDelegate {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            self.confirm_discard()
        }
    }

    impl AppDelegate {
        /// 파일 > 새로 만들기 (⌘N)
        #[unsafe(method(newDocument:))]
        fn new_document(&self, _sender: Option<&AnyObject>) {
            if !self.confirm_discard() {
                return;
            }
            self.editor().set_buffer(Buffer::new());
            self.ivars().path.replace(None);
            self.ivars().lossy.set(false);
            self.update_title();
        }

        /// 파일 > 열기 (⌘O)
        #[unsafe(method(openDocument:))]
        fn open_document(&self, _sender: Option<&AnyObject>) {
            if !self.confirm_discard() {
                return;
            }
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

        /// 파일 > 저장 (⌘S)
        #[unsafe(method(saveDocument:))]
        fn save_document(&self, _sender: Option<&AnyObject>) {
            self.save(false);
        }

        /// 파일 > 다른 이름으로 저장 (⇧⌘S)
        #[unsafe(method(saveDocumentAs:))]
        fn save_document_as(&self, _sender: Option<&AnyObject>) {
            self.save(true);
        }

        /// 편집 > 찾기… (⌘F)
        #[unsafe(method(showFindPanel:))]
        fn show_find_panel(&self, _sender: Option<&AnyObject>) {
            self.find_panel().show();
        }

        /// 편집 > 다음 찾기 (⌘G)
        #[unsafe(method(findNext:))]
        fn find_next(&self, _sender: Option<&AnyObject>) {
            self.find_panel().find(false);
        }

        /// 편집 > 이전 찾기 (⇧⌘G)
        #[unsafe(method(findPrevious:))]
        fn find_previous(&self, _sender: Option<&AnyObject>) {
            self.find_panel().find(true);
        }

        /// 편집 > 선택한 내용으로 찾기 (⌘E)
        #[unsafe(method(useSelectionForFind:))]
        fn use_selection_for_find(&self, _sender: Option<&AnyObject>) {
            self.find_panel().use_selection();
        }
    }
);

impl AppDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars::default());
        // SAFETY: NSObject의 기본 init 호출.
        unsafe { msg_send![super(this), init] }
    }

    fn window(&self) -> &NSWindow {
        self.ivars().window.get().expect("창은 시작할 때 만든다")
    }

    fn find_panel(&self) -> &FindPanel {
        let iv = self.ivars();
        iv.find.get_or_init(|| {
            let editor = iv.editor.get().expect("텍스트 뷰는 시작할 때 만든다");
            FindPanel::new(self.mtm(), editor)
        })
    }

    fn editor(&self) -> &EditorView {
        self.ivars()
            .editor
            .get()
            .expect("텍스트 뷰는 시작할 때 만든다")
    }

    fn display_name(&self) -> String {
        match &*self.ivars().path.borrow() {
            Some(path) => path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
            None => UNTITLED.to_string(),
        }
    }

    /// 창 제목과 수정됨 표시를 지금 문서에 맞춘다.
    fn update_title(&self) {
        let window = self.window();
        match &*self.ivars().path.borrow() {
            Some(path) => {
                window.setTitleWithRepresentedFilename(&NSString::from_str(&path.to_string_lossy()))
            }
            None => {
                window.setRepresentedFilename(ns_string!(""));
                window.setTitle(&NSString::from_str(UNTITLED));
            }
        }
        window.setDocumentEdited(self.editor().is_modified());
    }

    fn open_path(&self, path: &Path) {
        let started = Instant::now();
        let loaded = match file::load(path) {
            Ok(loaded) => loaded,
            Err(err) => {
                let message = format!("“{}”을(를) 열 수 없습니다.", path.display());
                alert(self.mtm(), &message, &err.to_string(), &["확인"]);
                return;
            }
        };
        let read = started.elapsed();
        let lines = loaded.buffer.line_count();
        self.editor().set_buffer(loaded.buffer);
        let absolute = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.ivars().path.replace(Some(absolute));
        self.ivars().lossy.set(loaded.lossy);
        self.update_title();

        // 측정용: BARIM_TIMING이 있으면 여는 데 걸린 시간을 표준 오류로 찍는다.
        if std::env::var_os("BARIM_TIMING").is_some() {
            eprintln!(
                "barim: {} 열기 — 읽기+색인 {:?}, 뷰 준비까지 {:?}, {lines}줄",
                path.display(),
                read,
                started.elapsed()
            );
        }
    }

    /// 저장한다. 경로가 없거나 `ask_path`면 저장 창을 띄운다. 저장했으면 true.
    fn save(&self, ask_path: bool) -> bool {
        let current = self.ivars().path.borrow().clone();
        let path = match current {
            Some(path) if !ask_path => {
                // 깨진 글자로 읽은 파일을 같은 자리에 저장하면 원래 바이트가 사라진다.
                if self.ivars().lossy.get() {
                    let detail = "UTF-8이 아닌 부분을 �로 바꿔 읽었습니다. 저장하면 그 부분의 원래 내용이 사라집니다.";
                    let choice = alert(self.mtm(), "그래도 저장할까요?", detail, &["저장", "취소"]);
                    if choice != NSAlertFirstButtonReturn {
                        return false;
                    }
                }
                path
            }
            _ => match self.ask_save_path() {
                Some(path) => path,
                None => return false,
            },
        };

        let editor = self.editor();
        if let Err(err) = editor.with_editor(|e| file::save(&path, e.buffer())) {
            let message = format!("“{}”을(를) 저장할 수 없습니다.", path.display());
            alert(self.mtm(), &message, &err.to_string(), &["확인"]);
            return false;
        }
        editor.mark_saved();
        self.ivars().path.replace(Some(path));
        self.ivars().lossy.set(false);
        self.update_title();
        true
    }

    fn ask_save_path(&self) -> Option<PathBuf> {
        let panel = NSSavePanel::savePanel(self.mtm());
        panel.setCanCreateDirectories(true);
        let name = match &*self.ivars().path.borrow() {
            Some(_) => self.display_name(),
            None => format!("{UNTITLED}.txt"),
        };
        panel.setNameFieldStringValue(&NSString::from_str(&name));
        if panel.runModal() != NSModalResponseOK {
            return None;
        }
        panel
            .URL()
            .and_then(|url| url.path())
            .map(|p| PathBuf::from(p.to_string()))
    }

    /// 수정된 문서를 버려도 되는지 묻는다. 저장했거나 버리기로 했으면 true.
    fn confirm_discard(&self) -> bool {
        if !self.editor().is_modified() {
            return true;
        }
        let message = format!("“{}”의 변경 사항을 저장할까요?", self.display_name());
        let detail = "저장하지 않으면 변경 사항이 사라집니다.";
        let choice = alert(
            self.mtm(),
            &message,
            detail,
            &["저장", "취소", "저장 안 함"],
        );
        if choice == NSAlertFirstButtonReturn {
            self.save(false)
        } else if choice == NSAlertSecondButtonReturn {
            false
        } else {
            // 창을 닫은 뒤 앱 종료에서 다시 묻지 않도록 저장된 것으로 친다.
            self.editor().mark_saved();
            true
        }
    }
}

/// 경고창을 띄우고 누른 버튼(NSAlertFirstButtonReturn부터)을 돌려준다.
fn alert(mtm: MainThreadMarker, message: &str, detail: &str, buttons: &[&str]) -> isize {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(message));
    alert.setInformativeText(&NSString::from_str(detail));
    for title in buttons {
        alert.addButtonWithTitle(&NSString::from_str(title));
    }
    alert.runModal()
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

    let scroll = NSScrollView::new(mtm);
    scroll.setHasVerticalScroller(true);
    scroll.setHasHorizontalScroller(true);
    scroll.setAutohidesScrollers(true);
    // 문서가 창보다 작을 때 남는 부분도 텍스트 배경색으로 보이게 한다.
    scroll.setDrawsBackground(true);
    scroll.setBackgroundColor(&NSColor::textBackgroundColor());

    let editor = EditorView::new(mtm);
    scroll.setDocumentView(Some(&editor));
    LineNumberRuler::install(mtm, &scroll, &editor);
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
