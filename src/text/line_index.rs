//! 덧붙이기 전용 바이트 버퍼의 성긴(sparse) 줄바꿈 색인.
//!
//! `\n`을 [`STRIDE`]개마다 하나씩 그 위치를 기억한다. 줄바꿈이 200만 개인
//! 파일이라도 색인은 약 250 KB이고, "앞에 줄바꿈이 몇 개인가"와 "n번째
//! 줄바꿈은 어디인가"를 이진 탐색 + 최대 [`STRIDE`]줄 훑기로 답한다.

/// 몇 개의 줄바꿈마다 위치를 기록할지.
const STRIDE: usize = 64;

#[derive(Debug, Default)]
pub struct LineIndex {
    /// `checkpoints[i]` = (i * STRIDE)번째 줄바꿈의 위치.
    checkpoints: Vec<usize>,
    /// 지금까지 본 줄바꿈 개수.
    count: usize,
    /// 지금까지 끝난 줄 중 가장 긴 줄의 바이트 길이, 마지막 줄이 시작한 위치.
    longest: usize,
    last_line_start: usize,
}

impl LineIndex {
    pub fn new(bytes: &[u8]) -> Self {
        let mut index = Self::default();
        index.extend(0, bytes);
        index
    }

    /// 버퍼 끝(`base` 위치)에 덧붙인 바이트를 색인에 반영하고, 그 안의 줄바꿈 수를 돌려준다.
    pub fn extend(&mut self, base: usize, bytes: &[u8]) -> usize {
        let before = self.count;
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                let pos = base + i;
                if self.count.is_multiple_of(STRIDE) {
                    self.checkpoints.push(pos);
                }
                self.count += 1;
                self.longest = self.longest.max(pos - self.last_line_start);
                self.last_line_start = pos + 1;
            }
        }
        self.count - before
    }

    /// 가장 긴 줄의 바이트 길이 (`\n` 제외). `len`은 버퍼 전체 길이.
    pub fn longest_line(&self, len: usize) -> usize {
        self.longest.max(len - self.last_line_start)
    }

    /// `buf[..offset]` 안의 줄바꿈 개수.
    pub fn rank(&self, buf: &[u8], offset: usize) -> usize {
        let i = self.checkpoints.partition_point(|&p| p < offset);
        if i == 0 {
            return count_newlines(&buf[..offset]);
        }
        let cp = self.checkpoints[i - 1];
        (i - 1) * STRIDE + count_newlines(&buf[cp..offset])
    }

    /// `n`번째(0부터) 줄바꿈의 위치.
    pub fn nth(&self, buf: &[u8], n: usize) -> usize {
        assert!(n < self.count, "줄바꿈 {n}번은 없음 (총 {})", self.count);
        let cp = self.checkpoints[n / STRIDE];
        let mut skip = n % STRIDE;
        for (i, &b) in buf[cp..].iter().enumerate() {
            if b == b'\n' {
                if skip == 0 {
                    return cp + i;
                }
                skip -= 1;
            }
        }
        unreachable!("색인이 버퍼 내용과 다름");
    }
}

pub fn count_newlines(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&b| b == b'\n').count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_and_nth_match_naive() {
        // 줄 길이가 들쭉날쭉한 문서를 STRIDE보다 훨씬 많은 줄로 만든다.
        let mut text = Vec::new();
        for i in 0..1000 {
            text.extend(std::iter::repeat_n(b'x', i % 7));
            text.push(b'\n');
        }
        // 덧붙이기를 나눠서 해도 같아야 한다.
        let mut index = LineIndex::default();
        index.extend(0, &text[..1234]);
        index.extend(1234, &text[1234..]);

        let positions: Vec<usize> = (0..text.len()).filter(|&i| text[i] == b'\n').collect();
        for (n, &pos) in positions.iter().enumerate() {
            assert_eq!(index.nth(&text, n), pos);
        }
        for offset in 0..=text.len() {
            assert_eq!(index.rank(&text, offset), count_newlines(&text[..offset]));
        }
        assert_eq!(index.longest_line(text.len()), 6);
    }

    #[test]
    fn longest_line_counts_last_line_without_newline() {
        let text = b"ab\nabcdef";
        assert_eq!(LineIndex::new(text).longest_line(text.len()), 6);
        assert_eq!(LineIndex::new(b"").longest_line(0), 0);
    }
}
