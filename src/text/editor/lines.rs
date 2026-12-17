//! 줄 단위 편집: 자동 들여쓰기, 들여쓰기·내어쓰기, 주석 토글, 줄 복제·옮기기,
//! 줄 이동(고 투 라인), 줄바꿈 방식 바꾸기.
//!
//! 여러 선택이 걸친 줄을 한꺼번에 고치고 실행 취소 한 단계로 기록한다. 수백만 줄을
//! 고쳐도 기록이 가볍도록 [`Spans`]에 모은다.

use std::ops::Range;

use super::{Editor, Kind, Selection};
use crate::text::Buffer;
use crate::text::history::Spans;
use crate::text::layout::{CELL, clusters, position_at, tab_width};

/// 줄 앞 공백·탭 바이트 수.
fn leading_ws(text: &str) -> usize {
    text.len() - text.trim_start_matches([' ', '\t']).len()
}

/// 내용 없는 줄 (`\r`만 남은 CRLF 줄 포함).
fn is_blank(text: &str) -> bool {
    text.trim_end_matches('\r')
        .trim_start_matches([' ', '\t'])
        .is_empty()
}

/// 정렬된 위치들((위치, 앞에 붙음))을 고친 뒤 문서 기준으로 옮긴다. `spans`는 앞에서
/// 뒤 순서. 넣은 자리에 있던 위치는 `stick`이면 넣은 글 앞에, 아니면 뒤에 남는다.
/// 지운 구간 안의 위치는 바꾼 글 뒤로.
fn map_sorted(positions: &[(usize, bool)], spans: &Spans) -> Vec<usize> {
    let mut i = 0;
    let mut delta = 0isize;
    positions
        .iter()
        .map(|&(p, stick)| {
            while i < spans.len() {
                let r = spans.range(i);
                if p < r.start || (p == r.start && stick) {
                    break;
                }
                let ins = spans.inserted(i).len();
                if p >= r.end {
                    delta += ins as isize - r.len() as isize;
                    i += 1;
                    continue;
                }
                return (r.start as isize + delta) as usize + ins;
            }
            (p as isize + delta) as usize
        })
        .collect()
}

/// 문서 앞부분의 들여쓰기를 보고 들여쓰기 한 단계를 어림한다: 탭으로 들여쓴 줄이
/// 많으면 탭, 공백이 많으면 이웃 줄 사이 들여쓰기 차이 중 가장 흔한 것(2·4·8칸).
/// 들여쓴 줄이 거의 없으면 None.
pub fn detect_indent(buf: &Buffer) -> Option<String> {
    const SAMPLE: usize = 256 << 10;
    let mut end = buf.len().min(SAMPLE);
    while !buf.is_char_boundary(end) {
        end -= 1;
    }
    let text = buf.slice(0..end);
    let (mut tabs, mut spaces) = (0usize, 0usize);
    // 차이 2, 4, 8칸이 나온 횟수
    let mut deltas = [0usize; 3];
    let mut prev = 0usize;
    for line in text.lines().take(10_000) {
        let rest = line.trim_start_matches([' ', '\t']);
        if rest.is_empty() {
            continue;
        }
        let ws = &line[..line.len() - rest.len()];
        if ws.starts_with('\t') {
            tabs += 1;
            continue;
        }
        if ws.is_empty() {
            prev = 0;
            continue;
        }
        // C 주석 이어지는 줄(" * ")은 한 칸 어긋나 있으니 세지 않는다.
        if rest.starts_with('*') && ws.len() % 2 == 1 {
            continue;
        }
        spaces += 1;
        let n = ws.bytes().take_while(|&b| b == b' ').count();
        match n.abs_diff(prev) {
            2 => deltas[0] += 1,
            4 => deltas[1] += 1,
            8 => deltas[2] += 1,
            _ => {}
        }
        prev = n;
    }
    if tabs + spaces < 3 {
        return None;
    }
    if tabs >= spaces {
        return Some("\t".to_string());
    }
    // 같으면 4 > 2 > 8 순.
    let width = [(deltas[1], 4), (deltas[0], 2), (deltas[2], 8)]
        .into_iter()
        .max_by_key(|&(count, w)| (count, w == 4, w == 2))
        .filter(|&(count, _)| count > 0)
        .map_or(4, |(_, w)| w);
    Some(" ".repeat(width))
}

