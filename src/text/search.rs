//! 문서 찾기.
//!
//! 버퍼 조각(piece)을 복사해 이어 붙이지 않고, 조각을 차례로 훑으며 KMP
//! 자동자로 한 바이트씩 맞춰 본다. 조각 경계에 걸친 일치도 찾고, 100 MB
//! 문서에서도 추가 메모리는 찾는 말 길이만큼뿐이다.
//!
//! 찾는 말과 문서가 모두 올바른 UTF-8이므로 바이트 단위 일치는 항상 글자
//! 경계에서 시작하고 끝난다. 대소문자 무시는 지금은 영문(ASCII)만 한다.
//!
//! 정규식은 regex-lite로 찾는다 (선형 시간, 작다). 문서를 통째로 복사하지 않고
//! 줄 경계에 맞춘 1 MB 덩어리씩 앞뒤 글자와 함께 복사해 찾는다. 그래서 `^` `$`
//! `\b`는 맞게 동작하지만, 한 덩어리를 넘는 여러 줄 일치는 찾지 못한다.

use std::ops::Range;

use super::Buffer;
use super::history::Spans;

/// 찾기. 그대로 찾기(KMP)와 정규식 두 가지.
pub struct Searcher {
    /// 찾는 말 (대소문자 무시면 소문자로 바꾼 것). 정규식이면 비어 있다.
    needle: Vec<u8>,
    /// KMP 실패 함수: `fail[i]` = needle[..=i]의 가장 긴 진접두사이자 접미사 길이.
    fail: Vec<usize>,
    case_sensitive: bool,
    regex: Option<regex_lite::Regex>,
}

/// 정규식 덩어리 크기.
const BLOCK: usize = 1 << 20;
/// 덩어리 앞뒤로 더 복사해 보는 글자 (줄이 아주 길 때 `\b` `$` 등을 맞게 보려고).
const CONTEXT: usize = 4096;

impl Searcher {
    /// 빈 말은 찾을 수 없으므로 None.
    pub fn new(needle: &str, case_sensitive: bool) -> Option<Self> {
        if needle.is_empty() {
            return None;
        }
        let needle: Vec<u8> = if case_sensitive {
            needle.as_bytes().to_vec()
        } else {
            needle.bytes().map(|b| b.to_ascii_lowercase()).collect()
        };
        let mut fail = vec![0; needle.len()];
        let mut k = 0;
        for i in 1..needle.len() {
            while k > 0 && needle[i] != needle[k] {
                k = fail[k - 1];
            }
            if needle[i] == needle[k] {
                k += 1;
            }
            fail[i] = k;
        }
        Some(Self {
            needle,
            fail,
            case_sensitive,
            regex: None,
        })
    }

    /// 정규식으로 찾는다. `^` `$`는 줄마다 (\r\n도). 잘못된 식이면 오류 글.
    pub fn regex(pattern: &str, case_sensitive: bool) -> Result<Self, String> {
        if pattern.is_empty() {
            return Err(crate::tr!("찾을 내용이 비어 있습니다", "Nothing to find").into());
        }
        let regex = regex_lite::RegexBuilder::new(pattern)
            .case_insensitive(!case_sensitive)
            .multi_line(true)
            .crlf(true)
            .build()
            .map_err(|e| {
                // 첫 줄만 (regex-lite 오류는 여러 줄로 위치를 그린다).
                let text = e.to_string();
                let last = text.lines().last().unwrap_or("").trim().to_string();
                crate::trf!(
                    "잘못된 정규식: {last}",
                    "Invalid regular expression: {last}"
                )
            })?;
        Ok(Self {
            needle: Vec::new(),
            fail: Vec::new(),
            case_sensitive,
            regex: Some(regex),
        })
    }

    pub fn is_regex(&self) -> bool {
        self.regex.is_some()
    }

    /// 그대로 찾기의 말 길이 (정규식이면 0: 일치마다 다르다).
    pub fn needle_len(&self) -> usize {
        self.needle.len()
    }

    /// `replacement`로 바꾸면 글이 길어질 수 있는지 (가로 폭을 다시 잴지).
    pub fn may_grow(&self, replacement: &str) -> bool {
        self.is_regex() || replacement.len() > self.needle.len()
    }

