//! 줄 번호: 스크롤 뷰의 세로 눈금자(NSRulerView) 자리에 그린다.
//!
//! 눈금자는 스크롤 뷰가 관리하므로 가로로 스크롤해도 왼쪽에 고정되고,
//! 세로로 스크롤하면 AppKit이 알아서 다시 그리라고 한다. 실제 숫자 그리기는
//! 글꼴과 줄 높이를 아는 텍스트 뷰에 맡긴다.

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSDragOperation, NSDraggingDestination, NSDraggingInfo, NSPasteboardTypeFileURL,
    NSRulerOrientation, NSRulerView, NSScrollView,
};
use objc2_foundation::{NSArray, NSObjectNSThreadPerformAdditions, NSObjectProtocol, NSRect};

use super::drop;
use super::editor_view::EditorView;

pub struct Ivars {
    editor: Retained<EditorView>,
}

define_class!(
    #[unsafe(super(NSRulerView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BarimLineNumberRuler"]
    #[ivars = Ivars]
    pub struct LineNumberRuler;

    unsafe impl NSObjectProtocol for LineNumberRuler {}

    /// 줄 번호 위에 놓은 파일도 연다.
    unsafe impl NSDraggingDestination for LineNumberRuler {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            drop::operation(sender)
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            drop::operation(sender)
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let accepted = drop::accept(sender);
            if accepted {
                // SAFETY: 편집 뷰에 정의된 셀렉터. 끌기가 끝난 뒤 다음 이벤트에서 연다.
                unsafe {
                    self.ivars().editor.performSelectorOnMainThread_withObject_waitUntilDone(
                        sel!(openDropped:),
                        None,
                        false,
                    )
                };
            }
            accepted
        }
    }

    impl LineNumberRuler {
        #[unsafe(method(drawHashMarksAndLabelsInRect:))]
        fn draw_labels(&self, dirty: NSRect) {
            self.ivars().editor.draw_line_numbers(self, dirty);
        }
    }
);

impl LineNumberRuler {
    /// 스크롤 뷰에 줄 번호 눈금자를 달고 텍스트 뷰와 연결한다.
    pub fn install(mtm: MainThreadMarker, scroll: &NSScrollView, editor: &Retained<EditorView>) {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            editor: editor.clone(),
        });
        // SAFETY: NSRulerView의 지정 초기화 메서드.
        let ruler: Retained<Self> = unsafe {
            msg_send![super(this), initWithScrollView: scroll, orientation: NSRulerOrientation::VerticalRuler]
        };
        // 눈금자가 자기 영역 밖(본문 위)까지 칠하지 않도록 자른다. macOS 14부터 기본이
        // "자르지 않음"이라, 안 하면 창 전체를 덮고 화면 버퍼 메모리도 커진다.
        if ruler.respondsToSelector(sel!(setClipsToBounds:)) {
            // SAFETY: 위에서 메서드가 있는지 확인했다.
            let _: () = unsafe { msg_send![&*ruler, setClipsToBounds: true] };
        }
        ruler.setClientView(Some(editor));
        // SAFETY: AppKit이 정의한 상수를 읽기만 한다.
        let file_url = unsafe { NSPasteboardTypeFileURL };
        ruler.registerForDraggedTypes(&NSArray::from_slice(&[file_url]));
        scroll.setVerticalRulerView(Some(&ruler));
        scroll.setHasVerticalRuler(true);
        scroll.setRulersVisible(true);
        editor.update_ruler_thickness();
    }
}
