//! 화면에 보이는 글의 언어. 한국어와 영어 두 가지만 두고, 글은 쓰는 자리에
//! 나란히 적는다 (따로 표를 두지 않아 가볍고, 빠진 번역이 생기지 않는다).
//!
//! 기본은 한국어. 맥 쪽이 시작할 때 시스템 언어를 보고 [`set_english`]를 부른다.

use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

/// 영어로 보일지 정한다 (시작할 때 한 번).
pub fn set_english(on: bool) {
    ENGLISH.store(on, Ordering::Relaxed);
}

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// 선호 언어 목록(앞이 먼저)에서 한국어와 영어 중 먼저 나오는 쪽을 고른다.
/// 둘 다 없으면 영어. macOS가 앱 언어를 고르는 방식과 같다.
pub fn prefers_english<'a>(languages: impl IntoIterator<Item = &'a str>) -> bool {
    for lang in languages {
        let base = lang.split(['-', '_']).next().unwrap_or("");
        match base {
            "ko" => return false,
            "en" => return true,
            _ => {}
        }
    }
    true
}

/// `tr!("한국어", "English")`: 지금 언어의 글 (`&'static str`).
#[macro_export]
macro_rules! tr {
    ($ko:literal, $en:literal $(,)?) => {
        if $crate::l10n::english() { $en } else { $ko }
    };
}

/// `trf!("{n}개", "{n} items", ...)`: 지금 언어로 `format!`.
#[macro_export]
macro_rules! trf {
    ($ko:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::l10n::english() {
            format!($en $(, $arg)*)
        } else {
            format!($ko $(, $arg)*)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_first_of_korean_or_english() {
        assert!(!prefers_english(["ko-KR", "en-US"]));
        assert!(prefers_english(["en-GB", "ko"]));
        assert!(!prefers_english(["ja-JP", "ko-KR", "en"]));
        assert!(prefers_english(["ja-JP", "zh-Hans"]));
        assert!(prefers_english([]));
        assert!(!prefers_english(["ko_KR"]));
    }
}
