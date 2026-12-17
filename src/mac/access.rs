//! VoiceOver 기본 지원: 편집 뷰를 접근성 "글 영역"으로 보이고, 글·선택·줄을
//! 알려 준다. 위치 바꾸기는 코어(`barim::text::access`)가 한다.
//!
//! 화면 읽기 프로그램이 한 번이라도 물어본 뒤에만 글을 만들어 두고 바뀜을
//! 알린다. 쓰지 않을 때는 비용이 없다.

use std::cell::Ref;

use barim::text::access::{self, AccessText};
use objc2::rc::Retained;
use objc2::{DefinedClass, Message};
use objc2_app_kit::{
    NSAccessibilityPostNotification, NSAccessibilitySelectedTextChangedNotification,
    NSAccessibilityTextAreaRole, NSAccessibilityValueChangedNotification,
};
use objc2_foundation::{NSAttributedString, NSPoint, NSRange, NSRect, NSSize, NSString};

use super::EditorView;

/// 만들어 둔 창 글과 그 NSString.
pub(super) struct Access {
    text: AccessText,
    ns: Retained<NSString>,
}

fn ns_range(r: std::ops::Range<usize>) -> NSRange {
    NSRange::new(r.start, r.end - r.start)
}

fn range_of(r: NSRange) -> std::ops::Range<usize> {
    r.location..r.location.saturating_add(r.length)
}

