//! vi 이동과 텍스트 객체에 쓰는 문서 읽기 도우미.
//!
//! 위치는 버퍼 바이트 오프셋이고, 커서는 늘 글자 묶음([`clusters`]) 경계에 선다.
//! 줄 내용에는 줄 끝 `\r`을 넣지 않는다.

use std::ops::Range;

use crate::text::Buffer;
use crate::text::layout::clusters;

/// 줄 내용(`\r\n`의 `\r` 제외)의 구간.
pub fn content(buf: &Buffer, line: usize) -> Range<usize> {
    let r = buf.line_range(line);
    if r.end > r.start && buf.byte_at(r.end - 1) == Some(b'\r') {
        r.start..r.end - 1
    } else {
        r
    }
}

pub fn text(buf: &Buffer, line: usize) -> String {
    buf.slice(content(buf, line))
}

pub fn line_of(buf: &Buffer, offset: usize) -> usize {
    buf.line_of_offset(offset.min(buf.len()))
}

pub fn last_line(buf: &Buffer) -> usize {
    buf.line_count() - 1
}

/// 줄의 글자 묶음들: (줄 안 시작, 줄 안 끝, 첫 글자).
pub fn cells(text: &str) -> Vec<(usize, usize, char)> {
    clusters(text)
        .map(|(s, e, ..)| (s, e, text[s..].chars().next().unwrap_or(' ')))
        .collect()
}

/// 줄 안 바이트 `byte`가 들어 있는 묶음의 번호 (줄 끝이면 묶음 수).
pub fn cell_index(cells: &[(usize, usize, char)], byte: usize) -> usize {
    cells.partition_point(|c| c.1 <= byte)
}

/// 줄의 첫 공백 아닌 글자 자리 (없으면 줄 끝).
pub fn first_non_blank(buf: &Buffer, line: usize) -> usize {
    let r = content(buf, line);
    let blanks = buf
        .bytes_in(r.clone())
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    r.start + blanks
}

/// 글자 묶음을 셀 때 줄 전체 대신 커서 근처만 보는 폭. 아주 긴 줄에서도
/// 키 하나에 줄 전체를 훑지 않도록.
const WINDOW: usize = 256;

/// `offset` 앞에서 글자 묶음이 반드시 끊기는 자리: 가장 가까운 ASCII 글자 앞
/// (없으면 `WINDOW` 앞의 글자 경계, 줄 처음보다 앞으로는 가지 않는다).
fn boundary_before(buf: &Buffer, line_start: usize, offset: usize) -> usize {
    let lo = offset.saturating_sub(WINDOW).max(line_start);
    let mut at = offset;
    while at > lo {
        at -= 1;
        if buf.byte_at(at).is_some_and(|b| b < 0x80) {
            return at;
        }
    }
    let mut at = lo;
    while at < offset && !buf.is_char_boundary(at) {
        at += 1;
    }
    at
}

/// 줄 `r` 안에서 `offset`을 덮는 글자 묶음 (시작, 끝). 줄 끝이면 None.
pub fn cell_at(buf: &Buffer, r: &Range<usize>, offset: usize) -> Option<(usize, usize)> {
    if offset >= r.end {
        return None;
    }
    let s = boundary_before(buf, r.start, offset + 1);
    let mut e = (offset + 64).min(r.end);
    while e < r.end && !buf.is_char_boundary(e) {
        e += 1;
    }
    let t = buf.slice(s..e);
    let found = clusters(&t).find(|&(_, ce, ..)| s + ce > offset);
    Some(found.map_or((offset, e), |(cs, ce, ..)| (s + cs, s + ce)))
}

/// 줄 처음(`line_start`)과 `end` 사이에서 `end` 바로 앞 글자 묶음의 시작.
pub fn cell_before(buf: &Buffer, line_start: usize, end: usize) -> usize {
    if end <= line_start {
        return end;
    }
    let s = boundary_before(buf, line_start, end);
    let t = buf.slice(s..end);
    s + clusters(&t).last().map_or(0, |c| c.0)
}

