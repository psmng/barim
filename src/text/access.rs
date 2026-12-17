//! 화면 읽기 프로그램(VoiceOver)에 보여 줄 글과 위치 바꾸기.
//!
//! 접근성 API는 글 전체를 하나의 문자열로, 위치는 UTF-16 번호로 다룬다. 아주 큰
//! 문서를 통째로 넘기면 물을 때마다 수백 MB를 복사하므로, 작은 문서는 전체를,
//! 큰 문서는 커서 둘레만 "창"으로 잘라 보여 준다 (줄 수로, 줄이 아주 길면 바이트
//! 수로도). 위치는 모두 이 창 안의 UTF-16 번호다.

use std::ops::Range;

use super::Buffer;

/// 이보다 작은 문서는 전체를 보여 준다.
pub const WHOLE_LIMIT: usize = 2 << 20;
/// 큰 문서에서 커서 위아래로 보여 줄 줄 수.
pub const SPAN_LINES: usize = 1000;
/// 큰 문서에서 커서 앞뒤로 보여 줄 최대 바이트 (아주 긴 줄).
pub const SPAN_BYTES: usize = 256 << 10;

/// 보여 줄 문서 바이트 범위. 작은 문서는 전체, 큰 문서는 커서 줄 위아래
/// [`SPAN_LINES`]줄을 커서 앞뒤 [`SPAN_BYTES`]로 자른 것 (글자 경계).
pub fn window(buffer: &Buffer, caret: usize) -> Range<usize> {
    let len = buffer.len();
    if len <= WHOLE_LIMIT {
        return 0..len;
    }
    let caret = caret.min(len);
    let count = buffer.line_count();
    let line = buffer.line_of_offset(caret);
    let mut start = buffer.line_start(line.saturating_sub(SPAN_LINES));
    let mut end = match line + SPAN_LINES + 1 {
        l if l < count => buffer.line_start(l),
        _ => len,
    };
    start = start.max(caret.saturating_sub(SPAN_BYTES));
    end = end.min(caret + SPAN_BYTES);
    while !buffer.is_char_boundary(start) {
        start -= 1;
    }
    while !buffer.is_char_boundary(end) {
        end += 1;
    }
    start..end
}

/// 창을 다시 잡아야 하는지: 커서가 창 밖이거나 가장자리 4분의 1 안으로 들어왔다
/// (문서 처음·끝에 붙은 쪽은 빼고).
pub fn needs_recenter(window: &Range<usize>, len: usize, caret: usize) -> bool {
    if caret < window.start || caret > window.end {
        return true;
    }
    let margin = window.len() / 4;
    (window.start > 0 && caret < window.start + margin)
        || (window.end < len && caret + margin > window.end)
}

/// 창 하나의 글과 줄 위치표.
pub struct AccessText {
    /// 만든 때의 문서 판 (`Buffer::rev`).
    pub rev: u64,
    /// 창의 문서 바이트 범위.
    pub range: Range<usize>,
    /// 창 처음의 문서 바이트 위치 (`range.start`).
    pub base: usize,
    /// 창의 글.
    pub text: String,
    /// 줄마다 시작 (창 안 바이트, UTF-16). 끝에 전체 길이를 하나 더.
    starts8: Vec<usize>,
    starts16: Vec<usize>,
}

impl AccessText {
    /// `range`는 글자 경계여야 한다 ([`window`]가 준 것).
    pub fn new(buffer: &Buffer, range: Range<usize>) -> Self {
        let base = range.start;
        let text = buffer.slice(range.clone());
        let mut starts8 = vec![0];
        let mut starts16 = vec![0];
        let mut u16s = 0;
        for (i, ch) in text.char_indices() {
            u16s += ch.len_utf16();
            // 창이 문서 중간에서 끝나면 마지막 줄바꿈 뒤 빈 줄은 없는 셈.
            if ch == '\n' && (i + 1 < text.len() || range.end == buffer.len()) {
                starts8.push(i + 1);
                starts16.push(u16s);
            }
        }
        starts8.push(text.len());
        starts16.push(u16s);
        Self {
            rev: buffer.rev(),
            range,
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

    /// UTF-16 위치에서 시작하는 글자 묶음(조합형 한글, 이모지 등)의 범위.
    pub fn cluster16(&self, index: usize) -> Range<usize> {
        let at = self.to_doc(index) - self.base;
        let line = self.line_of16(self.to16(self.base + at));
        let from = self.starts8[line];
        let end = self.starts8[line + 1];
        let rest = &self.text[from..end];
        let local = at - from;
        let cluster = super::layout::clusters(rest)
            .find(|c| c.0 <= local && local < c.1)
            .map_or(local..local, |c| c.0..c.1);
        self.to16(self.base + from + cluster.start)..self.to16(self.base + from + cluster.end)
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
        let t = AccessText::new(&buf, 0..buf.len());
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
        assert_eq!(t.cluster16(5), 5..7);
        assert_eq!(t.cluster16(0), 0..1);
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
        let len = buf.len();
        let count = buf.line_count();
        assert_eq!(window(&buf, 0), 0..buf.line_start(SPAN_LINES + 1));
        let mid = buf.line_start(count / 2) + 3;
        let w = window(&buf, mid);
        let line = buf.line_of_offset(mid);
        assert_eq!(
            w,
            buf.line_start(line - SPAN_LINES)..buf.line_start(line + SPAN_LINES + 1)
        );
        assert!(!needs_recenter(&w, len, mid));
        assert!(needs_recenter(&w, len, w.start + 10));
        assert!(needs_recenter(&w, len, w.end + 1));
        assert!(!needs_recenter(&window(&buf, 0), len, 0));
        let t = AccessText::new(&buf, w.clone());
        assert_eq!(t.line_count(), 2 * SPAN_LINES + 1);
        assert_eq!(t.to_doc(t.to16(mid)), mid);
        assert_eq!(t.line_of16(t.to16(mid)), SPAN_LINES);
        // 창 밖 위치는 창 끝으로.
        assert_eq!(t.to16(0), 0);
        assert_eq!(t.to16(len), t.len16());
    }

    #[test]
    fn very_long_line_is_cut_by_bytes() {
        let line = "한a".repeat(WHOLE_LIMIT / 3);
        let buf = Buffer::from_bytes(line.into_bytes());
        let caret = buf.len() / 2;
        let w = window(&buf, caret);
        assert!(w.len() <= 2 * SPAN_BYTES + 3);
        assert!(w.contains(&caret));
        let t = AccessText::new(&buf, w.clone());
        assert_eq!(t.line_count(), 1);
        assert_eq!(t.to_doc(t.to16(w.end)), w.end);
        assert!(!needs_recenter(&w, buf.len(), caret));
        assert!(needs_recenter(&w, buf.len(), w.end - 10));
    }

    #[test]
    fn small_and_empty_documents_are_whole() {
        let empty = Buffer::new();
        let t = AccessText::new(&empty, window(&empty, 0));
        assert_eq!((t.len16(), t.line_count()), (0, 1));
        assert_eq!(t.line_range16(0), 0..0);
        assert_eq!(t.to_doc(0), 0);
        let buf = Buffer::from_bytes(b"a\nb\n".to_vec());
        let t = AccessText::new(&buf, window(&buf, 0));
        assert_eq!(t.line_count(), 3);
        assert_eq!(t.line_range16(2), 4..4);
        assert_eq!(t.line_of16(4), 2);
    }
}
