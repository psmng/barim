//! NSApplication 시작과 앱 델리게이트.
//!
//! 문서마다 창이 하나씩이고(`document`), 창들은 macOS 기본 탭으로 모인다.
//! 새로 만들기·열기·최근 파일·찾기처럼 특정 문서에 매이지 않는 명령은
//! 응답 체인 끝의 앱 델리게이트가 받는다.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::time::Instant;

use barim::text::file;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate,
    NSApplicationTerminateReply, NSControlStateValueOff, NSControlStateValueOn, NSFont,
    NSFontManager, NSMenuItem, NSModalResponseOK, NSOpenPanel, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSNotification, NSObject, NSObjectProtocol, NSString, NSTimer, NSURL,
};

use super::codec::CfCodec;
use super::document::{self, Document, alert};
use super::find_panel::FindPanel;
use super::mapper::SnapshotMapper;
use super::sandbox;
use super::{fonts, menu, prefs, recent_menu, restore, vi_mode};

#[derive(Default)]
struct Ivars {
    /// 찾기 창. 시작을 가볍게 하려고 처음 찾을 때 만든다.
    find: OnceCell<Retained<FindPanel>>,
    /// 시작을 마쳤는지. 그 전에 Finder가 연 파일은 복구·창 복원 뒤에 연다.
    launched: Cell<bool>,
    pending: RefCell<Vec<PathBuf>>,
}