impl Editor {
    /// 줄을 바꿀 때 윗줄 들여쓰기를 따를지.
    pub fn set_auto_indent(&mut self, on: bool) {
        self.auto_indent = on;
    }

    /// 들여쓰기 한 단계로 쓸 글자 (탭 하나 또는 공백 여럿).
    pub fn set_indent_unit(&mut self, unit: &str) {
        if !unit.is_empty() && unit.bytes().all(|b| b == b' ' || b == b'\t') {
            self.indent_unit = unit.to_string();
        }
    }

    /// 이 문서의 줄바꿈 방식으로 줄을 바꾼다. 자동 들여쓰기가 켜져 있으면 커서 앞
    /// 들여쓰기를 새 줄에도 넣고, 공백뿐인 줄 끝에서 바꾸면 그 공백을 지운다
    /// (빈 줄에 공백이 남지 않게).
    pub fn insert_newline(&mut self) {
        self.break_line(true);
    }

    /// [`Editor::insert_newline`]과 같되 `trim`이 아니면 윗줄 공백을 그대로 둔다
    /// (vi 입력 모드: `.` 반복이 넣은 글만 다시 넣도록 앞 글자를 건드리지 않는다).
    pub fn break_line(&mut self, trim: bool) {
        if !self.auto_indent {
            return self.insert(self.newline);
        }
        let buf = &self.buffer;
        let edits: Vec<(Range<usize>, String)> = self
            .sels
            .iter()
            .map(|s| {
                let r = s.range();
                let line_start = buf.line_start(buf.line_of_offset(r.start));
                let ws = buf
                    .bytes_in(line_start..r.start)
                    .take_while(|&b| b == b' ' || b == b'\t')
                    .count();
                let indent = buf.slice(line_start..line_start + ws);
                let text = format!("{}{indent}", self.newline);
                let at_end = match buf.byte_at(r.end) {
                    None | Some(b'\n') => true,
                    Some(b'\r') => buf.byte_at(r.end + 1) == Some(b'\n'),
                    _ => false,
                };
                if trim && ws > 0 && line_start + ws == r.start && at_end {
                    (line_start..r.end, text)
                } else {
                    (r, text)
                }
            })
            .collect();
        let edits = edits.iter().map(|(r, t)| (r.clone(), t.as_str())).collect();
        self.edit(edits, Kind::Other, self.cursors());
    }

    /// `line`의 줄바꿈 뒤 위치 (마지막 줄이면 문서 끝).
    fn line_end_with_break(&self, line: usize) -> usize {
        if line + 1 < self.buffer.line_count() {
            self.buffer.line_start(line + 1)
        } else {
            self.buffer.len()
        }
    }

    /// 선택들이 걸친 줄 묶음 (첫 줄, 끝 줄), 앞에서 뒤 순서. 줄 처음에서 끝나는 선택은
    /// 그 줄을 넣지 않는다. 겹치는 묶음은 합치고, `join_adjacent`면 맞닿은 것도 합친다.
    fn line_blocks(&self, join_adjacent: bool) -> Vec<(usize, usize)> {
        let buf = &self.buffer;
        let mut out: Vec<(usize, usize)> = Vec::new();
        for s in &self.sels {
            let r = s.range();
            let a = buf.line_of_offset(r.start);
            let mut b = buf.line_of_offset(r.end);
            if b > a && r.end == buf.line_start(b) {
                b -= 1;
            }
            if let Some(last) = out.last_mut()
                && (a <= last.1 || (join_adjacent && a == last.1 + 1))
            {
                last.1 = last.1.max(b);
                continue;
            }
            out.push((a, b));
        }
        out
    }

    /// 선택들이 걸친 줄마다 `f(줄 시작, 내용)`을 부른다 (`\n` 제외, `\r`은 남음).
    fn for_each_selected_line(&self, mut f: impl FnMut(usize, &str)) {
        for (a, b) in self.line_blocks(false) {
            self.buffer.for_each_line(a..b + 1, &mut f);
        }
    }

