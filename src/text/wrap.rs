//! 자동 줄바꿈: 긴 줄을 화면 폭에 맞춰 여러 화면 줄로 나눈다.
//!
//! 화면 줄마다 따로 그린다 (탭 자리도 화면 줄 처음부터 센다). 그래서 화면 줄 안의
//! 가로 위치는 그 화면 줄 글자만으로 [`position_at`](super::layout::position_at)처럼 센다.
//! 문서 줄마다 화면 줄 수를 기억해 두고, 고친 줄만 다시 센다.

use std::ops::Range;

use super::Buffer;
use super::layout::{CELL, clusters};

/// `line`을 폭 `width`(단위)로 나눌 때 화면 줄이 시작하는 바이트 위치들 (첫 줄의 0은 뺌).
/// 공백 뒤에서 끊고, 끊을 곳이 없으면 글자 묶음 경계에서 끊는다. 넘치는 공백은 줄 끝에
/// 매단다. 화면 줄마다 글자가 하나 이상 들어간다.
pub fn wrap_points(line: &str, width: usize) -> Vec<usize> {
    let mut points = Vec::new();
    for_each_point(line, width, |p| points.push(p));
    points
}

/// 끊는 자리마다 `f`를 부른다.
fn for_each_point(line: &str, width: usize, mut f: impl FnMut(usize)) {
    if fits(line, width) {
        return;
    }
    let width = width.max(CELL);
    let mut start = 0;
    while start < line.len() {
        let Some(len) = row_len(&line[start..], width) else {
            break;
        };
        start += len;
        if start < line.len() && !is_line_end(&line[start..]) {
            f(start);
        } else {
            break;
        }
    }
}

/// 줄 끝 `\r`만 남았는지 (CRLF 줄의 끝은 새 화면 줄로 넘기지 않는다).
fn is_line_end(rest: &str) -> bool {
    rest == "\r"
}

/// 넘칠 리 없는 줄: 탭이 없고 바이트 수만큼의 칸에 들어간다 (글자 하나는 바이트
/// 수보다 넓지 않다).
fn fits(line: &str, width: usize) -> bool {
    line.len().saturating_mul(CELL) <= width && !line.contains('\t')
}

/// `rest` 앞에서 화면 줄 하나에 들어갈 바이트 수. 다 들어가면 None.
fn row_len(rest: &str, width: usize) -> Option<usize> {
    match ascii_row_len(rest, width) {
        Some(len) => len,
        None => row_len_slow(rest, width),
    }
}

fn row_len_slow(rest: &str, width: usize) -> Option<usize> {
    // 끊을 수 있는 곳: 공백 뒤, 한자·가나 앞.
    let mut last_break = None;
    for (start, end, at, w) in clusters(rest) {
        let ch = rest[start..].chars().next().unwrap_or(' ');
        let space = matches!(ch, ' ' | '\t' | '\r');
        if at + w > width && start > 0 && !space {
            if is_cjk_breakable(ch) {
                return Some(start);
            }
            return Some(last_break.unwrap_or(start));
        }
        if space {
            // 넘치는 공백도 이 화면 줄 끝에 매단다.
            last_break = Some(end);
        } else if is_cjk_breakable(ch) && start > 0 {
            last_break = Some(start);
        }
    }
    None
}

/// 화면 줄이 보통 ASCII(한 칸짜리, 탭·제어 문자 없음)로만 이루어졌을 때의
/// [`row_len`]. 글자마다 너비를 재지 않고 바이트로 바로 센다. 넘치는 글자가
/// 공백이거나 ASCII가 아닌 글자가 섞이면 None (느린 길로).
fn ascii_row_len(rest: &str, width: usize) -> Option<Option<usize>> {
    let cols = width / CELL;
    let bytes = rest.as_bytes();
    // 넘치는 글자까지 봐야 그 앞 글자에 붙는 글자(결합 문자 등)가 없는지 안다.
    let probe = &bytes[..bytes.len().min(cols + 1)];
    if cols == 0 || !probe.iter().all(|&b| (0x20..0x7f).contains(&b)) {
        return None;
    }
    if bytes.len() <= cols {
        return Some(None);
    }
    if bytes[cols] == b' ' {
        return None;
    }
    // 마지막 공백 뒤에서 끊는다. 공백이 없으면 넘치는 글자 앞에서.
    let at = probe[..cols]
        .iter()
        .rposition(|&b| b == b' ')
        .map_or(cols, |i| i + 1);
    Some(Some(at))
}

