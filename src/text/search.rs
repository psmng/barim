//! 문서 찾기.
//!
//! 버퍼 조각(piece)을 복사해 이어 붙이지 않고, 조각을 차례로 훑으며 KMP
//! 자동자로 한 바이트씩 맞춰 본다. 조각 경계에 걸친 일치도 찾고, 100 MB
//! 문서에서도 추가 메모리는 찾는 말 길이만큼뿐이다.
//!
//! 찾는 말과 문서가 모두 올바른 UTF-8이므로 바이트 단위 일치는 항상 글자
//! 경계에서 시작하고 끝난다. 대소문자 무시는 지금은 영문(ASCII)만 한다.

use std::ops::Range;

use super::Buffer;

pub struct Searcher {
    /// 찾는 말 (대소문자 무시면 소문자로 바꾼 것).
    needle: Vec<u8>,
    /// KMP 실패 함수: `fail[i]` = needle[..=i]의 가장 긴 진접두사이자 접미사 길이.
    fail: Vec<usize>,
    case_sensitive: bool,
}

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
        })
    }

    pub fn needle_len(&self) -> usize {
        self.needle.len()
    }

    /// 찾는 말과 정확히 같은지 (대소문자 설정 반영).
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
    pub fn find_next(&self, buffer: &Buffer, from: usize) -> Option<Range<usize>> {
        self.first_in(buffer, from..buffer.len())
            .or_else(|| self.first_in(buffer, 0..(from + self.needle_len() - 1).min(buffer.len())))
    }

    /// `before` 앞에서 끝나는 마지막 일치. 없으면 문서 끝에서부터 다시 찾는다.
    pub fn find_prev(&self, buffer: &Buffer, before: usize) -> Option<Range<usize>> {
        self.last_in(buffer, 0..before).or_else(|| {
            self.last_in(
                buffer,
                before.saturating_sub(self.needle_len() - 1)..buffer.len(),
            )
        })
    }

    pub fn find_all(&self, buffer: &Buffer) -> Vec<Range<usize>> {
        let mut all = Vec::new();
        self.scan(buffer, 0..buffer.len(), |m| {
            all.push(m);
            true
        });
        all
    }

    fn first_in(&self, buffer: &Buffer, range: Range<usize>) -> Option<Range<usize>> {
        let mut found = None;
        self.scan(buffer, range, |m| {
            found = Some(m);
            false
        });
        found
    }

    fn last_in(&self, buffer: &Buffer, range: Range<usize>) -> Option<Range<usize>> {
        let mut found = None;
        self.scan(buffer, range, |m| {
            found = Some(m);
            true
        });
        found
    }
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
}
