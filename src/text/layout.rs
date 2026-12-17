//! 가로 위치 계산과 화면용 문자열 만들기.
//!
//! 위·아래 커서 이동과 박스 선택은 "같은 가로 위치"를 기준으로 한다. 위치는
//! 고정폭 글꼴의 한 칸을 [`CELL`] 단위로 나눠 센다. 영문·숫자는 한 칸이고,
//! 한글·한자처럼 대체 글꼴로 그려지는 글자는 플랫폼이 잰 실제 폭을 쓴다
//! ([`set_measure`]). 그래서 계산한 위치가 화면에 그린 위치와 맞는다.
//! 실제 픽셀 위치는 플랫폼 계층이 CoreText로 구한다.
//!
//! 커서는 글자 묶음(앞 글자에 붙어 한 글자로 그려지는 것들, 예: 풀어 쓴 한글의
//! ㅎ+ㅏ+ㄴ, e+결합 악센트, 이모지 이음 시퀀스) 중간에 서지 않는다 ([`Joiner`]).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// 한 칸을 나누는 단위 수. 위치는 모두 이 단위로 센다.
pub const CELL: usize = 4096;

/// 탭 간격 기본값 (칸 수).
pub const TAB_WIDTH: usize = 4;

static TAB: AtomicUsize = AtomicUsize::new(TAB_WIDTH);

/// 탭 간격 (칸 수). 앱 설정으로 바꿀 수 있다 ([`set_tab_width`]).
pub fn tab_width() -> usize {
    TAB.load(Ordering::Relaxed)
}

/// 탭 간격을 정한다 (1–16칸). 플랫폼은 같은 간격으로 탭을 그려야 한다.
pub fn set_tab_width(cells: usize) {
    TAB.store(cells.clamp(1, 16), Ordering::Relaxed);
}

/// 한 줄에서 화면에 그리는 최대 글자 수. 수 MB짜리 한 줄에서도 멈추지 않도록 자른다.
pub const MAX_DRAW_CHARS: usize = 4096;

/// 영문 밖 글자(또는 이모지 표시가 붙은 글자 묶음)의 폭(단위)을 재는 함수.
/// 앱이 시작할 때 한 번 정한다.
static MEASURE: OnceLock<fn(&str) -> usize> = OnceLock::new();

/// 영문 밖 글자의 실제 폭(단위)을 재는 함수를 정한다. 처음 한 번만 효과가 있다.
/// 정하지 않으면 한글·한자·전각·이모지는 2칸, 나머지는 1칸으로 어림한다.
pub fn set_measure(measure: fn(&str) -> usize) {
    let _ = MEASURE.set(measure);
}

/// 글자(묶음) 문자열의 폭. 재는 함수가 없으면 첫 글자로 어림한다.
fn measured(text: &str) -> usize {
    match MEASURE.get() {
        Some(measure) => measure(text),
        None if text.contains(EMOJI_STYLE) => 2 * CELL,
        None => text.chars().next().map_or(0, estimated_width),
    }
}

/// 앞 글자를 이모지 모양(보통 더 넓다)으로 그리라는 표시 (❤️, 1️⃣, ©️).
const EMOJI_STYLE: char = '\u{FE0F}';

/// 어림 폭: 동아시아 넓은 글자는 2칸, 나머지는 1칸.
pub fn estimated_width(ch: char) -> usize {
    if is_wide(ch) { 2 * CELL } else { CELL }
}

fn is_wide(ch: char) -> bool {
    matches!(ch as u32,
        0x1100..=0x115F       // 한글 첫소리 자모
        | 0x2E80..=0x303E     // 한중일 부수, 기호
        | 0x3041..=0x33FF     // 가나, 호환 자모, 한중일 호환
        | 0x3400..=0x4DBF     // 한자 확장 A
        | 0x4E00..=0x9FFF     // 한자
        | 0xA960..=0xA97F     // 한글 첫소리 확장
        | 0xAC00..=0xD7A3     // 한글 음절
        | 0xF900..=0xFAFF     // 한자 호환
        | 0xFE30..=0xFE4F     // 한중일 호환 꼴
        | 0xFF00..=0xFF60     // 전각
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F   // 그림 문자
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD) // 한자 확장 B 이후
}

