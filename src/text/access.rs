//! 화면 읽기 프로그램(VoiceOver)에 보여 줄 글과 위치 바꾸기.
//!
//! 접근성 API는 글 전체를 하나의 문자열로, 위치는 UTF-16 번호로 다룬다. 아주 큰
//! 문서를 통째로 넘기면 물을 때마다 수백 MB를 복사하므로, 작은 문서는 전체를,
//! 큰 문서는 커서 둘레의 줄들만 "창"으로 잘라 보여 준다. 위치는 모두 이 창 안의
//! UTF-16 번호다.

use std::ops::Range;

use super::Buffer;

/// 이보다 작은 문서는 전체를 보여 준다.
pub const WHOLE_LIMIT: usize = 2 << 20;
/// 큰 문서에서 커서 위아래로 보여 줄 줄 수.
pub const SPAN_LINES: usize = 1000;

/// 보여 줄 문서 줄 범위. 작은 문서는 전체, 큰 문서는 커서 줄 둘레.
pub fn window_lines(buffer: &Buffer, caret_line: usize) -> Range<usize> {
    let count = buffer.line_count();
    if buffer.len() <= WHOLE_LIMIT {
        return 0..count;
    }
    let start = caret_line.saturating_sub(SPAN_LINES);
    let end = (caret_line + SPAN_LINES + 1).min(count);
    start..end
}

/// 창을 다시 잡아야 하는지: 커서 줄이 창 가장자리 4분의 1 안으로 들어왔다
/// (문서 처음·끝에 붙은 쪽은 빼고).
pub fn needs_recenter(window: &Range<usize>, line_count: usize, caret_line: usize) -> bool {
    if !window.contains(&caret_line) {
        return true;
    }
    let margin = window.len() / 4;
    (window.start > 0 && caret_line < window.start + margin)
        || (window.end < line_count && caret_line + margin >= window.end)
}

/// 창 하나의 글과 줄 위치표.
pub struct AccessText {
    /// 만든 때의 문서 판 (`Buffer::rev`).
    pub rev: u64,
    /// 문서 줄 범위.
    pub lines: Range<usize>,
    /// 창 첫 줄의 문서 바이트 위치.
    pub base: usize,
    /// 창의 글 (줄 끝 포함, 마지막 줄 뒤 줄바꿈은 문서에 있으면 포함).
    pub text: String,
    /// 줄마다 시작 (창 안 바이트, UTF-16). 끝에 전체 길이를 하나 더.
    starts8: Vec<usize>,
    starts16: Vec<usize>,
}

impl AccessText {
    pub fn new(buffer: &Buffer, lines: Range<usize>) -> Self {
        let count = buffer.line_count();
        let lines = lines.start.min(count - 1)..lines.end.clamp(1, count);
        let base = buffer.line_start(lines.start);
        let end = if lines.end < count {
            buffer.line_start(lines.end)
        } else {
            buffer.len()
        };
        let text = buffer.slice(base..end);
        let mut starts8 = Vec::with_capacity(lines.len() + 1);
        let mut starts16 = Vec::with_capacity(lines.len() + 1);
        starts8.push(0);
        starts16.push(0);
        let mut u16s = 0;
        for (i, ch) in text.char_indices() {
            u16s += ch.len_utf16();
            if ch == '\n' && starts8.len() < lines.len() {
                starts8.push(i + 1);
                starts16.push(u16s);
            }
        }
        starts8.push(text.len());
        starts16.push(u16s);
        Self {
            rev: buffer.rev(),
            lines,
            base,
            text,
            starts8,
            starts16,
        }
    }

    /// 전체 길이 (UTF-16).
    pub fn len16(&self) -> usize {
        *self.starts16.last().unwrap_or(&0)
    }

    /// 창 안 줄 수.
    pub fn line_count(&self) -> usize {
        self.starts8.len() - 1
    }

    /// UTF-16 위치가 든 창 안 줄 번호 (끝을 넘으면 마지막 줄).
    pub fn line_of16(&self, index: usize) -> usize {
        let lines = &self.starts16[..self.line_count()];
        lines.partition_point(|&s| s <= index).saturating_sub(1)
    }

    /// 창 안 줄의 UTF-16 범위 (줄 끝 글자 포함).
    pub fn line_range16(&self, line: usize) -> Range<usize> {
        let line = line.min(self.line_count() - 1);
        self.starts16[line]..self.starts16[line + 1]
    }

