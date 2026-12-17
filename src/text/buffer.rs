//! 피스테이블(piece table) 텍스트 버퍼.
//!
//! 원본 파일 내용(`original`)은 절대 바꾸지 않고, 새로 입력한 글자는
//! 덧붙이기 전용 버퍼(`added`)에 쌓는다. 문서는 두 버퍼의 구간(piece)을
//! 순서대로 이어 붙인 것이다. 그래서 큰 파일을 열어도 복사가 없고,
//! 편집 비용은 문서 크기가 아니라 piece 개수에 비례한다.
//!
//! - 모든 위치는 UTF-8 바이트 오프셋이며, 글자 경계여야 한다.
//! - 줄은 `\n`으로 나눈다. `\r\n`의 `\r`은 그리기 단계에서 처리한다.
//! - 각 piece는 안에 든 `\n` 개수를 기억해서 줄 번호 → 오프셋 변환이
//!   piece 개수만큼만 걸린다. piece 안에서는 버퍼별 줄바꿈 색인
//!   ([`LineIndex`])으로 찾아서 거대한 piece도 처음부터 훑지 않는다.

use std::ops::{Deref, Range};

use super::line_index::{LineIndex, count_newlines};
#[cfg(unix)]
use super::mapped::Mapping;

/// 원본 내용: 읽어 들인 바이트, 또는 메모리에 연결한 파일 (큰 UTF-8 파일).
#[derive(Debug)]
enum Original {
    Owned(Vec<u8>),
    #[cfg(unix)]
    Mapped(Mapping),
}

impl Default for Original {
    fn default() -> Self {
        Self::Owned(Vec::new())
    }
}

impl Deref for Original {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Owned(bytes) => bytes,
            #[cfg(unix)]
            Self::Mapped(map) => map,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Original,
    Added,
}

#[derive(Debug, Clone, Copy)]
struct Piece {
    source: Source,
    start: usize,
    len: usize,
    /// 이 구간 안의 `\n` 개수.
    newlines: usize,
}

#[derive(Debug, Default)]
pub struct Buffer {
    original: Original,
    added: Vec<u8>,
    original_lines: LineIndex,
    added_lines: LineIndex,
    pieces: Vec<Piece>,
    /// piece마다 그 piece 끝까지의 (바이트 수, 줄바꿈 수) 누적값. 위치나 줄로
    /// piece를 이분 탐색하므로, piece가 수십만 개여도 찾기가 빠르다.
    ends: Vec<(usize, usize)>,
    len: usize,
    newlines: usize,
    /// 마지막으로 물어본 뒤 고친 곳 중 가장 앞 위치 (구문 강조 기억을 버릴 곳).
    changed_from: Option<usize>,
    /// 마지막으로 물어본 뒤 고친 범위: (가장 앞 위치, 고치지 않은 끝부분 바이트 수).
    /// 자동 줄바꿈이 바뀐 줄만 다시 세는 데 쓴다.
    edit_span: Option<(usize, usize)>,
    /// 판 번호: 만들거나 고칠 때마다 새 번호를 받는다. 다른 버퍼와도 겹치지 않아서
    /// (프로세스 안에서) 같은 번호면 같은 내용이다. 센 것을 기억해 둘 때 쓴다.
    rev: u64,
}

/// 새 판 번호 (프로세스 안에서 겹치지 않는다).
fn next_rev() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// piece가 이보다 많아지면 `replace_many`가 문서를 한 덩어리로 다시 만든다.
/// 찾기는 이분 탐색이라 piece가 많아도 빠르지만, 편집 한 번마다 누적값을
/// 고치는 비용과 메모리(piece당 48바이트)는 piece 수에 비례한다.
#[cfg(not(test))]
const COMPACT_PIECES: usize = 1 << 20;
/// 시험에서는 작게 잡아 합치기와 piece가 많은 상태를 둘 다 빨리 시험한다.
#[cfg(test)]
const COMPACT_PIECES: usize = 8192;

/// `replace_many`가 훑는 위치: `old[piece]`의 `inner` 바이트째 = 문서의 `pos`.
#[derive(Default)]
struct Sweep {
    piece: usize,
    inner: usize,
    pos: usize,
}