/// 복구 파일을 새로 쓸지 보는 간격 (초).
const AUTOSAVE_SECS: f64 = 3.0;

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
            // 갑자기 꺼졌던 글을 먼저 되살리고, 지난번 창을 다시 연 뒤, 이번에 열라고 한
            // 파일을 연다.
            let recovered = restore::recover(mtm);
            if prefs::restore_session() {
                restore::reopen_session(mtm);
            }
            // `barim 파일…` 로 실행하면 그 파일들을 탭으로 연다 (시스템 인자는 뺀다).
            let mut paths = barim::session::file_args(std::env::args_os().skip(1));
            paths.append(&mut self.ivars().pending.take());
            self.ivars().launched.set(true);
            for path in &paths {
                open_path(self.mtm(), path);
            }
            if document::all().is_empty() {
                Document::new(mtm).show(None);
            }
            if recovered > 0 {
                let message = barim::trf!("저장하지 않은 문서 {recovered}개를 되살렸습니다.", "Recovered {recovered} unsaved document(s).");
                let detail = barim::tr!("barim이 지난번에 제대로 끝나지 않았습니다. 되살린 문서는 저장하거나 닫을 때까지 남아 있습니다.", "barim didn’t quit normally last time. Recovered documents are kept until you save or close them.");
                alert(mtm, &message, detail, &[barim::tr!("확인", "OK")]);
            }
            // 고친 문서의 복구 파일을 몇 초마다 새로 쓴다.
            // SAFETY: 이 객체에 정의된 셀렉터. 타이머가 이 객체를 붙잡는다 (앱과 수명이 같다).
            let timer = unsafe {
                NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                    AUTOSAVE_SECS,
                    self,
                    sel!(autosaveTick:),
                    None,
                    true,
                )
            };
            timer.setTolerance(1.0);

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
                let url = urls.objectAtIndex(i);
                // 파일만 연다 (URL 스킴은 등록하지 않았지만, 들어와도 경로로 착각하지 않게).
                if !url.isFileURL() {
                    continue;
                }
                if let Some(path) = url.path() {
                    let path = PathBuf::from(path.to_string());
                    if self.ivars().launched.get() {
                        open_path(self.mtm(), &path);
                    } else {
                        self.ivars().pending.borrow_mut().push(path);
                    }
                }
            }
        }

        /// 모든 문서를 확인하고 끝날 때: 창을 기억하고 복구 파일을 치운다.
        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _notification: &NSNotification) {
            if prefs::restore_session() {
                restore::save_session();
            }
            for doc in document::all() {
                doc.drop_recovery();
            }
            // 쓰던 복구 파일이 끝나야 지울 수 있다 (닫은 문서 것까지).
            document::wait_writers(std::time::Duration::from_secs(10));
            restore::release_owner();
        }

        /// 다른 앱에서 돌아오면 앞의 문서가 바깥에서 바뀌었는지 본다
        /// (창이 다시 key가 될 때도 보지만, 그 알림이 안 오는 경우를 위해).
        #[unsafe(method(applicationDidBecomeActive:))]
        fn did_become_active(&self, _notification: &NSNotification) {
            if let Some(doc) = document::current(self.mtm()) {
                doc.check_disk();
            }
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn should_terminate_after_last_window_closed(&self, _app: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            // 수정된 문서마다 묻는다. 하나라도 취소하면 종료하지 않는다.
            let selection = restore::selection(self.mtm());
            if document::all().iter().all(|doc| doc.confirm_discard()) {
                // 묻느라 앞으로 꺼낸 탭이 아니라 원래 보던 탭을 기억하도록.
                restore::reselect(selection);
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
            new_tab(self.mtm());
        }

        /// 탭 막대의 + 단추. 이 메서드가 있어야 AppKit이 + 단추를 보여 준다.
        #[unsafe(method(newWindowForTab:))]
        fn new_window_for_tab(&self, _sender: Option<&AnyObject>) {
            new_tab(self.mtm());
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
                    open_path(self.mtm(), Path::new(&path.to_string()));
                }
            }
        }

        /// 파일 > 최근 사용한 파일 > (파일)
        #[unsafe(method(openRecent:))]
        fn open_recent(&self, sender: Option<&NSMenuItem>) {
            if let Some(path) = sender.and_then(|item| recent_menu::path_at(item.tag())) {
                open_path(self.mtm(), &path);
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

        /// 보기 > 글자 크게 (⌘+, ⌘=)
        #[unsafe(method(makeTextBigger:))]
        fn make_text_bigger(&self, _sender: Option<&AnyObject>) {
            let size = prefs::font_size();
            let next = SIZES.iter().copied().find(|&s| s > size + 0.01).unwrap_or(fonts::MAX_SIZE);
            set_font(prefs::font_name().as_deref(), next);
        }

        /// 보기 > 글자 작게 (⌘-)
        #[unsafe(method(makeTextSmaller:))]
        fn make_text_smaller(&self, _sender: Option<&AnyObject>) {
            let size = prefs::font_size();
            let next = SIZES
                .iter()
                .rev()
                .copied()
                .find(|&s| s < size - 0.01)
                .unwrap_or(fonts::MIN_SIZE);
            set_font(prefs::font_name().as_deref(), next);
        }

        /// 보기 > 기본 크기 (⌘0)
        #[unsafe(method(makeTextStandardSize:))]
        fn make_text_standard_size(&self, _sender: Option<&AnyObject>) {
            set_font(prefs::font_name().as_deref(), fonts::DEFAULT_SIZE);
        }

        /// 보기 > 글꼴… : 글꼴 패널을 지금 글꼴로 연다.
        #[unsafe(method(showFonts:))]
        fn show_fonts(&self, _sender: Option<&AnyObject>) {
            let manager = NSFontManager::sharedFontManager(self.mtm());
            if let Some(font) = current_ns_font() {
                manager.setSelectedFont_isMultiple(&font, false);
            }
            // SAFETY: 표준 글꼴 패널을 띄운다.
            unsafe { manager.orderFrontFontPanel(None) };
        }

        /// 글꼴 패널에서 고른 글꼴. 고정폭 글꼴만 받는다.
        #[unsafe(method(changeFont:))]
        fn change_font(&self, _sender: Option<&AnyObject>) {
            let Some(current) = current_ns_font() else {
                return;
            };
            let chosen = NSFontManager::sharedFontManager(self.mtm()).convertFont(&current);
            let name = chosen.fontName().to_string();
            let size = chosen.pointSize().clamp(fonts::MIN_SIZE, fonts::MAX_SIZE);
            match fonts::font_named(&name, size) {
                Some(font) if fonts::is_fixed_pitch(&font) => set_font(Some(&name), size),
                _ => objc2_app_kit::NSBeep(),
            }
        }

        /// 보기 > 공백 보기 (설정에 기억)
        #[unsafe(method(toggleWhitespace:))]
        fn toggle_whitespace(&self, _sender: Option<&AnyObject>) {
            let on = !prefs::show_whitespace();
            prefs::set_show_whitespace(on);
            for doc in document::all() {
                doc.editor().set_show_whitespace(on);
            }
        }

        /// 보기 > 자동 줄바꿈 (설정에 기억)
        #[unsafe(method(toggleSoftWrap:))]
        fn toggle_soft_wrap(&self, _sender: Option<&AnyObject>) {
            let on = !prefs::soft_wrap();
            prefs::set_soft_wrap(on);
            for doc in document::all() {
                doc.editor().set_soft_wrap(on);
            }
        }

        #[unsafe(method(autosaveTick:))]
        fn autosave_tick(&self, _timer: Option<&AnyObject>) {
            for doc in document::all() {
                doc.autosave();
            }
        }

        /// 파일 > 페이지 설정… (⇧⌘P). 메뉴에서 NSApplication의 runPageLayout:을 바로
        /// 부르면 AppKit이 항목을 꺼 두므로 여기서 대신 부른다.
        #[unsafe(method(showPageSetup:))]
        fn show_page_setup(&self, _sender: Option<&AnyObject>) {
            let app = NSApplication::sharedApplication(self.mtm());
            // SAFETY: NSApplication의 runPageLayout:은 보낸 쪽(nil 가능)만 받는다.
            let _: () = unsafe { msg_send![&*app, runPageLayout: None::<&AnyObject>] };
        }

        /// 도움말 > barim 도움말 (⌘?): 시스템 언어에 맞는 사용 설명서.
        #[unsafe(method(openHelp:))]
        fn open_help(&self, _sender: Option<&AnyObject>) {
            open_web(if barim::l10n::english() {
                "https://github.com/psmng/barim/blob/master/docs/help.md"
            } else {
                "https://github.com/psmng/barim/blob/master/README.md#readme"
            });
        }

        /// 도움말 > 문제 신고·문의
        #[unsafe(method(openIssues:))]
        fn open_issues(&self, _sender: Option<&AnyObject>) {
            open_web("https://github.com/psmng/barim/issues");
        }

        /// 도움말 > 개인정보 처리방침
        #[unsafe(method(openPrivacy:))]
        fn open_privacy(&self, _sender: Option<&AnyObject>) {
            open_web("https://github.com/psmng/barim/blob/master/PRIVACY.md");
        }

        /// 파일 > 끝낼 때 열린 파일 기억
        #[unsafe(method(toggleRestoreSession:))]
        fn toggle_restore_session(&self, _sender: Option<&AnyObject>) {
            let on = !prefs::restore_session();
            prefs::set_restore_session(on);
            if !on {
                restore::forget_session();
            }
        }

        /// 편집 > 다른 기기와 클립보드 공유 (유니버설 클립보드)
        #[unsafe(method(toggleShareClipboard:))]
        fn toggle_share_clipboard(&self, _sender: Option<&AnyObject>) {
            prefs::set_share_clipboard(!prefs::share_clipboard());
        }

        /// 보기 > 탭 너비 > (tag 칸)
        #[unsafe(method(setTabWidth:))]
        fn set_tab_width(&self, sender: Option<&NSMenuItem>) {
            if let Some(cells) = sender.and_then(|item| usize::try_from(item.tag()).ok()) {
                prefs::set_tab_width(cells);
                apply_metrics();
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
                Some(s) if s == sel!(toggleWhitespace:) => {
                    item.setState(if prefs::show_whitespace() {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(s) if s == sel!(toggleRestoreSession:) => {
                    item.setState(if prefs::restore_session() {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(s) if s == sel!(toggleShareClipboard:) => {
                    item.setState(if prefs::share_clipboard() {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(s) if s == sel!(toggleSoftWrap:) => {
                    item.setState(if prefs::soft_wrap() {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(s) if s == sel!(setTabWidth:) => {
                    item.setState(if item.tag() as usize == prefs::tab_width() {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(s) if s == sel!(makeTextBigger:) => prefs::font_size() < fonts::MAX_SIZE,
                Some(s) if s == sel!(makeTextSmaller:) => prefs::font_size() > fonts::MIN_SIZE,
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

/// 기본 브라우저로 웹 페이지를 연다.
fn open_web(address: &str) {
    if let Some(url) = NSURL::URLWithString(&NSString::from_str(address)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

/// 글자 크게·작게가 지나가는 크기.
const SIZES: [f64; 17] = [
    8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 16.0, 18.0, 20.0, 24.0, 28.0, 32.0, 36.0, 48.0, 64.0,
    72.0,
];

/// 글꼴을 기억하고 모든 창에 바로 쓴다.
fn set_font(name: Option<&str>, size: f64) {
    prefs::set_font(name, size);
    apply_metrics();
}

/// 설정에서 글꼴 측정값을 다시 만들어 모든 창에 쓴다.
fn apply_metrics() {
    fonts::rebuild();
    for doc in document::all() {
        doc.editor().apply_metrics();
    }
}

/// 지금 편집 글꼴을 NSFont로.
pub(super) fn current_ns_font() -> Option<Retained<NSFont>> {
    let font = fonts::current().font.clone();
    // SAFETY: 유효한 글꼴의 이름과 크기를 읽는다.
    let (name, size) = unsafe { (font.post_script_name().to_string(), font.size()) };
    NSFont::fontWithName_size(&NSString::from_str(&name), size)
}

impl AppDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars::default());
        // SAFETY: NSObject의 기본 init 호출.
        unsafe { msg_send![super(this), init] }
    }

    fn find_panel(&self) -> &FindPanel {
        self.ivars().find.get_or_init(|| FindPanel::new(self.mtm()))
    }
}

/// 빈 문서를 지금 창의 새 탭으로 연다.
fn new_tab(mtm: MainThreadMarker) -> Retained<Document> {
    let host = document::current(mtm);
    let doc = Document::new(mtm);
    doc.show(host.as_ref().map(|h| h.window()));
    doc
}

/// 파일을 연다. 이미 열려 있으면 그 탭으로 가고, 앞의 문서가 빈 새 문서면
/// 그 자리에 연다. 아니면 새 탭.
pub fn open_path(mtm: MainThreadMarker, path: &Path) {
    // 최근 목록에서 고른 파일이면 남겨 둔 북마크로 권한을 되찾는다 (App Sandbox).
    let path = &sandbox::access(path);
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
            let message = barim::trf!(
                "“{}”을(를) 열 수 없습니다.",
                "Couldn’t open “{}”.",
                path.display()
            );
            let detail = if err.kind() == std::io::ErrorKind::PermissionDenied {
                barim::tr!(
                    "이 파일을 읽을 권한이 없습니다. 열기 창(⌘O)이나 Finder, 창에 끌어다 놓기로 열어 주세요. 터미널에서는 open -a barim 파일 을 쓰세요.",
                    "barim doesn’t have permission to read this file. Open it with File > Open (⌘O), from the Finder, or by dragging it onto a window. In Terminal, use open -a barim file."
                )
                .to_string()
            } else {
                err.to_string()
            };
            alert(mtm, &message, &detail, &[barim::tr!("확인", "OK")]);
            return;
        }
    };
    let read = started.elapsed();
    let lines = loaded.buffer.line_count();
    let mapped = loaded.buffer.is_mapped();

    let doc = match document::current(mtm) {
        Some(doc) if doc.is_blank() => doc,
        _ => new_tab(mtm),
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

/// 앱을 시작하고 이벤트 루프를 돈다. 반환하지 않는다.
pub fn run() {
    let mtm = MainThreadMarker::new().expect("barim은 메인 스레드에서 시작해야 합니다");
    let app = NSApplication::sharedApplication(mtm);
    // .app 번들 없이 실행해도 Dock 아이콘과 메뉴바가 나오도록 한다.
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    // 메뉴를 만들기 전에 언어를 정한다 (한국어가 영어보다 앞에 있으면 한국어).
    let languages = prefs::languages();
    barim::l10n::set_english(barim::l10n::prefers_english(
        languages.iter().map(String::as_str),
    ));
    menu::install(&app, mtm);

    let delegate = AppDelegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}