    /// 문서 바이트 위치 → 창 안 UTF-16 위치 (창 밖이면 가까운 끝).
    pub fn to16(&self, offset: usize) -> usize {
        let local = offset.saturating_sub(self.base).min(self.text.len());
        let line = self.starts8[..self.line_count()]
            .partition_point(|&s| s <= local)
            .saturating_sub(1);
        let from = self.starts8[line];
        let mut local = local;
        while !self.text.is_char_boundary(local) {
            local -= 1;
        }
        self.starts16[line] + self.text[from..local].encode_utf16().count()
    }

    /// 창 안 UTF-16 위치 → 문서 바이트 위치 (글자 가운데면 그 글자 앞, 끝을 넘으면 끝).
    pub fn to_doc(&self, index: usize) -> usize {
        let index = index.min(self.len16());
        let line = self.line_of16(index);
        let mut seen = self.starts16[line];
        let from = self.starts8[line];
        for (i, ch) in self.text[from..].char_indices() {
            let next = seen + ch.len_utf16();
            if next > index {
                return self.base + from + i;
            }
            seen = next;
        }
        self.base + self.text.len()
    }

    /// 창 안 UTF-16 범위의 글.
    pub fn slice16(&self, range: Range<usize>) -> String {
        let start = self.to_doc(range.start) - self.base;
        let end = self.to_doc(range.end.max(range.start)) - self.base;
        self.text[start..end].to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_offsets_both_ways() {
        let buf = Buffer::from_bytes("ab\n한글😀\n\nend".as_bytes().to_vec());
        let t = AccessText::new(&buf, 0..buf.line_count());
        assert_eq!(t.line_count(), 4);
        // "ab\n" 3, "한글😀\n" 2+2+1=5, "\n" 1, "end" 3
        assert_eq!(t.len16(), 12);
        assert_eq!(t.line_range16(1), 3..8);
        assert_eq!(t.line_range16(3), 9..12);
        assert_eq!(t.line_of16(0), 0);
        assert_eq!(t.line_of16(3), 1);
        assert_eq!(t.line_of16(8), 2);
        assert_eq!(t.line_of16(99), 3);
        let emoji = "ab\n한글".len();
        assert_eq!(t.to16(emoji), 5);
        assert_eq!(t.to_doc(5), emoji);
        // 대리 쌍 가운데는 그 글자 앞으로.
        assert_eq!(t.to_doc(6), emoji);
        assert_eq!(t.to16(emoji + 1), 5);
        assert_eq!(t.to_doc(99), buf.len());
        assert_eq!(t.slice16(3..7), "한글😀");
        for offset in 0..=buf.len() {
            if buf.is_char_boundary(offset) {
                assert_eq!(t.to_doc(t.to16(offset)), offset);
            }
        }
    }

    #[test]
    fn window_of_big_document_follows_caret() {
        let mut text = String::new();
        while text.len() <= WHOLE_LIMIT {
            text.push_str("가나다라마바사 0123456789\n");
        }
        let buf = Buffer::from_bytes(text.into_bytes());
        let count = buf.line_count();
        assert_eq!(window_lines(&buf, 0), 0..SPAN_LINES + 1);
        let mid = count / 2;
        let w = window_lines(&buf, mid);
        assert_eq!(w, mid - SPAN_LINES..mid + SPAN_LINES + 1);
        assert!(!needs_recenter(&w, count, mid));
        assert!(needs_recenter(&w, count, w.start + 10));
        assert!(needs_recenter(&w, count, w.end));
        let top = window_lines(&buf, 0);
        assert!(!needs_recenter(&top, count, 0));
        let t = AccessText::new(&buf, w.clone());
        assert_eq!(t.line_count(), w.len());
        assert_eq!(t.base, buf.line_start(w.start));
        let caret = buf.line_start(mid) + 3;
        assert_eq!(t.to_doc(t.to16(caret)), caret);
        assert_eq!(t.lines.start + t.line_of16(t.to16(caret)), mid);
        // 창 밖 위치는 창 끝으로.
        assert_eq!(t.to16(0), 0);
        assert_eq!(t.to16(buf.len()), t.len16());
    }

    #[test]
    fn small_and_empty_documents_are_whole() {
        let empty = Buffer::new();
        let t = AccessText::new(&empty, window_lines(&empty, 0));
        assert_eq!((t.len16(), t.line_count()), (0, 1));
        assert_eq!(t.line_range16(0), 0..0);
        assert_eq!(t.to_doc(0), 0);
        let buf = Buffer::from_bytes(b"a\nb\n".to_vec());
        let t = AccessText::new(&buf, window_lines(&buf, 0));
        assert_eq!(t.line_count(), 3);
        assert_eq!(t.line_range16(2), 4..4);
        assert_eq!(t.line_of16(4), 2);
    }
}