    /// 찾는 말과 정확히 같은지 (대소문자 설정 반영). 그대로 찾기 전용.
    pub fn is_match(&self, text: &str) -> bool {
        text.len() == self.needle.len()
            && text
                .bytes()
                .zip(&self.needle)
                .all(|(a, &b)| self.fold(a) == b)
    }

    fn fold(&self, b: u8) -> u8 {
        if self.case_sensitive {
            b
        } else {
            b.to_ascii_lowercase()
        }
    }

    /// `range` 안의 겹치지 않는 일치를 앞에서부터 `on_match`에 넘긴다.
    /// `on_match`가 false를 돌려주면 멈춘다.
    pub fn scan(
        &self,
        buffer: &Buffer,
        range: Range<usize>,
        mut on_match: impl FnMut(Range<usize>) -> bool,
    ) {
        let n = self.needle.len();
        let first = self.needle[0];
        let mut state = 0;
        for (base, chunk) in buffer.chunks_in(range) {
            let mut i = 0;
            while i < chunk.len() {
                if state == 0 {
                    // 첫 바이트가 나올 때까지 건너뛴다 (대부분의 시간이 여기서 빨리 지나간다).
                    match chunk[i..].iter().position(|&b| self.fold(b) == first) {
                        Some(skip) => i += skip,
                        None => break,
                    }
                }
                let b = self.fold(chunk[i]);
                while state > 0 && b != self.needle[state] {
                    state = self.fail[state - 1];
                }
                if b == self.needle[state] {
                    state += 1;
                }
                i += 1;
                if state == n {
                    let end = base + i;
                    if !on_match(end - n..end) {
                        return;
                    }
                    state = 0; // 겹치지 않게 처음부터
                }
            }
        }
    }

    /// `from` 뒤의 첫 일치. 없으면 문서 처음부터 다시 찾는다.
    /// 정규식의 빈 일치가 바로 `from`에 있으면 건너뛴다 (같은 자리를 되풀이하지 않게).
    pub fn find_next(&self, buffer: &Buffer, from: usize) -> Option<Range<usize>> {
        self.find_next_by(buffer, from, |_| true)
    }

    /// [`Searcher::find_next`]와 같되 `accept`가 true인 일치만 (한 번 훑으며 고른다).
    pub fn find_next_by(
        &self,
        buffer: &Buffer,
        from: usize,
        mut accept: impl FnMut(&Range<usize>) -> bool,
    ) -> Option<Range<usize>> {
        let len = buffer.len();
        let from = from.min(len);
        if self.is_regex() {
            let ahead = self.first_regex_by(buffer, from..len + 1, len, &mut |m| {
                !(m.is_empty() && m.start == from) && accept(m)
            });
            return ahead.or_else(|| self.first_regex_by(buffer, 0..from, len, &mut accept));
        }
        let ahead = self.first_in_by(buffer, from..len, &mut accept);
        ahead.or_else(|| {
            self.first_in_by(
                buffer,
                0..(from + self.needle_len() - 1).min(len),
                &mut accept,
            )
        })
    }

    /// `before` 앞에서 끝나는 마지막 일치. 없으면 문서 끝에서부터 다시 찾는다.
    pub fn find_prev(&self, buffer: &Buffer, before: usize) -> Option<Range<usize>> {
        let before = before.min(buffer.len());
        if self.is_regex() {
            let len = buffer.len();
            let behind = self.last_regex_by(buffer, 0..before, before, &mut |_| true);
            return behind.or_else(|| self.last_regex_by(buffer, 0..len + 1, len, &mut |_| true));
        }
        self.last_in(buffer, 0..before).or_else(|| {
            self.last_in(
                buffer,
                before.saturating_sub(self.needle_len() - 1)..buffer.len(),
            )
        })
    }

    /// `pos`보다 앞에서 시작하는 마지막 일치 (끝은 `pos`를 넘어도 된다).
    /// 없으면 문서 끝에서부터 다시 찾는다 (vi의 `?`·`N`).
    pub fn find_prev_start(&self, buffer: &Buffer, pos: usize) -> Option<Range<usize>> {
        self.find_prev_start_by(buffer, pos, |_| true)
    }

