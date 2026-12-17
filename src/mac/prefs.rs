//! 편집 설정 (NSUserDefaults에 기억). vi 설정은 [`super::vi_mode`]에 있다.

use objc2_foundation::{NSString, NSUserDefaults};

const AUTO_INDENT_KEY: &str = "autoIndent";

/// 줄을 바꿀 때 윗줄 들여쓰기를 따를지. 처음에는 켜져 있다.
pub fn auto_indent() -> bool {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str(AUTO_INDENT_KEY);
    defaults.objectForKey(&key).is_none() || defaults.boolForKey(&key)
}

pub fn set_auto_indent(on: bool) {
    NSUserDefaults::standardUserDefaults().setBool_forKey(on, &NSString::from_str(AUTO_INDENT_KEY));
}