/// 앞 글자에 붙어 한 글자로 그려지는 글자: 결합 부호, 풀어 쓴 한글(NFD)의
/// 가운뎃소리·끝소리, 이음표(ZWJ/ZWNJ), 이체자 선택자, 피부색 수식자.
pub(crate) fn is_extending(ch: char) -> bool {
    matches!(ch as u32,
        0x0300..=0x036F
        | 0x1160..=0x11FF
        | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF
        | 0x200C..=0x200D
        | 0x20D0..=0x20FF
        | 0x3099..=0x309A
        | 0xD7B0..=0xD7FF
        | 0xFE00..=0xFE0F
        | 0xFE20..=0xFE2F
        | 0x1F3FB..=0x1F3FF
        | 0xE0020..=0xE007F
        | 0xE0100..=0xE01EF)
}

/// 혼자 서지만 폭이 없는 글자: 폭 없는 공백, 방향 표시, BOM 등.
fn is_zero_width(ch: char) -> bool {
    matches!(ch as u32, 0x200B | 0x200E..=0x200F | 0x2060..=0x2064 | 0xFEFF)
}

fn is_regional_indicator(ch: char) -> bool {
    matches!(ch as u32, 0x1F1E6..=0x1F1FF)
}

/// 글자를 차례로 받아 앞 글자에 붙는지(같은 글자 묶음인지) 알려 준다.
/// 유니코드 글자 묶음 규칙을 편집기에 필요한 만큼만 줄인 것이다.
#[derive(Default, Clone, Copy)]
pub struct Joiner {
    prev: Option<char>,
    /// 국기(지역 표시 글자 두 개) 짝의 첫 글자 다음인지.
    flag_open: bool,
}

impl Joiner {
    /// `ch`가 바로 앞 글자에 붙으면 true.
    pub fn joins(&mut self, ch: char) -> bool {
        let joins = self.prev.is_some()
            && (is_extending(ch)
                || self.prev == Some('\u{200D}')
                || (self.flag_open && is_regional_indicator(ch)));
        self.flag_open = is_regional_indicator(ch) && !(joins && self.flag_open);
        self.prev = Some(ch);
        joins
    }
}

/// 글자 폭(단위). `position`은 줄 안 현재 위치로, 탭이 다음 탭 자리까지 가는 데 쓴다.
/// 앞 글자에 붙는 글자는 묶음의 첫 글자 폭에 들어 있다고 보고 [`clusters`]가 0으로 센다.
pub fn char_width(ch: char, position: usize) -> usize {
    match ch {
        '\t' => {
            let tab = tab_width() * CELL;
            tab - position % tab
        }
        c if c.is_ascii() => CELL,
        c if is_extending(c) || is_zero_width(c) => 0,
        c => measured(c.encode_utf8(&mut [0; 4])),
    }
}

/// 줄의 글자 묶음들: (시작 바이트, 끝 바이트, 시작 가로 위치, 폭).
pub fn clusters(line: &str) -> impl Iterator<Item = (usize, usize, usize, usize)> + '_ {
    let mut chars = line.char_indices().peekable();
    let mut joiner = Joiner::default();
    let mut position = 0;
    std::iter::from_fn(move || {
        let (start, first) = chars.next()?;
        joiner.joins(first);
        let mut end = start + first.len_utf8();
        while let Some(&(i, ch)) = chars.peek() {
            // 붙지 않으면 이 글자는 다음 묶음의 첫 글자라 상태를 바꾸지 않는다.
            let mut next = joiner;
            if !next.joins(ch) {
                break;
            }
            joiner = next;
            chars.next();
            end = i + ch.len_utf8();
        }
        // 이모지 표시가 붙으면 첫 글자만 잴 때보다 넓게 그려지므로 묶음째 잰다.
        let text = &line[start..end];
        let width = if end > start + first.len_utf8() && text.contains(EMOJI_STYLE) {
            measured(text)
        } else {
            char_width(first, position)
        };
        let at = position;
        position += width;
        Some((start, end, at, width))
    })
}

