//! 문서 하나 = 창 하나. 창들은 macOS 기본 탭으로 한 창에 모인다.
//!
//! 문서는 자기 창의 델리게이트라서 응답 체인(텍스트 뷰 → 창 → 델리게이트)으로
//! 저장 명령을 받는다. 열린 문서 목록은 이 모듈이 들고 있다.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use barim::session;
use barim::text::Buffer;
use barim::text::encoding::Encoding;
use barim::text::file::{self, Stamp};
use barim::text::highlight::Syntax;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSApplication,
    NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSControlStateValueOff,
    NSControlStateValueOn, NSMenuItem, NSModalResponseOK, NSSavePanel, NSScrollView, NSView,
    NSWindow, NSWindowDelegate, NSWindowOrderingMode, NSWindowStyleMask, NSWindowTabbingMode,
};
use objc2_foundation::{
    NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, ns_string,
};

use super::codec::CfCodec;
use super::editor_view::EditorView;
use super::line_numbers::LineNumberRuler;
use super::mapper::SnapshotMapper;
use super::print;
use super::sandbox::{self, ReplacementAside};
use super::status_bar::{self, StatusBar};
use super::vi_mode;
use super::{prefs, recent_menu, restore};

/// 새 창의 기본 크기 (포인트 단위).
const INITIAL_WIDTH: f64 = 900.0;
const INITIAL_HEIGHT: f64 = 640.0;
fn untitled() -> &'static str {
    barim::tr!("제목 없음", "Untitled")
}

thread_local! {
    /// 열린 문서들. 여기서 빠지면 문서와 창이 해제된다.
    static DOCUMENTS: RefCell<Vec<Retained<Document>>> = const { RefCell::new(Vec::new()) };
}

pub struct Ivars {
    window: Retained<NSWindow>,
    editor: Retained<EditorView>,
    /// 파일 경로. 새 문서면 없음.
    path: RefCell<Option<PathBuf>>,
    /// 파일 인코딩. 저장할 때 이 인코딩으로 쓴다.
    encoding: Cell<Encoding>,
    /// 파일에 실제로 쓰여 있는 인코딩. `encoding`과 다르면 저장할 것이 있다.
    saved_encoding: Cell<Encoding>,
    /// 마지막으로 읽거나 저장했을 때의 디스크 상태. 창이 앞으로 올 때 비교한다.
    stamp: Cell<Option<Stamp>>,
    /// 파일이 디스크에서 사라졌다 (저장할 것이 있는 것으로 본다).
    missing: Cell<bool>,
    /// 바깥에서 바뀐 파일 대신 이 창의 글을 두기로 했다 (디스크와 다르므로 저장할
    /// 것이 있는 것으로 본다. 실행 취소로 처음까지 가도).
    kept_mine: Cell<bool>,
    /// 바깥 변경을 묻는 중 (경고창 때문에 창이 다시 앞으로 와도 또 묻지 않게).
    checking: Cell<bool>,
    /// 이 앱 안에서의 문서 번호 (복구 파일 이름).
    id: u64,
    /// 복구 파일에 마지막으로 쓴 (문서 판 `Buffer::rev`, 인코딩 번호). 없으면 None.
    snap: Cell<Option<(u64, usize)>>,
    /// 복구 파일을 마지막으로 쓰기 시작한 때.
    snap_at: Cell<Option<Instant>>,
    /// 복구 파일을 쓰는 뒤쪽 스레드와 나누는 상태.
    writer: Arc<Writer>,
}

/// 복구 파일 쓰기 상태 (메인 스레드와 쓰는 스레드가 같이 본다).
#[derive(Default)]
struct Writer {
    /// 쓰는 중.
    busy: AtomicBool,
    /// 다 쓴 뒤 지워야 한다 (쓰는 사이에 저장했거나 닫았다).
    discard: AtomicBool,
}

/// 복구 파일을 다시 쓰는 최소 간격. 큰 문서는 크기에 비례해 더 길게 (초당 8 MB).
const SNAPSHOT_MIN_SECS: f64 = 3.0;
const SNAPSHOT_BYTES_PER_SEC: f64 = 8e6;

thread_local! {
    static NEXT_ID: Cell<u64> = const { Cell::new(1) };
}

/// 복구 파일을 쓰고 있는 스레드 수 (닫은 문서 것도). 끝낼 때 다 쓸 때까지 기다린다.
static WRITING: AtomicUsize = AtomicUsize::new(0);