/// 줄 앞 들여쓰기 글자.
pub fn indent_of(buf: &Buffer, line: usize) -> String {
    let t = text(buf, line);
    let n = t.len() - t.trim_start_matches([' ', '\t']).len();
    t[..n].to_string()
}

/// 노멀 모드 커서 자리로 맞춘다: 빈 줄이 아니면 줄 끝이 아니라 마지막 글자 위.
pub fn clamp_normal(buf: &Buffer, offset: usize) -> usize {
    let offset = offset.min(buf.len());
    let line = line_of(buf, offset);
    let r = content(buf, line);
    if offset >= r.end {
        // 줄 끝이면 마지막 글자로 (빈 줄이면 줄 처음).
        cell_before(buf, r.start, r.end)
    } else {
        // 묶음 중간이면 묶음 앞으로.
        cell_at(buf, &r, offset).map_or(offset, |c| c.0)
    }
}

/// 커서 자리 글자 묶음의 끝. 줄 끝(빈 줄 포함)이면 줄바꿈 뒤 (마지막 줄이면 그대로).
pub fn char_end(buf: &Buffer, offset: usize) -> usize {
    let line = line_of(buf, offset);
    let r = content(buf, line);
    if offset >= r.end {
        return if line < last_line(buf) {
            buf.line_start(line + 1)
        } else {
            buf.len()
        };
    }
    cell_at(buf, &r, offset).map_or(r.end, |c| c.1)
}

/// 같은 줄 안에서 앞 묶음의 시작 (줄 처음이면 None).
pub fn prev_in_line(buf: &Buffer, offset: usize) -> Option<usize> {
    let line = line_of(buf, offset);
    let r = content(buf, line);
    if offset <= r.start {
        return None;
    }
    Some(cell_before(buf, r.start, offset.min(r.end)))
}

/// 단어 이동용 글자 종류. 한글·한자·가나는 영문과 다른 단어로 본다 (vim과 같음).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// 빈 줄 (단어 하나로 친다).
    Empty,
    Space,
    Punct,
    Word,
    Hangul,
    Han,
    Hiragana,
    Katakana,
}

pub fn class_of(c: char, big: bool) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if big {
        Class::Word
    } else if c.is_alphanumeric() || c == '_' {
        match c as u32 {
            0xAC00..=0xD7A3 | 0x1100..=0x11FF | 0x3130..=0x318F => Class::Hangul,
            0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF => Class::Han,
            0x3040..=0x309F => Class::Hiragana,
            0x30A0..=0x30FF => Class::Katakana,
            _ => Class::Word,
        }
    } else {
        Class::Punct
    }
}

/// 문서를 글자 묶음 단위로 앞뒤로 걷는다. 줄마다 끝에 "줄바꿈" 자리가 하나 있다
/// (마지막 줄은 문서 끝). 빈 줄은 그 자리 하나뿐이고 [`Class::Empty`]다.
pub struct Walker<'a> {
    buf: &'a Buffer,
    big: bool,
    pub line: usize,
    start: usize,
    len: usize,
    cells: Vec<(usize, usize, char)>,
    k: usize,
    last: usize,
}

impl<'a> Walker<'a> {
    pub fn new(buf: &'a Buffer, offset: usize, big: bool) -> Self {
        let line = line_of(buf, offset);
        let mut w = Walker {
            buf,
            big,
            line,
            start: 0,
            len: 0,
            cells: Vec::new(),
            k: 0,
            last: last_line(buf),
        };
        w.load(line);
        w.k = cell_index(&w.cells, offset.saturating_sub(w.start));
        w
    }

    fn load(&mut self, line: usize) {
        let r = content(self.buf, line);
        let t = self.buf.slice(r.clone());
        self.line = line;
        self.start = r.start;
        self.len = t.len();
        self.cells = cells(&t);
    }

    fn class_at(&self, k: usize) -> Class {
        match self.cells.get(k) {
            Some(c) => class_of(c.2, self.big),
            None if self.cells.is_empty() => Class::Empty,
            None => Class::Space,
        }
    }

    pub fn class(&self) -> Class {
        self.class_at(self.k)
    }

