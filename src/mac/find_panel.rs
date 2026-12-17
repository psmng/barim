//! 찾기/바꾸기 창. 작은 떠 있는 패널 하나에 입력칸 두 개와 버튼 네 개.
//!
//! 실제 찾기·바꾸기는 코어(`text::search`, `Editor`)가 하고, 여기서는 입력칸을
//! 읽어 텍스트 뷰에 넘기고 결과를 상태 줄에 보여 주기만 한다.

use barim::text::search::Searcher;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBackingStoreType, NSButton, NSControlStateValueOn, NSPanel, NSTextField, NSWindowStyleMask,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, ns_string};

use super::document;
use super::editor_view::EditorView;

pub struct Ivars {
    panel: Retained<NSPanel>,
    find_field: Retained<NSTextField>,
    replace_field: Retained<NSTextField>,
    case_box: Retained<NSButton>,
    regex_box: Retained<NSButton>,
    status: Retained<NSTextField>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BarimFindPanel"]
    #[ivars = Ivars]
    pub struct FindPanel;

    unsafe impl NSObjectProtocol for FindPanel {}

    impl FindPanel {
        /// "다음 찾기" 버튼 (Enter).
        #[unsafe(method(findNextClicked:))]
        fn find_next_clicked(&self, _sender: Option<&AnyObject>) {
            self.find(false);
        }

        #[unsafe(method(findPreviousClicked:))]
        fn find_previous_clicked(&self, _sender: Option<&AnyObject>) {
            self.find(true);
        }

        #[unsafe(method(replaceClicked:))]
        fn replace_clicked(&self, _sender: Option<&AnyObject>) {
            let Some(searcher) = self.searcher() else {
                return;
            };
            let replacement = self.ivars().replace_field.stringValue().to_string();
            let Some(editor) = self.editor() else {
                return;
            };
            let (replaced, found) = editor.replace_next(&searcher, &replacement);
            let message = match (replaced, found) {
                (true, true) => barim::tr!("바꿨습니다", "Replaced"),
                (true, false) => barim::tr!("바꿨습니다 (더 없음)", "Replaced (no more)"),
                (false, true) => "",
                (false, false) => barim::tr!("찾을 수 없습니다", "Not found"),
            };
            self.set_status(message);
        }

        #[unsafe(method(replaceAllClicked:))]
        fn replace_all_clicked(&self, _sender: Option<&AnyObject>) {
            let Some(searcher) = self.searcher() else {
                return;
            };
            let replacement = self.ivars().replace_field.stringValue().to_string();
            let Some(editor) = self.editor() else {
                return;
            };
            let count = editor.replace_all(&searcher, &replacement);
            if count == 0 {
                self.set_status(barim::tr!("찾을 수 없습니다", "Not found"));
            } else {
                self.set_status(&barim::trf!("{count}개를 바꿨습니다", "Replaced {count}"));
            }
        }
    }
);

/// 패널 내용 크기와 배치 (포인트, 왼쪽 아래가 원점).
const WIDTH: f64 = 470.0;
const HEIGHT: f64 = 176.0;
const MARGIN: f64 = 14.0;
const LABEL_W: f64 = 56.0;
const BUTTON_W: f64 = 120.0;
const ROW_H: f64 = 24.0;