/// piece를 덧붙인다. 같은 버퍼에서 바로 이어지면 앞 piece를 늘린다.
fn push_piece(out: &mut Vec<Piece>, piece: Piece) {
    if let Some(last) = out.last_mut()
        && last.source == piece.source
        && last.start + last.len == piece.start
    {
        last.len += piece.len;
        last.newlines += piece.newlines;
        return;
    }
    out.push(piece);
}

/// UTF-8 이어지는 바이트(10xxxxxx)인지.
fn is_continuation(b: u8) -> bool {
    b & 0b1100_0000 == 0b1000_0000
}

impl Buffer {
    pub fn new() -> Self {
        Self::from_bytes(Vec::new())
    }

    /// 파일 내용으로 버퍼를 만든다. 내용은 복사하지 않고 소유권만 넘겨받는다.
    pub fn from_bytes(original: Vec<u8>) -> Self {
        Self::from_original(Original::Owned(original))
    }

    /// 메모리에 연결한 파일 내용으로 버퍼를 만든다. 복사하지 않는다.
    /// 내용은 유효한 UTF-8이어야 한다.
    #[cfg(unix)]
    pub fn from_mapping(map: Mapping) -> Self {
        debug_assert!(std::str::from_utf8(&map).is_ok());
        Self::from_original(Original::Mapped(map))
    }

    fn from_original(original: Original) -> Self {
        let len = original.len();
        let original_lines = LineIndex::new(&original);
        let newlines = original_lines.rank(&original, len);
        let pieces = if len == 0 {
            Vec::new()
        } else {
            vec![Piece {
                source: Source::Original,
                start: 0,
                len,
                newlines,
            }]
        };
        let mut buffer = Self {
            original,
            added: Vec::new(),
            original_lines,
            added_lines: LineIndex::default(),
            pieces,
            ends: Vec::new(),
            len,
            newlines,
            changed_from: None,
            edit_span: None,
            rev: next_rev(),
        };
        buffer.reindex_from(0);
        buffer
    }

    /// `from`번째 piece부터 누적값을 다시 계산한다.
    fn reindex_from(&mut self, from: usize) {
        self.ends.truncate(from);
        let (mut bytes, mut lines) = self.ends.last().copied().unwrap_or((0, 0));
        self.ends.reserve(self.pieces.len() - from);
        for p in &self.pieces[from..] {
            bytes += p.len;
            lines += p.newlines;
            self.ends.push((bytes, lines));
        }
    }

    /// `i`번째 piece가 시작하는 (문서 위치, 앞선 줄바꿈 수).
    fn piece_start(&self, i: usize) -> (usize, usize) {
        if i == 0 { (0, 0) } else { self.ends[i - 1] }
    }

    /// 원본을 메모리에 연결해 두었는지 (진단·시험용).
    pub fn is_mapped(&self) -> bool {
        #[cfg(unix)]
        if let Original::Mapped(_) = self.original {
            return true;
        }
        false
    }

    /// 문서 전체 바이트 길이.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 원본 파일에서 가장 긴 줄의 바이트 길이. 파일을 열 때 줄 색인과 함께
    /// 구해 두므로 공짜다. 편집으로 늘어난 줄은 반영하지 않는 어림값.
    pub fn longest_original_line(&self) -> usize {
        self.original_lines.longest_line(self.original.len())
    }

    /// 지금 문서에서 가장 긴 줄의 바이트 수. 문서 전체를 훑으므로 모두 바꾸기처럼
    /// 드문 일 뒤에만 쓴다.
    pub fn longest_line(&self) -> usize {
        let (mut longest, mut current) = (0, 0);
        for chunk in self.chunks() {
            let mut rest = chunk;
            while let Some(i) = rest.iter().position(|&b| b == b'\n') {
                longest = longest.max(current + i);
                current = 0;
                rest = &rest[i + 1..];
            }
            current += rest.len();
        }
        longest.max(current)
    }

    /// 줄 수. 빈 문서도 1줄이고, 마지막 `\n` 뒤에도 빈 줄이 하나 있다.
    pub fn line_count(&self) -> usize {
        self.newlines + 1
    }

    fn source(&self, source: Source) -> (&[u8], &LineIndex) {
        match source {
            Source::Original => (&self.original, &self.original_lines),
            Source::Added => (&self.added, &self.added_lines),
        }
    }

