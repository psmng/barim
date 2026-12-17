//! 텍스트 영역: 직접 만든 NSView에 보이는 줄만 CoreText로 그리고,
//! 키보드·마우스·입력기(IME) 이벤트를 코어 [`Editor`]로 넘긴다.
//!
//! NSScrollView 안에 문서 전체 크기의 뷰로 들어가고, AppKit은 스크롤할 때
//! 새로 드러난 띠(dirty rect)만 다시 그리라고 한다. 그래서 문서가 아무리
//! 커도 한 번에 그리는 줄은 화면에 보이는 수십 줄뿐이다.
//!
//! 입력기 좌표: `NSTextInputClient`가 쓰는 UTF-16 범위는 문서 전체가 아니라
//! "커서가 있는 줄 안"의 위치로 알려 준다. 수백 MB 문서에서 전체 UTF-16
//! 위치를 세지 않기 위해서이며, 한글 입력기는 이 범위만으로 충분하다.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use barim::text::highlight::{Highlighter, Kind, Span, Syntax};
use barim::text::layout::{CELL, DisplayLine, MAX_DRAW_CHARS, position_at};
use barim::text::search::Searcher;
use barim::text::vi::{self, Effect, Key, Mode as ViMode, ScrollTo, Vi};
use barim::text::wrap::{Wrap, row_ranges};
use barim::text::{Buffer, Editor, Motion, Selection, detect_indent};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSColor, NSCompositingOperation,
    NSControlStateValueOff, NSControlStateValueOn, NSDragOperation, NSDraggingDestination,
    NSDraggingInfo, NSEvent, NSEventModifierFlags, NSGraphicsContext, NSMenuItem, NSPasteboard,
    NSPasteboardContentsOptions, NSPasteboardTypeFileURL, NSPasteboardTypeString, NSRectFill,
    NSRectFillUsingOperation, NSRulerView, NSTextField, NSTextInputClient, NSView,
    NSViewFrameDidChangeNotification,
};
use objc2_core_foundation::{
    CFAttributedString, CFDictionary, CFMutableAttributedString, CFRange, CFRetained, CFString,
    CFType, CGAffineTransform, CGPoint,
};
use objc2_core_graphics::{CGColor, CGContext};
use objc2_core_text::{
    CTFont, CTLine, CTParagraphStyle, kCTFontAttributeName, kCTForegroundColorAttributeName,
    kCTParagraphStyleAttributeName,
};

#[path = "access.rs"]
mod access;

use super::fonts::{self, Metrics};
use super::status_bar::StatusBar;
use super::{document, drop, prefs, vi_mode};
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSNotFound, NSNotification,
    NSNotificationCenter, NSObjectNSThreadPerformAdditions, NSObjectProtocol, NSPoint, NSRange,
    NSRangePointer, NSRect, NSSize, NSString, NSUInteger, ns_string,
};

/// 새 문서 편집 상태 (설정 반영).
fn new_editor(buffer: Buffer) -> Editor {
    // 파일이 쓰는 들여쓰기를 따르고, 알 수 없으면 설정대로.
    let indent = detect_indent(&buffer).unwrap_or_else(prefs::indent_unit);
    let mut editor = Editor::new(buffer);
    editor.set_auto_indent(prefs::auto_indent());
    editor.set_indent_unit(&indent);
    editor
}

/// "줄" 또는 "줄:칸" (앞뒤 공백 무시). 칸이 없으면 1.
fn parse_line_column(text: &str) -> Option<(usize, usize)> {
    let mut parts = text.trim().splitn(2, [':', ',', ' ']);
    let line = parts.next()?.trim().parse().ok()?;
    let column = match parts.next() {
        Some(c) => c.trim().parse().ok()?,
        None => 1,
    };
    Some((line, column))
}

/// 텍스트 둘레 여백.
const PAD_X: f64 = 6.0;
const PAD_Y: f64 = 4.0;
/// 커서 굵기.
const CARET_WIDTH: f64 = 2.0;
/// 줄 번호 좌우 여백.
const GUTTER_PAD: f64 = 8.0;
/// 이보다 큰 파일은 구문 강조를 하지 않는다.
const MAX_HIGHLIGHT_BYTES: usize = 16 << 20;
/// 이보다 큰 파일은 창 크기를 바꾸는 동안 줄바꿈을 다시 세지 않는다.
const LIVE_REWRAP_BYTES: usize = 8 << 20;

/// 입력기가 조합 중인 글자 (예: 한글 "하"를 치는 중).
struct Marked {
    text: String,
    /// 조합 글자 안에서 커서가 있는 UTF-16 위치.
    caret: usize,
}

pub struct Ivars {
    editor: RefCell<Editor>,
    marked: RefCell<Option<Marked>>,
    /// 글꼴과 측정값 (모든 창이 같이 쓴다. 글꼴을 바꾸면 갈아 끼운다).
    metrics: RefCell<Rc<Metrics>>,
    /// 구문 강조. 언어를 모르거나 파일이 너무 크면 없다.
    highlighter: RefCell<Option<Highlighter>>,
    /// 파일 언어 (너무 커서 칠하지 않아도 주석 토글·부제목에 쓴다).
    syntax: Cell<Option<&'static Syntax>>,
    /// 지금까지 본 가장 넓은 줄 (가로 스크롤 폭).
    content_width: Cell<f64>,
    /// 공백·탭·줄 끝 표시.
    show_whitespace: Cell<bool>,
    /// 자동 줄바꿈.
    soft_wrap: Cell<bool>,
    /// 창 크기를 바꾸는 중이라 미룬 줄바꿈 다시 세기.
    wrap_pending: Cell<bool>,
    /// ⌥-드래그 박스 선택을 시작한 (줄, 칸). 박스 선택 중이 아니면 없다.
    box_anchor: Cell<Option<(usize, usize)>>,
    /// ⌘-클릭으로 커서를 없앴으면 이어지는 드래그는 무시한다.
    ignore_drag: Cell<bool>,
    /// vi 모드 상태. vi 모드가 꺼져 있으면 없다.
    vi: RefCell<Option<Vi>>,
    /// 창 아래 상태 표시줄.
    status: RefCell<Option<StatusBar>>,
    /// 화면 읽기 프로그램에 보여 줄 글. 물어본 적이 없으면 없다.
    access: RefCell<Option<access::Access>>,
}

impl Ivars {
    /// 지금 글꼴 측정값.
    fn m(&self) -> Rc<Metrics> {
        self.metrics.borrow().clone()
    }
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BarimEditorView"]
    #[ivars = Ivars]
    pub struct EditorView;

    unsafe impl NSObjectProtocol for EditorView {}