    /// 줄 단위 편집을 적용하고 선택을 따라 옮긴다. 비어 있지 않은 선택의 시작은 넣은
    /// 글 앞에 남아 (줄 처음부터 고른 줄은 계속 줄 전체가 선택됨), 커서는 넣은 글 뒤로.
    fn edit_lines(&mut self, spans: Spans) -> bool {
        if spans.is_empty() {
            return false;
        }
        let positions: Vec<(usize, bool)> = self
            .sels
            .iter()
            .flat_map(|s| {
                let r = s.range();
                [(r.start, !r.is_empty()), (r.end, false)]
            })
            .collect();
        let mapped = map_sorted(&positions, &spans);
        let sels = self
            .sels
            .iter()
            .zip(mapped.as_chunks::<2>().0)
            .map(|(s, m)| {
                if s.head >= s.anchor {
                    Selection::new(m[0], m[1])
                } else {
                    Selection::new(m[1], m[0])
                }
            })
            .collect();
        self.commit_lines(spans, sels, self.primary);
        true
    }

    /// 묶음을 적용하고 선택을 `sels`(고친 뒤 문서 기준)로 두고 한 단계로 기록한다.
    fn commit_lines(&mut self, mut spans: Spans, sels: Vec<Selection>, primary: usize) {
        let before = self.cursors();
        for i in 0..spans.len() {
            let deleted = self.buffer.slice(spans.range(i));
            spans.push_deleted(&deleted);
        }
        self.apply_to_buffer(&spans.forward());
        self.sels = sels;
        self.primary = primary;
        self.normalize();
        let after = self.cursors();
        self.history.record_spans(spans, before, after);
    }

    /// Tab 키: 여러 줄에 걸친 선택이 있으면 그 줄들을 들여쓰고, 아니면 들여쓰기
    /// 한 단계를 넣는다 (선택은 바뀜).
    pub fn insert_tab(&mut self) {
        let buf = &self.buffer;
        let multi_line = self.sels.iter().any(|s| {
            let r = s.range();
            !r.is_empty() && buf.line_of_offset(r.start) != buf.line_of_offset(r.end)
        });
        if multi_line {
            self.indent_lines();
        } else if self.indent_unit.starts_with(' ') {
            // 공백 들여쓰기: 커서마다 다음 들여쓰기 자리까지 공백을 넣는다.
            let width = self.indent_unit.len();
            let buf = &self.buffer;
            let texts: Vec<String> = self
                .sels
                .iter()
                .map(|s| {
                    let at = s.range().start;
                    let line_start = buf.line_start(buf.line_of_offset(at));
                    // 아주 긴 줄은 앞부분만 본다 (칸 수가 틀려도 공백 수만 달라진다).
                    let from = at.saturating_sub(4096).max(line_start);
                    let from = (from..=at).find(|&p| buf.is_char_boundary(p)).unwrap_or(at);
                    let column = position_at(&buf.slice(from..at), usize::MAX) / CELL;
                    " ".repeat(width - column % width)
                })
                .collect();
            let edits = self
                .sels
                .iter()
                .zip(&texts)
                .map(|(s, t)| (s.range(), t.as_str()))
                .collect();
            self.edit(edits, Kind::Other, self.cursors());
        } else {
            let unit = self.indent_unit.clone();
            self.insert(&unit);
        }
    }

    /// 들여쓰기 한 단계 (탭 하나 또는 공백 여럿).
    pub fn indent_unit(&self) -> &str {
        &self.indent_unit
    }

    /// 선택이 걸친 줄을 한 단계 들여쓴다 (빈 줄은 그대로).
    pub fn indent_lines(&mut self) -> bool {
        let mut spans = Spans::default();
        let unit = self.indent_unit.clone();
        self.for_each_selected_line(|start, text| {
            if !text.trim_end_matches('\r').is_empty() {
                spans.push(start..start, &unit);
            }
        });
        self.edit_lines(spans)
    }

    /// 선택이 걸친 줄을 한 단계 내어쓴다: 앞 탭 하나, 또는 한 단계 폭까지의 공백
    /// (공백 뒤 탭이 오면 그 탭까지).
    pub fn outdent_lines(&mut self) -> bool {
        let width = if self.indent_unit.starts_with(' ') {
            self.indent_unit.len()
        } else {
            tab_width()
        };
        let mut spans = Spans::default();
        self.for_each_selected_line(|start, text| {
            let mut n = 0;
            for b in text.bytes().take(width) {
                match b {
                    b'\t' => {
                        n += 1;
                        break;
                    }
                    b' ' => n += 1,
                    _ => break,
                }
            }
            if n > 0 {
                spans.push(start..start + n, "");
            }
        });
        self.edit_lines(spans)
    }