    /// 줄 끝(줄바꿈 자리)인지.
    pub fn at_line_end(&self) -> bool {
        self.k >= self.cells.len()
    }

    pub fn at_doc_end(&self) -> bool {
        self.at_line_end() && self.line == self.last
    }

    pub fn forward(&mut self) -> bool {
        if self.k < self.cells.len() {
            self.k += 1;
            true
        } else if self.line < self.last {
            self.load(self.line + 1);
            self.k = 0;
            true
        } else {
            false
        }
    }

    pub fn back(&mut self) -> bool {
        if self.k > 0 {
            self.k -= 1;
            true
        } else if self.line > 0 {
            self.load(self.line - 1);
            self.k = self.cells.len();
            true
        } else {
            false
        }
    }

    /// 다음 자리의 종류 (같은 줄 안만 본다. 줄 끝 다음은 Space로 친다).
    pub fn peek_next(&self) -> Option<Class> {
        if self.k < self.cells.len() {
            Some(self.class_at(self.k + 1))
        } else {
            None
        }
    }

    pub fn peek_prev(&self) -> Option<Class> {
        if self.k > 0 {
            Some(self.class_at(self.k - 1))
        } else if self.line > 0 {
            Some(Class::Space)
        } else {
            None
        }
    }

    pub fn offset(&self) -> usize {
        self.start + self.cells.get(self.k).map_or(self.len, |c| c.0)
    }
}

fn is_blank(c: Class) -> bool {
    matches!(c, Class::Space)
}

/// w / W: 다음 단어 시작. 빈 줄에서도 멈춘다.
pub fn word_forward(buf: &Buffer, from: usize, big: bool, count: usize) -> usize {
    let mut w = Walker::new(buf, from, big);
    for _ in 0..count {
        let start = w.class();
        if start == Class::Empty {
            if !w.forward() {
                break;
            }
        } else if !is_blank(start) {
            while w.class() == start {
                if !w.forward() {
                    return w.offset();
                }
            }
        }
        while is_blank(w.class()) {
            if !w.forward() {
                return w.offset();
            }
        }
    }
    w.offset()
}

/// e / E: 단어 끝.
pub fn word_end(buf: &Buffer, from: usize, big: bool, count: usize) -> usize {
    let mut w = Walker::new(buf, from, big);
    for _ in 0..count {
        if !w.forward() {
            break;
        }
        while matches!(w.class(), Class::Space | Class::Empty) {
            if !w.forward() {
                return w.offset();
            }
        }
        let c = w.class();
        while w.peek_next() == Some(c) {
            w.forward();
        }
    }
    w.offset()
}

/// b / B: 앞 단어 시작.
pub fn word_back(buf: &Buffer, from: usize, big: bool, count: usize) -> usize {
    let mut w = Walker::new(buf, from, big);
    for _ in 0..count {
        if !w.back() {
            break;
        }
        while is_blank(w.class()) {
            if !w.back() {
                return w.offset();
            }
        }
        let c = w.class();
        if c == Class::Empty {
            continue;
        }
        while w.peek_prev() == Some(c) {
            w.back();
        }
    }
    w.offset()
}

/// ge / gE: 앞 단어 끝.
pub fn word_end_back(buf: &Buffer, from: usize, big: bool, count: usize) -> usize {
    let mut w = Walker::new(buf, from, big);
    for _ in 0..count {
        let c = w.class();
        if matches!(c, Class::Space | Class::Empty) {
            if !w.back() {
                return 0;
            }
        } else {
            while w.class() == c {
                if !w.back() {
                    return 0;
                }
            }
        }
        while is_blank(w.class()) {
            if !w.back() {
                return 0;
            }
        }
    }
    w.offset()
}

/// 짝 괄호 찾기 (바이트 단위, 괄호는 모두 ASCII). `from`의 괄호에서 시작한다.
pub fn match_bracket(buf: &Buffer, from: usize) -> Option<usize> {
    let ch = buf.byte_at(from)?;
    let (open, close, forward) = match ch {
        b'(' => (b'(', b')', true),
        b'[' => (b'[', b']', true),
        b'{' => (b'{', b'}', true),
        b')' => (b'(', b')', false),
        b']' => (b'[', b']', false),
        b'}' => (b'{', b'}', false),
        _ => return None,
    };
    if forward {
        find_close(buf, from + 1, open, close, 0)
    } else {
        find_open(buf, from, open, close, 0)
    }
}