    /// 파일을 끌어다 놓으면 연다.
    unsafe impl NSDraggingDestination for EditorView {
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
                // SAFETY: 이 뷰에 정의된 셀렉터. 끌기가 끝난 뒤 다음 이벤트에서 연다.
                unsafe {
                    self.performSelectorOnMainThread_withObject_waitUntilDone(
                        sel!(openDropped:),
                        None,
                        false,
                    )
                };
            }
            accepted
        }
    }

    impl EditorView {
        /// 위에서 아래로 줄을 쌓으므로 y축을 뒤집는다.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        /// 배경을 직접 칠하므로 뒤의 뷰를 그릴 필요가 없다.
        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            self.draw(dirty);
        }

        // ── 접근성 (VoiceOver): 글 영역으로 보인다. 본체는 access.rs ──

        #[unsafe(method(isAccessibilityElement))]
        fn ax_is_element(&self) -> bool {
            true
        }

        #[unsafe(method_id(accessibilityRole))]
        fn ax_role_method(&self) -> Retained<NSString> {
            self.ax_role()
        }

        #[unsafe(method_id(accessibilityLabel))]
        fn ax_label(&self) -> Retained<NSString> {
            NSString::from_str(barim::tr!("편집기", "Editor"))
        }

        #[unsafe(method_id(accessibilityValue))]
        fn ax_value_method(&self) -> Retained<NSString> {
            self.ax_value()
        }

        #[unsafe(method(accessibilityNumberOfCharacters))]
        fn ax_length_method(&self) -> isize {
            self.ax_length()
        }

        #[unsafe(method_id(accessibilitySelectedText))]
        fn ax_selected_text_method(&self) -> Retained<NSString> {
            self.ax_selected_text()
        }

        #[unsafe(method(accessibilitySelectedTextRange))]
        fn ax_selected_range_method(&self) -> NSRange {
            self.ax_selected_range()
        }

        #[unsafe(method(setAccessibilitySelectedTextRange:))]
        fn ax_set_selected_range_method(&self, range: NSRange) {
            self.ax_set_selected_range(range);
        }

        #[unsafe(method(accessibilityVisibleCharacterRange))]
        fn ax_visible_range_method(&self) -> NSRange {
            self.ax_visible_range()
        }

        #[unsafe(method(accessibilityInsertionPointLineNumber))]
        fn ax_insertion_line_method(&self) -> isize {
            self.ax_insertion_line()
        }

        #[unsafe(method(accessibilityLineForIndex:))]
        fn ax_line_for_index_method(&self, index: isize) -> isize {
            self.ax_line_for_index(index)
        }

        #[unsafe(method(accessibilityRangeForLine:))]
        fn ax_range_for_line_method(&self, line: isize) -> NSRange {
            self.ax_range_for_line(line)
        }

        #[unsafe(method(accessibilityRangeForIndex:))]
        fn ax_range_for_index_method(&self, index: isize) -> NSRange {
            self.ax_range_for_index(index)
        }

        #[unsafe(method_id(accessibilityStringForRange:))]
        fn ax_string_method(&self, range: NSRange) -> Retained<NSString> {
            self.ax_string(range)
        }

        #[unsafe(method_id(accessibilityAttributedStringForRange:))]
        fn ax_attributed_string_method(&self, range: NSRange) -> Retained<NSAttributedString> {
            self.ax_attributed_string(range)
        }

        #[unsafe(method(accessibilityFrameForRange:))]
        fn ax_frame_for_range_method(&self, range: NSRange) -> NSRect {
            self.ax_frame_for_range(range)
        }

        #[unsafe(method(accessibilityRangeForPosition:))]
        fn ax_range_for_position_method(&self, point: NSPoint) -> NSRange {
            self.ax_range_for_position(point)
        }

        /// 그리다가 넓은 줄을 만나 미룬 크기 맞추기.
        #[unsafe(method(updateFrameSize:))]
        fn update_frame_size_later(&self, _arg: Option<&AnyObject>) {
            self.update_frame_size();
        }

        #[unsafe(method(openDropped:))]
        fn open_dropped(&self, _arg: Option<&AnyObject>) {
            drop::open_pending(self.mtm());
        }

        /// 스크롤 뷰 크기가 바뀜: 뷰가 보이는 곳을 채우게 하고, 자동 줄바꿈이면 다시
        /// 나눈다. 큰 파일은 창 크기를 다 바꾼 뒤에 한 번만.
        #[unsafe(method(clipFrameChanged:))]
        fn clip_frame_changed(&self, _note: &NSNotification) {
            let iv = self.ivars();
            if !iv.soft_wrap.get() {
                self.update_frame_size();
                return;
            }
            let big = iv.editor.borrow().buffer().len() > LIVE_REWRAP_BYTES;
            if big && self.inLiveResize() {
                iv.wrap_pending.set(true);
                self.update_frame_size();
            } else if iv.editor.borrow().wrap().map(Wrap::width) != Some(self.wrap_units()) {
                self.rewrap();
            } else {
                self.update_frame_size();
            }
        }

        #[unsafe(method(viewDidEndLiveResize))]
        fn view_did_end_live_resize(&self) {
            // SAFETY: NSView의 기본 구현을 부른다.
            let _: () = unsafe { msg_send![super(self), viewDidEndLiveResize] };
            if self.ivars().wrap_pending.get() {
                self.rewrap();
            }
        }

        /// ⌘=도 글자 크게 (메뉴는 ⌘+만 받는다).
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> Bool {
            let flags = event.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
            let is_bigger = flags == NSEventModifierFlags::Command
                && event
                    .charactersIgnoringModifiers()
                    .is_some_and(|c| c.to_string() == "=");
            if is_bigger {
                // SAFETY: 응답 체인(앱 델리게이트)에 정의된 셀렉터를 보낸다.
                unsafe {
                    NSApplication::sharedApplication(self.mtm()).sendAction_to_from(
                        sel!(makeTextBigger:),
                        None,
                        Some(self),
                    )
                };
            }
            Bool::new(is_bigger || {
                // SAFETY: NSView의 기본 구현을 부른다.
                let handled: Bool = unsafe { msg_send![super(self), performKeyEquivalent: event] };
                handled.as_bool()
            })
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            // 입력기에 먼저 넘긴다. 글자는 insertText/setMarkedText로,
            // 방향키 같은 명령은 doCommandBySelector로 돌아온다.
            ime_log(format_args!("keyDown chars={:?}", event.characters().map(|c| c.to_string())));
            if self.vi_key_down(event) {
                return;
            }
            self.interpretKeyEvents(&NSArray::from_slice(&[event]));
            self.log_state("after keyDown");
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.commit_marked_text();
            if let Some(window) = self.window() {
                window.makeFirstResponder(Some(self));
            }
            let flags = event.modifierFlags();
            let clicks = event.clickCount();
            self.ivars().box_anchor.set(None);
            self.ivars().ignore_drag.set(false);
            // ⌥-클릭/드래그: 박스(열) 선택.
            if flags.contains(NSEventModifierFlags::Option)
                && clicks == 1
                && !self.ivars().soft_wrap.get()
            {
                let at = self.position_at_event(event);
                self.ivars().box_anchor.set(Some(at));
                return self.change(false, |e| e.select_box(at, at));
            }
            let offset = self.offset_at_event(event);
            // ⌘-클릭: 커서 하나 더 (있던 자리면 없앰).
            if flags.contains(NSEventModifierFlags::Command) && clicks == 1 {
                let mut added = true;
                self.change(false, |e| added = e.add_cursor(offset));
                self.ivars().ignore_drag.set(!added);
                return;
            }
            let extend = flags.contains(NSEventModifierFlags::Shift);
            self.change(false, |e| match clicks {
                2 => e.select_word_at(offset),
                n if n >= 3 => e.select_line_at(offset),
                _ => e.set_cursor(offset, extend),
            });
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if self.ivars().ignore_drag.get() {
                return;
            }
            self.autoscroll(event);
            if let Some(anchor) = self.ivars().box_anchor.get() {
                let at = self.position_at_event(event);
                return self.change(false, |e| e.select_box(anchor, at));
            }
            let offset = self.offset_at_event(event);
            self.change(false, |e| e.set_cursor(offset, true));
        }

        #[unsafe(method(addNextOccurrence:))]
        fn add_next_occurrence(&self, _sender: Option<&AnyObject>) {
            self.commit_marked_text();
            self.change(false, |e| {
                e.add_next_occurrence();
            });
        }

        #[unsafe(method(addCursorAbove:))]
        fn add_cursor_above(&self, _sender: Option<&AnyObject>) {
            self.commit_marked_text();
            self.change(false, |e| e.add_cursor_vertically(-1));
        }

        #[unsafe(method(addCursorBelow:))]
        fn add_cursor_below(&self, _sender: Option<&AnyObject>) {
            self.commit_marked_text();
            self.change(false, |e| e.add_cursor_vertically(1));
        }

        /// 편집 > 줄로 이동 (⌘L)
        #[unsafe(method(goToLine:))]
        fn go_to_line(&self, _sender: Option<&AnyObject>) {
            if self.vi_command_line() {
                return;
            }
            self.commit_marked_text();
            if let Some((line, column)) = self.ask_line() {
                self.change(false, |e| e.go_to_line(line, column));
            }
        }

        /// 편집 > 들여쓰기 (⌘])
        #[unsafe(method(indentLines:))]
        fn indent_lines(&self, _sender: Option<&AnyObject>) {
            self.line_edit(|e| e.indent_lines());
        }

        /// 편집 > 내어쓰기 (⌘[)
        #[unsafe(method(outdentLines:))]
        fn outdent_lines(&self, _sender: Option<&AnyObject>) {
            self.line_edit(|e| e.outdent_lines());
        }

        /// 편집 > 주석 넣기/빼기 (⌘/). 줄 주석이 있는 언어에서만.
        #[unsafe(method(toggleComment:))]
        fn toggle_comment(&self, _sender: Option<&AnyObject>) {
            match self.syntax().and_then(Syntax::line_comment) {
                Some(prefix) => self.line_edit(|e| e.toggle_comment(prefix)),
                None => objc2_app_kit::NSBeep(),
            }
        }

        /// 편집 > 줄 복제 (⇧⌘D)
        #[unsafe(method(duplicateLines:))]
        fn duplicate_lines(&self, _sender: Option<&AnyObject>) {
            self.line_edit(|e| {
                e.duplicate_lines();
                true
            });
        }

        /// 편집 > 줄을 위로 (⌥↑)
        #[unsafe(method(moveLinesUp:))]
        fn move_lines_up(&self, _sender: Option<&AnyObject>) {
            self.line_edit(|e| e.move_lines(true));
        }

        /// 편집 > 줄을 아래로 (⌥↓)
        #[unsafe(method(moveLinesDown:))]
        fn move_lines_down(&self, _sender: Option<&AnyObject>) {
            self.line_edit(|e| e.move_lines(false));
        }

        /// 보기 > 들여쓰기 > 탭(tag 0) / 공백 n칸(tag n). 이 문서에 쓰고 새 문서 기본값으로 기억.
        #[unsafe(method(setIndent:))]
        fn set_indent(&self, sender: Option<&NSMenuItem>) {
            let spaces = sender.map_or(0, |item| item.tag().clamp(0, 16) as usize);
            prefs::set_indent(spaces);
            let unit = if spaces == 0 { "\t".to_string() } else { " ".repeat(spaces) };
            self.ivars().editor.borrow_mut().set_indent_unit(&unit);
            self.update_status();
        }

        /// 파일 > 줄바꿈 > LF(tag 0) / CRLF(tag 1): 모든 줄 끝을 바꾼다.
        #[unsafe(method(setLineEnding:))]
        fn set_line_ending(&self, sender: Option<&NSMenuItem>) {
            let newline = match sender.map(|item| item.tag()) {
                Some(1) => "\r\n",
                _ => "\n",
            };
            self.line_edit(|e| {
                let same = e.newline() == newline;
                e.convert_newlines(newline) > 0 || !same
            });
        }

        #[unsafe(method(selectAll:))]
        fn select_all(&self, _sender: Option<&AnyObject>) {
            if self.vi_command_line() {
                return;
            }
            self.change(false, Editor::select_all);
        }

        #[unsafe(method(undo:))]
        fn undo(&self, _sender: Option<&AnyObject>) {
            if self.vi_command_line() {
                return;
            }
            self.discard_marked_text();
            self.change(true, Editor::undo);
        }

        #[unsafe(method(redo:))]
        fn redo(&self, _sender: Option<&AnyObject>) {
            if self.vi_command_line() {
                return;
            }
            self.discard_marked_text();
            self.change(true, Editor::redo);
        }

        #[unsafe(method(copy:))]
        fn copy(&self, _sender: Option<&AnyObject>) {
            let text = self.ivars().editor.borrow().selected_text();
            if !text.is_empty() {
                set_clipboard(&text);
            }
        }

        #[unsafe(method(cut:))]
        fn cut(&self, _sender: Option<&AnyObject>) {
            if self.vi_command_line() {
                return;
            }
            let text = self.ivars().editor.borrow().selected_text();
            if !text.is_empty() {
                set_clipboard(&text);
                self.change(true, |e| e.paste(""));
            }
        }

        #[unsafe(method(paste:))]
        fn paste(&self, _sender: Option<&AnyObject>) {
            // SAFETY: AppKit이 정의한 상수를 읽기만 한다.
            let kind = unsafe { NSPasteboardTypeString };
            if let Some(text) = NSPasteboard::generalPasteboard().stringForType(kind) {
                // vi 명령줄이면 명령줄에 (첫 줄만).
                if self.vi_command_line() {
                    let text = text.to_string();
                    let line = text.lines().next().unwrap_or("");
                    self.with_vi(|vi| vi.command_text(line));
                    return self.update_status();
                }
                self.commit_marked_text();
                let text = text.to_string();
                self.change(true, |e| e.paste(&text));
            }
        }

        /// 할 수 없는 편집 메뉴는 흐리게 한다.
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            let editor = self.ivars().editor.borrow();
            match item.action() {
                Some(s) if s == sel!(undo:) => editor.can_undo(),
                Some(s) if s == sel!(redo:) => editor.can_redo(),
                Some(s) if s == sel!(copy:) || s == sel!(cut:) => editor.has_selection(),
                Some(s) if s == sel!(toggleComment:) => {
                    self.syntax().and_then(Syntax::line_comment).is_some()
                }
                Some(s) if s == sel!(setIndent:) => {
                    let unit = editor.indent_unit();
                    let spaces = if unit.starts_with('\t') { 0 } else { unit.len() as isize };
                    item.setState(if spaces == item.tag() {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                Some(s) if s == sel!(setLineEnding:) => {
                    let crlf = editor.newline() == "\r\n";
                    item.setState(if crlf == (item.tag() == 1) {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    true
                }
                _ => true,
            }
        }
    }

    unsafe impl NSTextInputClient for EditorView {
        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, string: &AnyObject, replacement: NSRange) {
            let text = string_of(string);
            ime_log(format_args!("insertText {text:?} replacement={}", fmt_range(replacement)));
            if self.vi_command_line() {
                self.with_vi(|vi| match utf16_range(replacement) {
                    Some(r) => vi.replace_command(r, &text),
                    None => vi.command_text(&text),
                });
                return self.update_status();
            }
            self.ivars().marked.replace(None);
            // macOS 한글 입력기는 밑줄 조합 대신 앞 글자를 바꿔 넣기도 한다 (ㅎ → 하 → 한).
            let range = self.doc_range_of(replacement);
            self.change(true, |e| match range {
                Some(range) => e.replace_range(range, &text),
                None => e.insert(&text),
            });
        }

        #[unsafe(method(doCommandBySelector:))]
        fn do_command(&self, selector: Sel) {
            ime_log(format_args!("doCommandBySelector {}", selector.name().to_string_lossy()));
            if self.vi_command_line() {
                let key = match selector {
                    s if s == sel!(insertNewline:) => Some(Key::Enter),
                    s if s == sel!(deleteBackward:) => Some(Key::Backspace),
                    s if s == sel!(cancelOperation:) => Some(Key::Esc),
                    _ => None,
                };
                if let Some(key) = key {
                    self.vi_key(key);
                }
                return;
            }
            self.command(selector);
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        fn set_marked_text(&self, string: &AnyObject, selected: NSRange, replacement: NSRange) {
            let text = string_of(string);
            ime_log(format_args!(
                "setMarkedText {text:?} selected={} replacement={}",
                fmt_range(selected),
                fmt_range(replacement)
            ));
            if self.vi_command_line() {
                self.with_vi(|vi| {
                    if let Some(r) = utf16_range(replacement) {
                        vi.replace_command(r, "");
                    }
                    vi.set_marked(&text);
                });
                return self.update_status();
            }
            // 바꿔 넣을 범위가 있으면 그 글자를, 없으면 선택된 글자를 지우고 조합을 시작한다.
            if let Some(range) = self.doc_range_of(replacement) {
                self.change(true, |e| e.replace_range(range, ""));
            } else if self.ivars().editor.borrow().has_selection() {
                self.change(true, |e| e.insert(""));
            }
            let marked = (!text.is_empty()).then_some(Marked { text, caret: selected.location });
            self.ivars().marked.replace(marked);
            self.refresh(true);
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            ime_log(format_args!("unmarkText"));
            self.commit_marked_text();
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            if let Some(len) = self.vi_command_len() {
                return NSRange::new(len, 0);
            }
            let (start, len) = self.line_local_selection();
            ime_log(format_args!("selectedRange -> {start},{len}"));
            NSRange::new(start, len)
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            let len = self.ivars().marked.borrow().as_ref().map(|m| m.text.encode_utf16().count());
            ime_log(format_args!("markedRange (marked utf16 len {len:?})"));
            if let Some(start) = self.vi_command_len() {
                let marked = self.vi_marked_len();
                return if marked > 0 {
                    NSRange::new(start, marked)
                } else {
                    NSRange::new(NSNotFound as NSUInteger, 0)
                };
            }
            match len {
                Some(len) => NSRange::new(self.line_local_selection().0, len),
                None => NSRange::new(NSNotFound as NSUInteger, 0),
            }
        }

        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            if self.vi_command_line() {
                self.vi_marked_len() > 0
            } else {
                self.ivars().marked.borrow().is_some()
            }
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        fn attributed_substring(
            &self,
            range: NSRange,
            actual: NSRangePointer,
        ) -> Option<Retained<NSAttributedString>> {
            ime_log(format_args!("attributedSubstring {}", fmt_range(range)));
            if self.vi_command_line() {
                let line = self.with_vi(|vi| vi.command_line().to_string()).unwrap_or_default();
                let units: Vec<u16> = line.encode_utf16().collect();
                let start = range.location.min(units.len());
                let end = (range.location + range.length).min(units.len());
                if !actual.is_null() {
                    // SAFETY: AppKit이 준 유효한 포인터.
                    unsafe { *actual = NSRange::new(start, end - start) };
                }
                let text = String::from_utf16_lossy(&units[start..end]);
                Some(NSAttributedString::from_nsstring(&NSString::from_str(&text)))
            } else {
                self.substring_for(range, actual)
            }
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes(&self) -> Retained<NSArray<NSAttributedStringKey>> {
            NSArray::new()
        }

        /// 입력기 후보 창을 띄울 위치: 커서 자리 (화면 좌표).
        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        fn first_rect(&self, range: NSRange, _actual: NSRangePointer) -> NSRect {
            ime_log(format_args!("firstRect {}", fmt_range(range)));
            let in_window = self.convertRect_toView(self.caret_rect(), None);
            match self.window() {
                Some(window) => window.convertRectToScreen(in_window),
                None => in_window,
            }
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index(&self, _point: NSPoint) -> NSUInteger {
            ime_log(format_args!("characterIndexForPoint"));
            NSNotFound as NSUInteger
        }
    }
);

impl EditorView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let ivars = Ivars {
            editor: RefCell::new(new_editor(Buffer::new())),
            marked: RefCell::new(None),
            metrics: RefCell::new(fonts::current()),
            highlighter: RefCell::new(None),
            syntax: Cell::new(None),
            content_width: Cell::new(0.0),
            show_whitespace: Cell::new(prefs::show_whitespace()),
            soft_wrap: Cell::new(prefs::soft_wrap()),
            wrap_pending: Cell::new(false),
            box_anchor: Cell::new(None),
            ignore_drag: Cell::new(false),
            vi: RefCell::new(None),
            status: RefCell::new(None),
            access: RefCell::new(None),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(100.0, 100.0));
        // SAFETY: NSView의 지정 초기화 메서드.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        // SAFETY: AppKit이 정의한 상수를 읽기만 한다.
        let file_url = unsafe { NSPasteboardTypeFileURL };
        this.registerForDraggedTypes(&NSArray::from_slice(&[file_url]));
        this
    }

    /// 디스크에서 다시 읽은 내용으로 바꾼다. 커서와 보던 자리는 될 수 있는 대로 지킨다
    /// (실행 취소 기록은 새로 시작).
    pub fn reload_buffer(&self, buffer: Buffer) {
        let head = self.ivars().editor.borrow().head();
        let top = self.top_anchor();
        let visible = self.visibleRect();
        let caret = self.caret_rect();
        let caret_shown = caret.origin.y >= visible.origin.y
            && caret.origin.y + caret.size.height <= visible.origin.y + visible.size.height;
        self.set_buffer(buffer);
        self.apply_edit(false, true, |e| e.set_cursor(head, false));
        self.restore_top(top);
        // 보던 커서 줄이 맨 아래에서 반쯤 잘리지 않게 (맨 위를 줄 경계에 맞추므로).
        if caret_shown {
            self.scrollRectToVisible(self.caret_rect());
        }
        self.refresh(false);
    }

    /// 보여 줄 문서를 바꾸고 뷰 크기를 문서에 맞춘다.
    pub fn set_buffer(&self, buffer: Buffer) {
        let iv = self.ivars();
        // 바이트 길이로 어림하므로 한글 줄은 실제보다 넓게 잡힌다 (스크롤 여유가 조금 남을 뿐).
        let longest = buffer.longest_original_line().min(MAX_DRAW_CHARS);
        iv.content_width
            .set((longest as f64 * iv.m().char_width + 2.0 * PAD_X).ceil());
        iv.marked.replace(None);
        iv.highlighter.replace(None);
        iv.editor.replace(new_editor(buffer));
        self.fit_ruler();
        self.set_wrap_width(false);
        if let Some(vi) = iv.vi.borrow_mut().as_mut() {
            *vi = Vi::new();
        }
        self.update_frame_size();
        // 문서 맨 앞으로. scrollPoint(0,0)는 클립 뷰의 여백(줄 번호 폭)을 무시하고
        // 본문 왼쪽을 줄 번호 밑에 숨기므로, 여백을 반영하는 scrollRectToVisible을 쓴다.
        self.scrollRectToVisible(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0)));
        self.setNeedsDisplay(true);
        self.update_status();
    }

    /// 구문 강조 언어를 정한다 (None이면 끈다). 아주 큰 파일은 칠하지 않는다:
    /// 끝으로 바로 가면 그 앞을 모두 훑어야 해서 잠깐 멈출 수 있기 때문이다.
    pub fn set_syntax(&self, syntax: Option<&'static Syntax>) {
        self.ivars().syntax.set(syntax);
        let too_big = self.ivars().editor.borrow().buffer().len() > MAX_HIGHLIGHT_BYTES;
        let highlighter = syntax.filter(|_| !too_big).map(Highlighter::new);
        let same = match (&*self.ivars().highlighter.borrow(), &highlighter) {
            (Some(a), Some(b)) => std::ptr::eq(a.syntax(), b.syntax()),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.ivars().highlighter.replace(highlighter);
            self.setNeedsDisplay(true);
        }
    }

    /// 파일 언어 (아주 큰 파일이라 칠하지 않아도).
    pub fn syntax(&self) -> Option<&'static Syntax> {
        self.ivars().syntax.get()
    }

    /// 글꼴·탭 너비가 바뀐 뒤 새 측정값으로 다시 그린다.
    pub fn apply_metrics(&self) {
        let iv = self.ivars();
        // 보던 맨 위 화면 줄을 지킨다 (커서를 따라가지 않는다).
        let top = self.top_anchor();
        let old = iv.m().char_width;
        iv.metrics.replace(fonts::current());
        let new = iv.m().char_width;
        let width = iv.content_width.get();
        iv.content_width
            .set(((width - 2.0 * PAD_X).max(0.0) / old * new + 2.0 * PAD_X).ceil());
        self.grow_width_for_caret_line();
        self.fit_ruler();
        // 칸 수가 같아도 글자 폭·탭 너비가 바뀌었으니 다시 센다.
        self.set_wrap_width(true);
        self.update_frame_size();
        self.restore_top(top);
        self.refresh(false);
    }

    /// 맨 위 화면 줄이 시작하는 문서 위치 (맨 위까지 올라가 있으면 None).
    /// 폭이나 글꼴이 바뀐 뒤 [`Self::restore_top`]으로 그 자리를 다시 맨 위에 둔다.
    fn top_anchor(&self) -> Option<usize> {
        let iv = self.ivars();
        let y = self.visibleRect().origin.y;
        if y <= 0.0 {
            return None;
        }
        let row = ((y - PAD_Y) / iv.m().line_height).floor().max(0.0) as usize;
        let (line, sub) = self.row_line(row);
        let (start, text) = {
            let editor = iv.editor.borrow();
            let buffer = editor.buffer();
            (buffer.line_start(line), buffer.line(line))
        };
        let rows = self.line_rows(line, &text);
        Some(start + rows[sub.min(rows.len() - 1)].start)
    }

    fn restore_top(&self, anchor: Option<usize>) {
        let y = anchor.map_or(0.0, |offset| {
            let (line, start, text) = {
                let editor = self.ivars().editor.borrow();
                let buffer = editor.buffer();
                let line = buffer.line_of_offset(offset.min(buffer.len()));
                (line, buffer.line_start(line), buffer.line(line))
            };
            let rows = self.line_rows(line, &text);
            let row = self.first_row_of(line) + row_of_byte(&rows, offset.saturating_sub(start));
            PAD_Y + row as f64 * self.ivars().m().line_height
        });
        self.scroll_to_y(y);
    }

    /// 스크롤 뷰에서 본문이 보이는 폭 (줄 번호 제외).
    fn clip_width(&self) -> f64 {
        let Some(scroll) = self.enclosingScrollView() else {
            return self.frame().size.width;
        };
        let clip = scroll.contentView().frame();
        // 요즘 macOS는 클립 뷰가 줄 번호 눈금자 밑까지 깔린다 (bounds가 음수 x에서 시작).
        // 눈금자에 가린 만큼 뺀다.
        let covered = scroll
            .verticalRulerView()
            .filter(|_| scroll.rulersVisible())
            .map_or(0.0, |ruler| {
                let r = ruler.frame();
                (r.origin.x + r.size.width - clip.origin.x).clamp(0.0, clip.size.width)
            });
        clip.size.width - covered
    }

    /// 자동 줄바꿈 폭(단위): 보이는 폭에 들어가는 칸 수.
    fn wrap_units(&self) -> usize {
        let m = self.ivars().m();
        let cols = ((self.clip_width() - 2.0 * PAD_X) / m.char_width)
            .floor()
            .max(1.0);
        cols as usize * CELL
    }

    /// 자동 줄바꿈을 켜고 끈다 (켜면 가로 스크롤이 없다).
    pub fn set_soft_wrap(&self, on: bool) {
        let iv = self.ivars();
        iv.soft_wrap.set(on);
        if let Some(scroll) = self.enclosingScrollView() {
            scroll.setHasHorizontalScroller(!on);
            let clip = scroll.contentView();
            clip.setPostsFrameChangedNotifications(true);
            let center = NSNotificationCenter::defaultCenter();
            // SAFETY: 이 뷰에 정의된 셀렉터, 보내는 쪽은 이 뷰의 클립 뷰.
            // 같은 관찰자를 두 번 넣지 않게 먼저 뺀다.
            unsafe {
                center.removeObserver_name_object(
                    self,
                    Some(NSViewFrameDidChangeNotification),
                    Some(&clip),
                );
                center.addObserver_selector_name_object(
                    self,
                    sel!(clipFrameChanged:),
                    Some(NSViewFrameDidChangeNotification),
                    Some(&clip),
                );
            }
        }
        self.rewrap();
    }

    /// 지금 폭으로 줄바꿈을 다시 센다 (꺼져 있으면 끈다).
    /// 보던 맨 위 화면 줄은 그대로 둔다.
    fn rewrap(&self) {
        let top = self.top_anchor();
        self.set_wrap_width(false);
        self.update_frame_size();
        self.restore_top(top);
        self.refresh(false);
    }

    /// 편집기의 줄바꿈 폭을 지금 설정과 보이는 폭에 맞춘다. `force`면 폭이 같아도
    /// 다시 센다 (글꼴, 크기, 탭 너비가 바뀐 때).
    fn set_wrap_width(&self, force: bool) {
        let iv = self.ivars();
        iv.wrap_pending.set(false);
        let width = iv.soft_wrap.get().then(|| self.wrap_units());
        let same = iv.editor.borrow().wrap().map(Wrap::width) == width;
        if force || !same {
            iv.editor.borrow_mut().set_wrap_width(width);
        }
        if width.is_none() {
            self.grow_width_for_caret_line();
        }
    }

    /// 공백 보기를 켜고 끈다.
    pub fn set_show_whitespace(&self, on: bool) {
        self.ivars().show_whitespace.set(on);
        self.setNeedsDisplay(true);
    }

    /// 자동 들여쓰기를 켜고 끈다.
    pub fn set_auto_indent(&self, on: bool) {
        self.ivars().editor.borrow_mut().set_auto_indent(on);
    }

    /// 줄로 이동 대화상자. 고른 (줄, 칸)을 돌려준다 (칸은 없으면 1).
    fn ask_line(&self) -> Option<(usize, usize)> {
        let mtm = self.mtm();
        let (current, count) = {
            let editor = self.ivars().editor.borrow();
            let buffer = editor.buffer();
            (
                buffer.line_of_offset(editor.head()) + 1,
                buffer.line_count(),
            )
        };
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(barim::tr!("줄로 이동", "Go to Line")));
        alert.setInformativeText(&NSString::from_str(&barim::trf!(
            "줄 번호 (1–{count}). “줄:칸”으로 칸도 정할 수 있습니다.",
            "Line number (1–{count}). Use “line:column” for a column."
        )));
        alert.addButtonWithTitle(&NSString::from_str(barim::tr!("이동", "Go")));
        // 영어 "Cancel"이 아니면 AppKit이 Esc를 붙여 주지 않는다.
        alert
            .addButtonWithTitle(&NSString::from_str(barim::tr!("취소", "Cancel")))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        let field =
            NSTextField::textFieldWithString(&NSString::from_str(&current.to_string()), mtm);
        field.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(220.0, 24.0),
        ));
        alert.setAccessoryView(Some(&field));
        alert.window().setInitialFirstResponder(Some(&field));
        if alert.runModal() != NSAlertFirstButtonReturn {
            return None;
        }
        parse_line_column(&field.stringValue().to_string())
    }

    // ── 줄 번호 ────────────────────────────────────────────

    fn ruler(&self) -> Option<Retained<NSRulerView>> {
        self.enclosingScrollView()?.verticalRulerView()
    }

    /// 줄 번호 자릿수에 맞춰 눈금자 너비를 정한다 (자릿수가 바뀔 때만 바뀜).
    pub fn update_ruler_thickness(&self) {
        let iv = self.ivars();
        // 눈금자가 본문을 가리는 폭이 바뀌었으니 다시 접는다.
        if self.fit_ruler()
            && iv.soft_wrap.get()
            && iv.editor.borrow().wrap().map(Wrap::width) != Some(self.wrap_units())
        {
            self.rewrap();
        }
    }

    /// 줄 번호 자릿수에 맞춰 눈금자 폭을 바꾼다. 바뀌었으면 true (다시 접지는 않는다).
    fn fit_ruler(&self) -> bool {
        let Some(ruler) = self.ruler() else {
            return false;
        };
        let iv = self.ivars();
        let digits = iv
            .editor
            .borrow()
            .buffer()
            .line_count()
            .to_string()
            .len()
            .max(2);
        let thickness = (digits as f64 * iv.m().char_width + 2.0 * GUTTER_PAD).ceil();
        let changed = thickness != ruler.ruleThickness();
        if changed {
            ruler.setRuleThickness(thickness);
        }
        changed
    }

    /// 눈금자(`ruler`)에 보이는 줄의 번호를 오른쪽 정렬로 그린다. 커서 줄은 진하게.
    pub fn draw_line_numbers(&self, ruler: &NSView, dirty: NSRect) {
        let iv = self.ivars();
        let dirty = intersect(dirty, ruler.bounds());
        NSColor::textBackgroundColor().setFill();
        NSRectFill(dirty);
        let bounds = ruler.bounds();
        NSColor::separatorColor().setFill();
        NSRectFill(NSRect::new(
            NSPoint::new(bounds.size.width - 1.0, dirty.origin.y),
            NSSize::new(1.0, dirty.size.height),
        ));

        let Some(ns_ctx) = NSGraphicsContext::currentContext() else {
            return;
        };
        let cg = ns_ctx.CGContext();
        let lh = iv.m().line_height;
        // 눈금자 좌표 → 텍스트 뷰 좌표로 바꿔 보이는 줄 범위를 구한다.
        let dirty_in_editor = self.convertRect_fromView(dirty, Some(ruler));
        let top_in_editor = dirty_in_editor.origin.y;
        let bottom_in_editor = top_in_editor + dirty_in_editor.size.height;
        let (line_count, head_line) = {
            let editor = iv.editor.borrow();
            let buffer = editor.buffer();
            (buffer.line_count(), buffer.line_of_offset(editor.head()))
        };
        // 화면 줄 범위 → 문서 줄 범위 (번호는 문서 줄의 첫 화면 줄에만).
        let first_row = ((top_in_editor - PAD_Y) / lh).floor().max(0.0) as usize;
        let end_row = ((bottom_in_editor - PAD_Y) / lh).ceil().max(0.0) as usize;
        let end_row = end_row.min(self.row_total());
        if first_row >= end_row {
            return;
        }
        let (first, sub) = self.row_line(first_row);
        let first = if sub > 0 { first + 1 } else { first };
        let end = (self.row_line(end_row - 1).0 + 1).min(line_count);
        // 눈금자가 뒤집힌 좌표계인지에 따라 글자 방향을 맞춘다.
        let d = if ruler.isFlipped() { -1.0 } else { 1.0 };
        CGContext::set_text_matrix(
            Some(&cg),
            CGAffineTransform {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d,
                tx: 0.0,
                ty: 0.0,
            },
        );

        for line in first..end {
            let top = PAD_Y + self.first_row_of(line) as f64 * lh;
            let baseline_in_editor = NSPoint::new(0.0, top + iv.m().ascent);
            let baseline = ruler
                .convertPoint_fromView(baseline_in_editor, Some(self))
                .y;
            let label = make_line(&(line + 1).to_string(), &iv.m().attributes);
            // SAFETY: 유효한 줄. 상승/하강 값은 필요 없으므로 null을 넘긴다.
            let width = unsafe {
                label.typographic_bounds(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if line == head_line {
                NSColor::textColor().set();
            } else {
                NSColor::secondaryLabelColor().set();
            }
            CGContext::set_text_position(
                Some(&cg),
                bounds.size.width - GUTTER_PAD - width,
                baseline,
            );
            // SAFETY: 현재 그리기 중인 유효한 컨텍스트.
            unsafe { label.draw(&cg) };
        }
    }

    /// 진단용: 커서 줄의 실제 내용과 조합 상태를 찍는다.
    fn log_state(&self, label: &str) {
        if !ime_log_enabled() {
            return;
        }
        let iv = self.ivars();
        let editor = iv.editor.borrow();
        let line = editor.buffer().line_of_offset(editor.head());
        let marked = iv
            .marked
            .borrow()
            .as_ref()
            .map(|m| (m.text.clone(), m.caret));
        eprintln!(
            "[ime] {label}: line {line} = {:?}, head={}, marked={marked:?}",
            editor.buffer().line(line),
            editor.head()
        );
    }

    /// 문서를 읽기 전용으로 빌려 쓴다 (저장 등).
    pub fn with_editor<R>(&self, f: impl FnOnce(&Editor) -> R) -> R {
        f(&self.ivars().editor.borrow())
    }

    pub fn is_modified(&self) -> bool {
        self.ivars().editor.borrow().is_modified()
    }

    /// 저장했음을 기록한다. 창의 수정됨 표시는 부르는 쪽이 갱신한다.
    pub fn mark_saved(&self) {
        self.ivars().editor.borrow_mut().mark_saved();
    }

    /// 저장한 적 없는 것으로 표시한다 (되살린 글).
    pub fn mark_unsaved(&self) {
        self.ivars().editor.borrow_mut().mark_unsaved();
    }

    /// 커서 위치와 맨 위에 보이는 글자 위치 (창 복원용).
    pub fn view_state(&self) -> (usize, usize) {
        let head = self.ivars().editor.borrow().head();
        (head, self.top_anchor().unwrap_or(0))
    }

    /// [`Self::view_state`]로 기억한 곳으로 커서와 화면을 옮긴다.
    pub fn set_view_state(&self, caret: usize, top: usize) {
        self.apply_edit(false, true, |e| e.set_cursor(caret, false));
        self.restore_top((top > 0).then_some(top));
        self.refresh(false);
    }

    // ── 찾기 / 바꾸기 (찾기 창이 부른다) ─────────────────────

    /// 선택된 글자.
    pub fn selected_text(&self) -> String {
        self.ivars().editor.borrow().selected_text()
    }

    /// 다음(또는 이전) 일치를 선택하고 보이게 한다. 찾았으면 true.
    pub fn find(&self, searcher: &Searcher, backwards: bool) -> bool {
        self.commit_marked_text();
        let mut found = false;
        self.change(false, |e| {
            found = if backwards {
                e.find_prev(searcher)
            } else {
                e.find_next(searcher)
            };
        });
        found
    }

    /// 선택이 일치하면 바꾸고 다음 일치를 선택한다. (바꿨는지, 다음을 찾았는지)
    pub fn replace_next(&self, searcher: &Searcher, replacement: &str) -> (bool, bool) {
        self.commit_marked_text();
        let mut result = (false, false);
        self.change(true, |e| result = e.replace_next(searcher, replacement));
        result
    }

    /// 모든 일치를 바꾼다. 바꾼 개수.
    pub fn replace_all(&self, searcher: &Searcher, replacement: &str) -> usize {
        self.commit_marked_text();
        let mut count = 0;
        self.change(true, |e| count = e.replace_all(searcher, replacement));
        if count > 0 && searcher.may_grow(replacement) {
            // 커서 줄이 아닌 줄도 길어졌을 수 있으니 가로 폭을 다시 잰다.
            let iv = self.ivars();
            let longest = iv
                .editor
                .borrow()
                .buffer()
                .longest_line()
                .min(MAX_DRAW_CHARS);
            let width = (longest as f64 * iv.m().char_width + 2.0 * PAD_X).ceil();
            if width > iv.content_width.get() {
                iv.content_width.set(width);
                self.update_frame_size();
            }
        }
        count
    }

    // ── 편집 ──────────────────────────────────────────────

    /// 편집 상태를 바꾸고 화면을 갱신한다. `edited`면 문서 내용이 바뀐 것.
    fn change(&self, edited: bool, f: impl FnOnce(&mut Editor)) {
        self.apply_edit(edited, true, f);
    }

    /// [`EditorView::change`]의 본체. `sync`면 바뀐 커서를 vi 모드에 알린다
    /// (마우스·메뉴로 바뀐 경우. vi가 직접 바꾼 경우는 아니다).
    fn apply_edit(&self, edited: bool, sync: bool, f: impl FnOnce(&mut Editor)) {
        let (changed_from, newline_changed) = {
            let mut editor = self.ivars().editor.borrow_mut();
            let newline = editor.newline();
            f(&mut editor);
            editor.sync_wrap();
            if sync && let Some(vi) = self.ivars().vi.borrow_mut().as_mut() {
                vi.sync(&mut editor);
                vi.after_change(&editor, edited);
            }
            let changed_from = editor.take_changed_from().map(|offset| {
                let buffer = editor.buffer();
                buffer.line_of_offset(offset.min(buffer.len()))
            });
            (changed_from, newline != editor.newline())
        };
        if let Some(line) = changed_from
            && let Some(h) = self.ivars().highlighter.borrow_mut().as_mut()
        {
            h.invalidate_from(line);
        }
        // 줄바꿈 방식이 바뀌면 (변환, 그 실행 취소) 창 부제목을 고친다.
        if newline_changed && let Some(window) = self.window() {
            document::refresh_title(&window);
        }
        // 내용이 실제로 바뀐 때만 폭을 다시 잰다 (vi 이동 키는 편집이 아니다.
        // 아주 긴 줄에서 키마다 줄 전체 폭을 재면 느리다).
        if edited && changed_from.is_some() {
            self.grow_width_for_caret_line();
            self.update_frame_size();
            self.update_ruler_thickness();
            if let Some(window) = self.window() {
                // 문서 쪽 사정(지워진 파일 등)도 본다.
                let dirty = document::for_editor(self).map_or_else(
                    || self.ivars().editor.borrow().is_modified(),
                    |doc| doc.is_dirty(),
                );
                window.setDocumentEdited(dirty);
            }
        }
        self.refresh(true);
    }

    /// 다시 그리고, 필요하면 커서가 보이게 스크롤한다.
    fn refresh(&self, reveal_caret: bool) {
        self.update_status();
        self.notify_access();
        self.setNeedsDisplay(true);
        if let Some(ruler) = self.ruler() {
            ruler.setNeedsDisplay(true);
        }
        if reveal_caret {
            let mut rect = self.caret_rect();
            // 커서 둘레에 약간 여유를 둔다.
            rect.origin.x -= self.ivars().m().char_width * 2.0;
            rect.size.width += self.ivars().m().char_width * 4.0;
            self.scrollRectToVisible(rect);
        }
    }

    /// 조합 중인 글자를 버린다 (실행 취소 등 문서가 통째로 바뀔 때).
    fn discard_marked_text(&self) {
        if self.ivars().marked.take().is_some()
            && let Some(ctx) = self.inputContext()
        {
            ctx.discardMarkedText();
        }
    }

    /// 조합 중인 글자를 그대로 확정해 넣는다 (클릭 등으로 조합이 끊길 때).
    fn commit_marked_text(&self) {
        let marked = self.ivars().marked.take();
        if let Some(m) = marked {
            self.change(true, |e| e.insert(&m.text));
            if let Some(ctx) = self.inputContext() {
                ctx.discardMarkedText();
            }
        }
    }

    /// 메뉴의 줄 편집. 바뀐 것이 없으면 (맨 위 줄을 위로 등) 삑 소리.
    fn line_edit(&self, f: impl FnOnce(&mut Editor) -> bool) {
        if self.vi_command_line() {
            return;
        }
        self.commit_marked_text();
        let mut done = false;
        self.change(true, |e| done = f(e));
        if !done {
            objc2_app_kit::NSBeep();
        }
    }

    fn command(&self, selector: Sel) {
        use Motion::*;
        let page =
            (self.visibleRect().size.height / self.ivars().m().line_height).max(1.0) as usize;

        // 이동 명령: (셀렉터, 이동, 선택 늘리기)
        let motions: [(Sel, Motion, bool); 32] = [
            (sel!(moveLeft:), Left, false),
            (sel!(moveRight:), Right, false),
            (sel!(moveUp:), Up, false),
            (sel!(moveDown:), Down, false),
            (sel!(moveWordLeft:), WordLeft, false),
            (sel!(moveWordRight:), WordRight, false),
            (sel!(moveToBeginningOfLine:), LineStart, false),
            (sel!(moveToLeftEndOfLine:), LineStart, false),
            (sel!(moveToEndOfLine:), LineEnd, false),
            (sel!(moveToRightEndOfLine:), LineEnd, false),
            (sel!(moveToBeginningOfDocument:), DocStart, false),
            (sel!(moveToEndOfDocument:), DocEnd, false),
            // Home/End 키: Notepad++·사쿠라처럼 줄 처음/끝으로 (macOS 기본은 문서 스크롤)
            (sel!(scrollToBeginningOfDocument:), LineStart, false),
            (sel!(scrollToEndOfDocument:), LineEnd, false),
            (sel!(pageUp:), LinesUp(page), false),
            (sel!(pageDown:), LinesDown(page), false),
            (sel!(scrollPageUp:), LinesUp(page), false),
            (sel!(scrollPageDown:), LinesDown(page), false),
            (sel!(moveLeftAndModifySelection:), Left, true),
            (sel!(moveRightAndModifySelection:), Right, true),
            (sel!(moveUpAndModifySelection:), Up, true),
            (sel!(moveDownAndModifySelection:), Down, true),
            (sel!(moveWordLeftAndModifySelection:), WordLeft, true),
            (sel!(moveWordRightAndModifySelection:), WordRight, true),
            (
                sel!(moveToBeginningOfLineAndModifySelection:),
                LineStart,
                true,
            ),
            (
                sel!(moveToLeftEndOfLineAndModifySelection:),
                LineStart,
                true,
            ),
            (sel!(moveToEndOfLineAndModifySelection:), LineEnd, true),
            (sel!(moveToRightEndOfLineAndModifySelection:), LineEnd, true),
            (
                sel!(moveToBeginningOfDocumentAndModifySelection:),
                DocStart,
                true,
            ),
            (sel!(moveToEndOfDocumentAndModifySelection:), DocEnd, true),
            (sel!(pageUpAndModifySelection:), LinesUp(page), true),
            (sel!(pageDownAndModifySelection:), LinesDown(page), true),
        ];
        if let Some(&(_, motion, extend)) = motions.iter().find(|(s, _, _)| *s == selector) {
            return self.change(false, |e| e.move_cursor(motion, extend));
        }

        let edit: fn(&mut Editor) = match selector {
            s if s == sel!(deleteBackward:)
                || s == sel!(deleteBackwardByDecomposingPreviousCharacter:) =>
            {
                Editor::delete_backward
            }
            s if s == sel!(deleteForward:) => Editor::delete_forward,
            s if s == sel!(deleteWordBackward:) => Editor::delete_word_backward,
            s if s == sel!(deleteToBeginningOfLine:) => Editor::delete_to_line_start,
            s if s == sel!(insertNewline:) || s == sel!(insertLineBreak:) => Editor::insert_newline,
            s if s == sel!(insertTab:) => Editor::insert_tab,
            s if s == sel!(insertBacktab:) => |e| {
                e.outdent_lines();
            },
            s if s == sel!(cancelOperation:) => return self.change(false, Editor::cancel),
            _ => return, // 모르는 명령은 조용히 무시한다.
        };
        self.change(true, edit);
    }

    // ── 좌표 계산 ──────────────────────────────────────────

    fn update_frame_size(&self) {
        let iv = self.ivars();
        let rows = self.row_total();
        let clip_width = self.clip_width();
        let width = if iv.soft_wrap.get() {
            clip_width
        } else {
            iv.content_width.get().max(clip_width)
        };
        // 글이 짧아도 보이는 곳을 다 채운다 (빈 곳 클릭, 파일 끌어다 놓기).
        let clip_height = self
            .enclosingScrollView()
            .map_or(0.0, |s| s.contentView().frame().size.height);
        let height = (rows as f64 * iv.m().line_height + 2.0 * PAD_Y).max(clip_height);
        let size = NSSize::new(width, height);
        if size != self.frame().size {
            self.setFrameSize(size);
        }
    }

    /// 편집한 줄이 지금까지보다 넓으면 가로 스크롤 폭을 늘린다.
    fn grow_width_for_caret_line(&self) {
        let iv = self.ivars();
        if iv.soft_wrap.get() {
            return;
        }
        let units = {
            let editor = iv.editor.borrow();
            let buffer = editor.buffer();
            // 그리는 폭은 MAX_DRAW_CHARS 칸에서 자르므로 줄 앞쪽만 재면 된다
            // (아주 긴 줄에서 편집할 때마다 줄 전체를 복사하지 않게).
            let width_of = |offset: usize| {
                let r = buffer.line_range(buffer.line_of_offset(offset));
                let mut end = r.end.min(r.start + MAX_DRAW_CHARS * 4);
                while end < r.end && !buffer.is_char_boundary(end) {
                    end += 1;
                }
                position_at(&buffer.slice(r.start..end), usize::MAX)
            };
            // 커서가 아주 많으면(수십만 줄 박스 등) 앞쪽 일부와 주 커서만 본다.
            editor
                .selections()
                .iter()
                .take(10_000)
                .map(|s| width_of(s.head))
                .fold(width_of(editor.head()), usize::max)
        };
        let width = (units.min(MAX_DRAW_CHARS * CELL) as f64 / CELL as f64 * iv.m().char_width
            + 2.0 * PAD_X)
            .ceil();
        if width > iv.content_width.get() {
            iv.content_width.set(width);
        }
    }

    /// 커서가 있는 줄 번호와 그 줄 안의 바이트 위치.
    fn head_position(&self) -> (usize, usize) {
        let editor = self.ivars().editor.borrow();
        let buffer = editor.buffer();
        let line = buffer.line_of_offset(editor.head());
        (line, editor.head() - buffer.line_start(line))
    }

    /// 화면 줄 수 합계 (자동 줄바꿈이 꺼져 있으면 문서 줄 수).
    fn row_total(&self) -> usize {
        let editor = self.ivars().editor.borrow();
        editor
            .wrap()
            .map_or(editor.buffer().line_count(), Wrap::total_rows)
    }

    /// 화면 줄 번호 → (문서 줄, 그 줄 안 몇 번째 화면 줄).
    fn row_line(&self, row: usize) -> (usize, usize) {
        let editor = self.ivars().editor.borrow();
        match editor.wrap() {
            Some(w) => w.line_of_row(row),
            None => (row.min(editor.buffer().line_count() - 1), 0),
        }
    }

    /// 문서 줄의 첫 화면 줄 번호.
    fn first_row_of(&self, line: usize) -> usize {
        self.ivars()
            .editor
            .borrow()
            .wrap()
            .map_or(line, |w| w.first_row(line))
    }

    /// 문서 줄 글자(`\n` 제외)를 화면 줄 구간들로.
    fn line_rows(&self, line: usize, text: &str) -> Vec<std::ops::Range<usize>> {
        let editor = self.ivars().editor.borrow();
        match editor.wrap() {
            Some(_) => row_ranges(text.len(), &editor.wrap_points_of(line, text)),
            None => {
                #[allow(clippy::single_range_in_vec_init)] // 화면 줄 하나 = 줄 전체
                let whole = vec![0..text.len()];
                whole
            }
        }
    }

    /// 화면 줄 하나의 화면용 줄과 CoreText 줄. 커서가 이 화면 줄에 있으면 조합 중인
    /// 글자를 끼워 넣는다. `head`는 줄 안 커서 위치 (이 화면 줄에 있을 때만).
    fn layout_row(&self, row_text: &str, head: Option<usize>) -> (DisplayLine, CFRetained<CTLine>) {
        let iv = self.ivars();
        let marked = iv.marked.borrow();
        let insert = match (&*marked, head) {
            (Some(m), Some(at)) => Some((at, m.text.as_str())),
            _ => None,
        };
        let display = DisplayLine::new(row_text, insert);
        let ct_line = make_line(&display.text, &iv.m().attributes);
        (display, ct_line)
    }

    /// 커서 자리: (문서 줄, 줄 글자, 화면 줄 구간들, 몇 번째 화면 줄, 줄 안 위치).
    fn head_row(&self) -> (usize, String, Vec<std::ops::Range<usize>>, usize, usize) {
        let (line, byte) = self.head_position();
        let text = self.ivars().editor.borrow().buffer().line(line);
        let rows = self.line_rows(line, &text);
        let sub = row_of_byte(&rows, byte);
        (line, text, rows, sub, byte)
    }

    /// 커서 자리의 사각형 (뷰 좌표).
    fn caret_rect(&self) -> NSRect {
        let iv = self.ivars();
        let (line, text, rows, sub, byte) = self.head_row();
        let r = rows[sub].clone();
        let (display, ct_line) = self.layout_row(&text[r.clone()], Some(byte - r.start));
        let marked_caret = iv.marked.borrow().as_ref().map_or(0, |m| m.caret);
        let x = PAD_X + x_at(&ct_line, display.utf16_at(byte - r.start) + marked_caret);
        let row = self.first_row_of(line) + sub;
        let lh = iv.m().line_height;
        let y = PAD_Y + row as f64 * lh;
        NSRect::new(NSPoint::new(x, y), NSSize::new(CARET_WIDTH, lh))
    }

    /// 문서 오프셋에서 시작하는 글자 묶음이 그려진 사각형 (뷰 좌표). 줄 끝(줄바꿈
    /// 자리)이면 글자 하나 폭.
    fn char_rect(&self, offset: usize) -> NSRect {
        let iv = self.ivars();
        let (line, byte) = {
            let editor = iv.editor.borrow();
            let buffer = editor.buffer();
            let offset = offset.min(buffer.len());
            let line = buffer.line_of_offset(offset);
            (line, offset - buffer.line_start(line))
        };
        let (text, rows) = self.line_for_layout(line);
        let byte = byte.min(text.len());
        let sub = row_of_byte(&rows, byte);
        let r = rows[sub].clone();
        let row_text = &text[r.clone()];
        let local = byte - r.start;
        let (display, ct_line) = self.layout_row(row_text, None);
        // 묶음(조합형 한글, 이모지) 가운데를 받으면 그 묶음 전체.
        let cluster = barim::text::layout::clusters(row_text).find(|c| c.0 <= local && local < c.1);
        let (x0, width) = match cluster {
            Some(c) => {
                let x0 = x_at(&ct_line, display.utf16_at(c.0));
                (x0, x_at(&ct_line, display.utf16_at(c.1)) - x0)
            }
            None => (x_at(&ct_line, display.utf16_at(local)), iv.m().char_width),
        };
        let lh = iv.m().line_height;
        let y = PAD_Y + (self.first_row_of(line) + sub) as f64 * lh;
        NSRect::new(NSPoint::new(PAD_X + x0, y), NSSize::new(width.max(1.0), lh))
    }

    /// 위치 계산에 쓸 줄 글자와 화면 줄 구간. 자동 줄바꿈이 꺼져 있으면 그리는
    /// 앞부분([`MAX_DRAW_CHARS`]자)만 읽는다: 수십 MB짜리 한 줄을 통째로 복사하지 않게
    /// (그 뒤는 화면에 그리지 않으므로 위치도 없다).
    fn line_for_layout(&self, line: usize) -> (String, Vec<std::ops::Range<usize>>) {
        let (text, wrapped) = {
            let editor = self.ivars().editor.borrow();
            let buffer = editor.buffer();
            let range = buffer.line_range(line);
            if editor.wrap().is_some() {
                (buffer.slice(range), true)
            } else {
                let mut end = range.end.min(range.start + MAX_DRAW_CHARS * 4 + 64);
                while end > range.start && !buffer.is_char_boundary(end) {
                    end -= 1;
                }
                (buffer.slice(range.start..end), false)
            }
        };
        if wrapped {
            let rows = self.line_rows(line, &text);
            return (text, rows);
        }
        #[allow(clippy::single_range_in_vec_init)] // 화면 줄 하나 = 읽은 앞부분 전체
        let whole = vec![0..text.len()];
        (text, whole)
    }

    /// 앞 글자의 시작 (문서 처음이면 None).
    fn prev_boundary(&self, offset: usize) -> Option<usize> {
        let editor = self.ivars().editor.borrow();
        let buffer = editor.buffer();
        let mut at = offset.min(buffer.len()).checked_sub(1)?;
        while !buffer.is_char_boundary(at) {
            at -= 1;
        }
        Some(at)
    }

    /// 커서 줄 안에서의 선택 범위 (UTF-16 시작, 길이). 입력기 보고용.
    fn line_local_selection(&self) -> (usize, usize) {
        let editor = self.ivars().editor.borrow();
        let buffer = editor.buffer();
        let range = buffer.line_range(buffer.line_of_offset(editor.head()));
        let text = buffer.slice(range.clone());
        let sel = editor.selection();
        let utf16 = |offset: usize| {
            let byte = offset.clamp(range.start, range.end) - range.start;
            text[..byte].encode_utf16().count()
        };
        let start = utf16(sel.start);
        (start, utf16(sel.end) - start)
    }

    /// 입력기가 쓰는 "커서 줄 안 UTF-16 범위"를 문서 바이트 범위로 바꾼다.
    /// 범위가 없거나(NSNotFound) 줄을 벗어나면 None, 끝만 넘치면 줄 끝까지.
    fn doc_range_of(&self, range: NSRange) -> Option<std::ops::Range<usize>> {
        if range.location == NSNotFound as NSUInteger {
            return None;
        }
        let editor = self.ivars().editor.borrow();
        let buffer = editor.buffer();
        let line = buffer.line_range(buffer.line_of_offset(editor.head()));
        let text = buffer.slice(line.clone());
        let byte_at = |utf16: usize| {
            let mut seen = 0;
            for (i, ch) in text.char_indices() {
                if seen >= utf16 {
                    return Some(i);
                }
                seen += ch.len_utf16();
            }
            (seen >= utf16).then_some(text.len())
        };
        let start = byte_at(range.location)?;
        let end = byte_at(range.location.saturating_add(range.length)).unwrap_or(text.len());
        Some(line.start + start..line.start + end)
    }

    /// 입력기에 커서 줄의 글자를 알려 준다. 한글 입력기는 이걸로 앞 글자를 확인하며,
    /// 못 받으면 자모를 합치지 않고 하나씩 넣는다.
    fn substring_for(
        &self,
        range: NSRange,
        actual: NSRangePointer,
    ) -> Option<Retained<NSAttributedString>> {
        let doc_range = self.doc_range_of(range)?;
        let text = self.ivars().editor.borrow().buffer().slice(doc_range);
        if text.is_empty() {
            return None;
        }
        if !actual.is_null() {
            let len = text.encode_utf16().count();
            // SAFETY: null이 아니면 AppKit이 준 유효한 출력 포인터.
            unsafe { *actual = NSRange::new(range.location, len) };
        }
        Some(NSAttributedString::from_nsstring(&NSString::from_str(
            &text,
        )))
    }

    /// 마우스 위치의 문서 오프셋.
    fn offset_at_event(&self, event: &NSEvent) -> usize {
        self.offset_at_point(self.convertPoint_fromView(event.locationInWindow(), None))
    }

    /// 뷰 좌표 자리의 문서 오프셋.
    fn offset_at_point(&self, point: NSPoint) -> usize {
        let iv = self.ivars();
        let row = ((point.y - PAD_Y) / iv.m().line_height).floor().max(0.0) as usize;
        let (line, sub) = self.row_line(row.min(self.row_total().saturating_sub(1)));
        let (text, rows) = self.line_for_layout(line);
        let r = rows[sub.min(rows.len() - 1)].clone();
        let (display, ct_line) = self.layout_row(&text[r.clone()], None);
        // SAFETY: 유효한 줄.
        let index = unsafe {
            ct_line.string_index_for_position(CGPoint::new((point.x - PAD_X).max(0.0), 0.0))
        };
        let mut byte = display.byte_at_utf16(index.max(0) as usize);
        // 끊긴 화면 줄 끝을 누르면 그 줄 마지막 글자 앞에 (끝은 다음 화면 줄 처음이다).
        if sub + 1 < rows.len() && byte >= r.len() {
            byte = barim::text::layout::clusters(&text[r.clone()])
                .last()
                .map_or(0, |c| c.0);
        }
        iv.editor.borrow().buffer().line_start(line) + r.start + byte
    }

    /// 마우스 위치의 (줄, 가로 위치). 박스 선택용이라 줄 끝을 넘어간 빈 곳도 센다.
    /// 가로 위치는 글자 폭 계산과 같은 단위라 화면에서 본 자리와 맞는다.
    fn position_at_event(&self, event: &NSEvent) -> (usize, usize) {
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        let iv = self.ivars();
        let count = iv.editor.borrow().buffer().line_count();
        let line =
            (((point.y - PAD_Y) / iv.m().line_height).floor().max(0.0) as usize).min(count - 1);
        let x = (point.x - PAD_X).max(0.0);
        (line, (x / iv.m().char_width * CELL as f64).round() as usize)
    }

    // ── 그리기 ────────────────────────────────────────────

    fn draw(&self, dirty: NSRect) {
        let iv = self.ivars();
        NSColor::textBackgroundColor().setFill();
        NSRectFill(dirty);

        let Some(ns_ctx) = NSGraphicsContext::currentContext() else {
            return;
        };
        let cg = ns_ctx.CGContext();
        // 뷰가 뒤집혀 있으므로 글자도 뒤집어서 똑바로 보이게 한다.
        CGContext::set_text_matrix(
            Some(&cg),
            CGAffineTransform {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: -1.0,
                tx: 0.0,
                ty: 0.0,
            },
        );

        let m = iv.m();
        let lh = m.line_height;
        let line_count = iv.editor.borrow().buffer().line_count();
        let (head_line, head_byte) = self.head_position();
        // vi 노멀·비주얼 모드면 커서는 글자 위의 네모 (줄, 줄 안 위치).
        let block: Option<(usize, usize)> = iv.vi.borrow().as_ref().and_then(|vi| {
            if matches!(vi.mode(), ViMode::Insert) {
                return None;
            }
            let editor = iv.editor.borrow();
            let buffer = editor.buffer();
            let at = vi.cursor(&editor).min(buffer.len());
            let line = buffer.line_of_offset(at);
            Some((line, at - buffer.line_start(line)))
        });
        let total = self.row_total();
        let first_row = ((dirty.origin.y - PAD_Y) / lh).floor().max(0.0) as usize;
        let end_row = ((dirty.origin.y + dirty.size.height - PAD_Y) / lh)
            .ceil()
            .max(0.0) as usize;
        let end_row = end_row.min(total);
        if first_row >= end_row {
            return;
        }
        let first = self.row_line(first_row).0;
        let end = self.row_line(end_row - 1).0 + 1;
        // 보이는 줄에 걸친 선택만 (선택은 위치 순이라 이분 탐색으로 찾는다).
        let (visible, primary_head) = {
            let editor = iv.editor.borrow();
            let buffer = editor.buffer();
            let from = buffer.line_start(first);
            let to = buffer.line_range(end - 1).end;
            let all = editor.selections();
            let skip = all.partition_point(|s| s.range().end < from);
            let visible: Vec<Selection> = all[skip..]
                .iter()
                .take_while(|s| s.range().start <= to)
                .copied()
                .collect();
            (visible, editor.head())
        };
        let is_key = self.window().is_some_and(|w| w.isKeyWindow());
        // 보이는 줄의 강조 구간. 없으면 줄마다 빈 목록.
        let spans: Vec<Vec<Span>> = match iv.highlighter.borrow_mut().as_mut() {
            Some(h) => h.spans(iv.editor.borrow().buffer(), first..end),
            None => Vec::new(),
        };
        let palette = (!spans.is_empty()).then(Palette::current);
        let selection_color = if is_key {
            NSColor::selectedTextBackgroundColor()
        } else {
            NSColor::unemphasizedSelectedTextBackgroundColor()
        };

        let mut widest: f64 = 0.0;
        for line in first..end {
            let (text, line_start) = {
                let editor = iv.editor.borrow();
                let buffer = editor.buffer();
                (buffer.line(line), buffer.line_start(line))
            };
            let rows = self.line_rows(line, &text);
            let base_row = self.first_row_of(line);
            let head_sub = (line == head_line).then(|| row_of_byte(&rows, head_byte));
            for (sub, r) in rows.iter().enumerate() {
                let row = base_row + sub;
                if row < first_row || row >= end_row {
                    continue;
                }
                let last_row = sub + 1 == rows.len();
                let top = PAD_Y + row as f64 * lh;
                let range = line_start + r.start..line_start + r.end;
                // 이 화면 줄에 있는 위치인지 (끊는 자리는 다음 화면 줄 처음).
                let here = |offset: usize| {
                    (range.start..range.end).contains(&offset) || (last_row && offset == range.end)
                };
                let head_here = (head_sub == Some(sub)).then(|| head_byte - r.start);
                let (display, ct_line) = self.layout_row(&text[r.clone()], head_here);

                // 선택 배경
                selection_color.setFill();
                for selection in visible.iter().map(Selection::range) {
                    if selection.is_empty()
                        || selection.start > range.end
                        || selection.end <= range.start
                    {
                        continue;
                    }
                    let a = selection.start.max(range.start) - range.start;
                    let b = selection.end.min(range.end) - range.start;
                    let x0 = x_at(&ct_line, display.utf16_at(a));
                    let mut x1 = x_at(&ct_line, display.utf16_at(b));
                    if selection.end > range.end && last_row {
                        x1 += m.char_width; // 줄바꿈까지 선택됨
                    }
                    NSRectFill(NSRect::new(
                        NSPoint::new(PAD_X + x0, top),
                        NSSize::new(x1 - x0, lh),
                    ));
                }

                // 탭이 많은 줄은 바이트 수로 어림한 폭보다 넓다: 그린 줄 끝까지 스크롤되게.
                widest = widest.max(x_at(&ct_line, display.text.encode_utf16().count()));

                // 글자. 칠할 구간이 없으면 속성의 "컨텍스트 색 사용"으로 여기서 정한 색을 따른다.
                if !display.text.is_empty() {
                    let colored = match (&palette, spans.get(line - first)) {
                        (Some(p), Some(line_spans)) if !line_spans.is_empty() => {
                            let row_spans = spans_in_row(line_spans, r);
                            Some(make_colored_line(&display, &row_spans, &m.font, &m.tabs, p))
                        }
                        _ => None,
                    };
                    NSColor::textColor().set();
                    CGContext::set_text_position(Some(&cg), PAD_X, top + m.ascent);
                    // SAFETY: 현재 그리기 중인 유효한 컨텍스트.
                    unsafe { colored.as_ref().unwrap_or(&ct_line).draw(&cg) };
                }
                if iv.show_whitespace.get() {
                    let has_break = last_row && line + 1 < line_count;
                    self.draw_whitespace(&cg, &display, &ct_line, top, has_break, dirty);
                }

                // 다른 커서들. 주 커서는 조합 중 글자와 함께 따로 그린다.
                NSColor::textColor().setFill();
                for sel in &visible {
                    if sel.head != primary_head && here(sel.head) {
                        let x = PAD_X + x_at(&ct_line, display.utf16_at(sel.head - range.start));
                        NSRectFill(NSRect::new(
                            NSPoint::new(x, top),
                            NSSize::new(CARET_WIDTH, lh),
                        ));
                    }
                }
                match block {
                    // vi 노멀·비주얼 모드: 주 커서는 네모로.
                    Some((block_line, byte)) if block_line == line && here(line_start + byte) => {
                        self.draw_block_cursor(&display, &ct_line, byte - r.start, top);
                    }
                    Some(_) => {}
                    None => {
                        if let Some(byte) = head_here {
                            self.draw_caret_decorations(&display, &ct_line, byte, top);
                        }
                    }
                }
            }
        }
        let width = (widest + 2.0 * PAD_X + m.char_width).ceil();
        if !iv.soft_wrap.get() && width > iv.content_width.get() {
            iv.content_width.set(width);
            // 그리는 중에는 크기를 바꾸지 않는다: 다음 차례에.
            // SAFETY: 이 뷰에 정의된 인자 없는 셀렉터.
            unsafe {
                self.performSelectorOnMainThread_withObject_waitUntilDone(
                    sel!(updateFrameSize:),
                    None,
                    false,
                )
            };
        }
    }

    /// 공백 보기: 공백 `·`, 탭 `→`, 전각 공백 `□`, 줄 끝 `↵`을 흐리게.
    fn draw_whitespace(
        &self,
        cg: &CGContext,
        display: &DisplayLine,
        ct_line: &CTLine,
        top: f64,
        has_break: bool,
        dirty: NSRect,
    ) {
        let m = self.ivars().m();
        let baseline = top + m.ascent;
        let (left, right) = (
            dirty.origin.x - PAD_X,
            dirty.origin.x + dirty.size.width - PAD_X,
        );
        NSColor::tertiaryLabelColor().set();
        let draw = |mark: usize, x: f64| {
            CGContext::set_text_position(Some(cg), PAD_X + x, baseline);
            // SAFETY: 현재 그리기 중인 유효한 컨텍스트.
            unsafe { m.marks[mark].0.draw(cg) };
        };
        let mut utf16 = 0;
        for ch in display.text.chars() {
            let mark = match ch {
                ' ' => Some(0),
                '\t' => Some(1),
                '\u{3000}' => Some(2),
                _ => None,
            };
            if let Some(mark) = mark {
                let x0 = x_at(ct_line, utf16);
                if x0 > right {
                    return;
                }
                let x1 = x_at(ct_line, utf16 + ch.len_utf16());
                if x1 >= left {
                    let w = m.marks[mark].1;
                    let x = if mark == 1 {
                        x0 + 1.0
                    } else {
                        (x0 + x1 - w) / 2.0
                    };
                    draw(mark, x);
                }
            }
            utf16 += ch.len_utf16();
        }
        if has_break {
            let end = x_at(ct_line, utf16);
            if end <= right {
                draw(3, end + 1.0);
            }
        }
    }

    /// vi 노멀 모드 커서: 글자를 덮는 반투명 네모 (줄 끝이면 한 칸).
    fn draw_block_cursor(&self, display: &DisplayLine, ct_line: &CTLine, byte: usize, top: f64) {
        let iv = self.ivars();
        let a = display.utf16_at(byte);
        let x0 = x_at(ct_line, a);
        let next = display.text.encode_utf16().count().min(a + 1);
        // 글자 묶음 끝까지 (한글·이모지는 넓다).
        let text_after: String = String::from_utf16_lossy(
            &display
                .text
                .encode_utf16()
                .skip(a)
                .take(16)
                .collect::<Vec<u16>>(),
        );
        let cluster_units = barim::text::layout::clusters(&text_after)
            .next()
            .map_or(0, |(_, e, ..)| text_after[..e].encode_utf16().count());
        let b = if cluster_units > 0 {
            a + cluster_units
        } else {
            next
        };
        let mut w = x_at(ct_line, b) - x0;
        if w <= 0.5 {
            w = iv.m().char_width;
        }
        let focused = self.window().is_some_and(|w| w.isKeyWindow());
        let color = NSColor::textColor().colorWithAlphaComponent(if focused { 0.4 } else { 0.2 });
        color.setFill();
        // NSRectFill은 섞지 않고 덮어써서 글자가 가려진다. 겹쳐 그린다.
        NSRectFillUsingOperation(
            NSRect::new(
                NSPoint::new(PAD_X + x0, top),
                NSSize::new(w, iv.m().line_height),
            ),
            NSCompositingOperation::SourceOver,
        );
    }

    /// 조합 중인 글자 밑줄과 커서.
    fn draw_caret_decorations(
        &self,
        display: &DisplayLine,
        ct_line: &CTLine,
        byte: usize,
        top: f64,
    ) {
        let iv = self.ivars();
        let lh = iv.m().line_height;
        let start = display.utf16_at(byte);
        let marked = iv.marked.borrow();
        NSColor::textColor().setFill();
        if let Some(m) = &*marked {
            let x0 = x_at(ct_line, start);
            let x1 = x_at(ct_line, start + m.text.encode_utf16().count());
            NSRectFill(NSRect::new(
                NSPoint::new(PAD_X + x0, top + lh - 2.0),
                NSSize::new(x1 - x0, 1.0),
            ));
        }
        let caret = start + marked.as_ref().map_or(0, |m| m.caret);
        let x = PAD_X + x_at(ct_line, caret);
        NSRectFill(NSRect::new(
            NSPoint::new(x, top),
            NSSize::new(CARET_WIDTH, lh),
        ));
    }
}

/// 위치가 들어 있는 화면 줄 번호 (끊는 자리는 다음 화면 줄 처음).
fn row_of_byte(rows: &[std::ops::Range<usize>], byte: usize) -> usize {
    rows.partition_point(|r| r.start <= byte).saturating_sub(1)
}

/// 줄의 강조 구간 중 화면 줄 `row`에 걸친 것을 화면 줄 기준으로.
fn spans_in_row(spans: &[Span], row: &std::ops::Range<usize>) -> Vec<Span> {
    spans
        .iter()
        .filter(|s| s.range.start < row.end && s.range.end > row.start)
        .map(|s| Span {
            range: s.range.start.max(row.start) - row.start..s.range.end.min(row.end) - row.start,
            kind: s.kind,
        })
        .collect()
}

/// 두 사각형의 겹치는 부분 (안 겹치면 크기 0).
fn intersect(a: NSRect, b: NSRect) -> NSRect {
    let x0 = a.origin.x.max(b.origin.x);
    let y0 = a.origin.y.max(b.origin.y);
    let x1 = (a.origin.x + a.size.width).min(b.origin.x + b.size.width);
    let y1 = (a.origin.y + a.size.height).min(b.origin.y + b.size.height);
    NSRect::new(
        NSPoint::new(x0, y0),
        NSSize::new((x1 - x0).max(0.0), (y1 - y0).max(0.0)),
    )
}

/// 시스템 클립보드에 글자를 넣는다. 설정에서 켜지 않았으면 이 Mac에만 두어
/// 유니버설 클립보드로 다른 기기에 넘어가지 않게 한다.
fn set_clipboard(text: &str) {
    let pasteboard = NSPasteboard::generalPasteboard();
    if super::prefs::share_clipboard() {
        pasteboard.clearContents();
    } else {
        pasteboard.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
    }
    // SAFETY: AppKit이 정의한 상수를 읽기만 한다.
    pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
}

/// 진단용 입력기 로그를 켰는지 (환경 변수 `BARIM_IME_LOG`).
fn ime_log_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("BARIM_IME_LOG").is_some())
}

