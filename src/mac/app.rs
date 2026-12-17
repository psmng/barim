//! NSApplication 시작과 앱 델리게이트.
//!
//! 문서마다 창이 하나씩이고(`document`), 창들은 macOS 기본 탭으로 모인다.
//! 새로 만들기·열기·최근 파일·찾기처럼 특정 문서에 매이지 않는 명령은
//! 응답 체인 끝의 앱 델리게이트가 받는다.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::time::Instant;

use barim::text::file;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSApplicationTerminateReply, NSControlStateValueOff, NSControlStateValueOn, NSMenuItem,
    NSModalResponseOK, NSOpenPanel,
};
use objc2_foundation::{NSArray, NSNotification, NSObject, NSObjectProtocol, NSURL};

use super::codec::CfCodec;
use super::document::{self, Document, alert};
use super::find_panel::FindPanel;
use super::mapper::SnapshotMapper;
use super::{menu, prefs, recent_menu, vi_mode};

#[derive(Default)]
struct Ivars {
    /// 찾기 창. 시작을 가볍게 하려고 처음 찾을 때 만든다.
    find: OnceCell<Retained<FindPanel>>,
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
            // `barim 파일…` 로 실행하면 그 파일들을 탭으로 연다. (-로 시작하는 건 시스템 인자)
            let paths: Vec<PathBuf> = std::env::args_os()
                .skip(1)
                .filter(|a| !a.to_string_lossy().starts_with('-'))
                .map(PathBuf::from)
                .collect();
            for path in &paths {
                self.open_path(path);
            }
            if document::all().is_empty() {
                Document::new(mtm).show(None);
            }

            let app = NSApplication::sharedApplication(mtm);
            #[allow(deprecated)] // activate()는 macOS 14 이상이라 하위 호환용으로 유지
            app.activateIgnoringOtherApps(true);