    /// [`Searcher::find_prev_start`]와 같되 `accept`가 true인 일치만.
    pub fn find_prev_start_by(
        &self,
        buffer: &Buffer,
        pos: usize,
        mut accept: impl FnMut(&Range<usize>) -> bool,
    ) -> Option<Range<usize>> {
        let len = buffer.len();
        let pos = pos.min(len);
        if self.is_regex() {
            let behind = self.last_regex_by(buffer, 0..pos, len, &mut accept);
            return behind.or_else(|| self.last_regex_by(buffer, 0..len + 1, len, &mut accept));
        }
        let end = (pos + self.needle_len() - 1).min(len);
        let behind = self.last_in_by(buffer, 0..end, &mut accept);
        behind.or_else(|| self.last_in_by(buffer, 0..len, &mut accept))
    }

    pub fn find_all(&self, buffer: &Buffer) -> Vec<Range<usize>> {
        let mut all = Vec::new();
        self.each(buffer, 0..buffer.len(), |m| {
            all.push(m);
            true
        });
        all
    }

    /// `range` 안의 겹치지 않는 일치를 앞에서부터 넘긴다. false를 돌려주면 멈춘다.
    pub fn each(
        &self,
        buffer: &Buffer,
        range: Range<usize>,
        mut on_match: impl FnMut(Range<usize>) -> bool,
    ) {
        match &self.regex {
            Some(re) => regex_scan(
                re,
                buffer,
                range.start..range.end + 1,
                range.end,
                |_, m, _| on_match(m),
            ),
            None => self.scan(buffer, range, on_match),
        }
    }

    /// 일치마다 (구간, 바꿀 글): 시작이 `starts` 안(끝 포함)이고 끝이 `end_limit`을
    /// 넘지 않는 것. 정규식이면 `$1` `${이름}` `$0`을 펼치고, `unescape`면 `\n` `\t` `\\`도
    /// 글자로 바꾼다. 그대로 찾기면 `replacement` 그대로.
    pub fn replacements(
        &self,
        buffer: &Buffer,
        starts: Range<usize>,
        end_limit: usize,
        replacement: &str,
        unescape_text: bool,
    ) -> Spans {
        let mut out = Spans::default();
        match &self.regex {
            Some(re) => {
                let template = if unescape_text {
                    unescape(replacement)
                } else {
                    replacement.to_string()
                };
                let mut expanded = String::new();
                regex_scan(
                    re,
                    buffer,
                    starts.start..starts.end + 1,
                    end_limit,
                    |text, m, base| {
                        expanded.clear();
                        if let Some(caps) = re.captures_at(text, m.start - base) {
                            caps.expand(&template, &mut expanded);
                        }
                        out.push(m, &expanded);
                        true
                    },
                );
            }
            None => self.scan(buffer, starts.start..end_limit, |m| {
                out.push(m, replacement);
                true
            }),
        }
        out
    }

    /// `range`가 바로 일치하는 곳이면 바꿀 글 (바꾸기 버튼: 선택이 일치인지 볼 때).
    pub fn replacement_at(
        &self,
        buffer: &Buffer,
        range: Range<usize>,
        replacement: &str,
    ) -> Option<String> {
        match &self.regex {
            Some(re) => {
                let template = unescape(replacement);
                let mut found = None;
                regex_scan(
                    re,
                    buffer,
                    range.start..range.start + 1,
                    buffer.len(),
                    |text, m, base| {
                        if m == range {
                            found = Some(expand(re, text, m.start - base, &template));
                        }
                        false
                    },
                );
                found
            }
            None => self
                .is_match(&buffer.slice(range))
                .then(|| replacement.to_string()),
        }
    }

    fn last_in(&self, buffer: &Buffer, range: Range<usize>) -> Option<Range<usize>> {
        let mut found = None;
        self.scan(buffer, range, |m| {
            found = Some(m);
            true
        });
        found
    }