    fn piece_bytes(&self, p: &Piece) -> &[u8] {
        &self.source(p.source).0[p.start..p.start + p.len]
    }

    /// piece 시작부터 `inner` 바이트 안의 줄바꿈 개수.
    fn newlines_in_prefix(&self, p: &Piece, inner: usize) -> usize {
        let (buf, index) = self.source(p.source);
        index.rank(buf, p.start + inner) - index.rank(buf, p.start)
    }

    /// 문서 순서대로 바이트 조각을 돌려준다. 그리기·저장은 이걸로 복사 없이 한다.
    pub fn chunks(&self) -> impl Iterator<Item = &[u8]> {
        self.pieces.iter().map(|p| self.piece_bytes(p))
    }

    /// `range`에 걸친 바이트 조각을 (문서 위치, 조각) 쌍으로 차례로 돌려준다. 복사 없음.
    pub fn chunks_in(&self, range: Range<usize>) -> impl Iterator<Item = (usize, &[u8])> {
        let first = self.locate(range.start).0;
        let mut pos = self.piece_start(first).0;
        self.pieces[first..]
            .iter()
            .map(|p| self.piece_bytes(p))
            .map_while(move |c| {
                let (cs, ce) = (pos, pos + c.len());
                pos = ce;
                (cs < range.end).then_some((cs, ce, c))
            })
            .filter_map(move |(cs, ce, c)| {
                if ce <= range.start {
                    return None;
                }
                let a = range.start.max(cs);
                let b = range.end.min(ce);
                Some((a, &c[a - cs..b - cs]))
            })
    }

    /// 문서 전체를 String으로. 테스트와 작은 문서용.
    pub fn text(&self) -> String {
        let mut out = Vec::with_capacity(self.len);
        for c in self.chunks() {
            out.extend_from_slice(c);
        }
        String::from_utf8(out).expect("버퍼는 항상 유효한 UTF-8이어야 한다")
    }

    /// `offset`이 들어 있는 piece 번호와 그 piece 안의 위치.
    /// 끝(offset == len)이면 (pieces.len(), 0).
    fn locate(&self, offset: usize) -> (usize, usize) {
        let i = self.ends.partition_point(|&(end, _)| end <= offset);
        if i == self.pieces.len() {
            return (i, 0);
        }
        (i, offset - self.piece_start(i).0)
    }

    /// `offset` 자리의 바이트. 끝이면 None.
    pub fn byte_at(&self, offset: usize) -> Option<u8> {
        let (i, inner) = self.locate(offset);
        self.pieces.get(i).map(|p| self.piece_bytes(p)[inner])
    }

    /// `offset`이 글자 경계인지 (끝도 경계).
    pub fn is_char_boundary(&self, offset: usize) -> bool {
        match self.byte_at(offset) {
            Some(b) => !is_continuation(b),
            None => offset == self.len,
        }
    }

    fn check_boundary(&self, offset: usize) {
        assert!(
            offset <= self.len,
            "오프셋 {offset}이 길이 {}를 넘음",
            self.len
        );
        assert!(
            self.is_char_boundary(offset),
            "오프셋 {offset}이 글자 경계가 아님"
        );
    }

    /// `offset`에서 piece를 둘로 나눠 그 경계의 piece 번호를 돌려준다.
    fn split_at(&mut self, offset: usize) -> usize {
        let (i, inner) = self.locate(offset);
        if i == self.pieces.len() || inner == 0 {
            return i;
        }
        let p = self.pieces[i];
        let left_newlines = self.newlines_in_prefix(&p, inner);
        let left = Piece {
            len: inner,
            newlines: left_newlines,
            ..p
        };
        let right = Piece {
            start: p.start + inner,
            len: p.len - inner,
            newlines: p.newlines - left_newlines,
            ..p
        };
        self.pieces[i] = left;
        self.pieces.insert(i + 1, right);
        let (bytes, lines) = self.piece_start(i);
        self.ends
            .insert(i, (bytes + left.len, lines + left.newlines));
        i + 1
    }