            // 측정용: BARIM_EXIT_AFTER_LAUNCH가 있으면 첫 창을 띄운 직후 종료한다.
            if std::env::var_os("BARIM_EXIT_AFTER_LAUNCH").is_some() {
                app.terminate(None);
            }
        }

        /// Finder에서 파일을 더블클릭하거나 "다음으로 열기", Dock 아이콘에 끌어다 놓기.
        /// 앱이 이걸로 시작되면 applicationDidFinishLaunching보다 먼저 오므로,
        /// 그때는 빈 새 문서를 따로 만들지 않는다.
        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _app: &NSApplication, urls: &NSArray<NSURL>) {
            for i in 0..urls.count() {
                if let Some(path) = urls.objectAtIndex(i).path() {
                    self.open_path(Path::new(&path.to_string()));
                }
            }
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn should_terminate_after_last_window_closed(&self, _app: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            // 수정된 문서마다 묻는다. 하나라도 취소하면 종료하지 않는다.
            if document::all().iter().all(|doc| doc.confirm_discard()) {
                NSApplicationTerminateReply::TerminateNow
            } else {
                NSApplicationTerminateReply::TerminateCancel
            }
        }
    }

    impl AppDelegate {
        /// 파일 > 새로 만들기 (⌘N): 새 탭에 빈 문서.
        #[unsafe(method(newDocument:))]
        fn new_document(&self, _sender: Option<&AnyObject>) {
            self.new_tab();
        }

        /// 탭 막대의 + 단추. 이 메서드가 있어야 AppKit이 + 단추를 보여 준다.
        #[unsafe(method(newWindowForTab:))]
        fn new_window_for_tab(&self, _sender: Option<&AnyObject>) {
            self.new_tab();
        }

        /// 파일 > 열기 (⌘O). 여러 개를 고르면 모두 탭으로 연다.
        #[unsafe(method(openDocument:))]
        fn open_document(&self, _sender: Option<&AnyObject>) {
            let panel = NSOpenPanel::openPanel(self.mtm());
            panel.setCanChooseFiles(true);
            panel.setCanChooseDirectories(false);
            panel.setAllowsMultipleSelection(true);
            if panel.runModal() != NSModalResponseOK {
                return;
            }
            let urls = panel.URLs();
            for i in 0..urls.count() {
                if let Some(path) = urls.objectAtIndex(i).path() {
                    self.open_path(Path::new(&path.to_string()));
                }
            }
        }

        /// 파일 > 최근 사용한 파일 > (파일)
        #[unsafe(method(openRecent:))]
        fn open_recent(&self, sender: Option<&NSMenuItem>) {
            if let Some(path) = sender.and_then(|item| recent_menu::path_at(item.tag())) {
                self.open_path(&path);
            }
        }

        /// 파일 > 최근 사용한 파일 > 메뉴 지우기
        #[unsafe(method(clearRecent:))]
        fn clear_recent(&self, _sender: Option<&AnyObject>) {
            recent_menu::clear();
        }

        /// 찾기 창이 앞에 있어도 ⌘S가 뒤의 문서를 저장하게 한다.
        /// (문서 창이 앞이면 응답 체인에서 문서가 먼저 받는다.)
        #[unsafe(method(saveDocument:))]
        fn save_document(&self, _sender: Option<&AnyObject>) {
            if let Some(doc) = document::current(self.mtm()) {
                doc.save(false);
            }
        }

        #[unsafe(method(saveDocumentAs:))]
        fn save_document_as(&self, _sender: Option<&AnyObject>) {
            if let Some(doc) = document::current(self.mtm()) {
                doc.save(true);
            }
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

        /// 편집 > vi 모드: 모든 문서에서 켜고 끈다 (설정에 기억).
        #[unsafe(method(toggleViMode:))]
        fn toggle_vi_mode(&self, _sender: Option<&AnyObject>) {
            let on = !vi_mode::enabled();
            vi_mode::set_enabled(on);
            for doc in document::all() {
                doc.editor().set_vi(on);
            }
        }

        /// 편집 > 자동 들여쓰기: 모든 문서에서 켜고 끈다 (설정에 기억).
        #[unsafe(method(toggleAutoIndent:))]
        fn toggle_auto_indent(&self, _sender: Option<&AnyObject>) {
            let on = !prefs::auto_indent();
            prefs::set_auto_indent(on);
            for doc in document::all() {
                doc.editor().set_auto_indent(on);
            }
        }

        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            match item.action() {
                Some(s) if s == sel!(toggleAutoIndent:) => {
                    item.setState(if prefs::auto_indent() {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(s) if s == sel!(toggleViMode:) => {
                    item.setState(if vi_mode::enabled() {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(s) if s == sel!(clearRecent:) => !recent_menu::is_empty(),
                Some(s) if s == sel!(saveDocument:) || s == sel!(saveDocumentAs:) => {
                    document::current(self.mtm()).is_some()
                }
                _ => true,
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

    fn find_panel(&self) -> &FindPanel {
        self.ivars().find.get_or_init(|| FindPanel::new(self.mtm()))
    }

    /// 빈 문서를 지금 창의 새 탭으로 연다.
    fn new_tab(&self) -> Retained<Document> {
        let mtm = self.mtm();
        let host = document::current(mtm);
        let doc = Document::new(mtm);
        doc.show(host.as_ref().map(|h| h.window()));
        doc
    }

    /// 파일을 연다. 이미 열려 있으면 그 탭으로 가고, 앞의 문서가 빈 새 문서면
    /// 그 자리에 연다. 아니면 새 탭.
    fn open_path(&self, path: &Path) {
        let mtm = self.mtm();
        let absolute = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(doc) = document::with_path(&absolute) {
            doc.show(None);
            recent_menu::note(&absolute);
            return;
        }

        let started = Instant::now();
        let loaded = match file::load(&absolute, None, &CfCodec, &SnapshotMapper) {
            Ok(loaded) => loaded,
            Err(err) => {
                recent_menu::remove(&absolute);
                let message = format!("“{}”을(를) 열 수 없습니다.", path.display());
                alert(mtm, &message, &err.to_string(), &["확인"]);
                return;
            }
        };
        let read = started.elapsed();
        let lines = loaded.buffer.line_count();
        let mapped = loaded.buffer.is_mapped();

        let doc = match document::current(mtm) {
            Some(doc) if doc.is_blank() => doc,
            _ => self.new_tab(),
        };
        doc.set_loaded(loaded, absolute.clone());
        doc.show(None);
        recent_menu::note(&absolute);

        // 측정용: BARIM_TIMING이 있으면 여는 데 걸린 시간을 표준 오류로 찍는다.
        if std::env::var_os("BARIM_TIMING").is_some() {
            eprintln!(
                "barim: {} 열기 — 읽기+색인 {:?}, 뷰 준비까지 {:?}, {lines}줄, 연결 {mapped}",
                path.display(),
                read,
                started.elapsed()
            );
        }
    }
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