impl FindPanel {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, HEIGHT));
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::UtilityWindow;
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            rect,
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: 패널 수명은 Retained가 관리한다.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setTitle(&NSString::from_str(barim::tr!(
            "찾기 / 바꾸기",
            "Find / Replace"
        )));
        panel.setFloatingPanel(true);
        panel.setHidesOnDeactivate(true);

        let field_x = MARGIN + LABEL_W;
        let field_w = WIDTH - field_x - BUTTON_W - 2.0 * MARGIN;
        let row = |i: f64| HEIGHT - MARGIN - ROW_H - i * (ROW_H + 8.0);

        let find_field = NSTextField::textFieldWithString(ns_string!(""), mtm);
        find_field.setFrame(frame(field_x, row(0.0), field_w, ROW_H));
        find_field.setPlaceholderString(Some(&NSString::from_str(barim::tr!("찾을 내용", "Find"))));
        let replace_field = NSTextField::textFieldWithString(ns_string!(""), mtm);
        replace_field.setFrame(frame(field_x, row(1.0), field_w, ROW_H));
        replace_field.setPlaceholderString(Some(&NSString::from_str(barim::tr!(
            "바꿀 내용",
            "Replace with"
        ))));

        let find_label =
            NSTextField::labelWithString(&NSString::from_str(barim::tr!("찾기", "Find")), mtm);
        find_label.setFrame(frame(MARGIN, row(0.0) + 3.0, LABEL_W, ROW_H - 6.0));
        let replace_label =
            NSTextField::labelWithString(&NSString::from_str(barim::tr!("바꾸기", "Replace")), mtm);
        replace_label.setFrame(frame(MARGIN, row(1.0) + 3.0, LABEL_W, ROW_H - 6.0));

        // SAFETY: 대상은 아래에서 정하고, 셀렉터는 이 클래스에 있다.
        let case_box = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &NSString::from_str(barim::tr!("대소문자 구분", "Match Case")),
                None,
                None,
                mtm,
            )
        };
        case_box.setFrame(frame(field_x, row(2.0), field_w / 2.0, ROW_H));
        // SAFETY: 위와 같다.
        let regex_box = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &NSString::from_str(barim::tr!("정규식", "Regular Expression")),
                None,
                None,
                mtm,
            )
        };
        regex_box.setFrame(frame(
            field_x + field_w / 2.0,
            row(2.0),
            field_w / 2.0,
            ROW_H,
        ));
        regex_box.setToolTip(Some(&NSString::from_str(barim::tr!(
            "예: \\d+  ^\\s*$  (\\w+)=(\\w+)\n바꾸기에서 $1 $2, 줄바꿈 \\n, 탭 \\t",
            "e.g. \\d+  ^\\s*$  (\\w+)=(\\w+)\nIn Replace: $1 $2, newline \\n, tab \\t"
        ))));
        let status = NSTextField::labelWithString(ns_string!(""), mtm);
        // 상태 줄은 맨 아래 한 줄 전체 (정규식 오류 글이 길어도 잘리지 않게).
        status.setFrame(frame(
            MARGIN,
            row(4.0) + 3.0,
            WIDTH - 2.0 * MARGIN,
            ROW_H - 6.0,
        ));

        let content = panel.contentView().expect("패널에는 내용 뷰가 있다");
        for view in [&*find_label, &*replace_label] {
            content.addSubview(view);
        }
        for view in [&*find_field, &*replace_field] {
            content.addSubview(view);
        }
        content.addSubview(&case_box);
        content.addSubview(&regex_box);
        content.addSubview(&status);

        let ivars = Ivars {
            panel,
            find_field,
            replace_field,
            case_box,
            regex_box,
            status,
        };
        let this: Retained<Self> = {
            let this = Self::alloc(mtm).set_ivars(ivars);
            // SAFETY: NSObject의 기본 init 호출.
            unsafe { msg_send![super(this), init] }
        };

        // 버튼 (오른쪽 세로 줄). 첫 버튼은 Enter 기본 버튼.
        let buttons: [(&NSString, Sel); 4] = [
            (
                &NSString::from_str(barim::tr!("다음 찾기", "Find Next")),
                sel!(findNextClicked:),
            ),
            (
                &NSString::from_str(barim::tr!("이전 찾기", "Find Previous")),
                sel!(findPreviousClicked:),
            ),
            (
                &NSString::from_str(barim::tr!("바꾸기", "Replace")),
                sel!(replaceClicked:),
            ),
            (
                &NSString::from_str(barim::tr!("모두 바꾸기", "Replace All")),
                sel!(replaceAllClicked:),
            ),
        ];
        let button_x = WIDTH - MARGIN - BUTTON_W;
        for (i, (title, action)) in buttons.into_iter().enumerate() {
            // SAFETY: 이 객체에 정의된 셀렉터만 넘긴다.
            let button = unsafe {
                NSButton::buttonWithTitle_target_action(title, Some(&this), Some(action), mtm)
            };
            button.setFrame(frame(button_x, row(i as f64) - 2.0, BUTTON_W, ROW_H + 4.0));
            if i == 0 {
                button.setKeyEquivalent(ns_string!("\r"));
            }
            content.addSubview(&button);
        }
        // 찾기 칸의 Enter는 기본 버튼("다음 찾기")이 받는다. 칸에 동작을 따로 걸면
        // Enter 한 번에 두 번 찾고, 칸을 벗어날 때(Tab 등)도 찾아 버린다.
        this
    }

    /// 패널을 띄우고 찾기 칸을 고른다.
    pub fn show(&self) {
        let iv = self.ivars();
        if !iv.panel.isVisible() {
            iv.panel.center();
        }
        iv.panel.makeKeyAndOrderFront(None);
        iv.panel.makeFirstResponder(Some(&iv.find_field));
        // SAFETY: 표준 NSTextField 메서드.
        unsafe { iv.find_field.selectText(None) };
    }

    /// 다음/이전 찾기 (⌘G / ⇧⌘G). 찾을 말이 없으면 패널을 띄운다.
    pub fn find(&self, backwards: bool) {
        let Some(searcher) = self.searcher() else {
            return self.show();
        };
        let Some(editor) = self.editor() else {
            return;
        };
        let found = editor.find(&searcher, backwards);
        self.set_status(if found {
            ""
        } else {
            barim::tr!("찾을 수 없습니다", "Not found")
        });
    }

    /// 선택한 글자를 찾을 말로 쓴다 (⌘E).
    pub fn use_selection(&self) {
        let Some(editor) = self.editor() else {
            return;
        };
        let text = editor.selected_text();
        if !text.is_empty() {
            self.ivars()
                .find_field
                .setStringValue(&NSString::from_str(&text));
        }
    }

    /// 찾고 바꿀 문서: 찾기 창 뒤에 있는 문서 창의 텍스트 뷰.
    fn editor(&self) -> Option<Retained<EditorView>> {
        document::current(self.mtm()).map(|doc| doc.editor().clone())
    }

    /// 입력칸과 체크로 찾기를 만든다. 정규식이 틀렸으면 상태 줄에 알리고 None.
    fn searcher(&self) -> Option<Searcher> {
        let iv = self.ivars();
        let needle = iv.find_field.stringValue().to_string();
        let case_sensitive = iv.case_box.state() == NSControlStateValueOn;
        if iv.regex_box.state() == NSControlStateValueOn && !needle.is_empty() {
            return match Searcher::regex(&needle, case_sensitive) {
                Ok(s) => Some(s),
                Err(e) => {
                    self.set_status(&e);
                    None
                }
            };
        }
        Searcher::new(&needle, case_sensitive)
    }

    fn set_status(&self, message: &str) {
        let status = &self.ivars().status;
        let text = NSString::from_str(message);
        status.setStringValue(&text);
        // 그래도 넘치면 마우스를 올려 전부 볼 수 있게.
        status.setToolTip((!message.is_empty()).then_some(&*text));
    }
}

fn frame(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
