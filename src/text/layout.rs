//! 고정폭 글꼴 기준의 칸(column) 계산. 탭 펼치기와 화면용 문자열 만들기.
//!
//! 위·아래 커서 이동은 "같은 칸"을 기준으로 한다. 실제 픽셀 위치는
//! 플랫폼 계층이 CoreText로 구하고, 여기서는 칸 단위만 다룬다.

/// 탭 한 칸의 너비 (칸 수).
pub const TAB_WIDTH: usize = 4;

/// 한 줄에서 화면에 그리는 최대 글자 수. 수 MB짜리 한 줄에서도 멈추지 않도록 자른다.
pub const MAX_DRAW_CHARS: usize = 4096;

/// 글자가 차지하는 칸 수 (한글·한자·전각은 2칸으로 어림). `column`은 탭 계산용 현재 칸.
pub fn char_columns(ch: char, column: usize) -> usize {
    match ch {
        '\t' => TAB_WIDTH - column % TAB_WIDTH,
        c if (c as u32) < 0x1100 => 1,
        _ => 2,
    }
}

/// 줄 안의 바이트 위치 `byte`가 몇 번째 칸인지.
pub fn column_at(line: &str, byte: usize) -> usize {
    let mut column = 0;
    for (i, ch) in line.char_indices() {
        if i >= byte {
            break;
        }
        column += char_columns(ch, column);
    }
    column
}

/// `column`칸에 가장 가까운 글자 경계의 바이트 위치. 글자 중간이면 가까운 쪽으로.
pub fn byte_at_column(line: &str, column: usize) -> usize {
    let mut current = 0;
    for (i, ch) in line.char_indices() {
        let width = char_columns(ch, current);
        if current + width > column {
            // 글자의 왼쪽 절반이면 앞, 오른쪽 절반이면 뒤.
            return if column - current < width.div_ceil(2) {
                i
            } else {
                i + ch.len_utf8()
            };
        }
        current += width;
    }
    line.len()
}

/// 화면에 그릴 문자열. 줄 끝 `\r`을 빼고, 탭을 공백으로 펼치고, 너무 긴 줄은 자른다.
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
        let mut column = 0;
        let mut utf16 = 0;
        let push = |text: &mut String, ch: char, column: &mut usize, utf16: &mut usize| {
            let width = char_columns(ch, *column);
            if ch == '\t' {
                text.extend(std::iter::repeat_n(' ', width));
                *utf16 += width;
            } else {
                text.push(ch);
                *utf16 += ch.len_utf16();
            }
            *column += width;
        };
        for (count, (i, ch)) in line.char_indices().enumerate() {
            // 조합 중인 글자가 여기 끼면, 이 위치는 조합 글자 "앞"을 가리킨다.
            map.push((i, utf16));
            if let Some((at, s)) = marked
                && at == i
            {
                for m in s.chars() {
                    push(&mut text, m, &mut column, &mut utf16);
                }
            }
            if count >= MAX_DRAW_CHARS {
                break;
            }
            push(&mut text, ch, &mut column, &mut utf16);
        }
        if map.last().is_none_or(|&(b, _)| b < line.len()) {
            map.push((line.len(), utf16));
        }
        if let Some((at, s)) = marked
            && at >= line.len()
        {
            for m in s.chars() {
                push(&mut text, m, &mut column, &mut utf16);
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

    #[test]
    fn columns_with_tabs_and_wide_chars() {
        assert_eq!(column_at("a\tb", 2), 4);
        assert_eq!(column_at("한글a", 6), 4);
        assert_eq!(byte_at_column("한글a", 4), 6);
        assert_eq!(byte_at_column("한글a", 3), 6); // 글의 오른쪽 절반 → 뒤
        assert_eq!(byte_at_column("한글a", 2), 3);
        assert_eq!(byte_at_column("ab", 99), 2);
        assert_eq!(byte_at_column("\tx", 3), 1); // 탭 오른쪽 절반 → 뒤
    }

    #[test]
    fn display_line_maps_positions() {
        let d = DisplayLine::new("a\t한\r", None);
        assert_eq!(d.text, "a   한");
        assert_eq!(d.utf16_at(0), 0);
        assert_eq!(d.utf16_at(1), 1);
        assert_eq!(d.utf16_at(2), 4);
        assert_eq!(d.utf16_at(5), 5);
        assert_eq!(d.byte_at_utf16(3), 2);
        assert_eq!(d.byte_at_utf16(5), 5);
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