    /// 선택이 걸친 줄을 줄 주석으로 바꾸거나 되돌린다. 빈 줄이 아닌 줄이 모두 주석이면
    /// 주석 표시(와 뒤 공백 하나)를 지우고, 아니면 공통 들여쓰기 자리에 `prefix `를 넣는다.
    pub fn toggle_comment(&mut self, prefix: &str) -> bool {
        // (줄 시작, 들여쓰기 바이트 수, 주석인지)
        let mut lines: Vec<(usize, usize, bool)> = Vec::new();
        let mut common: Option<String> = None;
        self.for_each_selected_line(|start, text| {
            if is_blank(text) {
                return;
            }
            let ws = leading_ws(text);
            let commented = text[ws..].starts_with(prefix);
            lines.push((start, ws, commented));
            let indent = &text[..ws];
            common = Some(match common.take() {
                None => indent.to_string(),
                Some(c) => {
                    let n = c
                        .bytes()
                        .zip(indent.bytes())
                        .take_while(|(x, y)| x == y)
                        .count();
                    c[..n].to_string()
                }
            });
        });
        let mut spans = Spans::default();
        if lines.iter().all(|l| l.2) {
            for &(start, ws, _) in &lines {
                let at = start + ws + prefix.len();
                let space = usize::from(self.buffer.byte_at(at) == Some(b' '));
                spans.push(start + ws..at + space, "");
            }
        } else {
            let at = common.map_or(0, |c| c.len());
            let text = format!("{prefix} ");
            for &(start, _, _) in &lines {
                spans.push(start + at..start + at, &text);
            }
        }
        self.edit_lines(spans)
    }

    /// 선택이 걸친 줄을 바로 아래에 복제하고, 선택을 복제한 줄로 옮긴다.
    pub fn duplicate_lines(&mut self) {
        let blocks = self.line_blocks(true);
        let mut spans = Spans::default();
        // 묶음마다 (시작, 끝(줄바꿈 뒤), 옮길 거리)
        let mut shifts: Vec<(usize, usize, usize)> = Vec::new();
        let mut grown = 0;
        for (a, b) in blocks {
            let start = self.buffer.line_start(a);
            let end = self.line_end_with_break(b);
            let block = self.buffer.slice(start..end);
            let text = if b + 1 < self.buffer.line_count() {
                block
            } else {
                // 마지막 줄 (줄바꿈 없음): 앞에 줄바꿈을 붙여 끝에 넣는다.
                format!("{}{block}", self.newline)
            };
            grown += text.len();
            shifts.push((start, end, grown));
            spans.push(end..end, &text);
        }
        let sels = self.shifted(&shifts, |p, shift| p + shift);
        self.commit_lines(spans, sels, self.primary);
    }

    /// 선택마다 들어 있는 묶음의 거리만큼 옮긴 선택. `shifts`는 (시작, 끝, 거리),
    /// 묶음 밖 선택은 앞 묶음까지의 거리(`base`)를 쓴다.
    fn shifted(
        &self,
        shifts: &[(usize, usize, usize)],
        apply: impl Fn(usize, usize) -> usize,
    ) -> Vec<Selection> {
        let mut j = 0;
        self.sels
            .iter()
            .map(|s| {
                let r = s.range();
                while j < shifts.len() && shifts[j].1 < r.start {
                    j += 1;
                }
                let shift = shifts.get(j).map_or(0, |b| b.2);
                Selection::new(apply(s.anchor, shift), apply(s.head, shift))
            })
            .collect()
    }