/// `byte`가 글자 묶음 중간이면 그 묶음 끝으로 민다 (색 구간 경계 등이 묶음을 나누지 않도록).
/// 앞뒤 글자만 보는 간단한 판정이다 (국기 짝은 보지 않는다).
pub fn snap_forward(line: &str, mut byte: usize) -> usize {
    while let (Some(prev), Some(next)) = (
        line[..byte].chars().next_back(),
        line[byte..].chars().next(),
    ) {
        if !is_extending(next) && prev != '\u{200D}' {
            break;
        }
        byte += next.len_utf8();
    }
    byte
}

/// 줄 안의 바이트 위치 `byte`의 가로 위치(단위). 묶음 중간이면 그 묶음의 앞.
pub fn position_at(line: &str, byte: usize) -> usize {
    let mut position = 0;
    for (_, end, at, width) in clusters(line) {
        if end > byte {
            return at;
        }
        position = at + width;
    }
    position
}

/// 가로 위치 `target`(단위)에 가장 가까운 글자 묶음 경계의 바이트 위치.
/// 글자 중간이면 가까운 쪽으로, 줄 끝을 넘으면 줄 끝.
pub fn byte_at_position(line: &str, target: usize) -> usize {
    for (start, end, at, width) in clusters(line) {
        if at + width > target {
            // 글자의 왼쪽 절반이면 앞, 오른쪽 절반이면 뒤.
            return if target - at < width.div_ceil(2) {
                start
            } else {
                end
            };
        }
    }
    line.len()
}

/// 화면에 그릴 문자열. 줄 끝 `\r`을 빼고, 너무 긴 줄은 자른다. 탭은 그대로 두고
/// 플랫폼이 [`tab_width`]칸 간격의 탭 자리로 그린다 (앞 글자 폭이 칸의 배수가 아니어도 맞도록).
/// `marked`가 있으면 그 바이트 위치에 조합 중인 글자를 끼워 넣는다.
pub struct DisplayLine {
    pub text: String,
    /// 원래 줄의 글자 경계 → `text` 안의 UTF-16 위치 (CoreText 좌표용).
    /// (줄 바이트 위치, UTF-16 위치) 쌍이 오름차순으로 들어 있고 마지막은 줄 끝.
    map: Vec<(usize, usize)>,
}

impl DisplayLine {
    pub fn new(line: &str, marked: Option<(usize, &str)>) -> Self {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let mut text = String::new();
        let mut map = Vec::new();
        let mut utf16 = 0;
        let push = |text: &mut String, ch: char, utf16: &mut usize| {
            text.push(ch);
            *utf16 += ch.len_utf16();
        };
        for (count, (i, ch)) in line.char_indices().enumerate() {
            // 조합 중인 글자가 여기 끼면, 이 위치는 조합 글자 "앞"을 가리킨다.
            map.push((i, utf16));
            if let Some((at, s)) = marked
                && at == i
            {
                for m in s.chars() {
                    push(&mut text, m, &mut utf16);
                }
            }
            if count >= MAX_DRAW_CHARS {
                break;
            }
            push(&mut text, ch, &mut utf16);
        }
        if map.last().is_none_or(|&(b, _)| b < line.len()) {
            map.push((line.len(), utf16));
        }
        if let Some((at, s)) = marked
            && at >= line.len()
        {
            for m in s.chars() {
                push(&mut text, m, &mut utf16);
            }
        }
        Self { text, map }
    }

    /// 줄 안 바이트 위치 → 화면 문자열의 UTF-16 위치. 잘린 부분은 끝으로.
    /// 조합 중인 글자가 끼어 있는 위치는 그 글자 앞을 가리킨다.
    pub fn utf16_at(&self, byte: usize) -> usize {
        match self.map.binary_search_by_key(&byte, |&(b, _)| b) {
            Ok(i) => self.map[i].1,
            Err(i) => self.map.get(i).or(self.map.last()).map_or(0, |&(_, u)| u),
        }
    }