fn ime_log(args: std::fmt::Arguments) {
    if ime_log_enabled() {
        eprintln!("[ime] {args}");
    }
}

fn fmt_range(range: NSRange) -> String {
    if range.location == NSNotFound as NSUInteger {
        "NotFound".to_string()
    } else {
        format!("{},{}", range.location, range.length)
    }
}

/// 입력기가 넘기는 NSString 또는 NSAttributedString에서 글자를 꺼낸다.
fn string_of(object: &AnyObject) -> String {
    if let Some(s) = object.downcast_ref::<NSString>() {
        s.to_string()
    } else if let Some(s) = object.downcast_ref::<NSAttributedString>() {
        s.string().to_string()
    } else {
        String::new()
    }
}

/// CoreText 줄에서 UTF-16 위치의 x 좌표.
fn x_at(line: &CTLine, utf16: usize) -> f64 {
    // SAFETY: 유효한 줄. 보조 오프셋은 필요 없다.
    unsafe { line.offset_for_string_index(utf16 as isize, std::ptr::null_mut()) }
}

/// 강조 색. 다크 모드에 맞춰 바뀌는 시스템 색을 그릴 때마다 CGColor로 바꾼다
/// (그리기 중에는 뷰의 외관으로 풀린다).
struct Palette {
    text: Retained<CGColor>,
    keyword: Retained<CGColor>,
    string: Retained<CGColor>,
    comment: Retained<CGColor>,
    number: Retained<CGColor>,
}