    /// 선택이 걸친 줄을 한 줄 위(`up`)나 아래로 옮긴다. 문서 끝에 닿은 묶음이 있으면
    /// 아무것도 하지 않고 false.
    pub fn move_lines(&mut self, up: bool) -> bool {
        let blocks = self.line_blocks(true);
        let count = self.buffer.line_count();
        if blocks
            .iter()
            .any(|&(a, b)| if up { a == 0 } else { b + 1 >= count })
        {
            return false;
        }
        let buf = &self.buffer;
        let break_of = |text: &str| -> &'static str {
            if text.ends_with("\r\n") {
                "\r\n"
            } else if text.ends_with('\n') {
                "\n"
            } else {
                ""
            }
        };
        let mut spans = Spans::default();
        // (묶음 시작, 묶음 끝, 옮길 거리, 바꾼 구간 끝)
        let mut moves: Vec<(usize, usize, isize, usize)> = Vec::new();
        for (a, b) in blocks {
            let start = buf.line_start(a);
            let end = self.line_end_with_break(b);
            let block = buf.slice(start..end);
            if up {
                let other_start = buf.line_start(a - 1);
                let other = buf.slice(other_start..start);
                let text = match break_of(&block) {
                    // 옮기는 묶음이 마지막 줄: 위 줄의 줄바꿈을 가져온다.
                    "" => {
                        let nl = break_of(&other);
                        format!("{block}{nl}{}", &other[..other.len() - nl.len()])
                    }
                    _ => format!("{block}{other}"),
                };
                moves.push((start, end, -(other.len() as isize), end));
                spans.push(other_start..end, &text);
            } else {
                let other_end = self.line_end_with_break(b + 1);
                let other = buf.slice(end..other_end);
                let (text, first) = match break_of(&other) {
                    "" => {
                        let nl = break_of(&block);
                        let first = format!("{other}{nl}");
                        (
                            format!("{first}{}", &block[..block.len() - nl.len()]),
                            first,
                        )
                    }
                    _ => (format!("{other}{block}"), other),
                };
                moves.push((start, end, first.len() as isize, other_end));
                spans.push(start..other_end, &text);
            }
        }
        // 한 묶음은 옆 줄과 자리만 바꾸므로 묶음 밖 위치는 그대로다.
        let mut j = 0;
        let sels: Vec<Selection> = self
            .sels
            .iter()
            .map(|s| {
                let r = s.range();
                while j < moves.len() && moves[j].1 < r.start {
                    j += 1;
                }
                // 마지막 줄과 자리를 바꾸면 묶음 끝 줄바꿈이 앞으로 가므로 구간 끝을 넘지 않게.
                let (shift, limit) = moves
                    .get(j)
                    .filter(|m| m.0 <= r.start)
                    .map_or((0, usize::MAX), |m| (m.2, m.3));
                let at = |p: usize| ((p as isize + shift) as usize).min(limit);
                Selection::new(at(s.anchor), at(s.head))
            })
            .collect();
        self.commit_lines(spans, sels, self.primary);
        true
    }

    /// `line`번째 줄(1부터)의 `column`번째 글자(1부터, 글자 묶음 단위) 위치로 커서를
    /// 옮긴다. 넘는 값은 끝으로 맞춘다.
    pub fn go_to_line(&mut self, line: usize, column: usize) {
        let buf = &self.buffer;
        let line = line.clamp(1, buf.line_count()) - 1;
        let range = buf.line_range(line);
        let end = if range.end > range.start
            && buf.byte_at(range.end - 1) == Some(b'\r')
            && line + 1 < buf.line_count()
        {
            range.end - 1
        } else {
            range.end
        };
        let mut at = range.start;
        if column > 1 {
            // 긴 줄도 앞부분만 본다.
            let look = (end - range.start).min((column - 1) * 64 + 64);
            let mut look_end = range.start + look;
            while !buf.is_char_boundary(look_end) {
                look_end -= 1;
            }
            let text = buf.slice(range.start..look_end);
            at = match clusters(&text).nth(column - 1) {
                Some((i, ..)) => range.start + i,
                None => look_end,
            };
        }
        self.set_cursor(at, false);
    }

    /// 문서 줄바꿈을 `newline`("\n" 또는 "\r\n")으로 바꾸고 모든 줄 끝을 맞춘다.
    /// 실행 취소 한 단계. 이미 같으면 줄 끝만 맞춘다 (섞인 문서). 바꾼 줄 수.
    pub fn convert_newlines(&mut self, newline: &'static str) -> usize {
        let to_crlf = newline == "\r\n";
        let mut spans = Spans::default();
        let mut prev = 0u8;
        for (pos, chunk) in self.buffer.chunks_in(0..self.buffer.len()) {
            for (i, &b) in chunk.iter().enumerate() {
                if b == b'\n' {
                    let at = pos + i;
                    if to_crlf && prev != b'\r' {
                        spans.push(at..at, "\r");
                    } else if !to_crlf && prev == b'\r' {
                        spans.push(at - 1..at, "");
                    }
                }
                prev = b;
            }
        }
        let from = self.newline;
        if spans.is_empty() && from == newline {
            return 0;
        }
        let count = spans.len();
        let before = self.cursors();
        // 줄 끝(`\n` 앞) 커서는 넣은 `\r` 앞에 남아야 줄 끝에 그대로 있다.
        let positions: Vec<(usize, bool)> = self
            .sels
            .iter()
            .flat_map(|s| [(s.anchor.min(s.head), true), (s.anchor.max(s.head), true)])
            .collect();
        let mapped = map_sorted(&positions, &spans);
        for i in 0..spans.len() {
            let deleted = self.buffer.slice(spans.range(i));
            spans.push_deleted(&deleted);
        }
        if !spans.is_empty() {
            self.apply_to_buffer(&spans.forward());
        }
        for (s, m) in self.sels.iter_mut().zip(mapped.as_chunks::<2>().0) {
            *s = if s.head >= s.anchor {
                Selection::new(m[0], m[1])
            } else {
                Selection::new(m[1], m[0])
            };
        }
        self.newline = newline;
        self.normalize();
        let after = self.cursors();
        self.history
            .record_newline(spans, from, newline, before, after);
        count
    }
}

