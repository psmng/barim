//! 편집 설정 (NSUserDefaults에 기억). vi 설정은 [`super::vi_mode`]에 있다.

use objc2_foundation::{NSString, NSUserDefaults};

const AUTO_INDENT_KEY: &str = "autoIndent";
const RESTORE_SESSION_KEY: &str = "restoreSession";
const SHARE_CLIPBOARD_KEY: &str = "shareClipboard";
const FONT_NAME_KEY: &str = "fontName";
const FONT_SIZE_KEY: &str = "fontSize";
const TAB_WIDTH_KEY: &str = "tabWidth";
const INDENT_KEY: &str = "indent";
const WHITESPACE_KEY: &str = "showWhitespace";

fn defaults() -> objc2::rc::Retained<NSUserDefaults> {
    NSUserDefaults::standardUserDefaults()
}

fn key(k: &str) -> objc2::rc::Retained<NSString> {
    NSString::from_str(k)
}

/// 선호 언어 목록 (앞이 먼저). 시스템 설정의 언어, 이 앱만 따로 정한 언어,
/// 실행 인자 `-AppleLanguages '(en)'`이 모두 여기로 온다.
pub fn languages() -> Vec<String> {
    let Some(list) = defaults().stringArrayForKey(&key("AppleLanguages")) else {
        return Vec::new();
    };
    (0..list.count())
        .map(|i| list.objectAtIndex(i).to_string())
        .collect()
}

/// 정해 둔 정수 (없으면 None).
fn integer(k: &str) -> Option<isize> {
    let d = defaults();
    d.objectForKey(&key(k)).map(|_| d.integerForKey(&key(k)))
}

/// 줄을 바꿀 때 윗줄 들여쓰기를 따를지. 처음에는 켜져 있다.
/// 끝낼 때 열린 파일을 기억했다가 다시 켤 때 연다 (기본 켬).
pub fn restore_session() -> bool {
    let d = defaults();
    d.objectForKey(&key(RESTORE_SESSION_KEY)).is_none() || d.boolForKey(&key(RESTORE_SESSION_KEY))
}

pub fn set_restore_session(on: bool) {
    defaults().setBool_forKey(on, &key(RESTORE_SESSION_KEY));
}

/// 복사한 글을 유니버설 클립보드로 다른 Apple 기기에도 넘길지. 기본은 꺼짐 (이 Mac에만).
pub fn share_clipboard() -> bool {
    defaults().boolForKey(&key(SHARE_CLIPBOARD_KEY))
}

pub fn set_share_clipboard(on: bool) {
    defaults().setBool_forKey(on, &key(SHARE_CLIPBOARD_KEY));
}

pub fn auto_indent() -> bool {
    let d = defaults();
    d.objectForKey(&key(AUTO_INDENT_KEY)).is_none() || d.boolForKey(&key(AUTO_INDENT_KEY))
}

pub fn set_auto_indent(on: bool) {
    defaults().setBool_forKey(on, &key(AUTO_INDENT_KEY));
}

/// 편집 글꼴 PostScript 이름. 없으면 시스템 고정폭 글꼴.
pub fn font_name() -> Option<String> {
    defaults()
        .stringForKey(&key(FONT_NAME_KEY))
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

pub fn font_size() -> f64 {
    let d = defaults();
    if d.objectForKey(&key(FONT_SIZE_KEY)).is_none() {
        return super::fonts::DEFAULT_SIZE;
    }
    d.doubleForKey(&key(FONT_SIZE_KEY))
        .clamp(super::fonts::MIN_SIZE, super::fonts::MAX_SIZE)
}

/// 글꼴을 기억한다. `name`이 None이면 시스템 고정폭 글꼴.
pub fn set_font(name: Option<&str>, size: f64) {
    let d = defaults();
    match name {
        // SAFETY: NSString 값은 속성 목록에 넣을 수 있는 형식이다.
        Some(n) => unsafe { d.setObject_forKey(Some(&key(n)), &key(FONT_NAME_KEY)) },
        None => d.removeObjectForKey(&key(FONT_NAME_KEY)),
    }
    d.setDouble_forKey(size, &key(FONT_SIZE_KEY));
}

/// 탭 너비 (칸). 기본 4.
pub fn tab_width() -> usize {
    integer(TAB_WIDTH_KEY)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| (1..=16).contains(n))
        .unwrap_or(barim::text::layout::TAB_WIDTH)
}

pub fn set_tab_width(cells: usize) {
    defaults().setInteger_forKey(cells as isize, &key(TAB_WIDTH_KEY));
}

/// 새 문서 들여쓰기: 0이면 탭, 아니면 공백 칸 수. 기본은 탭.
pub fn indent() -> usize {
    integer(INDENT_KEY)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n <= 16)
        .unwrap_or(0)
}

pub fn set_indent(spaces: usize) {
    defaults().setInteger_forKey(spaces as isize, &key(INDENT_KEY));
}

/// 들여쓰기 설정을 글자로: 탭 또는 공백 여럿.
pub fn indent_unit() -> String {
    match indent() {
        0 => "\t".to_string(),
        n => " ".repeat(n),
    }
}

pub fn show_whitespace() -> bool {
    defaults().boolForKey(&key(WHITESPACE_KEY))
}

pub fn set_show_whitespace(on: bool) {
    defaults().setBool_forKey(on, &key(WHITESPACE_KEY));
}

const SOFT_WRAP_KEY: &str = "softWrap";

/// 자동 줄바꿈 (창 폭에 맞춰 긴 줄을 나눠 보임).
pub fn soft_wrap() -> bool {
    defaults().boolForKey(&key(SOFT_WRAP_KEY))
}

pub fn set_soft_wrap(on: bool) {
    defaults().setBool_forKey(on, &key(SOFT_WRAP_KEY));
}