    fn first_in_by(
        &self,
        buffer: &Buffer,
        range: Range<usize>,
        accept: &mut dyn FnMut(&Range<usize>) -> bool,
    ) -> Option<Range<usize>> {
        let mut found = None;
        self.scan(buffer, range, |m| {
            if accept(&m) {
                found = Some(m);
                return false;
            }
            true
        });
        found
    }

    fn last_in_by(
        &self,
        buffer: &Buffer,
        range: Range<usize>,
        accept: &mut dyn FnMut(&Range<usize>) -> bool,
    ) -> Option<Range<usize>> {
        let mut found = None;
        self.scan(buffer, range, |m| {
            if accept(&m) {
                found = Some(m);
            }
            true
        });
        found
    }

    /// 시작이 `starts` 안이고 끝이 `end_limit`을 넘지 않는 첫 정규식 일치 (`accept`인 것).
    fn first_regex_by(
        &self,
        buffer: &Buffer,
        starts: Range<usize>,
        end_limit: usize,
        accept: &mut dyn FnMut(&Range<usize>) -> bool,
    ) -> Option<Range<usize>> {
        let re = self.regex.as_ref()?;
        let mut found = None;
        regex_scan(re, buffer, starts, end_limit, |_, m, _| {
            if accept(&m) {
                found = Some(m);
                return false;
            }
            true
        });
        found
    }

    /// 시작이 `starts` 안이고 끝이 `end_limit`을 넘지 않는 마지막 정규식 일치 (`accept`인 것).
    /// 뒤에서부터 덩어리씩 본다 (문서 끝 근처에서 처음부터 훑지 않게).
    fn last_regex_by(
        &self,
        buffer: &Buffer,
        starts: Range<usize>,
        end_limit: usize,
        accept: &mut dyn FnMut(&Range<usize>) -> bool,
    ) -> Option<Range<usize>> {
        let re = self.regex.as_ref()?;
        let mut hi = starts.end.min(buffer.len() + 1);
        while hi > starts.start {
            let lo = hi.saturating_sub(BLOCK).max(starts.start);
            let lo = prev_boundary(buffer, lo).max(starts.start);
            let mut found = None;
            regex_scan(re, buffer, lo..hi, end_limit, |_, m, _| {
                if accept(&m) {
                    found = Some(m);
                }
                true
            });
            if found.is_some() {
                return found;
            }
            hi = lo;
        }
        None
    }
}

/// 정규식 일치를 앞에서부터 찾는다: 시작이 `starts` 안(문서 끝의 빈 일치를 위해
/// `starts.end`는 문서 길이 + 1까지 된다)이고 끝이 `end_limit` 이하인 것.
/// `on_match(덩어리 글, 일치 구간, 덩어리 시작 위치)`가 false면 멈춘다.
fn regex_scan(
    re: &regex_lite::Regex,
    buffer: &Buffer,
    starts: Range<usize>,
    end_limit: usize,
    mut on_match: impl FnMut(&str, Range<usize>, usize) -> bool,
) {
    let len = buffer.len();
    let end_limit = end_limit.min(len);
    let mut start = starts.start.min(len);
    let stop = starts.end.min(len + 1);
    // 앞 일치의 끝 (겹치지 않게, 빈 일치가 바로 뒤에 붙지 않게).
    let mut last_end: Option<usize> = None;
    while start < stop {
        // 덩어리 끝은 글자 경계에 맞춘다 (한글 글자 가운데서 다음 덩어리를 시작하지 않게).
        let block_end = if start + BLOCK >= stop {
            stop
        } else {
            next_boundary_at_or_after(buffer, start + BLOCK).min(stop)
        };
        // 앞뒤 글자: 앞은 줄 처음이나 CONTEXT까지, 뒤는 줄 끝(줄바꿈 포함)이나 CONTEXT까지.
        let line_start = buffer.line_start(buffer.line_of_offset(start));
        let base = prev_boundary(buffer, start.saturating_sub(CONTEXT).max(line_start));
        let probe = block_end.min(len);
        let line = buffer.line_of_offset(probe);
        let line_end = if line + 1 < buffer.line_count() {
            buffer.line_start(line + 1)
        } else {
            len
        };
        let ctx_end = next_boundary_at_or_after(buffer, line_end.min(probe + CONTEXT).max(probe));
        // 덩어리 끝이 줄 끝이나 문서 끝이 아니면, 거기에 닿은 일치는 잘린 것일 수 있다.
        let cut = ctx_end < line_end;
        let text = buffer.slice(base..ctx_end);
        let mut pos = start - base;
        let mut next_start = block_end;
        loop {
            if pos > text.len() {
                break;
            }
            let Some(m) = re.find_at(&text, pos) else {
                break;
            };
            let (ms, me) = (base + m.start(), base + m.end());
            if ms >= block_end {
                break;
            }
            if cut && m.end() == text.len() && ms > start {
                // 잘렸을 수 있다: 다음 덩어리를 이 일치 자리에서 다시 시작한다.
                next_start = ms;
                break;
            }
            pos = if m.start() == m.end() {
                m.end() + text[m.end()..].chars().next().map_or(1, char::len_utf8)
            } else {
                m.end()
            };
            let touching_empty = m.start() == m.end() && last_end == Some(ms);
            // \r\n 사이에서 시작하거나 끝나는 일치는 버린다 (줄바꿈을 반만 지우지 않게).
            let bytes = text.as_bytes();
            let inside_crlf =
                |i: usize| i > 0 && i < bytes.len() && bytes[i - 1] == b'\r' && bytes[i] == b'\n';
            if inside_crlf(m.start()) || inside_crlf(m.end()) {
                continue;
            }
            if me > end_limit || touching_empty {
                if me > end_limit && ms >= end_limit {
                    return;
                }
                continue;
            }
            last_end = Some(me);
            if !on_match(&text, ms..me, base) {
                return;
            }
        }
        start = match last_end {
            Some(e) if e > next_start => e,
            _ => next_start,
        };
    }
}

