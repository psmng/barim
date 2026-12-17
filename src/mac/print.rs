//! 인쇄 (파일 > 인쇄…, ⌘P).
//!
//! 화면용 편집 뷰는 보이는 줄만 그리므로, 인쇄할 때는 글 전체를 담은 NSTextView를
//! 종이 폭으로 따로 만들어 AppKit에 쪽 나누기를 맡긴다. 머리말(제목·날짜)과
//! 꼬리말(쪽 번호)은 AppKit 기본 것을 쓴다.

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSColor, NSFont, NSMutableParagraphStyle, NSPrintHeaderAndFooter, NSPrintInfo,
    NSPrintOperation, NSPrintingPaginationMode, NSTextView, NSWindow,
};
use objc2_foundation::{NSArray, NSNumber, NSPoint, NSRect, NSSize, NSString};

use super::{fonts, prefs};

/// 인쇄 글자 크기 범위 (포인트). 화면에서 크게 키워 써도 종이에는 읽기 좋은 크기로.
const MIN_POINTS: f64 = 8.0;
const MAX_POINTS: f64 = 11.0;

/// 이보다 큰 글은 인쇄 준비(전체 배치)에 오래 걸릴 수 있어 먼저 묻는다.
pub const LARGE_BYTES: usize = 8 * 1024 * 1024;

/// `text`를 `window`에 붙는 인쇄 창으로 인쇄한다. `title`은 머리말과 인쇄 작업 이름.
pub fn run(mtm: MainThreadMarker, window: &NSWindow, title: &str, text: &str) {
    let info = NSPrintInfo::sharedPrintInfo();
    // 긴 줄은 종이 폭에서 접고(자동 줄바꿈), 위에서부터 채운다.
    info.setHorizontalPagination(NSPrintingPaginationMode::Fit);
    info.setVerticallyCentered(false);
    info.setHorizontallyCentered(false);
    // SAFETY: 사전 값 형식은 NSNumber(BOOL)로, AppKit이 정한 키에 넣는다.
    unsafe {
        info.dictionary().setObject_forKey(
            &NSNumber::new_bool(true),
            ProtocolObject::from_ref(NSPrintHeaderAndFooter),
        );
    }

    let paper = info.paperSize();
    let width = (paper.width - info.leftMargin() - info.rightMargin()).max(72.0);
    let height = (paper.height - info.topMargin() - info.bottomMargin()).max(72.0);
    let view = NSTextView::initWithFrame(
        NSTextView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height)),
    );
    view.setEditable(false);
    view.setRichText(false);
    view.setDrawsBackground(false);
    view.setVerticallyResizable(true);
    view.setHorizontallyResizable(false);
    // 다크 모드에서도 종이에는 검은 글자로.
    view.setTextColor(Some(&NSColor::blackColor()));

    let font = print_font();
    // 탭은 편집기와 같은 칸 수로.
    let style = NSMutableParagraphStyle::new();
    style.setTabStops(Some(&NSArray::new()));
    style.setDefaultTabInterval(prefs::tab_width() as f64 * cell_width(&font));
    view.setDefaultParagraphStyle(Some(&style));
    view.setFont(Some(&font));
    view.setString(&NSString::from_str(text));
    // 글 전체 높이로 늘려 둔다 (쪽 나누기는 이 높이를 본다).
    view.sizeToFit();

    let operation = NSPrintOperation::printOperationWithView_printInfo(&view, &info);
    operation.setJobTitle(Some(&NSString::from_str(title)));
    // SAFETY: 결과를 받을 델리게이트 없이 창에 붙는 시트로 띄운다.
    unsafe {
        operation.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
            window,
            None,
            None,
            std::ptr::null_mut(),
        );
    }
}

/// 편집 글꼴과 같은 글꼴을 인쇄 크기로.
fn print_font() -> Retained<NSFont> {
    let size = prefs::font_size().clamp(MIN_POINTS, MAX_POINTS);
    super::app::current_ns_font()
        .and_then(|font| NSFont::fontWithName_size(&font.fontName(), size))
        .or_else(|| NSFont::userFixedPitchFontOfSize(size))
        .unwrap_or_else(|| NSFont::systemFontOfSize(size))
}

/// 인쇄 글꼴의 한 칸 폭: 편집 글꼴의 칸 폭을 크기 비율로 줄인다.
fn cell_width(font: &NSFont) -> f64 {
    let metrics = fonts::current();
    // SAFETY: 유효한 글꼴의 크기를 읽는다.
    let screen = unsafe { metrics.font.size() };
    (metrics.char_width * font.pointSize() / screen.max(1.0)).max(1.0)
}