impl Palette {
    fn current() -> Self {
        Self {
            text: NSColor::textColor().CGColor(),
            keyword: NSColor::systemPurpleColor().CGColor(),
            string: NSColor::systemRedColor().CGColor(),
            comment: NSColor::systemGrayColor().CGColor(),
            number: NSColor::systemBlueColor().CGColor(),
        }
    }

    fn of(&self, kind: Kind) -> &CGColor {
        match kind {
            Kind::Keyword => &self.keyword,
            Kind::String => &self.string,
            Kind::Comment => &self.comment,
            Kind::Number => &self.number,
        }
    }
}

/// 구간마다 색을 입힌 CoreText 줄. `spans`는 원래 줄의 바이트 구간.
fn make_colored_line(
    display: &DisplayLine,
    spans: &[Span],
    font: &CTFont,
    tabs: &CTParagraphStyle,
    palette: &Palette,
) -> CFRetained<CTLine> {
    // SAFETY: CoreText가 정의한 상수 키를 읽기만 한다.
    let (font_key, color_key, tabs_key) = unsafe {
        (
            kCTFontAttributeName,
            kCTForegroundColorAttributeName,
            kCTParagraphStyleAttributeName,
        )
    };
    let base = CFDictionary::<CFString, CFType>::from_slices(
        &[font_key, color_key, tabs_key],
        &[font.as_ref(), palette.text.as_ref(), tabs.as_ref()],
    );
    let s = CFString::from_str(&display.text);
    let total = display.text.encode_utf16().count();
    // SAFETY: 유효한 문자열과 속성 사전. 구간은 문자열 길이 안으로 자른다.
    unsafe {
        let plain = CFAttributedString::new(None, Some(&s), Some(base.as_opaque()))
            .expect("CFAttributedString 생성 실패");
        let colored = CFMutableAttributedString::new_copy(None, 0, Some(&plain))
            .expect("CFMutableAttributedString 생성 실패");
        for span in spans {
            let a = display.utf16_at(span.range.start).min(total);
            let b = display.utf16_at(span.range.end).min(total);
            if a < b {
                let range = CFRange {
                    location: a as isize,
                    length: (b - a) as isize,
                };
                let color: &CFType = palette.of(span.kind).as_ref();
                CFMutableAttributedString::set_attribute(
                    Some(&colored),
                    range,
                    Some(color_key),
                    Some(color),
                );
            }
        }
        CTLine::with_attributed_string(&colored)
    }
}

