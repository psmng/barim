//! 글자 폭 재기와 탭 자리.
//!
//! 코어의 가로 위치 계산([`layout`])이 화면과 맞도록, 영문 밖 글자(한글·한자 등은
//! 대체 글꼴로 그려져 고정폭의 2칸이 아니다)는 CoreText로 실제 폭을 한 번 재서
//! 기억해 둔다. 한글 음절은 모두 같은 글꼴·같은 폭이라 '가' 하나만 잰다. 한자·가나는
//! 글자마다 대체 글꼴이 달라 폭이 다를 수 있어(예: 11.3pt와 13.0pt) 글자마다 잰다.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;

use barim::text::layout::{self, CELL};
use objc2_core_foundation::{CFArray, CFDictionary, CFRetained, CFString, CFType};
use objc2_core_text::{CTParagraphStyle, CTParagraphStyleSetting, CTParagraphStyleSpecifier};

use super::editor_view::measure_width;

struct Measurer {
    attributes: CFRetained<CFDictionary<CFString, CFType>>,
    char_width: f64,
    cache: HashMap<String, usize>,
}

thread_local! {
    static MEASURER: RefCell<Option<Measurer>> = const { RefCell::new(None) };
}

/// 편집 뷰의 글꼴 속성과 한 칸 폭으로 글자 폭 재기를 켠다. 처음 한 번만 효과가 있다.
pub fn install(attributes: CFRetained<CFDictionary<CFString, CFType>>, char_width: f64) {
    MEASURER.with(|m| {
        let mut m = m.borrow_mut();
        if m.is_none() {
            *m = Some(Measurer {
                attributes,
                char_width,
                cache: HashMap::new(),
            });
        }
    });
    layout::set_measure(measure);
}

/// 글자(묶음) 폭(단위). 메인 스레드에서만 잰다. 다른 스레드나 켜기 전에는 어림값.
fn measure(text: &str) -> usize {
    // 한글 음절은 모두 같은 폭이라 하나만 잰다.
    let key = match text.chars().next() {
        Some(c @ '가'..='힣') if text.len() == c.len_utf8() => "가",
        _ => text,
    };
    let estimate = || text.chars().next().map_or(0, layout::estimated_width);
    MEASURER.with(|m| {
        let Ok(mut m) = m.try_borrow_mut() else {
            return estimate();
        };
        let Some(Measurer {
            attributes,
            char_width,
            cache,
        }) = m.as_mut()
        else {
            return estimate();
        };
        if let Some(&width) = cache.get(key) {
            return width;
        }
        let width = measure_width(key, attributes);
        let units = (width / *char_width * CELL as f64).round() as usize;
        cache.insert(key.to_owned(), units);
        units
    })
}

/// `interval` 포인트마다 탭 자리를 두는 문단 모양. CoreText 기본값(28pt마다 12개)은 지운다.
pub fn tab_style(interval: f64) -> CFRetained<CTParagraphStyle> {
    let stops = CFArray::<CFType>::empty();
    let stops_ref: *const CFArray<CFType> = &*stops;
    let settings = [
        CTParagraphStyleSetting {
            spec: CTParagraphStyleSpecifier::TabStops,
            valueSize: size_of::<*const CFArray<CFType>>(),
            value: NonNull::from(&stops_ref).cast::<c_void>(),
        },
        CTParagraphStyleSetting {
            spec: CTParagraphStyleSpecifier::DefaultTabInterval,
            valueSize: size_of::<f64>(),
            value: NonNull::from(&interval).cast::<c_void>(),
        },
    ];
    // SAFETY: 값 포인터들은 이 호출 동안 살아 있고 크기가 맞다. CoreText가 값을 복사한다.
    unsafe { CTParagraphStyle::new(settings.as_ptr(), settings.len()) }
}