/// 바꿀 글의 `\n` `\t` `\\`를 글자로 (정규식 모드).
fn unescape(template: &str) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `text`의 `at`에서 시작하는 일치로 `$1` 등을 펼친다.
fn expand(re: &regex_lite::Regex, text: &str, at: usize, template: &str) -> String {
    let mut out = String::new();
    if let Some(caps) = re.captures_at(text, at) {
        caps.expand(template, &mut out);
    }
    out
}

fn prev_boundary(buffer: &Buffer, mut at: usize) -> usize {
    at = at.min(buffer.len());
    while at > 0 && !buffer.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn next_boundary_at_or_after(buffer: &Buffer, mut at: usize) -> usize {
    at = at.min(buffer.len());
    while at < buffer.len() && !buffer.is_char_boundary(at) {
        at += 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 여러 조각으로 나뉜 버퍼 (조각 경계에 걸친 일치를 시험하려고).
    fn fragmented(text: &str) -> Buffer {
        let mut buffer = Buffer::new();
        // 한 글자씩 앞에 끼워 넣으면 조각이 잘게 나뉜다.
        let chars: Vec<char> = text.chars().collect();
        for ch in chars.iter().rev() {
            buffer.insert(0, &ch.to_string());
        }
        assert_eq!(buffer.text(), text);
        buffer
    }

    fn naive(hay: &str, needle: &str) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(i) = hay[from..].find(needle) {
            out.push(from + i..from + i + needle.len());
            from += i + needle.len();
        }
        out
    }

    #[test]
    fn finds_across_piece_boundaries() {
        let text = "가나다 abcabcab 가나 aab aaab 끝가나";
        let buffer = fragmented(text);
        for needle in ["가나", "abcab", "aab", "a", "끝가나", "없음"] {
            let s = Searcher::new(needle, true).unwrap();
            assert_eq!(
                s.find_all(&buffer),
                naive(text, needle),
                "needle {needle:?}"
            );
        }
    }

    #[test]
    fn next_and_prev_wrap_around() {
        let buffer = Buffer::from_bytes(b"x foo y foo z".to_vec());
        let s = Searcher::new("foo", true).unwrap();
        assert_eq!(s.find_next(&buffer, 0), Some(2..5));
        assert_eq!(s.find_next(&buffer, 5), Some(8..11));
        assert_eq!(s.find_next(&buffer, 11), Some(2..5)); // 처음으로 돌아감
        assert_eq!(s.find_prev(&buffer, 8), Some(2..5));
        assert_eq!(s.find_prev(&buffer, 2), Some(8..11)); // 끝으로 돌아감
        assert_eq!(s.find_prev(&buffer, 13), Some(8..11));
    }

    #[test]
    fn wrap_finds_match_overlapping_start_position() {
        // 커서가 일치 한가운데 있을 때도 돌아서 그 일치를 찾는다.
        let buffer = Buffer::from_bytes(b"foo".to_vec());
        let s = Searcher::new("foo", true).unwrap();
        assert_eq!(s.find_next(&buffer, 1), Some(0..3));
        assert_eq!(s.find_prev(&buffer, 2), Some(0..3));
    }

    #[test]
    fn case_insensitive_ascii() {
        let buffer = Buffer::from_bytes("Hello HELLO hello 한글".as_bytes().to_vec());
        let s = Searcher::new("hello", false).unwrap();
        assert_eq!(s.find_all(&buffer).len(), 3);
        assert!(s.is_match("HeLLo"));
        let s = Searcher::new("hello", true).unwrap();
        assert_eq!(s.find_all(&buffer), vec![12..17]);
        assert!(!s.is_match("Hello"));
    }

    #[test]
    fn empty_needle_is_rejected() {
        assert!(Searcher::new("", true).is_none());
    }

    fn rx(p: &str) -> Searcher {
        Searcher::regex(p, true).unwrap()
    }

    #[test]
    fn regex_find_next_prev_and_wrap() {
        let buffer = fragmented("ab12 cd345\nx9 한글7");
        let s = rx(r"\d+");
        assert_eq!(s.find_all(&buffer), vec![2..4, 7..10, 12..13, 20..21]);
        assert_eq!(s.find_next(&buffer, 4), Some(7..10));
        assert_eq!(s.find_next(&buffer, 21), Some(2..4)); // 처음으로
        assert_eq!(s.find_prev(&buffer, 7), Some(2..4));
        assert_eq!(s.find_prev(&buffer, 2), Some(20..21)); // 끝으로
        assert_eq!(s.find_prev_start(&buffer, 8), Some(7..10));
        // ^ $ 는 줄마다, \r\n 도
        let buffer = Buffer::from_bytes(b"foo\r\nbar foo\r\nfoo".to_vec());
        assert_eq!(rx("^foo").find_all(&buffer), vec![0..3, 14..17]);
        assert_eq!(rx("foo$").find_all(&buffer), vec![0..3, 9..12, 14..17]);
        // 커서가 줄 가운데여도 ^ 를 거기서 맞추지 않는다
        assert_eq!(rx("^bar").find_next(&buffer, 6), Some(5..8));
        assert_eq!(rx("^ar").find_next(&buffer, 6), None);
        // 대소문자
        let s = Searcher::regex("FOO", false).unwrap();
        assert_eq!(s.find_all(&buffer).len(), 3);
        assert!(Searcher::regex("(", true).is_err());
        assert!(Searcher::regex("", true).is_err());
    }

    #[test]
    fn regex_empty_matches_advance() {
        let buffer = Buffer::from_bytes(b"ab\n\ncd".to_vec());
        let s = rx("^");
        assert_eq!(s.find_all(&buffer), vec![0..0, 3..3, 4..4]);
        // 빈 일치에서 다음 찾기는 같은 자리에 머물지 않는다
        assert_eq!(s.find_next(&buffer, 0), Some(3..3));
        assert_eq!(s.find_next(&buffer, 4), Some(0..0));
        let s = rx("$");
        assert_eq!(s.find_all(&buffer), vec![2..2, 3..3, 6..6]);
        // a* 는 겹치지 않고, 앞 일치 바로 뒤의 빈 일치는 없다
        let buffer = Buffer::from_bytes(b"baab".to_vec());
        assert_eq!(rx("a*").find_all(&buffer), vec![0..0, 1..3, 4..4]);
    }

    #[test]
    fn regex_replacements_expand_groups() {
        let buffer = Buffer::from_bytes("이름: 홍길동, 나이: 30\nkey=value".as_bytes().to_vec());
        let s = rx(r"(\w+)=(\w+)");
        let plan = s.replacements(
            &buffer,
            0..buffer.len(),
            buffer.len(),
            r"$2=$1\t\\$0\n",
            true,
        );
        assert_eq!(plan.len(), 1);
        assert_eq!(plan.inserted(0), "value=key\t\\key=value\n");
        let s = rx(r"(?<n>\d+)");
        let plan = s.replacements(&buffer, 0..buffer.len(), buffer.len(), "[${n}]", true);
        assert_eq!(plan.inserted(0), "[30]");
        // 선택이 바로 일치일 때만
        let at = buffer.text().find("key").unwrap();
        let s = rx(r"(\w+)=(\w+)");
        assert_eq!(
            s.replacement_at(&buffer, at..at + 9, "$2"),
            Some("value".to_string())
        );
        assert_eq!(s.replacement_at(&buffer, at..at + 3, "$2"), None);
    }

    #[test]
    fn regex_across_blocks_and_long_lines() {
        // 덩어리 경계(1 MB)에 걸친 일치, 한 줄이 아주 긴 경우도 빠짐없이
        let mut text = String::new();
        let mut expected = Vec::new();
        while text.len() < 3 * BLOCK {
            text.push_str(&"x".repeat(997));
            expected.push(text.len()..text.len() + 6);
            text.push_str("needle");
        }
        let buffer = Buffer::from_bytes(text.clone().into_bytes());
        let s = rx("needle");
        assert_eq!(s.find_all(&buffer), expected);
        // 덩어리 끝에서 잘릴 뻔한 긴 일치
        let s = rx("x+needle");
        assert_eq!(s.find_all(&buffer).len(), expected.len());
        assert_eq!(
            s.find_prev(&buffer, buffer.len()).map(|m| m.end),
            Some(expected.last().unwrap().end)
        );
        // $ 는 진짜 줄 끝에서만
        let s = rx("needle$");
        assert_eq!(
            s.find_all(&buffer),
            vec![expected.last().unwrap().clone()]
                .into_iter()
                .filter(|m| m.end == buffer.len())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn regex_matches_whole_text_search() {
        // 덩어리로 찾은 결과 = 문서 전체를 한 번에 찾은 결과
        let texts = [
            "",
            "a\nb\r\n\r\nccc",
            "가나 다라\n마바 사아\n",
            "x  y\tz\n\n  end",
            "aaa\nbab\n",
        ];
        let pats = [
            r"\w+",
            "^",
            "$",
            r"\s*",
            "a*",
            r"^\s*$",
            r"\b",
            "가|다라",
            r"(?s).",
            r"\n",
        ];
        for t in texts {
            let buffer = fragmented(t);
            for p in pats {
                let re = regex_lite::RegexBuilder::new(p)
                    .multi_line(true)
                    .crlf(true)
                    .build()
                    .unwrap();
                // \r\n 사이에 걸치는 일치는 일부러 버린다.
                let inside = |i: usize| i > 0 && t.as_bytes()[i - 1..].starts_with(b"\r\n");
                let want: Vec<Range<usize>> = re
                    .find_iter(t)
                    .map(|m| m.range())
                    .filter(|m| !inside(m.start) && !inside(m.end))
                    .collect();
                assert_eq!(rx(p).find_all(&buffer), want, "text {t:?} pattern {p:?}");
            }
        }
    }

    #[test]
    fn regex_blocks_end_on_char_boundaries() {
        // 1 MB 덩어리 끝이 한글 글자 가운데에 걸려도 (빈 일치도) 멈추지 않고 다 찾는다
        let line = "한글 문서 가나다 x\n";
        let text = line.repeat(60_000);
        let buffer = Buffer::from_bytes(text.clone().into_bytes());
        for p in ["x*", r"\s*", "x"] {
            let re = regex_lite::RegexBuilder::new(p)
                .multi_line(true)
                .build()
                .unwrap();
            let want: Vec<Range<usize>> = re.find_iter(&text).map(|m| m.range()).collect();
            assert_eq!(rx(p).find_all(&buffer), want, "{p}");
        }
    }
}