impl EditorView {
    /// 지금 문서·커서에 맞는 창 글. 문서가 바뀌었거나 커서가 창 가장자리로 가면 새로.
    fn access(&self) -> Ref<'_, Access> {
        let iv = self.ivars();
        let fresh = {
            let editor = iv.editor.borrow();
            let buffer = editor.buffer();
            let caret_line = buffer.line_of_offset(editor.head());
            match iv.access.borrow().as_ref() {
                Some(a) => {
                    a.text.rev == buffer.rev()
                        && !access::needs_recenter(&a.text.lines, buffer.line_count(), caret_line)
                }
                None => false,
            }
        };
        if !fresh {
            let text = {
                let editor = iv.editor.borrow();
                let buffer = editor.buffer();
                let caret_line = buffer.line_of_offset(editor.head());
                AccessText::new(buffer, access::window_lines(buffer, caret_line))
            };
            let ns = NSString::from_str(&text.text);
            iv.access.replace(Some(Access { text, ns }));
        }
        Ref::map(iv.access.borrow(), |a| a.as_ref().expect("방금 만들었다"))
    }

    /// 화면 읽기 프로그램이 보고 있으면 글·선택이 바뀌었다고 알린다 (다시 그릴 때마다).
    pub(super) fn notify_access(&self) {
        let iv = self.ivars();
        let Some(rev) = iv.access.borrow().as_ref().map(|a| a.text.rev) else {
            return;
        };
        let now = iv.editor.borrow().buffer().rev();
        // SAFETY: 이 뷰는 접근성 요소이고, 알림 이름은 AppKit 상수.
        unsafe {
            if rev != now {
                NSAccessibilityPostNotification(self, NSAccessibilityValueChangedNotification);
            }
            NSAccessibilityPostNotification(self, NSAccessibilitySelectedTextChangedNotification);
        }
    }

    pub(super) fn ax_role(&self) -> Retained<NSString> {
        // SAFETY: AppKit 상수.
        unsafe { NSAccessibilityTextAreaRole }.retain()
    }

    pub(super) fn ax_value(&self) -> Retained<NSString> {
        self.access().ns.clone()
    }

    pub(super) fn ax_length(&self) -> isize {
        self.access().text.len16() as isize
    }

    pub(super) fn ax_selected_range(&self) -> NSRange {
        let a = self.access();
        let sel = self.ivars().editor.borrow().selection();
        ns_range(a.text.to16(sel.start)..a.text.to16(sel.end))
    }

    pub(super) fn ax_selected_text(&self) -> Retained<NSString> {
        let range = self.ax_selected_range();
        self.ax_string(range)
    }

    /// VoiceOver가 커서를 옮긴다.
    pub(super) fn ax_set_selected_range(&self, range: NSRange) {
        let (start, end) = {
            let a = self.access();
            let r = range_of(range);
            (a.text.to_doc(r.start), a.text.to_doc(r.end))
        };
        self.change(false, |e| e.select(start, end));
    }

    pub(super) fn ax_insertion_line(&self) -> isize {
        let a = self.access();
        let head = self.ivars().editor.borrow().head();
        a.text.line_of16(a.text.to16(head)) as isize
    }

    pub(super) fn ax_line_for_index(&self, index: isize) -> isize {
        self.access().text.line_of16(index.max(0) as usize) as isize
    }

    pub(super) fn ax_range_for_line(&self, line: isize) -> NSRange {
        let a = self.access();
        if line < 0 || line as usize >= a.text.line_count() {
            return NSRange::new(0, 0);
        }
        ns_range(a.text.line_range16(line as usize))
    }

    pub(super) fn ax_string(&self, range: NSRange) -> Retained<NSString> {
        NSString::from_str(&self.access().text.slice16(range_of(range)))
    }

    pub(super) fn ax_attributed_string(&self, range: NSRange) -> Retained<NSAttributedString> {
        NSAttributedString::from_nsstring(&self.ax_string(range))
    }

    /// UTF-16 위치의 글자 하나 범위 (대리 쌍이면 2).
    pub(super) fn ax_range_for_index(&self, index: isize) -> NSRange {
        let a = self.access();
        let start = a.text.to_doc(index.max(0) as usize);
        let local = start - a.text.base;
        let len = a.text.text[local..]
            .chars()
            .next()
            .map_or(0, char::len_utf16);
        NSRange::new(a.text.to16(start), len)
    }

    /// 보이는 줄의 범위.
    pub(super) fn ax_visible_range(&self) -> NSRange {
        let lines = self.visible_lines();
        let a = self.access();
        let first = lines.start.clamp(a.text.lines.start, a.text.lines.end - 1);
        let last = lines.end.clamp(first + 1, a.text.lines.end);
        let start = a.text.line_range16(first - a.text.lines.start).start;
        let end = a.text.line_range16(last - 1 - a.text.lines.start).end;
        ns_range(start..end)
    }

    /// 범위가 화면에 놓인 사각형 (화면 좌표). 여러 화면 줄이면 그 줄들 전체 폭.
    pub(super) fn ax_frame_for_range(&self, range: NSRange) -> NSRect {
        let (start, end) = {
            let a = self.access();
            let r = range_of(range);
            (a.text.to_doc(r.start), a.text.to_doc(r.end))
        };
        let from = self.offset_rect(start);
        let to = self.offset_rect(end);
        let rect = if from.origin.y == to.origin.y {
            let width = (to.origin.x - from.origin.x).max(self.ivars().m().char_width);
            NSRect::new(from.origin, NSSize::new(width, from.size.height))
        } else {
            let bottom = to.origin.y + to.size.height;
            NSRect::new(
                NSPoint::new(0.0, from.origin.y),
                NSSize::new(self.bounds().size.width, bottom - from.origin.y),
            )
        };
        let in_window = self.convertRect_toView(rect, None);
        match self.window() {
            Some(window) => window.convertRectToScreen(in_window),
            None => in_window,
        }
    }

    /// 화면 좌표의 글자 범위.
    pub(super) fn ax_range_for_position(&self, point: NSPoint) -> NSRange {
        let Some(window) = self.window() else {
            return NSRange::new(0, 0);
        };
        let in_view = self.convertPoint_fromView(window.convertPointFromScreen(point), None);
        let offset = self.offset_at_point(in_view);
        let index = self.access().text.to16(offset) as isize;
        self.ax_range_for_index(index)
    }
}