/// 문자열 하나로 CoreText 줄을 만든다.
pub(super) fn make_line(
    text: &str,
    attributes: &CFDictionary<CFString, CFType>,
) -> CFRetained<CTLine> {
    let s = CFString::from_str(text);
    // SAFETY: 유효한 문자열과 CoreText 속성 사전.
    unsafe {
        let attributed = CFAttributedString::new(None, Some(&s), Some(attributes.as_opaque()))
            .expect("CFAttributedString 생성 실패");
        CTLine::with_attributed_string(&attributed)
    }
}

pub(super) fn measure_width(text: &str, attributes: &CFDictionary<CFString, CFType>) -> f64 {
    let line = make_line(text, attributes);
    // SAFETY: 유효한 줄. 상승/하강 값은 필요 없으므로 null을 넘긴다.
    unsafe {
        line.typographic_bounds(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    }
}

// ── vi 모드 ────────────────────────────────────────────

/// vi가 쓰는 플랫폼 기능: 클립보드, 보이는 줄.
struct ViewHost {
    /// 보이는 문서 줄. 편집기를 빌린 채로 vi가 물으므로 미리 센다.
    visible: std::ops::Range<usize>,
}

impl vi::Host for ViewHost {
    fn clipboard(&mut self) -> Option<String> {
        // SAFETY: AppKit이 정의한 상수를 읽기만 한다.
        let kind = unsafe { NSPasteboardTypeString };
        NSPasteboard::generalPasteboard()
            .stringForType(kind)
            .map(|s| s.to_string())
    }

    fn set_clipboard(&mut self, text: &str) {
        set_clipboard(text);
    }

    fn visible_lines(&self) -> std::ops::Range<usize> {
        self.visible.clone()
    }
}

impl EditorView {
    /// 화면에 다 보이는 문서 줄 (편집기를 빌리므로 편집 중에는 부르지 않는다).
    fn visible_lines(&self) -> std::ops::Range<usize> {
        let iv = self.ivars();
        let rect = self.visibleRect();
        let lh = iv.m().line_height;
        let first = ((rect.origin.y - PAD_Y) / lh).ceil().max(0.0) as usize;
        let last = ((rect.origin.y + rect.size.height - PAD_Y) / lh)
            .floor()
            .max(0.0) as usize;
        let last = last.max(first + 1);
        // 자동 줄바꿈이면 화면 줄을 문서 줄로 (반쯤 걸린 첫 줄은 다음 줄부터).
        let (first_line, sub) = self.row_line(first);
        let first_line = if sub > 0 { first_line + 1 } else { first_line };
        let (last_line, _) = self.row_line(last.saturating_sub(1));
        let first_line = first_line.min(last_line);
        first_line..last_line + 1
    }
}

/// 입력기가 준 UTF-16 범위 (없음 표시면 None).
fn utf16_range(range: NSRange) -> Option<std::ops::Range<usize>> {
    (range.location != NSNotFound as NSUInteger)
        .then(|| range.location..range.location + range.length)
}

impl EditorView {
    /// 창 아래 상태 표시줄을 붙인다.
    pub fn set_status_bar(&self, bar: StatusBar) {
        self.ivars().status.replace(Some(bar));
        self.update_status();
    }

    /// vi 모드를 켜거나 끈다.
    pub fn set_vi(&self, on: bool) {
        let iv = self.ivars();
        if on == iv.vi.borrow().is_some() {
            return;
        }
        self.commit_marked_text();
        if on {
            let mut vi = Vi::new();
            vi.sync(&mut iv.editor.borrow_mut());
            iv.vi.replace(Some(vi));
        } else {
            // 입력 중이었으면 묶음을 닫는다.
            iv.vi.replace(None);
            iv.editor.borrow_mut().end_group();
        }
        self.refresh(false);
    }

    fn with_vi<R>(&self, f: impl FnOnce(&mut Vi) -> R) -> Option<R> {
        self.ivars().vi.borrow_mut().as_mut().map(f)
    }

    fn vi_mode(&self) -> Option<ViMode> {
        self.ivars().vi.borrow().as_ref().map(Vi::mode)
    }

    fn vi_command_line(&self) -> bool {
        self.vi_mode() == Some(ViMode::CommandLine)
    }

    /// 명령줄 모드면 명령줄 글자의 UTF-16 길이.
    fn vi_command_len(&self) -> Option<usize> {
        self.ivars().vi.borrow().as_ref().and_then(|vi| {
            (vi.mode() == ViMode::CommandLine).then(|| vi.command_line().encode_utf16().count())
        })
    }

    /// 명령줄에서 조합 중인 글자의 UTF-16 길이.
    fn vi_marked_len(&self) -> usize {
        self.with_vi(|vi| vi.marked().encode_utf16().count())
            .unwrap_or(0)
    }

    /// vi 모드에서 키를 처리했으면 true (아니면 입력기로 넘긴다).
    fn vi_key_down(&self, event: &NSEvent) -> bool {
        let Some(mode) = self.vi_mode() else {
            return false;
        };
        let ctrl = event
            .modifierFlags()
            .contains(NSEventModifierFlags::Control);
        match mode {
            ViMode::Normal | ViMode::Visual(_) => {
                if let Some(key) = vi_mode::key_of(event) {
                    self.vi_key(key);
                    return true;
                }
                // ⌘ 조합은 원래대로 (⌘← 등). 그 밖에 모르는 키는 글자가
                // 문서에 들어가지 않게 삼킨다.
                !event
                    .modifierFlags()
                    .contains(NSEventModifierFlags::Command)
            }
            ViMode::Insert => {
                if vi_mode::is_escape(event) {
                    self.commit_marked_text();
                    // 한글 입력기는 밑줄 없이 조합하기도 하므로 (ㅎ→하→한)
                    // 조합 상태를 늘 비운다. 안 그러면 다음 입력 때 앞 글자를 고쳐 쓴다.
                    if let Some(ctx) = self.inputContext() {
                        ctx.discardMarkedText();
                    }
                    self.vi_key(Key::Esc);
                    return true;
                }
                // 입력 모드의 Ctrl-w (단어 지우기), Ctrl-u (줄 앞까지 지우기)
                if ctrl
                    && self.ivars().marked.borrow().is_none()
                    && let Some(Key::Ctrl(c @ ('w' | 'u'))) = vi_mode::key_of(event)
                {
                    self.vi_key(Key::Ctrl(c));
                    return true;
                }
                false
            }
            ViMode::CommandLine => {
                let composing = self.vi_marked_len() > 0;
                if vi_mode::is_escape(event) {
                    if let Some(ctx) = self.inputContext() {
                        ctx.discardMarkedText();
                    }
                    self.with_vi(|vi| vi.set_marked(""));
                    self.vi_key(Key::Esc);
                    return true;
                }
                if composing {
                    return false;
                }
                let key = match (event.keyCode(), vi_mode::key_of(event)) {
                    (36 | 76, _) => Some(Key::Enter),
                    (51, _) => Some(Key::Backspace),
                    (_, Some(k @ Key::Ctrl('w' | 'u' | 'h'))) => Some(k),
                    _ => None,
                };
                match key {
                    Some(key) => {
                        self.vi_key(key);
                        true
                    }
                    None => false,
                }
            }
        }
    }

    /// vi에 키 하나를 보내고 결과를 화면과 문서에 반영한다.
    fn vi_key(&self, key: Key) {
        let Some(mut vi) = self.ivars().vi.take() else {
            return;
        };
        let mut effect = Effect::None;
        let visible = self.visible_lines();
        self.apply_edit(true, false, |editor| {
            let mut host = ViewHost { visible };
            effect = vi_mode::with_shared(|sh| {
                let before = sh.options.clone();
                let effect = vi.key(sh, editor, &mut host, key);
                if sh.options != before {
                    vi_mode::save_options(&sh.options);
                }
                effect
            });
        });
        self.ivars().vi.replace(Some(vi));
        self.vi_effect(effect);
        self.refresh(true);
    }

    fn vi_effect(&self, effect: Effect) {
        let doc = || document::for_editor(self);
        match effect {
            Effect::None => {}
            Effect::Beep => objc2_app_kit::NSBeep(),
            Effect::Save => {
                if let Some(doc) = doc()
                    && doc.save(false)
                {
                    self.with_vi(|vi| vi.notify(barim::tr!("저장했습니다", "Saved"), false));
                }
            }
            Effect::SaveClose => {
                if let Some(doc) = doc()
                    && doc.save(false)
                {
                    doc.window().close();
                }
            }
            Effect::Close { force: true } => {
                if let Some(doc) = doc() {
                    doc.window().close();
                }
            }
            Effect::Close { force: false } => {
                if let Some(window) = self.window() {
                    window.performClose(None);
                }
            }
            Effect::Scroll(to) => {
                let caret = self.caret_rect();
                let visible = self.visibleRect();
                let y = match to {
                    ScrollTo::Top => caret.origin.y - PAD_Y,
                    ScrollTo::Center => {
                        caret.origin.y - (visible.size.height - caret.size.height) / 2.0
                    }
                    ScrollTo::Bottom => {
                        caret.origin.y + caret.size.height - visible.size.height + PAD_Y
                    }
                };
                self.scroll_to_y(y);
            }
            Effect::ScrollLines(n) => {
                let y = self.visibleRect().origin.y + n as f64 * self.ivars().m().line_height;
                self.scroll_to_y(y);
            }
        }
    }

    fn scroll_to_y(&self, y: f64) {
        let visible = self.visibleRect();
        let max = (self.frame().size.height - visible.size.height).max(0.0);
        let y = y.clamp(0.0, max);
        if let Some(clip) = self.enclosingScrollView().map(|s| s.contentView()) {
            clip.scrollToPoint(NSPoint::new(clip.bounds().origin.x, y));
            if let Some(scroll) = self.enclosingScrollView() {
                scroll.reflectScrolledClipView(&clip);
            }
        }
    }

    /// 상태 표시줄 글을 지금 상태에 맞춘다.
    fn update_status(&self) {
        let iv = self.ivars();
        let status = iv.status.borrow();
        let Some(bar) = status.as_ref() else {
            return;
        };
        let (left, error) = match iv.vi.borrow().as_ref().map(Vi::status) {
            Some(st) => match (st.command, st.message) {
                (Some(cmd), _) => (format!("{cmd}▏"), false),
                (None, Some((msg, err))) => (msg, err),
                (None, None) => (
                    format!("{}    {}", st.mode, st.keys).trim().to_string(),
                    false,
                ),
            },
            None => (String::new(), false),
        };
        bar.set_left(&left, error);
        let editor = iv.editor.borrow();
        let buffer = editor.buffer();
        let head = editor.head();
        let line = buffer.line_of_offset(head);
        let start = buffer.line_start(line);
        // 아주 긴 줄에서는 칸을 세지 않는다 (키마다 수 MB를 훑지 않도록).
        let right = if head - start <= 64 << 10 {
            let col = barim::text::layout::clusters(&buffer.slice(start..head)).count();
            barim::trf!("줄 {}, 칸 {}", "Ln {}, Col {}", line + 1, col + 1)
        } else {
            barim::trf!("줄 {}", "Ln {}", line + 1)
        };
        let indent = match editor.indent_unit() {
            u if u.starts_with('\t') => barim::tr!("탭", "Tabs").to_string(),
            u => barim::trf!("공백 {}", "Spaces: {}", u.len()),
        };
        let right = format!("{indent}   {right}");
        let sels = editor.selections().len();
        let right = if sels > 1 {
            barim::trf!("커서 {sels}개   {right}", "{sels} cursors   {right}")
        } else {
            right
        };
        bar.set_right(&right);
    }
}