    pub fn insert(&mut self, offset: usize, text: &str) {
        self.check_boundary(offset);
        if text.is_empty() {
            return;
        }
        self.note_change(offset, offset);
        let bytes = text.as_bytes();
        let start = self.added.len();
        self.added.extend_from_slice(bytes);
        let newlines = self.added_lines.extend(start, bytes);
        self.len += bytes.len();
        self.newlines += newlines;

        let i = self.split_at(offset);
        // 바로 앞 piece가 added 버퍼 끝에 이어진다면 늘리기만 한다 (연속 타이핑).
        if i > 0 {
            let prev = &mut self.pieces[i - 1];
            if prev.source == Source::Added && prev.start + prev.len == start {
                prev.len += bytes.len();
                prev.newlines += newlines;
                self.reindex_from(i - 1);
                return;
            }
        }
        let piece = Piece {
            source: Source::Added,
            start,
            len: bytes.len(),
            newlines,
        };
        self.pieces.insert(i, piece);
        self.reindex_from(i);
    }

    pub fn delete(&mut self, range: Range<usize>) {
        assert!(range.start <= range.end, "잘못된 범위 {range:?}");
        self.check_boundary(range.start);
        self.check_boundary(range.end);
        if range.is_empty() {
            return;
        }
        self.note_change(range.start, range.end);
        let first = self.split_at(range.start);
        let last = self.split_at(range.end);
        let removed_newlines: usize = self.pieces[first..last].iter().map(|p| p.newlines).sum();
        self.pieces.drain(first..last);
        self.reindex_from(first);
        self.len -= range.len();
        self.newlines -= removed_newlines;
    }

    /// 여러 구간을 한 번에 바꾼다. `edits`는 지금 문서 기준 (구간, 넣을 글자)이고
    /// 앞에서 뒤 순서로 겹치지 않아야 한다. piece 목록을 한 번 훑어 새로 만들므로
    /// 바꿀 곳이 많아도 (piece 수 + 바꿀 곳 수)에 비례한다. 하나씩 `delete`/`insert`
    /// 하면 매번 piece 목록 뒤쪽을 옮겨서 바꿀 곳 수의 제곱이 된다.
    ///
    /// 지운 글자들을 `edits` 순서대로 이어 붙여 돌려준다 (실행 취소 기록용).
    pub fn replace_many(&mut self, edits: &[(Range<usize>, &str)]) -> String {
        if let (Some((first, _)), Some((last, _))) = (edits.first(), edits.last()) {
            self.note_change(first.start, last.end);
        }
        let old = std::mem::take(&mut self.pieces);
        let mut out: Vec<Piece> = Vec::with_capacity(old.len() + 2 * edits.len() + 1);
        let mut at = Sweep::default();
        let mut prev_end = 0;
        let mut removed = Vec::new();

        for (range, text) in edits {
            assert!(
                prev_end <= range.start && range.start <= range.end && range.end <= self.len,
                "잘못된 범위 {range:?}"
            );
            prev_end = range.end;
            self.sweep(&old, &mut at, range.start, Some(&mut out), None);
            self.sweep(&old, &mut at, range.end, None, Some(&mut removed));
            if !text.is_empty() {
                let bytes = text.as_bytes();
                let start = self.added.len();
                self.added.extend_from_slice(bytes);
                let newlines = self.added_lines.extend(start, bytes);
                push_piece(
                    &mut out,
                    Piece {
                        source: Source::Added,
                        start,
                        len: bytes.len(),
                        newlines,
                    },
                );
            }
        }
        self.sweep(&old, &mut at, self.len, Some(&mut out), None);

        self.len = out.iter().map(|p| p.len).sum();
        self.newlines = out.iter().map(|p| p.newlines).sum();
        self.pieces = out;
        self.reindex_from(0);
        if self.pieces.len() > COMPACT_PIECES {
            self.compact();
        }
        // 모든 구간 끝이 글자 경계임을 확인했으니 그대로 UTF-8이다.
        String::from_utf8(removed).expect("글자 경계로 자른 UTF-8")
    }