#[cfg(test)]
mod tests {
    use super::super::Editor;
    use crate::text::Buffer;

    fn editor(text: &str) -> Editor {
        Editor::new(Buffer::from_bytes(text.as_bytes().to_vec()))
    }

    fn text(e: &Editor) -> String {
        e.buffer().text()
    }

    /// 실행 취소하면 처음으로, 다시 실행하면 고친 뒤로 돌아오는지.
    fn round_trip(e: &mut Editor, before: &str) {
        let after = text(e);
        let sels = e.selections().to_vec();
        e.undo();
        assert_eq!(text(e), before);
        e.redo();
        assert_eq!(text(e), after);
        assert_eq!(e.selections(), sels.as_slice());
    }

    #[test]
    fn auto_indent_follows_line_and_trims_blank_lines() {
        let mut e = editor("fn a() {\n    let x = 1;");
        e.set_auto_indent(true);
        e.set_cursor(e.buffer().len(), false);
        e.insert_newline();
        assert_eq!(text(&e), "fn a() {\n    let x = 1;\n    ");
        // 공백뿐인 줄에서 다시 바꾸면 그 줄 공백은 지운다.
        e.insert_newline();
        assert_eq!(text(&e), "fn a() {\n    let x = 1;\n\n    ");
        // 들여쓰기 중간에서 바꾸면 커서 앞 공백만 따른다.
        let mut e = editor("\t\tx");
        e.set_auto_indent(true);
        e.set_cursor(1, false);
        e.insert_newline();
        assert_eq!(text(&e), "\t\n\t\tx");
        // vi용: 공백을 지우지 않는다.
        let mut e = editor("  ");
        e.set_auto_indent(true);
        e.set_cursor(2, false);
        e.break_line(false);
        assert_eq!(text(&e), "  \n  ");
        // CRLF 문서
        let mut e = editor("  a\r\nb");
        e.set_auto_indent(true);
        e.set_cursor(3, false);
        e.insert_newline();
        assert_eq!(text(&e), "  a\r\n  \r\nb");
        // 꺼져 있으면 그냥 줄바꿈
        let mut e = editor("  a");
        e.set_cursor(3, false);
        e.insert_newline();
        assert_eq!(text(&e), "  a\n");
    }