/// 낱말 안이어도 앞에서 끊을 수 있는 글자 (한자·가나). 한글은 낱말 단위로 끊는다.
fn is_cjk_breakable(ch: char) -> bool {
    matches!(ch as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

/// 문서 줄마다 화면 줄 수와 그 누적값.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wrap {
    width: usize,
    /// 줄마다 화면 줄 수 (1 이상).
    rows: Vec<u32>,
    /// `prefix[i]` = 줄 i 앞까지의 화면 줄 수. 길이는 줄 수 + 1.
    prefix: Vec<usize>,
}

impl Wrap {
    /// 문서 전체를 폭 `width`(단위)로 센다.
    pub fn new(buf: &Buffer, width: usize) -> Self {
        let mut rows = Vec::with_capacity(buf.line_count());
        buf.for_each_line(0..buf.line_count(), |_, text| {
            rows.push(row_count(text, width));
        });
        // 누적값을 한 번에 잡는다. 줄 수만큼 늘려 가며 큰 덩어리를 여러 번 다시
        // 잡으면 macOS 할당자가 버린 덩어리를 쥐고 있어 다시 접을 때마다 메모리가 는다.
        let mut wrap = Wrap {
            width,
            rows,
            prefix: Vec::with_capacity(buf.line_count() + 1),
        };
        wrap.rebuild_prefix(0);
        wrap
    }

    pub fn width(&self) -> usize {
        self.width
    }

    /// 문서를 고친 뒤 바뀐 줄만 다시 센다. `from`은 고친 곳 중 가장 앞 위치,
    /// `tail`은 고치지 않은 문서 끝부분의 바이트 수 (둘 다 고친 뒤 문서 기준).
    pub fn update(&mut self, buf: &Buffer, from: usize, tail: usize) {
        let count = buf.line_count();
        let old_count = self.rows.len();
        let first = buf.line_of_offset(from.min(buf.len()));
        let last_new = buf.line_of_offset(buf.len().saturating_sub(tail).max(from.min(buf.len())));
        // 바뀌지 않은 끝부분 줄은 줄 수 차이만큼 밀린다.
        let last_old = (last_new + old_count).saturating_sub(count);
        if first >= old_count || last_old < first || last_old >= old_count {
            *self = Wrap::new(buf, self.width);
            return;
        }
        let mut fresh = Vec::with_capacity(last_new + 1 - first);
        buf.for_each_line(first..last_new + 1, |_, text| {
            fresh.push(row_count(text, self.width));
        });
        self.rows.splice(first..last_old + 1, fresh);
        debug_assert_eq!(self.rows.len(), count);
        self.rebuild_prefix(first);
    }

    fn rebuild_prefix(&mut self, from: usize) {
        self.prefix.truncate(from + 1);
        if self.prefix.is_empty() {
            self.prefix.push(0);
        }
        let mut total = self.prefix[from];
        for &r in &self.rows[from..] {
            total += r as usize;
            self.prefix.push(total);
        }
    }

    /// 화면 줄 수 합계.
    pub fn total_rows(&self) -> usize {
        *self.prefix.last().unwrap_or(&0)
    }

    /// 문서 줄 `line`의 첫 화면 줄 번호.
    pub fn first_row(&self, line: usize) -> usize {
        self.prefix[line.min(self.rows.len())]
    }

    /// 문서 줄 `line`의 화면 줄 수.
    pub fn rows_of(&self, line: usize) -> usize {
        self.rows.get(line).map_or(1, |&r| r as usize)
    }

    /// 화면 줄 번호 → (문서 줄, 그 줄 안 몇 번째 화면 줄). 끝을 넘으면 마지막 줄.
    pub fn line_of_row(&self, row: usize) -> (usize, usize) {
        let line = self.prefix.partition_point(|&p| p <= row).saturating_sub(1);
        let line = line.min(self.rows.len().saturating_sub(1));
        let sub = (row - self.prefix[line].min(row)).min(self.rows_of(line) - 1);
        (line, sub)
    }
}

/// 줄 하나의 화면 줄 수.
fn row_count(text: &str, width: usize) -> u32 {
    let mut rows = 1;
    for_each_point(text, width, |_| rows += 1);
    rows
}

/// 줄 안 화면 줄들의 바이트 구간 (`points`는 [`wrap_points`] 결과).
pub fn row_ranges(len: usize, points: &[usize]) -> Vec<Range<usize>> {
    let mut starts = vec![0];
    starts.extend_from_slice(points);
    starts
        .iter()
        .enumerate()
        .map(|(i, &s)| s..starts.get(i + 1).copied().unwrap_or(len))
        .collect()
}

/// `byte`가 들어 있는 화면 줄 번호. 끊는 자리는 다음 화면 줄 처음으로 본다.
pub fn row_at(points: &[usize], byte: usize) -> usize {
    points.partition_point(|&p| p <= byte)
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: usize = CELL;

    #[test]
    fn long_line_points_are_remembered_until_edit() {
        use crate::text::Editor;
        let line = "word ".repeat(20_000);
        let mut e = Editor::new(Buffer::from_bytes(line.clone().into_bytes()));
        e.set_wrap_width(Some(12 * C));
        let first = e.wrap_points_of(0, &line);
        assert!(std::rc::Rc::ptr_eq(&first, &e.wrap_points_of(0, &line)));
        e.set_cursor(0, false);
        e.insert("x");
        let text = e.buffer().line(0);
        assert_eq!(
            &*e.wrap_points_of(0, &text),
            &wrap_points(&text, 12 * C)[..]
        );
        e.set_wrap_width(Some(12 * C));
        assert!(!std::rc::Rc::ptr_eq(&first, &e.wrap_points_of(0, &text)));
    }

    #[test]
    fn ascii_fast_path_matches_slow_path() {
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut rand = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let pieces = ["a", "b", " ", "  ", "xyz", "é", "\t", "한", "e\u{301}", "."];
        let mut fast = 0;
        for _ in 0..20000 {
            let len = rand(40);
            let text: String = (0..len).map(|_| pieces[rand(pieces.len())]).collect();
            let width = rand(12) * C + [0, C / 2][rand(2)];
            if let Some(got) = ascii_row_len(&text, width) {
                fast += 1;
                assert_eq!(got, row_len_slow(&text, width), "{text:?} {width}");
            }
        }
        assert!(fast > 1000);
    }

    #[test]
    fn wraps_after_spaces_or_anywhere_in_long_words() {
        assert_eq!(wrap_points("hello world foo", 11 * C), vec![12]);
        assert_eq!(wrap_points("hello world", 11 * C), Vec::<usize>::new());
        // 넘치는 공백은 매단다.
        assert_eq!(wrap_points("hello world", 5 * C), vec![6]);
        assert_eq!(wrap_points("hello    world", 5 * C), vec![9]);
        // 끊을 곳이 없으면 글자에서.
        assert_eq!(wrap_points("abcdefgh", 3 * C), vec![3, 6]);
        // 끝 \r은 새 화면 줄로 넘기지 않는다.
        assert_eq!(wrap_points("abc\r", 3 * C), Vec::<usize>::new());
        // 폭이 한 칸보다 좁아도 글자 하나씩은 들어간다.
        assert_eq!(wrap_points("ab", 1), vec![1]);
        // 한글은 낱말 단위 (estimated: 2칸)
        assert_eq!(wrap_points("가나 다라", 5 * C), vec![7]);
        // 한자는 아무 데서나
        assert_eq!(wrap_points("漢字漢字", 5 * C), vec![6]);
    }

    #[test]
    fn tabs_count_from_row_start() {
        // "ab\tc": 탭은 4칸 자리까지 → 4칸 폭에서는 c가 넘친다. 탭 뒤에서 끊는다.
        assert_eq!(wrap_points("ab\tc", 4 * C), vec![3]);
    }

    #[test]
    fn rows_prefix_and_lookup() {
        let buf = Buffer::from_bytes(b"aaaa aaaa\nb\n\ncccc cccc cccc".to_vec());
        let w = Wrap::new(&buf, 5 * C);
        assert_eq!(w.total_rows(), 2 + 1 + 1 + 3);
        assert_eq!(w.first_row(3), 4);
        assert_eq!(w.line_of_row(0), (0, 0));
        assert_eq!(w.line_of_row(1), (0, 1));
        assert_eq!(w.line_of_row(2), (1, 0));
        assert_eq!(w.line_of_row(6), (3, 2));
        assert_eq!(w.line_of_row(99), (3, 2));
        assert_eq!(row_ranges(9, &[5]), vec![0..5, 5..9]);
        assert_eq!(row_at(&[5], 4), 0);
        assert_eq!(row_at(&[5], 5), 1);
    }

    #[test]
    fn update_matches_full_rebuild() {
        let mut seed = 0x1234_5678_9abc_def1u64;
        let mut rand = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut buf = Buffer::from_bytes(b"one two three\nfour\n\nfive six seven eight".to_vec());
        let width = 6 * C;
        let mut w = Wrap::new(&buf, width);
        for _ in 0..2000 {
            let len = buf.len();
            let a = rand(len + 1);
            let b = (a + rand(8)).min(len);
            let text = ["", "x", "\n", "long word here ", "a\nb\nc"][rand(5)];
            let tail = len - b;
            buf.delete(a..b);
            buf.insert(a, text);
            w.update(&buf, a, tail);
            let fresh = Wrap::new(&buf, width);
            assert_eq!(w.rows, fresh.rows);
            assert_eq!(w.prefix, fresh.prefix);
        }
    }

    #[test]
    fn editor_keeps_wrap_in_sync_and_moves_by_rows() {
        use crate::text::{Editor, Motion};
        let mut e = Editor::new(Buffer::from_bytes(b"aaaa bbbb cccc\nx".to_vec()));
        e.set_wrap_width(Some(5 * C));
        assert_eq!(e.wrap().unwrap().total_rows(), 4);
        e.set_cursor(1, false);
        e.move_cursor(Motion::Down, false);
        assert_eq!(e.head(), 6); // bbbb의 둘째 글자
        e.move_cursor(Motion::Down, false);
        assert_eq!(e.head(), 11);
        e.move_cursor(Motion::Down, false);
        assert_eq!(e.head(), 16); // x 뒤 (줄 끝)
        e.move_cursor(Motion::Up, false);
        assert_eq!(e.head(), 11);
        // 긴 화면 줄에서 짧은 화면 줄로: 끊긴 줄이면 마지막 글자 앞.
        let mut e = Editor::new(Buffer::from_bytes(b"ab cdefgh".to_vec()));
        e.set_wrap_width(Some(6 * C));
        e.set_cursor(8, false);
        e.move_cursor(Motion::Up, false);
        assert_eq!(e.head(), 2);
        // 줄 처음/끝은 화면 줄 기준. 끊긴 화면 줄 끝은 마지막 글자(공백) 앞.
        let mut e = Editor::new(Buffer::from_bytes(b"aaaa bbbb cccc\nx".to_vec()));
        e.set_wrap_width(Some(5 * C));
        e.set_cursor(7, false);
        e.move_cursor(Motion::LineStart, false);
        assert_eq!(e.head(), 5);
        e.move_cursor(Motion::LineEnd, false);
        assert_eq!(e.head(), 9);
        e.move_cursor(Motion::LineEnd, false);
        assert_eq!(e.head(), 9);
        e.set_cursor(12, false);
        e.move_cursor(Motion::LineEnd, false);
        assert_eq!(e.head(), 14);
        e.move_cursor(Motion::LineStart, false);
        assert_eq!(e.head(), 10);
        e.set_cursor(12, false);
        e.delete_to_line_start();
        assert_eq!(e.buffer().line(0), "aaaa bbbb cc");
        e.set_wrap_width(None);
        e.set_cursor(7, false);
        e.move_cursor(Motion::LineEnd, false);
        assert_eq!(e.head(), 12);

        let mut seed = 0x0bad_cafe_1234_5678u64;
        let mut rand = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut e = Editor::new(Buffer::from_bytes(
            "한글 낱말 사이 long words\n\tindent\r\nend"
                .as_bytes()
                .to_vec(),
        ));
        let width = 7 * C;
        e.set_wrap_width(Some(width));
        for _ in 0..1500 {
            let len = e.buffer().len();
            match rand(9) {
                0 => e.insert(["x ", "한 ", "\n", "abcdefghij", "\t"][rand(5)]),
                1 => e.delete_backward(),
                2 => e.undo(),
                3 => e.redo(),
                4 => e.move_cursor(Motion::Down, rand(2) == 0),
                5 => e.move_cursor(Motion::Up, false),
                6 => {
                    e.add_cursor(rand(len + 1));
                }
                7 => e.paste("p\nq r s t u v"),
                _ => e.move_cursor(Motion::LinesDown(3), false),
            }
            e.sync_wrap();
            let fresh = Wrap::new(e.buffer(), width);
            assert_eq!(e.wrap(), Some(&fresh));
            assert!(e.buffer().is_char_boundary(e.head()));
        }
    }
}