    /// piece가 너무 많아지면 (모두 바꾸기 뒤 등) 문서를 한 덩어리로 새로 만든다.
    /// 줄 찾기가 piece 수에 비례하므로, 그대로 두면 화면 그리기가 느려진다.
    /// 실행 취소 기록은 piece가 아니라 글자로 남아 있어서 영향이 없다.
    fn compact(&mut self) {
        let mut bytes = Vec::with_capacity(self.len);
        for chunk in self.chunks() {
            bytes.extend_from_slice(chunk);
        }
        let (changed_from, edit_span, rev) = (self.changed_from, self.edit_span, self.rev);
        *self = Buffer::from_bytes(bytes);
        self.changed_from = changed_from;
        self.edit_span = edit_span;
        self.rev = rev;
    }

    /// 고치기 전 문서의 `offset..end`를 고친다.
    fn note_change(&mut self, offset: usize, end: usize) {
        self.rev = next_rev();
        self.changed_from = Some(self.changed_from.map_or(offset, |c| c.min(offset)));
        // 고친 곳 뒤는 그대로 남는다 (뒤에서 고친 것이 앞의 끝부분을 줄일 뿐).
        let tail = self.len - end;
        self.edit_span = Some(match self.edit_span {
            Some((from, t)) => (from.min(offset), t.min(tail)),
            None => (offset, tail),
        });
    }

    /// 판 번호: 내용이 바뀔 때마다 달라진다.
    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// 마지막으로 물어본 뒤 고친 범위 (가장 앞 위치, 고치지 않은 끝부분 바이트 수).
    /// 묻고 나면 비운다.
    pub fn take_edit_span(&mut self) -> Option<(usize, usize)> {
        self.edit_span.take()
    }

    /// 마지막으로 물어본 뒤 고친 곳 중 가장 앞 위치. 묻고 나면 비운다.
    pub fn take_changed_from(&mut self) -> Option<usize> {
        self.changed_from.take()
    }

    /// `replace_many`의 한 걸음: 문서 위치 `target`까지 나아가며, `out`이 있으면
    /// 지나간 구간을 거기 옮겨 담고, `removed`가 있으면 그 바이트를 모은다.
    /// 도착한 곳이 글자 경계인지도 본다.
    fn sweep(
        &self,
        old: &[Piece],
        at: &mut Sweep,
        target: usize,
        mut out: Option<&mut Vec<Piece>>,
        mut removed: Option<&mut Vec<u8>>,
    ) {
        while at.pos < target {
            let p = old[at.piece];
            let take = (p.len - at.inner).min(target - at.pos);
            if let Some(out) = out.as_deref_mut() {
                let newlines = if at.inner == 0 && take == p.len {
                    p.newlines
                } else if take <= 4096 {
                    // 짧은 조각은 직접 센다. 색인(rank)은 최대 64줄을 훑으므로 더 비싸다.
                    count_newlines(&self.piece_bytes(&p)[at.inner..at.inner + take])
                } else {
                    self.newlines_in_prefix(&p, at.inner + take)
                        - self.newlines_in_prefix(&p, at.inner)
                };
                push_piece(
                    out,
                    Piece {
                        start: p.start + at.inner,
                        len: take,
                        newlines,
                        ..p
                    },
                );
            }
            if let Some(removed) = removed.as_deref_mut() {
                removed.extend_from_slice(&self.piece_bytes(&p)[at.inner..at.inner + take]);
            }
            at.inner += take;
            at.pos += take;
            if at.inner == p.len {
                at.piece += 1;
                at.inner = 0;
            }
        }
        if let Some(p) = old.get(at.piece) {
            assert!(
                !is_continuation(self.piece_bytes(p)[at.inner]),
                "오프셋 {target}이 글자 경계가 아님"
            );
        }
    }

    /// `line`번째 줄(0부터)이 시작하는 바이트 오프셋.
    pub fn line_start(&self, line: usize) -> usize {
        assert!(
            line < self.line_count(),
            "줄 {line}이 줄 수 {}를 넘음",
            self.line_count()
        );
        if line == 0 {
            return 0;
        }
        // line번째 줄은 (line)번째 `\n` 바로 뒤에서 시작한다. 그 줄바꿈이 든 piece를 찾고,
        // 그 안의 (remaining)번째 줄바꿈을 색인으로 바로 찾는다.
        let i = self.ends.partition_point(|&(_, lines)| lines < line);
        let p = &self.pieces[i];
        let (pos, before) = self.piece_start(i);
        let remaining = line - before;
        let (buf, index) = self.source(p.source);
        let nl = index.nth(buf, index.rank(buf, p.start) + remaining - 1);
        pos + (nl - p.start) + 1
    }

