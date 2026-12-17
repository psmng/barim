//! vi 모드의 맥 쪽: 켜고 끄기(설정에 기억), 문서끼리 나눠 쓰는 vi 상태,
//! 키 이벤트를 vi 키로 바꾸기.
//!
//! 노멀 모드 키는 입력기를 거치지 않고 자판 위치(keyCode)로 읽는다. 그래서 한글
//! 입력기가 켜져 있어도 `ㅓ` 자리는 `j`로 동작한다.

use std::cell::{Cell, RefCell};

use barim::text::vi::{Key, Options, Shared};
use objc2_app_kit::{NSEvent, NSEventModifierFlags};
use objc2_foundation::{NSString, NSUserDefaults};

const ENABLED_KEY: &str = "viMode";

thread_local! {
    static SHARED: RefCell<Shared> = RefCell::new({
        let mut shared = Shared::default();
        shared.options = load_options();
        shared
    });
    static ENABLED: Cell<Option<bool>> = const { Cell::new(None) };
}

fn defaults() -> objc2::rc::Retained<NSUserDefaults> {
    NSUserDefaults::standardUserDefaults()
}

/// vi 모드가 켜져 있는지 (처음 한 번 설정에서 읽는다).
pub fn enabled() -> bool {
    ENABLED.with(|e| match e.get() {
        Some(v) => v,
        None => {
            let v = defaults().boolForKey(&NSString::from_str(ENABLED_KEY));
            e.set(Some(v));
            v
        }
    })
}

pub fn set_enabled(on: bool) {
    ENABLED.with(|e| e.set(Some(on)));
    defaults().setBool_forKey(on, &NSString::from_str(ENABLED_KEY));
}

pub fn with_shared<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    SHARED.with_borrow_mut(f)
}

fn load_options() -> Options {
    let d = defaults();
    let key = |k: &str| NSString::from_str(k);
    let mut o = Options::default();
    if d.objectForKey(&key("vi.shiftwidth")).is_none() {
        return o;
    }
    o.ignorecase = d.boolForKey(&key("vi.ignorecase"));
    o.smartcase = d.boolForKey(&key("vi.smartcase"));
    o.clipboard = d.boolForKey(&key("vi.clipboard"));
    o.expandtab = d.boolForKey(&key("vi.expandtab"));
    o.indent_set = d.boolForKey(&key("vi.indentSet"));
    o.shiftwidth = usize::try_from(d.integerForKey(&key("vi.shiftwidth")))
        .ok()
        .filter(|n| (1..=16).contains(n))
        .unwrap_or(4);
    o
}

/// `:set`으로 바꾼 설정을 기억한다.
pub fn save_options(o: &Options) {
    let d = defaults();
    let key = |k: &str| NSString::from_str(k);
    d.setBool_forKey(o.ignorecase, &key("vi.ignorecase"));
    d.setBool_forKey(o.smartcase, &key("vi.smartcase"));
    d.setBool_forKey(o.clipboard, &key("vi.clipboard"));
    d.setBool_forKey(o.expandtab, &key("vi.expandtab"));
    d.setBool_forKey(o.indent_set, &key("vi.indentSet"));
    d.setInteger_forKey(o.shiftwidth as isize, &key("vi.shiftwidth"));
}

/// 미국 자판 기준 keyCode → (글자, Shift 글자).
fn us_key(code: u16) -> Option<(char, char)> {
    Some(match code {
        0 => ('a', 'A'),
        1 => ('s', 'S'),
        2 => ('d', 'D'),
        3 => ('f', 'F'),
        4 => ('h', 'H'),
        5 => ('g', 'G'),
        6 => ('z', 'Z'),
        7 => ('x', 'X'),
        8 => ('c', 'C'),
        9 => ('v', 'V'),
        11 => ('b', 'B'),
        12 => ('q', 'Q'),
        13 => ('w', 'W'),
        14 => ('e', 'E'),
        15 => ('r', 'R'),
        16 => ('y', 'Y'),
        17 => ('t', 'T'),
        18 => ('1', '!'),
        19 => ('2', '@'),
        20 => ('3', '#'),
        21 => ('4', '$'),
        22 => ('6', '^'),
        23 => ('5', '%'),
        24 => ('=', '+'),
        25 => ('9', '('),
        26 => ('7', '&'),
        27 => ('-', '_'),
        28 => ('8', '*'),
        29 => ('0', ')'),
        30 => (']', '}'),
        31 => ('o', 'O'),
        32 => ('u', 'U'),
        33 => ('[', '{'),
        34 => ('i', 'I'),
        35 => ('p', 'P'),
        37 => ('l', 'L'),
        38 => ('j', 'J'),
        39 => ('\'', '"'),
        40 => ('k', 'K'),
        41 => (';', ':'),
        42 => ('\\', '|'),
        43 => (',', '<'),
        44 => ('/', '?'),
        45 => ('n', 'N'),
        46 => ('m', 'M'),
        47 => ('.', '>'),
        49 => (' ', ' '),
        50 => ('`', '~'),
        _ => return None,
    })
}

/// Esc 또는 Ctrl-[ / Ctrl-c 인지.
pub fn is_escape(event: &NSEvent) -> bool {
    let code = event.keyCode();
    let ctrl = event
        .modifierFlags()
        .contains(NSEventModifierFlags::Control);
    code == 53 || (ctrl && (code == 33 || code == 8))
}

/// 키 이벤트를 vi 키로. ⌘ 조합은 메뉴 몫이라 None.
pub fn key_of(event: &NSEvent) -> Option<Key> {
    let flags = event.modifierFlags();
    if flags.contains(NSEventModifierFlags::Command) {
        return None;
    }
    let code = event.keyCode();
    let special = match code {
        53 => Some(Key::Esc),
        36 | 76 => Some(Key::Enter),
        51 => Some(Key::Backspace),
        48 => Some(Key::Tab),
        117 => Some(Key::Delete),
        123 => Some(Key::Left),
        124 => Some(Key::Right),
        125 => Some(Key::Down),
        126 => Some(Key::Up),
        115 => Some(Key::Home),
        119 => Some(Key::End),
        116 => Some(Key::PageUp),
        121 => Some(Key::PageDown),
        114 => Some(Key::Insert),
        _ => None,
    };
    if special.is_some() {
        return special;
    }
    if flags.contains(NSEventModifierFlags::Control) {
        let (c, _) = us_key(code)?;
        return Some(if c == '[' { Key::Esc } else { Key::Ctrl(c) });
    }
    // 영문 자판이면 그 글자 (Dvorak 등도 맞게), 아니면(한글·가나 등) 자판 위치로.
    let chars = event.charactersIgnoringModifiers().map(|s| s.to_string());
    if let Some(s) = chars {
        let mut it = s.chars();
        if let (Some(c), None) = (it.next(), it.next())
            && c.is_ascii()
            && !c.is_ascii_control()
        {
            return Some(Key::Char(c));
        }
    }
    let (lower, upper) = us_key(code)?;
    Some(Key::Char(if flags.contains(NSEventModifierFlags::Shift) {
        upper
    } else {
        lower
    }))
}