/// `from`부터 앞으로 짝이 맞지 않는 닫는 괄호를 찾는다 (`depth`겹 안쪽에서 시작).
pub fn find_close(buf: &Buffer, from: usize, open: u8, close: u8, depth: usize) -> Option<usize> {
    let mut depth = depth;
    for (i, b) in buf.bytes_in(from..buf.len()).enumerate() {
        if b == open {
            depth += 1;
        } else if b == close {
            if depth == 0 {
                return Some(from + i);
            }
            depth -= 1;
        }
    }
    None
}

/// `before` 앞에서 거꾸로 짝이 맞지 않는 여는 괄호를 찾는다.
pub fn find_open(buf: &Buffer, before: usize, open: u8, close: u8, depth: usize) -> Option<usize> {
    const BLOCK: usize = 64 * 1024;
    let mut depth = depth;
    let mut end = before;
    while end > 0 {
        let start = end.saturating_sub(BLOCK);
        let bytes: Vec<u8> = buf.bytes_in(start..end).collect();
        for (i, &b) in bytes.iter().enumerate().rev() {
            if b == close {
                depth += 1;
            } else if b == open {
                if depth == 0 {
                    return Some(start + i);
                }
                depth -= 1;
            }
        }
        end = start;
    }
    None
}

/// 텍스트 객체 iw/aw 등의 구간 (줄 안).
pub fn word_object(buf: &Buffer, at: usize, big: bool, around: bool) -> Option<Range<usize>> {
    let line = line_of(buf, at);
    let r = content(buf, line);
    let t = buf.slice(r.clone());
    let c = cells(&t);
    if c.is_empty() {
        return None;
    }
    let i = cell_index(&c, at - r.start).min(c.len() - 1);
    let class = |k: usize| class_of(c[k].2, big);
    let run = |k: usize| {
        let cl = class(k);
        let mut a = k;
        while a > 0 && class(a - 1) == cl {
            a -= 1;
        }
        let mut b = k;
        while b + 1 < c.len() && class(b + 1) == cl {
            b += 1;
        }
        (a, b)
    };
    let (a, b) = run(i);
    if !around {
        return Some(r.start + c[a].0..r.start + c[b].1);
    }
    if class(i) == Class::Space {
        // 공백 + 다음 단어
        let end = if b + 1 < c.len() { run(b + 1).1 } else { b };
        return Some(r.start + c[a].0..r.start + c[end].1);
    }
    // 단어 + 뒤 공백 (없으면 앞 공백)
    if b + 1 < c.len() && class(b + 1) == Class::Space {
        let (_, e) = run(b + 1);
        Some(r.start + c[a].0..r.start + c[e].1)
    } else if a > 0 && class(a - 1) == Class::Space {
        let (s, _) = run(a - 1);
        Some(r.start + c[s].0..r.start + c[b].1)
    } else {
        Some(r.start + c[a].0..r.start + c[b].1)
    }
}

/// i" a" 등 (줄 안). 커서가 따옴표 쌍 안이나 위에 있으면 그 쌍, 아니면 뒤의 첫 쌍.
pub fn quote_object(buf: &Buffer, at: usize, quote: char, around: bool) -> Option<Range<usize>> {
    let line = line_of(buf, at);
    let r = content(buf, line);
    let t = buf.slice(r.clone());
    let q = quote as u8;
    let bytes = t.as_bytes();
    let quotes: Vec<usize> = (0..bytes.len())
        .filter(|&i| bytes[i] == q && (i == 0 || bytes[i - 1] != b'\\'))
        .collect();
    let col = at - r.start;
    let pair = quotes
        .as_chunks::<2>()
        .0
        .iter()
        .find(|p| p[0] <= col && col <= p[1])
        .or_else(|| quotes.as_chunks::<2>().0.iter().find(|p| p[0] > col))?;
    let [open, close] = *pair;
    if !around {
        return Some(r.start + open + 1..r.start + close);
    }
    // 바깥: 따옴표 + 뒤 공백 (없으면 앞 공백)
    let after = t[close + 1..].len() - t[close + 1..].trim_start_matches([' ', '\t']).len();
    if after > 0 {
        return Some(r.start + open..r.start + close + 1 + after);
    }
    let before = t[..open].len() - t[..open].trim_end_matches([' ', '\t']).len();
    Some(r.start + open - before..r.start + close + 1)
}