/// 쓰고 있는 복구 파일이 다 끝날 때까지 (최대 `limit`) 기다린다.
pub fn wait_writers(limit: std::time::Duration) {
    let start = Instant::now();
    while WRITING.load(Ordering::SeqCst) > 0 && start.elapsed() < limit {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// `Encoding::ALL` 안의 번호 (복구 파일에 남긴다).
fn encoding_index(encoding: Encoding) -> usize {
    Encoding::ALL
        .iter()
        .position(|&e| e == encoding)
        .unwrap_or(0)
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BarimDocument"]
    #[ivars = Ivars]
    pub struct Document;

    unsafe impl NSObjectProtocol for Document {}

    unsafe impl NSWindowDelegate for Document {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            self.confirm_discard()
        }

        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            self.forget();
        }

        /// 창(탭)이 앞으로 오면 바깥에서 파일을 바꿨는지 본다.
        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _notification: &NSNotification) {
            self.check_disk();
        }
    }

    impl Document {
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

        /// 파일 > 인코딩 지정해서 다시 열기 > (인코딩). tag가 Encoding::ALL 번호.
        #[unsafe(method(reopenWithEncoding:))]
        fn reopen_with_encoding(&self, sender: Option<&NSMenuItem>) {
            if let Some(encoding) = sender.and_then(encoding_of) {
                self.reopen(encoding);
            }
        }

        /// 파일 > 저장할 인코딩 > (인코딩). 다음 저장부터 이 인코딩으로 쓴다.
        #[unsafe(method(setSaveEncoding:))]
        fn set_save_encoding(&self, sender: Option<&NSMenuItem>) {
            if let Some(encoding) = sender.and_then(encoding_of)
                && encoding != self.ivars().encoding.get()
            {
                self.ivars().encoding.set(encoding);
                self.update_title();
            }
        }

        /// 파일 > 인쇄… (⌘P)
        #[unsafe(method(printDocument:))]
        fn print_document(&self, _sender: Option<&AnyObject>) {
            self.print();
        }

        /// 파일 > 저장된 상태로 되돌리기
        #[unsafe(method(revertDocumentToSaved:))]
        fn revert_document_to_saved(&self, _sender: Option<&AnyObject>) {
            self.revert();
        }

        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            match item.action() {
                Some(s) if s == sel!(revertDocumentToSaved:) => {
                    self.ivars().path.borrow().is_some() && self.is_dirty()
                }
                Some(s) if s == sel!(setSaveEncoding:) => {
                    let current = encoding_of(item) == Some(self.ivars().encoding.get());
                    item.setState(if current {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(s) if s == sel!(reopenWithEncoding:) => self.ivars().path.borrow().is_some(),
                _ => true,
            }
        }
    }
);

impl Document {
    /// 빈 문서와 그 창을 만들고 목록에 넣는다. 창은 아직 보이지 않는다.
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let (window, editor) = new_window(mtm);
        let ivars = Ivars {
            window,
            editor,
            path: RefCell::new(None),
            encoding: Cell::new(Encoding::Utf8),
            saved_encoding: Cell::new(Encoding::Utf8),
            stamp: Cell::new(None),
            missing: Cell::new(false),
            kept_mine: Cell::new(false),
            checking: Cell::new(false),
            id: NEXT_ID.with(|n| n.replace(n.get() + 1)),
            snap: Cell::new(None),
            snap_at: Cell::new(None),
            writer: Arc::default(),
        };
        let this: Retained<Self> = {
            let this = Self::alloc(mtm).set_ivars(ivars);
            // SAFETY: NSObject의 기본 init 호출.
            unsafe { msg_send![super(this), init] }
        };
        this.window()
            .setDelegate(Some(ProtocolObject::from_ref(&*this)));
        this.update_title();
        DOCUMENTS.with_borrow_mut(|docs| docs.push(this.clone()));
        this
    }

    pub fn window(&self) -> &NSWindow {
        &self.ivars().window
    }

    pub fn editor(&self) -> &Retained<EditorView> {
        &self.ivars().editor
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.ivars().path.borrow().clone()
    }

    /// 저장하지 않은 변경이 있는지 (글, 저장할 인코딩, 사라진 파일).
    pub fn is_dirty(&self) -> bool {
        let iv = self.ivars();
        self.has_edits() || iv.missing.get() || iv.kept_mine.get()
    }

    /// 이 편집기에서 고친 것이 있는지 (글 또는 저장할 인코딩).
    fn has_edits(&self) -> bool {
        let iv = self.ivars();
        self.editor().is_modified() || iv.encoding.get() != iv.saved_encoding.get()
    }

    /// 파일 없이, 고치지도 않은 빈 문서인지 (파일을 열면 이 자리를 쓴다).
    pub fn is_blank(&self) -> bool {
        self.ivars().path.borrow().is_none()
            && !self.editor().is_modified()
            && self.editor().with_editor(|e| e.buffer().is_empty())
    }

    /// 읽은 파일을 이 문서에 넣는다. `path`는 절대 경로.
    pub fn set_loaded(&self, loaded: file::Loaded, path: PathBuf) {
        self.ivars().stamp.set(Stamp::of(&path).ok());
        self.ivars().missing.set(false);
        self.ivars().kept_mine.set(false);
        self.editor().set_buffer(loaded.buffer);
        self.editor().set_syntax(Syntax::for_path(&path));
        self.ivars().path.replace(Some(path));
        self.ivars().encoding.set(loaded.encoding);
        self.ivars().saved_encoding.set(loaded.encoding);
        self.update_title();
    }

    /// 창을 앞으로 가져온다. `tab_of`가 있으면 그 창의 탭으로 붙인다.
    pub fn show(&self, tab_of: Option<&NSWindow>) {
        let window = self.window();
        if let Some(host) = tab_of
            && !std::ptr::eq(host, window)
        {
            host.addTabbedWindow_ordered(window, NSWindowOrderingMode::Above);
        }
        window.makeKeyAndOrderFront(None);
    }

    fn display_name(&self) -> String {
        match &*self.ivars().path.borrow() {
            Some(path) => path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
            None => untitled().to_string(),
        }
    }

    /// 창 제목(탭 이름)과 수정됨 표시를 지금 문서에 맞춘다.
    fn update_title(&self) {
        let window = self.window();
        match &*self.ivars().path.borrow() {
            Some(path) => {
                // setTitleWithRepresentedFilename은 탭 이름에 폴더 경로까지 붙인다.
                window.setTitle(&NSString::from_str(&self.display_name()));
                window.setRepresentedFilename(&NSString::from_str(&path.to_string_lossy()));
            }
            None => {
                window.setRepresentedFilename(ns_string!(""));
                window.setTitle(&NSString::from_str(untitled()));
            }
        }
        window.setDocumentEdited(self.is_dirty());
        // 부제목: 인코딩 · 줄바꿈
        let newline = match self.editor().with_editor(|e| e.newline()) {
            "\r\n" => "CRLF",
            _ => "LF",
        };
        let encoding = self.ivars().encoding.get().name();
        let subtitle = match self.editor().syntax() {
            Some(syntax) => format!("{} · {encoding} · {newline}", syntax.label()),
            None => format!("{encoding} · {newline}"),
        };
        window.setSubtitle(&NSString::from_str(&subtitle));
    }

    /// 파일을 지정한 인코딩으로 다시 읽는다. 고친 내용이 있으면 먼저 묻는다.
    fn reopen(&self, encoding: Encoding) {
        let Some(path) = self.path() else {
            return;
        };
        if self.is_dirty() {
            let message = barim::trf!("{}(으)로 다시 열까요?", "Reopen as {}?", encoding.name());
            let detail = barim::tr!(
                "다시 열면 저장하지 않은 변경 사항이 사라집니다.",
                "Reopening discards your unsaved changes."
            );
            let choice = alert(
                self.mtm(),
                &message,
                detail,
                &[
                    barim::tr!("다시 열기", "Reopen"),
                    barim::tr!("취소", "Cancel"),
                ],
            );
            if choice != NSAlertFirstButtonReturn {
                return;
            }
        }
        match file::load(&path, Some(encoding), &CfCodec, &SnapshotMapper) {
            Ok(loaded) => self.set_loaded(loaded, path),
            Err(err) => {
                let message = barim::trf!(
                    "“{}”을(를) 다시 열 수 없습니다.",
                    "Couldn’t reopen “{}”.",
                    self.display_name()
                );
                alert(
                    self.mtm(),
                    &message,
                    &err.to_string(),
                    &[barim::tr!("확인", "OK")],
                );
            }
        }
    }

    /// 글 전체를 인쇄한다. 아주 큰 글이면 오래 걸릴 수 있다고 먼저 묻는다.
    fn print(&self) {
        let text = self
            .editor()
            .with_editor(|e| (e.buffer().len() <= print::LARGE_BYTES).then(|| e.buffer().text()));
        let text = match text {
            Some(text) => text,
            None => {
                let message = barim::tr!("큰 문서를 인쇄할까요?", "Print this large document?");
                let detail = barim::tr!(
                    "쪽을 나누는 데 시간이 오래 걸리고 종이가 많이 들 수 있습니다.",
                    "Laying out the pages can take a long time and use many sheets of paper."
                );
                let choice = alert(
                    self.mtm(),
                    message,
                    detail,
                    &[barim::tr!("인쇄", "Print"), barim::tr!("취소", "Cancel")],
                );
                if choice != NSAlertFirstButtonReturn {
                    return;
                }
                self.editor().with_editor(|e| e.buffer().text())
            }
        };
        print::run(self.mtm(), self.window(), &self.display_name(), &text);
    }

    /// 마지막으로 저장한 내용으로 되돌린다 (실행 취소 기록도 지운다).
    fn revert(&self) {
        let Some(path) = self.path() else {
            return;
        };
        if !self.is_dirty() {
            return;
        }
        let message = barim::trf!(
            "“{}”을(를) 저장된 상태로 되돌릴까요?",
            "Revert “{}” to the saved version?",
            self.display_name()
        );
        let detail = barim::tr!(
            "저장하지 않은 변경 사항이 사라지며, 실행 취소로 되살릴 수 없습니다.",
            "Your unsaved changes will be lost and can’t be undone."
        );
        let choice = alert(
            self.mtm(),
            &message,
            detail,
            &[
                barim::tr!("되돌리기", "Revert"),
                barim::tr!("취소", "Cancel"),
            ],
        );
        if choice != NSAlertFirstButtonReturn {
            return;
        }
        let iv = self.ivars();
        iv.checking.set(true);
        if self.reload_from_disk(&path) {
            iv.stamp.set(Stamp::of(&path).ok());
            iv.missing.set(false);
            self.drop_recovery();
        }
        iv.checking.set(false);
        self.update_title();
    }

    /// 바깥에서 파일을 바꾸거나 지웠는지 본다. 고친 것이 없으면 조용히 다시 읽고,
    /// 있으면 어느 쪽을 남길지 묻는다. 지워졌으면 알리고 저장할 것이 있는 것으로 둔다.
    pub fn check_disk(&self) {
        let iv = self.ivars();
        let Some(path) = self.path() else {
            return;
        };
        if iv.checking.get() || iv.stamp.get().is_none() {
            return;
        }
        iv.checking.set(true);
        match Stamp::of(&path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if !iv.missing.replace(true) {
                    self.update_title();
                    let message = barim::trf!(
                        "“{}”이(가) 디스크에서 사라졌습니다.",
                        "“{}” was deleted from the disk.",
                        self.display_name()
                    );
                    let detail = barim::tr!(
                        "내용은 편집기에 남아 있습니다. 저장하면 파일을 다시 만듭니다.",
                        "The text is still in the editor. Saving creates the file again."
                    );
                    alert(self.mtm(), &message, detail, &[barim::tr!("확인", "OK")]);
                }
            }
            // 읽을 권한이 없어졌거나 디스크를 뺀 경우 등: 묻지 않는다.
            Err(_) => {}
            Ok(now) if Some(now) == iv.stamp.get() && !iv.missing.get() => {}
            Ok(now) => {
                // 묻는 동안 다시 묻지 않게 먼저 지금 상태를 기억한다.
                let before = iv.stamp.replace(Some(now));
                iv.missing.set(false);
                let reload = !(self.has_edits() || iv.kept_mine.get()) || {
                    self.window().makeKeyAndOrderFront(None);
                    let message = barim::trf!(
                        "“{}”이(가) 다른 프로그램에서 바뀌었습니다.",
                        "“{}” was changed by another program.",
                        self.display_name()
                    );
                    let detail = barim::tr!(
                        "다시 읽으면 이 창에서 저장하지 않은 변경 사항이 사라집니다.",
                        "Reloading discards the unsaved changes in this window."
                    );
                    let choice = alert(
                        self.mtm(),
                        &message,
                        detail,
                        &[
                            barim::tr!("다시 읽기", "Reload"),
                            barim::tr!("내 것 유지", "Keep Mine"),
                        ],
                    );
                    choice == NSAlertFirstButtonReturn
                };
                if reload {
                    if !self.reload_from_disk(&path) {
                        // 못 읽었으면 다음에 창으로 돌아올 때 다시 해 본다.
                        iv.stamp.set(before);
                    }
                } else {
                    iv.kept_mine.set(true);
                }
                self.update_title();
            }
        }
        iv.checking.set(false);
    }

    /// 디스크 내용으로 바꾼다 (같은 인코딩으로, 안 되면 알아내서). 읽었으면 true.
    fn reload_from_disk(&self, path: &Path) -> bool {
        let iv = self.ivars();
        let loaded = file::load(
            path,
            Some(iv.saved_encoding.get()),
            &CfCodec,
            &SnapshotMapper,
        )
        .or_else(|_| file::load(path, None, &CfCodec, &SnapshotMapper));
        match loaded {
            Ok(loaded) => {
                self.editor().reload_buffer(loaded.buffer);
                iv.encoding.set(loaded.encoding);
                iv.saved_encoding.set(loaded.encoding);
                iv.kept_mine.set(false);
                true
            }
            Err(err) => {
                let message = barim::trf!(
                    "“{}”을(를) 다시 읽을 수 없습니다.",
                    "Couldn’t reload “{}”.",
                    self.display_name()
                );
                alert(
                    self.mtm(),
                    &message,
                    &err.to_string(),
                    &[barim::tr!("확인", "OK")],
                );
                false
            }
        }
    }

    /// 저장한다. 경로가 없거나 `ask_path`면 저장 창을 띄운다. 저장했으면 true
    /// (바깥에서 바뀐 파일을 다시 읽기로 해서 저장할 것이 없어진 때도 true).
    pub fn save(&self, ask_path: bool) -> bool {
        let current = self.path();
        let path = match current {
            Some(path) if !ask_path => path,
            _ => match self.ask_save_path() {
                Some(path) => path,
                None => return false,
            },
        };
        let iv = self.ivars();
        // 저장하는 동안에는 (경고창이 닫혀 창이 다시 key가 되어도) 바깥 변경을 따로
        // 묻지 않는다. 같은 변경을 두 번 물어 고친 글을 버리게 될 수 있다.
        let was_checking = iv.checking.replace(true);
        let saved = match self.before_write(&path) {
            BeforeWrite::Write => self.write_to(path),
            BeforeWrite::Reloaded => true,
            BeforeWrite::Cancel => false,
        };
        iv.checking.set(was_checking);
        saved
    }

    /// 저장하려는 파일이 이 창에서 마지막으로 본 뒤 바깥에서 바뀌었는지 본다.
    /// 다른 파일에 저장하거나, 바뀌지 않았거나, 이미 "내 것 유지"를 골랐으면 그냥 쓴다.
    /// 이 창에서 고친 것이 없으면 조용히 다시 읽고, 있으면 묻는다.
    fn before_write(&self, path: &Path) -> BeforeWrite {
        let iv = self.ivars();
        if self.path().as_deref() != Some(path) {
            return BeforeWrite::Write;
        }
        let (Some(known), Ok(now)) = (iv.stamp.get(), Stamp::of(path)) else {
            return BeforeWrite::Write;
        };
        if now == known {
            return BeforeWrite::Write;
        }
        // 파일이 (다시) 있으니 사라졌던 표시는 끈다.
        iv.missing.set(false);
        let reloaded = |doc: &Self| {
            iv.stamp.set(Some(now));
            let result = if doc.reload_from_disk(path) {
                BeforeWrite::Reloaded
            } else {
                iv.stamp.set(Some(known));
                BeforeWrite::Cancel
            };
            doc.update_title();
            result
        };
        if !self.is_dirty() {
            return reloaded(self);
        }
        let message = barim::trf!(
            "“{}”이(가) 다른 프로그램에서 바뀌었습니다.",
            "“{}” was changed by another program.",
            self.display_name()
        );
        let detail = barim::tr!(
            "덮어쓰면 바깥에서 바꾼 내용이, 다시 읽으면 이 창에서 고친 내용이 사라집니다.",
            "Overwriting discards the other program’s changes; reloading discards the changes in this window."
        );
        let choice = alert(
            self.mtm(),
            &message,
            detail,
            &[
                barim::tr!("덮어쓰기", "Overwrite"),
                barim::tr!("취소", "Cancel"),
                barim::tr!("다시 읽기", "Reload"),
            ],
        );
        if choice == NSAlertFirstButtonReturn {
            BeforeWrite::Write
        } else if choice == NSAlertSecondButtonReturn {
            // 이 창의 글을 둔다: 돌아올 때 또 묻지 않고, 저장할 것이 있는 것으로 둔다.
            iv.stamp.set(Some(now));
            iv.kept_mine.set(true);
            self.update_title();
            BeforeWrite::Cancel
        } else {
            reloaded(self)
        }
    }

    /// `path`에 쓴다. 지금 인코딩에 없는 글자가 있으면 UTF-8로 쓸지 묻는다. 썼으면 true.
    fn write_to(&self, path: PathBuf) -> bool {
        let iv = self.ivars();
        let editor = self.editor();
        let mut encoding = iv.encoding.get();
        loop {
            let written = editor.with_editor(|e| {
                file::save_with(&path, e.buffer(), encoding, &CfCodec, &ReplacementAside)
            });
            match written {
                Ok(()) => break,
                Err(err) if file::is_unrepresentable(&err) => {
                    let message = barim::trf!(
                        "{}에 없는 글자가 있어 저장할 수 없습니다.",
                        "Some characters can’t be saved in {}.",
                        encoding.name()
                    );
                    let detail = barim::tr!(
                        "UTF-8로 저장하면 모든 글자를 저장할 수 있습니다.",
                        "UTF-8 can store every character."
                    );
                    let choice = alert(
                        self.mtm(),
                        &message,
                        detail,
                        &[
                            barim::tr!("UTF-8로 저장", "Save as UTF-8"),
                            barim::tr!("취소", "Cancel"),
                        ],
                    );
                    if choice != NSAlertFirstButtonReturn {
                        return false;
                    }
                    encoding = Encoding::Utf8;
                    iv.encoding.set(encoding);
                }
                Err(err) => {
                    let message = barim::trf!(
                        "“{}”을(를) 저장할 수 없습니다.",
                        "Couldn’t save “{}”.",
                        path.display()
                    );
                    alert(
                        self.mtm(),
                        &message,
                        &err.to_string(),
                        &[barim::tr!("확인", "OK")],
                    );
                    return false;
                }
            }
        }
        editor.mark_saved();
        self.drop_recovery();
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        iv.stamp.set(Stamp::of(&path).ok());
        iv.missing.set(false);
        iv.kept_mine.set(false);
        recent_menu::note(&path);
        // 다른 이름으로 저장하면 확장자가 바뀌어 언어가 달라질 수 있다.
        editor.set_syntax(Syntax::for_path(&path));
        iv.path.replace(Some(path));
        iv.saved_encoding.set(encoding);
        self.update_title();
        true
    }

    fn ask_save_path(&self) -> Option<PathBuf> {
        let panel = NSSavePanel::savePanel(self.mtm());
        panel.setCanCreateDirectories(true);
        let name = match &*self.ivars().path.borrow() {
            Some(_) => self.display_name(),
            None => format!("{}.txt", untitled()),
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
    pub fn confirm_discard(&self) -> bool {
        if !self.is_dirty() {
            return true;
        }
        // 어느 문서를 묻는지 보이게 그 탭을 앞으로. 묻는 동안 창이 다시 key가 되어도
        // 바깥 변경을 따로 묻지 않는다.
        self.window().makeKeyAndOrderFront(None);
        let iv = self.ivars();
        let was_checking = iv.checking.replace(true);
        let keep = self.ask_discard();
        iv.checking.set(was_checking);
        keep
    }

    fn ask_discard(&self) -> bool {
        let message = barim::trf!(
            "“{}”의 변경 사항을 저장할까요?",
            "Save changes to “{}”?",
            self.display_name()
        );
        let detail = barim::tr!(
            "저장하지 않으면 변경 사항이 사라집니다.",
            "Your changes will be lost if you don’t save them."
        );
        let choice = alert(
            self.mtm(),
            &message,
            detail,
            &[
                barim::tr!("저장", "Save"),
                barim::tr!("취소", "Cancel"),
                barim::tr!("저장 안 함", "Don’t Save"),
            ],
        );
        if choice == NSAlertFirstButtonReturn {
            self.save(false)
        } else if choice == NSAlertSecondButtonReturn {
            false
        } else {
            // 저장된 것으로 표시하지 않는다. ⌘Q 중간에 다른 탭에서 취소하면
            // 이 문서는 남으므로, 나중에 닫을 때 다시 물어야 한다.
            // (닫힌 문서는 목록에서 빠지므로 종료할 때 두 번 묻지 않는다.)
            true
        }
    }

    // ── 저장하지 않은 내용 복구 ─────────────────────────

    /// 고친 것이 있으면 복구 파일을 새로 쓰고 (바뀐 때만, 뒤쪽 스레드에서),
    /// 없으면 지운다. 앱이 몇 초마다 부른다.
    pub fn autosave(&self) {
        let iv = self.ivars();
        if !self.is_dirty() {
            if iv.snap.get().is_some() {
                self.drop_recovery();
            }
            return;
        }
        if iv.writer.busy.load(Ordering::SeqCst) {
            return;
        }
        let (rev, len) = self
            .editor()
            .with_editor(|e| (e.buffer().rev(), e.buffer().len()));
        let encoding = encoding_index(iv.encoding.get());
        if iv.snap.get() == Some((rev, encoding)) {
            return;
        }
        // 타이머가 조금 일찍 와도 한 번 건너뛰지 않게 1초 여유를 둔다.
        let wait = (len as f64 / SNAPSHOT_BYTES_PER_SEC).max(SNAPSHOT_MIN_SECS) - 1.0;
        if iv
            .snap_at
            .get()
            .is_some_and(|at| at.elapsed().as_secs_f64() < wait)
        {
            return;
        }
        let Some(file) = restore::recovery_file(iv.id) else {
            return;
        };
        let bytes = self.editor().with_editor(|e| {
            let mut bytes = Vec::with_capacity(len);
            for chunk in e.buffer().chunks() {
                bytes.extend_from_slice(chunk);
            }
            bytes
        });
        let path = self.path();
        // 원래 파일을 마지막으로 본 상태. 되살린 뒤 그 사이에 바뀌었는지 알아볼 때 쓴다.
        let stamp = iv.stamp.get();
        let writer = iv.writer.clone();
        writer.busy.store(true, Ordering::SeqCst);
        writer.discard.store(false, Ordering::SeqCst);
        WRITING.fetch_add(1, Ordering::SeqCst);
        iv.snap.set(Some((rev, encoding)));
        iv.snap_at.set(Some(Instant::now()));
        std::thread::spawn(move || {
            let _ = session::write_recovery(
                &file,
                path.as_deref(),
                encoding,
                stamp.as_ref(),
                [bytes.as_slice()],
            );
            // 쓰는 사이에 저장했거나 닫았으면 방금 쓴 것도 지운다.
            if writer.discard.load(Ordering::SeqCst) {
                let _ = std::fs::remove_file(&file);
            }
            writer.busy.store(false, Ordering::SeqCst);
            WRITING.fetch_sub(1, Ordering::SeqCst);
        });
    }

    /// 복구 파일을 지운다 (저장했거나, 버렸거나, 닫을 때).
    pub fn drop_recovery(&self) {
        let iv = self.ivars();
        iv.snap.set(None);
        iv.snap_at.set(None);
        iv.writer.discard.store(true, Ordering::SeqCst);
        if let Some(file) = restore::recovery_file(iv.id) {
            let _ = std::fs::remove_file(file);
        }
    }

    /// 복구 파일에서 되살린 글을 넣는다. 원래 파일이 있으면 그 경로로 저장하도록 둔다.
    /// 되살린 복구 파일은 이 문서의 것으로 옮겨 다음에 쓸 때까지 남긴다.
    pub fn set_recovered(&self, recovered: session::Recovery, from: &Path) {
        let iv = self.ivars();
        let encoding = Encoding::ALL
            .get(recovered.encoding)
            .copied()
            .unwrap_or(Encoding::Utf8);
        let buffer = Buffer::from_bytes(recovered.text);
        let rev = buffer.rev();
        self.editor().set_buffer(buffer);
        self.editor().mark_unsaved();
        if let Some(path) = &recovered.path {
            // 샌드박스: 원래 파일에 다시 저장할 권한을 북마크로 되찾는다.
            sandbox::access(path);
            self.editor().set_syntax(Syntax::for_path(path));
            // 꺼지기 전에 본 파일 상태와 비교해야, 그 뒤에 다른 프로그램이 쓴 것을 ⌘S가
            // 묻지 않고 덮어쓰지 않는다. 기록이 없으면 바뀐 것으로 본다.
            iv.stamp
                .set(recovered.stamp.or_else(|| Stamp::decode("0 - 0 0")));
            iv.missing.set(!path.exists());
        }
        iv.path.replace(recovered.path);
        iv.encoding.set(encoding);
        iv.saved_encoding.set(encoding);
        if let Some(file) = restore::recovery_file(iv.id)
            && std::fs::rename(from, &file).is_ok()
        {
            iv.snap.set(Some((rev, encoding_index(encoding))));
            iv.snap_at.set(Some(Instant::now()));
        }
        self.update_title();
    }

    /// 창이 닫힐 때 목록에서 뺀다. 지금 이 문서의 메서드 안이므로 바로 해제하지
    /// 않고, 이번 이벤트가 끝날 때 풀리도록 autorelease에 맡긴다.
    fn forget(&self) {
        self.drop_recovery();
        let removed = DOCUMENTS.with_borrow_mut(|docs| {
            let i = docs.iter().position(|d| std::ptr::eq(&**d, self))?;
            Some(docs.remove(i))
        });
        if let Some(doc) = removed {
            doc.window().setDelegate(None);
            let _ = Retained::autorelease_ptr(doc);
        }
    }
}

/// 저장 전에 바깥 변경을 본 결과.
enum BeforeWrite {
    /// 쓴다.
    Write,
    /// 디스크 내용으로 다시 읽었다 (쓸 것이 없다).
    Reloaded,
    /// 쓰지 않는다.
    Cancel,
}

/// 인코딩 메뉴 항목의 tag → 인코딩.
fn encoding_of(item: &NSMenuItem) -> Option<Encoding> {
    usize::try_from(item.tag())
        .ok()
        .and_then(|i| Encoding::ALL.get(i).copied())
}

/// 열린 문서들 (앞에서부터 연 순서).
/// 이 창 문서의 제목·부제목을 다시 맞춘다 (줄바꿈 방식이 바뀌었을 때 등).
pub fn refresh_title(window: &NSWindow) {
    let doc = DOCUMENTS.with_borrow(|docs| {
        docs.iter()
            .find(|d| std::ptr::eq(d.window(), window))
            .cloned()
    });
    if let Some(doc) = doc {
        doc.update_title();
    }
}

pub fn all() -> Vec<Retained<Document>> {
    DOCUMENTS.with_borrow(|docs| docs.clone())
}

/// 지금 앞에 있는 문서 (찾기 창이 앞에 있어도 그 뒤의 문서 창).
/// 앱이 아직 활성이 아니어서 주 창이 없으면 마지막으로 연 보이는 문서.
pub fn current(mtm: MainThreadMarker) -> Option<Retained<Document>> {
    let main = NSApplication::sharedApplication(mtm).mainWindow();
    DOCUMENTS.with_borrow(|docs| {
        let found = main.and_then(|main| docs.iter().find(|d| std::ptr::eq(d.window(), &*main)));
        found
            .or_else(|| docs.iter().rev().find(|d| d.window().isVisible()))
            .cloned()
    })
}

/// 이 편집 뷰를 가진 문서.
pub fn for_editor(view: &EditorView) -> Option<Retained<Document>> {
    DOCUMENTS.with_borrow(|docs| {
        docs.iter()
            .find(|d| std::ptr::eq(&**d.editor(), view))
            .cloned()
    })
}

/// 이 경로를 이미 연 문서.
pub fn with_path(path: &Path) -> Option<Retained<Document>> {
    DOCUMENTS.with_borrow(|docs| {
        docs.iter()
            .find(|d| d.ivars().path.borrow().as_deref() == Some(path))
            .cloned()
    })
}

/// 경고창을 띄우고 누른 버튼(NSAlertFirstButtonReturn부터)을 돌려준다.
pub fn alert(mtm: MainThreadMarker, message: &str, detail: &str, buttons: &[&str]) -> isize {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(message));
    alert.setInformativeText(&NSString::from_str(detail));
    for title in buttons {
        let button = alert.addButtonWithTitle(&NSString::from_str(title));
        // 영어 "Cancel"이 아니면 AppKit이 Esc를 붙여 주지 않는다.
        if *title == barim::tr!("취소", "Cancel") {
            button.setKeyEquivalent(ns_string!("\u{1b}"));
        }
    }
    alert.runModal()
}