    /// `line`번째 줄의 바이트 범위 (`\n` 제외).
    pub fn line_range(&self, line: usize) -> Range<usize> {
        let start = self.line_start(line);
        let end = if line + 1 < self.line_count() {
            self.line_start(line + 1) - 1
        } else {
            self.len
        };
        start..end
    }

    /// 범위의 내용을 String으로 복사한다.
    pub fn slice(&self, range: Range<usize>) -> String {
        assert!(range.start <= range.end && range.end <= self.len);
        let mut out = Vec::with_capacity(range.len());
        for (_, c) in self.chunks_in(range) {
            out.extend_from_slice(c);
        }
        String::from_utf8(out).expect("범위는 글자 경계여야 한다")
    }

    /// `range`의 바이트를 차례로 넘긴다 (글자 경계가 아니어도 된다).
    pub fn bytes_in(&self, range: Range<usize>) -> impl Iterator<Item = u8> + '_ {
        self.chunks_in(range).flat_map(|(_, c)| c.iter().copied())
    }

    /// `line`번째 줄의 내용 (`\n` 제외).
    pub fn line(&self, line: usize) -> String {
        self.slice(self.line_range(line))
    }

    /// `lines` 범위의 줄을 차례로 (줄 시작 위치, 내용(`\n` 제외)) 으로 넘긴다.
    /// 줄마다 따로 찾지 않고 한 번 훑으므로 수만 줄도 빠르다 (박스 선택용).
    pub fn for_each_line(&self, lines: Range<usize>, mut f: impl FnMut(usize, &str)) {
        let lines = lines.start..lines.end.min(self.line_count());
        if lines.is_empty() {
            return;
        }
        fn text(bytes: &[u8]) -> &str {
            std::str::from_utf8(bytes).expect("줄은 글자 경계에서 나뉜다")
        }
        let mut line = lines.start;
        let mut start = self.line_start(line);
        // 여러 piece에 걸친 줄은 여기 모은다.
        let mut pending: Vec<u8> = Vec::new();
        for (pos, chunk) in self.chunks_in(start..self.len) {
            let mut rest = chunk;
            let mut at = pos;
            while let Some(i) = rest.iter().position(|&b| b == b'\n') {
                if pending.is_empty() {
                    f(start, text(&rest[..i]));
                } else {
                    pending.extend_from_slice(&rest[..i]);
                    f(start, text(&pending));
                    pending.clear();
                }
                line += 1;
                if line == lines.end {
                    return;
                }
                at += i + 1;
                start = at;
                rest = &rest[i + 1..];
            }
            pending.extend_from_slice(rest);
        }
        // 문서 끝까지 왔으면 지금 줄이 마지막 줄이다.
        f(start, text(&pending));
    }

    /// 바이트 오프셋이 속한 줄 번호.
    pub fn line_of_offset(&self, offset: usize) -> usize {
        assert!(offset <= self.len);
        let (i, inner) = self.locate(offset);
        match self.pieces.get(i) {
            Some(p) => self.piece_start(i).1 + self.newlines_in_prefix(p, inner),
            None => self.newlines,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_differ_between_buffers_and_edits() {
        let mut a = Buffer::from_bytes(b"x".to_vec());
        let b = Buffer::from_bytes(b"x".to_vec());
        assert_ne!(a.rev(), b.rev());
        assert_ne!(Buffer::new().rev(), Buffer::new().rev());
        let before = a.rev();
        a.insert(0, "y");
        assert_ne!(a.rev(), before);
        assert_ne!(a.rev(), b.rev());
    }

    fn lines_of(s: &str) -> Vec<&str> {
        s.split('\n').collect()
    }

    /// 버퍼가 기준 문자열과 모든 면에서 같은지 확인한다.
    fn assert_matches(buf: &Buffer, expected: &str) {
        assert_eq!(buf.text(), expected);
        assert_eq!(buf.len(), expected.len());
        let lines = lines_of(expected);
        assert_eq!(buf.line_count(), lines.len());
        let mut offset = 0;
        for (i, l) in lines.iter().enumerate() {
            assert_eq!(buf.line_start(i), offset, "line_start({i})");
            assert_eq!(buf.line(i), *l, "line({i})");
            assert_eq!(buf.line_of_offset(offset), i, "line_of_offset({offset})");
            offset += l.len() + 1;
        }
    }

    #[test]
    fn empty() {
        let b = Buffer::new();
        assert!(b.is_empty());
        assert_matches(&b, "");
        assert_matches(&Buffer::from_bytes(Vec::new()), "");
    }

    #[test]
    fn from_bytes_lines() {
        let s = "첫 줄\n둘째\n\n마지막";
        assert_matches(&Buffer::from_bytes(s.as_bytes().to_vec()), s);
        let t = "끝에 줄바꿈\n";
        assert_matches(&Buffer::from_bytes(t.as_bytes().to_vec()), t);
    }

    #[test]
    fn insert_start_middle_end() {
        let mut b = Buffer::from_bytes(b"hello world".to_vec());
        b.insert(0, ">> ");
        b.insert(b.len(), "!");
        b.insert(8, ",");
        assert_matches(&b, ">> hello, world!");
    }

    #[test]
    fn typing_merges_pieces() {
        let mut b = Buffer::new();
        for (i, ch) in "안녕하세요".chars().enumerate() {
            let at = "안녕하세요".char_indices().nth(i).unwrap().0;
            b.insert(at, &ch.to_string());
        }
        assert_matches(&b, "안녕하세요");
        assert_eq!(b.pieces.len(), 1, "연속 입력은 piece 하나로 합쳐져야 한다");
    }

    #[test]
    fn insert_newlines() {
        let mut b = Buffer::from_bytes(b"ab".to_vec());
        b.insert(1, "\nX\n");
        assert_matches(&b, "a\nX\nb");
    }

    #[test]
    fn delete_across_pieces() {
        let mut b = Buffer::from_bytes(b"0123\n456\n789".to_vec());
        b.insert(5, "가나\n");
        assert_matches(&b, "0123\n가나\n456\n789");
        b.delete(3..12);
        assert_matches(&b, "012456\n789");
        b.delete(0..b.len());
        assert_matches(&b, "");
    }

    #[test]
    #[should_panic(expected = "글자 경계")]
    fn insert_inside_char_panics() {
        let mut b = Buffer::from_bytes("한".as_bytes().to_vec());
        b.insert(1, "x");
    }

    #[test]
    #[should_panic(expected = "글자 경계")]
    fn delete_inside_char_panics() {
        let mut b = Buffer::from_bytes("한글".as_bytes().to_vec());
        b.delete(0..4);
    }

    /// 외부 의존성 없이 쓰는 작은 의사난수 생성기.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn random_boundary(rng: &mut Rng, s: &str) -> usize {
        let bounds: Vec<usize> = s.char_indices().map(|(i, _)| i).chain([s.len()]).collect();
        bounds[rng.below(bounds.len())]
    }

    /// 무작위 편집을 String과 똑같이 적용해 결과를 비교한다.
    #[test]
    fn random_edits_match_string() {
        const SAMPLES: [&str; 6] = ["a", "가", "\n", "xy\nz", "한글\n", "🙂"];
        for seed in 1..=20u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            // 줄 색인의 간격(64줄)보다 훨씬 많은 줄로 시작한다.
            let initial = "원본 첫 줄\nsecond line\n\n셋째 🙂 줄\n".repeat(50);
            let initial = initial.as_str();
            let mut model = initial.to_string();
            let mut buf = Buffer::from_bytes(initial.as_bytes().to_vec());
            for step in 0..300 {
                if model.is_empty() || rng.below(3) != 0 {
                    let at = random_boundary(&mut rng, &model);
                    let t = SAMPLES[rng.below(SAMPLES.len())];
                    model.insert_str(at, t);
                    buf.insert(at, t);
                } else {
                    let a = random_boundary(&mut rng, &model);
                    let b = random_boundary(&mut rng, &model);
                    let r = a.min(b)..a.max(b);
                    model.replace_range(r.clone(), "");
                    buf.delete(r);
                }
                if step % 25 == 0 {
                    assert_matches(&buf, &model);
                }
            }
            assert_matches(&buf, &model);
        }
    }
    /// piece가 수천 개인 상태에서도 위치·줄 찾기와 이어지는 편집이 맞다.
    #[test]
    fn many_pieces_lookups_and_edits() {
        let text = "가-b\n".repeat(3000);
        let mut b = Buffer::from_bytes(text.clone().into_bytes());
        let edits: Vec<(Range<usize>, &str)> =
            (0..3000).map(|i| (i * 6 + 3..i * 6 + 4, "+\n")).collect();
        b.replace_many(&edits);
        assert!(b.pieces.len() > 6000);
        let mut model = text.replace('-', "+\n");
        assert_matches(&b, &model);
        let mut rng = Rng(7);
        for _ in 0..200 {
            let at = random_boundary(&mut rng, &model);
            if rng.below(2) == 0 {
                model.insert_str(at, "x\n");
                b.insert(at, "x\n");
            } else {
                let end = random_boundary(&mut rng, &model).min(at + 8);
                let end = (at..=end)
                    .rev()
                    .find(|&e| model.is_char_boundary(e))
                    .unwrap_or(at);
                model.replace_range(at..end, "");
                b.delete(at..end);
            }
        }
        assert_matches(&b, &model);
    }

    #[test]
    fn for_each_line_walks_across_pieces() {
        let mut b = Buffer::from_bytes("첫\n둘째 줄\n\n넷".as_bytes().to_vec());
        b.insert(4, "가\n나");
        let model = b.text();
        let all: Vec<&str> = model.split('\n').collect();
        for from in 0..all.len() {
            for to in from..=all.len() + 1 {
                let mut got = Vec::new();
                b.for_each_line(from..to, |start, line| got.push((start, line.to_string())));
                let want: Vec<(usize, String)> = (from..to.min(all.len()))
                    .map(|i| (b.line_start(i), all[i].to_string()))
                    .collect();
                assert_eq!(got, want, "{from}..{to}");
            }
        }
    }

    #[test]
    fn longest_line_sees_edits() {
        let mut b = Buffer::from_bytes(b"ab\ncdef\ng".to_vec());
        assert_eq!(b.longest_line(), 4);
        b.insert(1, "xxxxx");
        assert_eq!(b.longest_line(), 7);
        b.insert(b.len(), "\n");
        assert_eq!(b.longest_line(), 7);
    }
    #[test]
    fn replace_many_matches_one_by_one() {
        let mut rng = Rng(7);
        for _ in 0..200 {
            let mut b = Buffer::from_bytes("가나다 abc\nxyz 라\n".repeat(3).into_bytes());
            b.insert(3, "끼움\n");
            b.delete(13..16);
            let mut model = b.text();
            // 겹치지 않는 구간 몇 개: 경계를 짝수 개 골라 정렬해 둘씩 묶는다.
            let mut bounds: Vec<usize> = (0..2 + 2 * rng.below(4))
                .map(|_| random_boundary(&mut rng, &model))
                .collect();
            bounds.sort();
            let edits: Vec<(Range<usize>, &str)> = bounds
                .chunks(2)
                .map(|w| (w[0]..w[1], ["", "Z", "한\n", "\n\n"][rng.below(4)]))
                .collect();
            let expected_removed: String = edits.iter().map(|(r, _)| &model[r.clone()]).collect();
            for (r, t) in edits.iter().rev() {
                model.replace_range(r.clone(), t);
            }
            assert_eq!(b.replace_many(&edits), expected_removed);
            assert_matches(&b, &model);
        }
    }

    #[test]
    #[should_panic]
    fn replace_many_inside_char_panics() {
        let mut b = Buffer::from_bytes("가나".as_bytes().to_vec());
        b.replace_many(&[(1..3, "x")]);
    }
    #[test]
    fn replace_many_compacts_when_pieces_pile_up() {
        let text = "a-b\n".repeat(COMPACT_PIECES);
        let mut b = Buffer::from_bytes(text.clone().into_bytes());
        let edits: Vec<(Range<usize>, &str)> = (0..COMPACT_PIECES)
            .map(|i| (i * 4 + 1..i * 4 + 2, "+"))
            .collect();
        b.replace_many(&edits);
        assert_eq!(b.pieces.len(), 1);
        assert_matches(&b, &text.replace('-', "+"));
    }
}