    #[test]
    fn indent_and_outdent_selected_lines() {
        let before = "a\n\n  b\nc";
        let mut e = editor(before);
        e.select(0, 6); // a ~ b 앞까지
        assert!(e.indent_lines());
        assert_eq!(text(&e), "\ta\n\n\t  b\nc");
        // 선택은 줄 처음부터 그대로, 끝은 따라간다.
        assert_eq!(e.selection(), 0..8);
        round_trip(&mut e, before);
        assert!(e.outdent_lines());
        assert_eq!(text(&e), before);
        // 공백 들여쓰기: 한 단계 폭까지만, 공백 뒤 탭은 함께.
        let mut e = editor("      x\n  \ty\nz");
        e.set_indent_unit("    ");
        e.select_all();
        assert!(e.outdent_lines());
        assert_eq!(text(&e), "  x\ny\nz");
        assert!(e.indent_lines());
        assert_eq!(text(&e), "      x\n    y\n    z");
        // 줄 처음에서 끝나는 선택은 그 줄을 넣지 않는다.
        let mut e = editor("a\nb\n");
        e.select(0, 2);
        e.indent_lines();
        assert_eq!(text(&e), "\ta\nb\n");
        // 커서만 있어도 그 줄을 들여쓰고 커서는 같은 글자 앞에 남는다.
        let mut e = editor("ab");
        e.set_cursor(1, false);
        e.indent_lines();
        assert_eq!((text(&e).as_str(), e.head()), ("\tab", 2));
        assert!(!editor("x").outdent_lines());
    }

    #[test]
    fn toggle_line_comments() {
        let before = "  if a {\n\n    b();\n  }";
        let mut e = editor(before);
        e.select_all();
        assert!(e.toggle_comment("//"));
        assert_eq!(text(&e), "  // if a {\n\n  //   b();\n  // }");
        round_trip(&mut e, before);
        assert!(e.toggle_comment("//"));
        assert_eq!(text(&e), before);
        // 하나라도 주석이 아니면 모두 주석으로.
        let mut e = editor("# a\nb");
        e.select_all();
        e.toggle_comment("#");
        assert_eq!(text(&e), "# # a\n# b");
        // 뒤 공백이 없는 주석도 지운다.
        let mut e = editor("--x\n  -- y");
        e.select_all();
        e.toggle_comment("--");
        assert_eq!(text(&e), "x\n  y");
        // 커서 자리 유지: 글자 앞에 있던 커서는 그 글자 앞에.
        let mut e = editor("abc");
        e.set_cursor(1, false);
        e.toggle_comment("//");
        assert_eq!((text(&e).as_str(), e.head()), ("// abc", 4));
        // 탭과 공백이 섞인 들여쓰기는 공통 부분에 넣는다.
        let mut e = editor("\tx\n  y");
        e.select_all();
        e.toggle_comment("#");
        assert_eq!(text(&e), "# \tx\n#   y");
    }

    #[test]
    fn duplicate_lines_moves_selection_to_copy() {
        let before = "a\nbc\nd";
        let mut e = editor(before);
        e.set_cursor(3, false); // b|c
        e.duplicate_lines();
        assert_eq!(text(&e), "a\nbc\nbc\nd");
        assert_eq!(e.head(), 6);
        round_trip(&mut e, before);
        // 마지막 줄
        let mut e = editor("a\r\nb");
        e.set_cursor(4, false);
        e.duplicate_lines();
        assert_eq!(text(&e), "a\r\nb\r\nb");
        assert_eq!(e.head(), 7);
        // 여러 줄 선택과 여러 커서
        let mut e = editor("1\n2\n3\n4");
        e.set_cursors(&[0, 6], 1);
        e.duplicate_lines();
        assert_eq!(text(&e), "1\n1\n2\n3\n4\n4");
        let heads: Vec<usize> = e.selections().iter().map(|s| s.head).collect();
        assert_eq!(heads, vec![2, 10]);
    }

    #[test]
    fn move_lines_up_and_down() {
        let before = "a\nb\nc";
        let mut e = editor(before);
        e.set_cursor(2, false); // b
        assert!(e.move_lines(true));
        assert_eq!((text(&e).as_str(), e.head()), ("b\na\nc", 0));
        assert!(!e.move_lines(true));
        round_trip(&mut e, before);
        assert!(e.move_lines(false));
        assert!(e.move_lines(false));
        assert_eq!((text(&e).as_str(), e.head()), ("a\nc\nb", 4));
        assert!(!e.move_lines(false));
        // 마지막 줄을 위로: 줄바꿈이 따라 바뀐다 (CRLF).
        let mut e = editor("x\r\ny\r\nz");
        e.set_cursor(6, false);
        assert!(e.move_lines(true));
        assert_eq!((text(&e).as_str(), e.head()), ("x\r\nz\r\ny", 3));
        e.move_lines(false);
        assert_eq!(text(&e), "x\r\ny\r\nz");
        // 여러 줄 선택은 함께, 선택은 따라간다.
        let mut e = editor("1\n2\n3\n4\n");
        e.select(2, 5); // 2 ~ 3
        assert!(e.move_lines(false));
        assert_eq!(text(&e), "1\n4\n2\n3\n");
        assert_eq!(e.selection(), 4..7);
        // 끝의 빈 줄 아래로는 내려가고, 거기서 더는 안 된다.
        assert!(e.move_lines(false));
        assert_eq!(text(&e), "1\n4\n\n2\n3");
        assert!(!e.move_lines(false));
    }