fn new_window(mtm: MainThreadMarker) -> (Retained<NSWindow>, Retained<EditorView>) {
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
    // 창 수명은 Document가 관리하므로 닫을 때 AppKit이 해제하지 않게 한다.
    // SAFETY: Retained로 소유 중이라 안전하다.
    unsafe { window.setReleasedWhenClosed(false) };
    // 사용자 설정("문서를 열 때 탭 사용")과 관계없이 늘 탭으로 모은다.
    window.setTabbingMode(NSWindowTabbingMode::Preferred);
    window.setTabbingIdentifier(ns_string!("barim"));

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

    // 본문(스크롤 뷰) 아래에 상태 표시줄.
    let content = NSView::initWithFrame(NSView::alloc(mtm), rect);
    let bar = StatusBar::new(mtm, INITIAL_WIDTH);
    scroll.setFrame(NSRect::new(
        NSPoint::new(0.0, status_bar::HEIGHT),
        NSSize::new(INITIAL_WIDTH, INITIAL_HEIGHT - status_bar::HEIGHT),
    ));
    scroll.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    content.addSubview(&scroll);
    content.addSubview(&bar.view);
    window.setContentView(Some(&content));
    editor.set_status_bar(bar);
    editor.set_vi(vi_mode::enabled());
    editor.set_soft_wrap(prefs::soft_wrap());
    window.makeFirstResponder(Some(&editor));
    window.center();
    (window, editor)
}
