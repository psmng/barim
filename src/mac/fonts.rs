//! 편집 글꼴과 그 측정값 (모든 창이 같이 쓴다). 글꼴·크기·탭 너비를 바꾸면 새로 만들고,
//! 글자 폭 재기([`widths`])도 새 글꼴로 다시 잰다.

use std::cell::RefCell;
use std::rc::Rc;

use barim::text::layout;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_core_text::{
    CTFont, CTFontUIFontType, CTLine, CTParagraphStyle, kCTFontAttributeName,
    kCTForegroundColorFromContextAttributeName, kCTParagraphStyleAttributeName,
};

use super::editor_view::{make_line, measure_width};
use super::{prefs, widths};

/// 기본 글자 크기 (포인트).
pub const DEFAULT_SIZE: f64 = 13.0;
pub const MIN_SIZE: f64 = 8.0;
pub const MAX_SIZE: f64 = 72.0;

pub struct Metrics {
    /// 칠한 줄을 만들 때 쓰는 글꼴 (색은 구간마다 따로 준다).
    pub font: CFRetained<CTFont>,
    /// CoreText 속성: 글꼴 + 탭 자리 + 색은 현재 그래픽 컨텍스트에서.
    pub attributes: CFRetained<CFDictionary<CFString, CFType>>,
    /// 탭 자리 (탭 너비 칸 간격).
    pub tabs: CFRetained<CTParagraphStyle>,
    pub line_height: f64,
    pub ascent: f64,
    /// 고정폭 한 칸 폭.
    pub char_width: f64,
    /// 공백 보기 표시: 공백, 탭, 전각 공백, 줄 끝.
    pub marks: [(CFRetained<CTLine>, f64); 4],
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<Metrics>>> = const { RefCell::new(None) };
}

/// 지금 글꼴의 측정값. 처음 부르면 설정에서 만든다.
pub fn current() -> Rc<Metrics> {
    CURRENT.with_borrow_mut(|c| c.get_or_insert_with(|| Rc::new(build())).clone())
}

/// 설정(글꼴·크기·탭 너비)이 바뀐 뒤 다시 만든다.
pub fn rebuild() -> Rc<Metrics> {
    let metrics = Rc::new(build());
    CURRENT.with_borrow_mut(|c| *c = Some(metrics.clone()));
    metrics
}

/// 이름으로 글꼴을 만든다. 없는 이름이면 None.
pub fn font_named(name: &str, size: f64) -> Option<CFRetained<CTFont>> {
    // SAFETY: 유효한 이름과 크기. 변환 행렬은 쓰지 않는다.
    let font = unsafe { CTFont::with_name(&CFString::from_str(name), size, std::ptr::null()) };
    // 없는 이름이면 CoreText가 대신 기본 글꼴(Helvetica 등)을 준다.
    // SAFETY: 유효한 글꼴.
    let actual = unsafe { font.post_script_name() }.to_string();
    (actual == name).then_some(font)
}

fn system_font(size: f64) -> CFRetained<CTFont> {
    // SAFETY: 사용자 고정폭 글꼴(보통 Menlo/SF Mono)을 만든다. 실패할 수 없는 기본 유형.
    unsafe { CTFont::new_ui_font_for_language(CTFontUIFontType::UserFixedPitch, size, None) }
        .expect("고정폭 시스템 글꼴을 찾을 수 없음")
}

/// 영문 글자 폭이 모두 같은지 (박스 선택·칸 계산이 고정폭을 가정한다).
pub fn is_fixed_pitch(font: &CTFont) -> bool {
    let attributes = plain(font);
    let widths: Vec<f64> = ["iiii", "WWWW", "0000", "...."]
        .iter()
        .map(|t| measure_width(t, &attributes))
        .collect();
    widths.iter().all(|w| (w - widths[0]).abs() < 0.05)
}

fn plain(font: &CTFont) -> CFRetained<CFDictionary<CFString, CFType>> {
    // SAFETY: CoreText가 정의한 상수 키를 읽기만 한다.
    let (font_key, color_key) = unsafe {
        (
            kCTFontAttributeName,
            kCTForegroundColorFromContextAttributeName,
        )
    };
    CFDictionary::<CFString, CFType>::from_slices(
        &[font_key, color_key],
        &[font.as_ref(), CFBoolean::new(true).as_ref()],
    )
}

fn build() -> Metrics {
    let size = prefs::font_size();
    let font = prefs::font_name()
        .and_then(|name| font_named(&name, size))
        .filter(|f| is_fixed_pitch(f))
        .unwrap_or_else(|| system_font(size));
    layout::set_tab_width(prefs::tab_width());

    // SAFETY: 유효한 글꼴의 측정값을 읽는다.
    let (ascent, descent, leading) = unsafe { (font.ascent(), font.descent(), font.leading()) };
    let line_height = (ascent + descent + leading).ceil();
    let char_width = measure_width("0000000000", &plain(&font)) / 10.0;
    let tabs = widths::tab_style(char_width * layout::tab_width() as f64);
    // SAFETY: CoreText가 정의한 상수 키를 읽기만 한다.
    let (font_key, color_key, tabs_key) = unsafe {
        (
            kCTFontAttributeName,
            kCTForegroundColorFromContextAttributeName,
            kCTParagraphStyleAttributeName,
        )
    };
    let attributes = CFDictionary::<CFString, CFType>::from_slices(
        &[font_key, color_key, tabs_key],
        &[font.as_ref(), CFBoolean::new(true).as_ref(), tabs.as_ref()],
    );
    widths::install(attributes.clone(), char_width);
    let mark = |text: &str| {
        let line = make_line(text, &attributes);
        let width = measure_width(text, &attributes);
        (line, width)
    };
    let marks = [mark("·"), mark("→"), mark("□"), mark("↵")];
    Metrics {
        font,
        attributes,
        tabs,
        line_height,
        ascent,
        char_width,
        marks,
    }
}
