//! 텍스트 영역: 직접 만든 NSView에 보이는 줄만 CoreText로 그린다.
//!
//! NSScrollView 안에 문서 전체 크기의 뷰로 들어가고, AppKit은 스크롤할 때
//! 새로 드러난 띠(dirty rect)만 다시 그리라고 한다. 그래서 문서가 아무리
//! 커도 한 번에 그리는 줄은 화면에 보이는 수십 줄뿐이다.

use std::cell::RefCell;

use barim::text::Buffer;
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSColor, NSGraphicsContext, NSRectFill, NSView};
use objc2_core_foundation::{
    CFAttributedString, CFBoolean, CFDictionary, CFRetained, CFString, CFType, CGAffineTransform,
};
use objc2_core_graphics::CGContext;
use objc2_core_text::{
    CTFont, CTFontUIFontType, CTLine, kCTFontAttributeName,
    kCTForegroundColorFromContextAttributeName,
};
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRect, NSSize};

/// 기본 글자 크기 (포인트).
const FONT_SIZE: f64 = 13.0;
/// 텍스트 둘레 여백.
const PAD_X: f64 = 6.0;
const PAD_Y: f64 = 4.0;
/// 탭 한 칸의 너비 (글자 수).
const TAB_WIDTH: usize = 4;
/// 한 줄에서 그리는 최대 글자 수. 압축된 JS 같은 수 MB짜리 한 줄에서도
/// 멈추지 않도록 자른다. (가로 스크롤 최적화는 이후 단계)
const MAX_DRAW_CHARS: usize = 4096;

pub struct Ivars {
    buffer: RefCell<Buffer>,
    /// CoreText 속성: 고정폭 글꼴(사전이 소유) + 색은 현재 그래픽 컨텍스트에서.
    attributes: CFRetained<CFDictionary<CFString, CFType>>,
    line_height: f64,
    ascent: f64,
    char_width: f64,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BarimEditorView"]
    #[ivars = Ivars]
    pub struct EditorView;

    unsafe impl NSObjectProtocol for EditorView {}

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

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            self.draw(dirty);
        }
    }
);

impl EditorView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: 사용자 고정폭 글꼴(보통 Menlo/SF Mono)을 만든다. 실패할 수 없는 기본 유형.
        let font = unsafe {
            CTFont::new_ui_font_for_language(CTFontUIFontType::UserFixedPitch, FONT_SIZE, None)
        }
        .expect("고정폭 시스템 글꼴을 찾을 수 없음");

        // SAFETY: CoreText가 정의한 상수 키를 읽기만 한다.
        let (font_key, color_key) = unsafe {
            (
                kCTFontAttributeName,
                kCTForegroundColorFromContextAttributeName,
            )
        };
        let attributes = CFDictionary::<CFString, CFType>::from_slices(
            &[font_key, color_key],
            &[font.as_ref(), CFBoolean::new(true).as_ref()],
        );

        // SAFETY: 유효한 글꼴의 측정값을 읽는다.
        let (ascent, descent, leading) = unsafe { (font.ascent(), font.descent(), font.leading()) };
        let line_height = (ascent + descent + leading).ceil();
        let char_width = measure_width("0000000000", &attributes) / 10.0;

        let ivars = Ivars {
            buffer: RefCell::new(Buffer::new()),
            attributes,
            line_height,
            ascent,
            char_width,
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(100.0, 100.0));
        // SAFETY: NSView의 지정 초기화 메서드.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    /// 보여 줄 문서를 바꾸고 뷰 크기를 문서에 맞춘다.
    pub fn set_buffer(&self, buffer: Buffer) {
        let longest = longest_line_columns(&buffer).min(MAX_DRAW_CHARS);
        let iv = self.ivars();
        let size = NSSize::new(
            (longest as f64 * iv.char_width + 2.0 * PAD_X).ceil(),
            buffer.line_count() as f64 * iv.line_height + 2.0 * PAD_Y,
        );
        *iv.buffer.borrow_mut() = buffer;
        self.setFrameSize(size);
        self.scrollPoint(NSPoint::new(0.0, 0.0));
        self.setNeedsDisplay(true);
    }

    fn draw(&self, dirty: NSRect) {
        let iv = self.ivars();
        NSColor::textBackgroundColor().setFill();
        NSRectFill(dirty);

        let Some(ns_ctx) = NSGraphicsContext::currentContext() else {
            return;
        };
        let cg = ns_ctx.CGContext();
        // 글자 색은 속성의 "컨텍스트 색 사용"으로 여기서 정한 색을 따른다 (다크 모드 대응).
        NSColor::textColor().set();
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

        let buffer = iv.buffer.borrow();
        let lh = iv.line_height;
        let first = ((dirty.origin.y - PAD_Y) / lh).floor().max(0.0) as usize;
        let end = ((dirty.origin.y + dirty.size.height - PAD_Y) / lh)
            .ceil()
            .max(0.0) as usize;
        let end = end.min(buffer.line_count());

        let mut text = String::new();
        for line in first..end {
            text.clear();
            expand_for_display(&buffer.line(line), &mut text);
            if text.is_empty() {
                continue;
            }
            let ct_line = make_line(&text, &iv.attributes);
            let baseline = PAD_Y + line as f64 * lh + iv.ascent;
            CGContext::set_text_position(Some(&cg), PAD_X, baseline);
            // SAFETY: 현재 그리기 중인 유효한 컨텍스트.
            unsafe { ct_line.draw(&cg) };
        }
    }
}

/// 문자열 하나로 CoreText 줄을 만든다.
fn make_line(text: &str, attributes: &CFDictionary<CFString, CFType>) -> CFRetained<CTLine> {
    let s = CFString::from_str(text);
    // SAFETY: 유효한 문자열과 CoreText 속성 사전.
    unsafe {
        let attributed = CFAttributedString::new(None, Some(&s), Some(attributes.as_opaque()))
            .expect("CFAttributedString 생성 실패");
        CTLine::with_attributed_string(&attributed)
    }
}

fn measure_width(text: &str, attributes: &CFDictionary<CFString, CFType>) -> f64 {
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

/// 화면용으로 줄을 다듬는다: 줄 끝 `\r` 제거, 탭을 공백으로 펼침, 너무 긴 줄 자르기.
fn expand_for_display(line: &str, out: &mut String) {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let mut column = 0;
    for ch in line.chars().take(MAX_DRAW_CHARS) {
        if ch == '\t' {
            let spaces = TAB_WIDTH - column % TAB_WIDTH;
            out.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        } else {
            out.push(ch);
            column += display_columns(ch);
        }
    }
}

/// 고정폭 글꼴에서 글자가 차지하는 칸 수 (한글·한자·전각은 2칸으로 어림).
fn display_columns(ch: char) -> usize {
    if (ch as u32) < 0x1100 { 1 } else { 2 }
}

/// 가로 스크롤 너비를 정하려고 가장 긴 줄의 칸 수를 어림한다.
/// 문서를 한 번 훑는다. 바이트 길이로 세므로 한글은 실제보다 넓게 잡힌다.
fn longest_line_columns(buffer: &Buffer) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for chunk in buffer.chunks() {
        for &b in chunk {
            if b == b'\n' {
                longest = longest.max(current);
                current = 0;
            } else if b == b'\t' {
                current += TAB_WIDTH;
            } else {
                current += 1;
            }
        }
    }
    longest.max(current)
}