/// i( a( 등. `count`겹 바깥 괄호까지.
pub fn bracket_object(
    buf: &Buffer,
    at: usize,
    open: char,
    close: char,
    around: bool,
    count: usize,
) -> Option<Range<usize>> {
    let (o, c) = (open as u8, close as u8);
    let mut start = match buf.byte_at(at) {
        Some(b) if b == o => at,
        Some(b) if b == c => find_open(buf, at, o, c, 0)?,
        _ => find_open(buf, at, o, c, 0)?,
    };
    for _ in 1..count {
        start = find_open(buf, start, o, c, 0)?;
    }
    let end = find_close(buf, start + 1, o, c, 0)?;
    if around {
        Some(start..end + 1)
    } else {
        Some(start + 1..end)
    }
}

/// 공백뿐인 줄인지 (문단 경계).
pub fn is_blank_line(buf: &Buffer, line: usize) -> bool {
    text(buf, line).trim().is_empty()
}

/// ip / ap: (첫 줄, 끝 줄).
pub fn paragraph_object(buf: &Buffer, at: usize, around: bool, count: usize) -> (usize, usize) {
    let last = last_line(buf);
    let line = line_of(buf, at);
    let blank = is_blank_line(buf, line);
    let mut a = line;
    while a > 0 && is_blank_line(buf, a - 1) == blank {
        a -= 1;
    }
    let mut b = line;
    let extend = |mut b: usize| {
        let kind = is_blank_line(buf, b);
        while b < last && is_blank_line(buf, b + 1) == kind {
            b += 1;
        }
        b
    };
    b = extend(b);
    let mut runs = 1;
    if around && b < last {
        b = extend(b + 1);
        runs += 1;
    } else if around && !blank && a > 0 {
        // 뒤에 빈 줄이 없으면 앞 빈 줄들을 넣는다.
        while a > 0 && is_blank_line(buf, a - 1) {
            a -= 1;
        }
    }
    for _ in 1..count {
        if b >= last {
            break;
        }
        b = extend(b + 1);
        if around && b < last {
            b = extend(b + 1);
        }
    }
    let _ = runs;
    (a, b)
}

/// } / {: 다음(앞) 빈 줄. 없으면 문서 끝(처음).
pub fn paragraph_forward(buf: &Buffer, from: usize, count: usize) -> usize {
    let last = last_line(buf);
    let mut line = line_of(buf, from);
    for _ in 0..count {
        // 지금 빈 줄들은 건너뛰고, 글 줄들을 지나 다음 빈 줄.
        while line < last && text(buf, line).is_empty() {
            line += 1;
        }
        while line < last && !text(buf, line).is_empty() {
            line += 1;
        }
        if line >= last && !text(buf, last).is_empty() {
            return buf.len();
        }
    }
    buf.line_start(line)
}

pub fn paragraph_back(buf: &Buffer, from: usize, count: usize) -> usize {
    let mut line = line_of(buf, from);
    for _ in 0..count {
        while line > 0 && text(buf, line).is_empty() {
            line -= 1;
        }
        while line > 0 && !text(buf, line).is_empty() {
            line -= 1;
        }
    }
    buf.line_start(line)
}