    /// 화면 문자열의 UTF-16 위치 → 가장 가까운 줄 안 바이트 위치.
    pub fn byte_at_utf16(&self, utf16: usize) -> usize {
        let i = self.map.partition_point(|&(_, u)| u < utf16);
        match (i.checked_sub(1).map(|j| self.map[j]), self.map.get(i)) {
            (Some((pb, pu)), Some(&(nb, nu))) => {
                if utf16 - pu <= nu - utf16 {
                    pb
                } else {
                    nb
                }
            }
            (_, Some(&(b, _))) => b,
            (Some((b, _)), None) => b,
            (None, None) => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: usize = CELL;

    #[test]
    fn positions_with_tabs_and_wide_chars() {
        assert_eq!(position_at("a\tb", 2), 4 * C);
        assert_eq!(position_at("한글a", 6), 4 * C);
        assert_eq!(byte_at_position("한글a", 4 * C), 6);
        assert_eq!(byte_at_position("한글a", 3 * C), 6); // 글의 오른쪽 절반 → 뒤
        assert_eq!(byte_at_position("한글a", 2 * C), 3);
        assert_eq!(byte_at_position("ab", 99 * C), 2);
        assert_eq!(byte_at_position("\tx", 3 * C), 1); // 탭 오른쪽 절반 → 뒤
        // 칸의 배수가 아닌 곳에서도 탭은 다음 탭 자리까지.
        assert_eq!(char_width('\t', C + C / 3), 3 * C - C / 3);
    }

    #[test]
    fn decomposed_hangul_and_marks_have_no_width() {
        // 풀어 쓴 "한" (ㅎ+ㅏ+ㄴ)은 한 글자 폭, e + 결합 악센트는 한 칸.
        let nfd = "\u{1112}\u{1161}\u{11AB}x";
        assert_eq!(position_at(nfd, nfd.len() - 1), 2 * C);
        assert_eq!(position_at("e\u{301}x", 3), C);
        // 폭 없는 글자 사이는 가까운 쪽 경계로.
        assert_eq!(byte_at_position(nfd, 2 * C), nfd.len() - 1);
    }

    #[test]
    fn clusters_join_marks_emoji_sequences_and_flags() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let text =
            format!("e\u{301}{family}\u{1F44D}\u{1F3FD}\u{1F1F0}\u{1F1F7}\u{1F1EF}\u{200B}x");
        let ranges: Vec<_> = clusters(&text).map(|(s, e, ..)| s..e).collect();
        let f = family.len();
        assert_eq!(
            ranges,
            [
                0..3,
                3..3 + f,
                3 + f..11 + f,
                11 + f..19 + f,
                19 + f..23 + f,
                23 + f..26 + f,
                26 + f..27 + f
            ]
        );
        // 이음 시퀀스는 첫 글자 폭 하나만, 폭 없는 공백은 0.
        assert_eq!(position_at(&text, 3 + f), 3 * C); // é 한 칸 + 가족 그림 두 칸
        assert_eq!(position_at(&text, 26 + f) - position_at(&text, 23 + f), 0);
        // 이모지 표시(FE0F)가 붙으면 묶음째 잰다 (재는 함수가 없으면 두 칸).
        let heart = "\u{2764}\u{FE0F}x";
        assert_eq!(position_at(heart, heart.len() - 1), 2 * C);
        let keycap = "1\u{FE0F}\u{20E3}x";
        assert_eq!(position_at(keycap, keycap.len() - 1), 2 * C);
        assert_eq!(position_at("\u{2764}x", 3), C);
        assert_eq!(snap_forward(keycap, 1), 7);
        assert_eq!(snap_forward(keycap, 7), 7);
        assert_eq!(snap_forward(&text, 3 + 4), 3 + f); // 가족 이모지 안 → 끝
        // 묶음 안을 가리키는 바이트는 묶음 앞의 위치.
        assert_eq!(position_at(&text, 1), 0);
    }

    #[test]
    fn display_line_maps_positions() {
        let d = DisplayLine::new("a\t한\r", None);
        assert_eq!(d.text, "a\t한");
        assert_eq!(d.utf16_at(0), 0);
        assert_eq!(d.utf16_at(1), 1);
        assert_eq!(d.utf16_at(2), 2);
        assert_eq!(d.utf16_at(5), 3);
        assert_eq!(d.byte_at_utf16(2), 2);
        assert_eq!(d.byte_at_utf16(3), 5);
    }

    #[test]
    fn display_line_inserts_marked_text() {
        let d = DisplayLine::new("ab", Some((1, "한")));
        assert_eq!(d.text, "a한b");
        assert_eq!(d.utf16_at(1), 1);
        let d = DisplayLine::new("ab", Some((2, "ㅎ")));
        assert_eq!(d.text, "abㅎ");
        assert_eq!(d.utf16_at(2), 2);
    }
}