    #[test]
    fn tab_indents_only_multi_line_selections() {
        let mut e = editor("ab\ncd");
        e.select(0, 1);
        e.insert_tab();
        assert_eq!(text(&e), "\tb\ncd");
        e.select(0, 5);
        e.insert_tab();
        assert_eq!(text(&e), "\t\tb\n\tcd");
        e.set_indent_unit("  ");
        e.set_cursor(0, false);
        e.insert_tab();
        assert_eq!(text(&e), "  \t\tb\n\tcd");
    }

    #[test]
    fn tab_inserts_spaces_to_next_stop() {
        let mut e = editor("ab\n한");
        e.set_indent_unit("    ");
        e.set_cursors(&[2, 6], 0);
        e.insert_tab();
        // ab|  → 2칸, 한(2칸 남짓)| → 나머지
        let t = text(&e);
        assert!(t.starts_with("ab  \n한 "), "{t:?}");
        assert!(e.can_undo());
    }

    #[test]
    fn detect_indent_from_text() {
        let detect = |t: &str| super::detect_indent(&Buffer::from_bytes(t.as_bytes().to_vec()));
        assert_eq!(detect("a\n\tb\n\tc\n\t\td\n"), Some("\t".into()));
        assert_eq!(detect("a {\n  b {\n    c\n  }\n}\n"), Some("  ".into()));
        assert_eq!(detect("a:\n    b\n    c\n        d\n"), Some("    ".into()));
        assert_eq!(detect("/*\n * x\n * y\n */\nf() {\n    g\n}\n"), None);
        assert_eq!(detect("plain\ntext\n"), None);
    }

    #[test]
    fn go_to_line_and_column() {
        let mut e = editor("ab\r\n한글x\r\nz");
        e.go_to_line(2, 1);
        assert_eq!(e.head(), 4);
        e.go_to_line(2, 3);
        assert_eq!(e.head(), 10);
        // 넘으면 줄 끝 (\r 앞)
        e.go_to_line(2, 99);
        assert_eq!(e.head(), 11);
        e.go_to_line(99, 1);
        assert_eq!(e.head(), 13);
        e.go_to_line(0, 1);
        assert_eq!(e.head(), 0);
    }

    #[test]
    fn convert_newlines_both_ways_with_undo() {
        let before = "a\nb\r\nc\n";
        let mut e = editor(before);
        assert_eq!(e.newline(), "\n");
        e.set_cursor(5, false); // c 앞
        assert_eq!(e.convert_newlines("\r\n"), 2);
        assert_eq!(text(&e), "a\r\nb\r\nc\r\n");
        assert_eq!((e.newline(), e.head()), ("\r\n", 6));
        e.insert_newline();
        assert_eq!(text(&e), "a\r\nb\r\n\r\nc\r\n");
        e.undo();
        e.undo();
        assert_eq!((text(&e).as_str(), e.newline()), (before, "\n"));
        e.redo();
        assert_eq!(
            (text(&e).as_str(), e.newline()),
            ("a\r\nb\r\nc\r\n", "\r\n")
        );
        assert_eq!(e.convert_newlines("\n"), 3);
        assert_eq!(text(&e), "a\nb\nc\n");
        assert_eq!(e.convert_newlines("\n"), 0);
        assert!(e.can_undo());
        // 줄이 없어도 방식은 바뀐다.
        let mut e = editor("");
        e.convert_newlines("\r\n");
        e.insert_newline();
        assert_eq!(text(&e), "\r\n");
    }
}