/// 커서 자리(없으면 뒤)의 단어 (* # 용): (구간, 낱말).
pub fn keyword_at(buf: &Buffer, at: usize) -> Option<(Range<usize>, String)> {
    let line = line_of(buf, at);
    let r = content(buf, line);
    let t = buf.slice(r.clone());
    let c = cells(&t);
    let i = cell_index(&c, at - r.start);
    let is_word = |k: usize| {
        !matches!(
            class_of(c[k].2, false),
            Class::Space | Class::Punct | Class::Empty
        )
    };
    let k = (i..c.len()).find(|&k| is_word(k))?;
    let mut a = k;
    while a > 0 && is_word(a - 1) && class_of(c[a - 1].2, false) == class_of(c[k].2, false) {
        a -= 1;
    }
    let mut b = k;
    while b + 1 < c.len() && class_of(c[b + 1].2, false) == class_of(c[k].2, false) {
        b += 1;
    }
    let range = r.start + c[a].0..r.start + c[b].1;
    Some((range.clone(), t[c[a].0..c[b].1].to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(s: &str) -> Buffer {
        Buffer::from_bytes(s.as_bytes().to_vec())
    }

    #[test]
    fn word_motions_like_vim() {
        let b = buf("foo.bar baz\n\n  한글abc qux");
        // w: foo → . → bar → baz → (빈 줄) → 한글 → abc → qux
        let mut at = 0;
        let mut stops = vec![];
        for _ in 0..7 {
            at = word_forward(&b, at, false, 1);
            stops.push(at);
        }
        assert_eq!(stops, [3, 4, 8, 12, 15, 21, 25]);
        // W: 공백만 경계
        assert_eq!(word_forward(&b, 0, true, 1), 8);
        // e
        assert_eq!(word_end(&b, 0, false, 1), 2);
        assert_eq!(word_end(&b, 2, false, 1), 3);
        assert_eq!(word_end(&b, 8, false, 1), 10);
        assert_eq!(word_end(&b, 10, false, 1), 18); // 빈 줄 건너 "한글" 끝(글)
        // b
        assert_eq!(word_back(&b, 25, false, 1), 21);
        assert_eq!(word_back(&b, 15, false, 1), 12);
        assert_eq!(word_back(&b, 12, false, 1), 8);
        assert_eq!(word_back(&b, 8, false, 2), 3);
        // ge
        assert_eq!(word_end_back(&b, 8, false, 1), 6);
        assert_eq!(word_end_back(&b, 21, false, 1), 18);
        // 문서 끝
        assert_eq!(word_forward(&b, 25, false, 1), b.len());
    }

    #[test]
    fn objects() {
        let b = buf("say \"hi there\" (a (b) c) end");
        assert_eq!(word_object(&b, 1, false, false), Some(0..3));
        assert_eq!(word_object(&b, 1, false, true), Some(0..4));
        assert_eq!(quote_object(&b, 7, '"', false), Some(5..13));
        assert_eq!(quote_object(&b, 7, '"', true), Some(4..15));
        assert_eq!(quote_object(&b, 0, '"', false), Some(5..13)); // 뒤의 첫 쌍
        assert_eq!(bracket_object(&b, 19, '(', ')', false, 1), Some(19..20));
        assert_eq!(bracket_object(&b, 19, '(', ')', false, 2), Some(16..23));
        assert_eq!(bracket_object(&b, 17, '(', ')', true, 1), Some(15..24));
        assert_eq!(match_bracket(&b, 15), Some(23));
        assert_eq!(match_bracket(&b, 23), Some(15));
    }

    #[test]
    fn paragraphs_and_clamp() {
        let b = buf("a\nb\n\nc\n\n\nd");
        assert_eq!(paragraph_object(&b, 0, false, 1), (0, 1));
        assert_eq!(paragraph_object(&b, 0, true, 1), (0, 2));
        assert_eq!(paragraph_object(&b, b.line_start(3), true, 1), (3, 5));
        assert_eq!(paragraph_forward(&b, 0, 1), b.line_start(2));
        assert_eq!(paragraph_forward(&b, 0, 2), b.line_start(4));
        assert_eq!(paragraph_back(&b, b.len(), 1), b.line_start(5));
        let b = buf("ab\r\n\r\nx");
        assert_eq!(clamp_normal(&b, 2), 1);
        assert_eq!(clamp_normal(&b, 4), 4);
        assert_eq!(char_end(&b, 4), 6);
        assert_eq!(text(&b, 0), "ab");
    }
}
