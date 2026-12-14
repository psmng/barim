//! 문서 하나의 편집 상태: 버퍼 + 커서/선택 + 이동·삭제 규칙.
//!
//! 플랫폼과 무관하게 여기서 모든 편집 규칙을 정하고 테스트한다.
//! 위치는 모두 버퍼의 UTF-8 바이트 오프셋이다.

use std::ops::Range;

use super::Buffer;
use super::history::{Change, Edit, History, Kind, Replacement};
use super::layout::{byte_at_column, column_at};
use super::search::Searcher;

/// 커서 이동 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
    /// 여러 줄 위/아래 (페이지 이동).
    LinesUp(usize),
    LinesDown(usize),
}

pub struct Editor {
    buffer: Buffer,
    /// 선택의 고정된 끝. 선택이 없으면 `head`와 같다.
    anchor: usize,
    /// 커서 위치 (선택의 움직이는 끝).
    head: usize,
    /// 위·아래로 움직일 때 유지할 칸. 좌우 이동이나 입력을 하면 잊는다.
    goal_column: Option<usize>,
    history: History,
    /// 이 문서의 줄바꿈 ("\n" 또는 "\r\n"). 첫 줄을 보고 정한다.
    newline: &'static str,
}

/// `\r\n`, `\r`, `\n`을 모두 `newline`으로 바꾼다.
fn normalize_newlines(text: &str, newline: &str) -> String {
    if !text.contains('\r') && newline == "\n" {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push_str(newline);
            }
            '\n' => out.push_str(newline),
            c => out.push(c),
        }
    }
    out
}

/// 단어 이동용 글자 종류.
#[derive(PartialEq, Eq)]
enum CharClass {
    Space,
    Word,
    Punct,
}

fn class_of(ch: char) -> CharClass {
    if ch.is_whitespace() {
        CharClass::Space
    } else if ch.is_alphanumeric() || ch == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

impl Editor {
    pub fn new(buffer: Buffer) -> Self {
        let newline = if buffer.line(0).ends_with('\r') {
            "\r\n"
        } else {
            "\n"
        };
        Self {
            buffer,
            anchor: 0,
            head: 0,
            goal_column: None,
            history: History::default(),
            newline,
        }
    }

    /// 마지막 저장(또는 열기) 이후 내용이 바뀌었는지.
    pub fn is_modified(&self) -> bool {
        self.history.is_modified()
    }

    /// 지금 상태를 저장된 상태로 표시한다.
    pub fn mark_saved(&mut self) {
        self.history.mark_saved();
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn undo(&mut self) {
        let Some(step) = self.history.pop_undo() else {
            return;
        };
        match &step.change {
            Change::Edits(edits) => {
                for e in edits.iter().rev() {
                    self.buffer.delete(e.offset..e.offset + e.inserted.len());
                    self.buffer.insert(e.offset, &e.deleted);
                }
            }
            Change::Replace(r) => {
                self.buffer.replace_many(&r.backward());
            }
        }
        (self.anchor, self.head) = step.before;
        self.goal_column = None;
        self.history.push_redo(step);
    }

    pub fn redo(&mut self) {
        let Some(step) = self.history.pop_redo() else {
            return;
        };
        match &step.change {
            Change::Edits(edits) => {
                for e in edits {
                    self.buffer.delete(e.offset..e.offset + e.deleted.len());
                    self.buffer.insert(e.offset, &e.inserted);
                }
            }
            Change::Replace(r) => {
                self.buffer.replace_many(&r.forward());
            }
        }
        (self.anchor, self.head) = step.after;
        self.goal_column = None;
        self.history.push_undo(step);
    }

    /// `range`를 `text`로 바꾸고 기록한다. 커서는 넣은 글자 뒤로.
    fn replace(&mut self, range: Range<usize>, text: &str, kind: Kind, before: (usize, usize)) {
        if range.is_empty() && text.is_empty() {
            (self.anchor, self.head) = before;
            return;
        }
        let deleted = self.buffer.slice(range.clone());
        self.buffer.delete(range.clone());
        self.buffer.insert(range.start, text);
        let head = range.start + text.len();
        (self.anchor, self.head) = (head, head);
        self.goal_column = None;
        let edit = Edit {
            offset: range.start,
            deleted,
            inserted: text.to_string(),
        };
        self.history.record(edit, kind, before, (head, head));
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    /// 마지막으로 물어본 뒤 문서를 고친 곳 중 가장 앞 위치 (구문 강조용).
    pub fn take_changed_from(&mut self) -> Option<usize> {
        self.buffer.take_changed_from()
    }

    /// 이 문서의 줄바꿈 ("\n" 또는 "\r\n").
    pub fn newline(&self) -> &'static str {
        self.newline
    }

    /// 커서 위치.
    pub fn head(&self) -> usize {
        self.head
    }

    /// 선택 범위 (앞→뒤 순서). 선택이 없으면 빈 범위.
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn has_selection(&self) -> bool {
        self.anchor != self.head
    }

    /// 커서를 `offset`으로 옮긴다. `extend`면 선택을 늘린다.
    pub fn set_cursor(&mut self, offset: usize, extend: bool) {
        let offset = self.clamp_to_boundary(offset);
        self.head = offset;
        if !extend {
            self.anchor = offset;
        }
        self.goal_column = None;
    }

    /// 두 위치 사이를 선택한다.
    pub fn select(&mut self, anchor: usize, head: usize) {
        self.anchor = self.clamp_to_boundary(anchor);
        self.head = self.clamp_to_boundary(head);
        self.goal_column = None;
    }

    /// `offset`이 있는 단어(또는 공백·기호 덩어리)를 선택한다. 더블클릭용.
    pub fn select_word_at(&mut self, offset: usize) {
        let offset = self.clamp_to_boundary(offset);
        let (line, byte) = self.line_and_byte(offset);
        let text = self.buffer.line(line);
        let start = offset - byte;
        // 커서 오른쪽 글자 기준, 줄 끝이면 왼쪽 글자 기준.
        let Some(ch) = text[byte..]
            .chars()
            .next()
            .or_else(|| text[..byte].chars().next_back())
        else {
            return self.set_cursor(offset, false);
        };
        let class = class_of(ch);
        let left = text[..byte]
            .char_indices()
            .rev()
            .take_while(|&(_, c)| class_of(c) == class)
            .last()
            .map_or(byte, |(i, _)| i);
        let right = text[byte..]
            .char_indices()
            .find(|&(_, c)| class_of(c) != class)
            .map_or(text.len(), |(i, _)| byte + i);
        self.select(start + left, start + right);
    }

    /// `offset`이 있는 줄 전체(줄바꿈 포함)를 선택한다. 세 번 클릭용.
    pub fn select_line_at(&mut self, offset: usize) {
        let line = self.buffer.line_of_offset(offset.min(self.buffer.len()));
        let range = self.buffer.line_range(line);
        let end = if line + 1 < self.buffer.line_count() {
            range.end + 1
        } else {
            range.end
        };
        self.select(range.start, end);
    }

    pub fn select_all(&mut self) {
        self.select(0, self.buffer.len());
    }

    /// 범위를 넘거나 글자 중간이면 앞쪽 글자 경계로 맞춘다.
    fn clamp_to_boundary(&self, offset: usize) -> usize {
        let mut offset = offset.min(self.buffer.len());
        while !self.buffer.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    fn prev_char(&self, offset: usize) -> usize {
        if offset == 0 {
            return 0;
        }
        self.clamp_to_boundary(offset - 1)
    }

    fn next_char(&self, offset: usize) -> usize {
        let len = self.buffer.len();
        let mut next = (offset + 1).min(len);
        while !self.buffer.is_char_boundary(next) {
            next += 1;
        }
        next
    }

    /// 줄 번호와 그 줄 안의 바이트 위치.
    fn line_and_byte(&self, offset: usize) -> (usize, usize) {
        let line = self.buffer.line_of_offset(offset);
        (line, offset - self.buffer.line_start(line))
    }

    pub fn move_cursor(&mut self, motion: Motion, extend: bool) {
        // 선택이 있는 채로 좌우 이동(늘리기 아님)을 하면 선택의 그쪽 끝으로 간다.
        if !extend && self.has_selection() {
            let sel = self.selection();
            match motion {
                Motion::Left => return self.set_cursor(sel.start, false),
                Motion::Right => return self.set_cursor(sel.end, false),
                _ => {}
            }
        }
        let target = match motion {
            Motion::Left => self.prev_char(self.head),
            Motion::Right => self.next_char(self.head),
            Motion::Up => return self.move_vertically(-1, extend),
            Motion::Down => return self.move_vertically(1, extend),
            Motion::LinesUp(n) => return self.move_vertically(-(n as isize), extend),
            Motion::LinesDown(n) => return self.move_vertically(n as isize, extend),
            Motion::WordLeft => self.word_left(self.head),
            Motion::WordRight => self.word_right(self.head),
            Motion::LineStart => {
                self.buffer
                    .line_range(self.buffer.line_of_offset(self.head))
                    .start
            }
            Motion::LineEnd => {
                self.buffer
                    .line_range(self.buffer.line_of_offset(self.head))
                    .end
            }
            Motion::DocStart => 0,
            Motion::DocEnd => self.buffer.len(),
        };
        self.set_cursor(target, extend);
    }

    fn move_vertically(&mut self, delta: isize, extend: bool) {
        let (line, byte) = self.line_and_byte(self.head);
        let text = self.buffer.line(line);
        let goal = self.goal_column.unwrap_or_else(|| column_at(&text, byte));
        let last = self.buffer.line_count() - 1;
        let target_line = line.saturating_add_signed(delta).min(last);
        let target = if delta < 0 && line == 0 {
            0
        } else if delta > 0 && line == last {
            self.buffer.len()
        } else {
            let start = self.buffer.line_start(target_line);
            let target_text = self.buffer.line(target_line);
            let target_text = target_text.strip_suffix('\r').unwrap_or(&target_text);
            start + byte_at_column(target_text, goal)
        };
        self.head = target;
        if !extend {
            self.anchor = target;
        }
        self.goal_column = Some(goal);
    }

    /// 앞 단어의 시작. 줄 맨 앞이면 이전 줄 끝으로.
    fn word_left(&self, offset: usize) -> usize {
        let (line, byte) = self.line_and_byte(offset);
        if byte == 0 {
            return self.prev_char(offset);
        }
        let text = self.buffer.line(line);
        let start = offset - byte;
        let chars: Vec<(usize, char)> = text[..byte].char_indices().collect();
        let mut i = chars.len();
        while i > 0 && class_of(chars[i - 1].1) == CharClass::Space {
            i -= 1;
        }
        if i > 0 {
            let class = class_of(chars[i - 1].1);
            while i > 0 && class_of(chars[i - 1].1) == class {
                i -= 1;
            }
        }
        start + chars.get(i).map_or(0, |&(b, _)| b)
    }

    /// 다음 단어의 끝. 줄 맨 끝이면 다음 줄 처음으로.
    fn word_right(&self, offset: usize) -> usize {
        let (line, byte) = self.line_and_byte(offset);
        let text = self.buffer.line(line);
        if byte >= text.len() {
            return self.next_char(offset);
        }
        let start = offset - byte;
        let mut iter = text[byte..].char_indices().peekable();
        while iter
            .next_if(|&(_, c)| class_of(c) == CharClass::Space)
            .is_some()
        {}
        if let Some(&(_, c)) = iter.peek() {
            let class = class_of(c);
            while iter.next_if(|&(_, c)| class_of(c) == class).is_some() {}
        }
        start + byte + iter.peek().map_or(text.len() - byte, |&(b, _)| b)
    }

    /// 선택을 지우고 그 자리에 글자를 넣는다. 커서는 넣은 글자 뒤로.
    pub fn insert(&mut self, text: &str) {
        // 이어서 친 글자는 묶되, 줄바꿈에서는 끊는다.
        let kind = if text.is_empty() || text.contains('\n') {
            Kind::Other
        } else {
            Kind::Typing
        };
        self.replace(self.selection(), text, kind, (self.anchor, self.head));
    }

    /// 지정한 범위를 글자로 바꾼다. 입력기가 앞 글자를 고쳐 쓸 때 쓴다
    /// (예: 한글 두벌식이 "ㅎ"을 "하"로 바꿈). 이어서 치는 글자로 취급해 묶는다.
    pub fn replace_range(&mut self, range: Range<usize>, text: &str) {
        let start = self.clamp_to_boundary(range.start);
        let end = self.clamp_to_boundary(range.end.max(start));
        let kind = if text.contains('\n') {
            Kind::Other
        } else {
            Kind::Typing
        };
        self.replace(start..end, text, kind, (self.anchor, self.head));
    }

    /// 선택된 글자 (복사용).
    pub fn selected_text(&self) -> String {
        self.buffer.slice(self.selection())
    }

    /// 붙여넣기. 줄바꿈은 이 문서 방식으로 맞추고, 한 단계로 기록한다.
    pub fn paste(&mut self, text: &str) {
        let text = normalize_newlines(text, self.newline);
        self.replace(
            self.selection(),
            &text,
            Kind::Other,
            (self.anchor, self.head),
        );
    }

    /// 커서 뒤(선택이 있으면 선택 끝 뒤)의 다음 일치를 선택한다. 끝에 닿으면 처음부터.
    pub fn find_next(&mut self, searcher: &Searcher) -> bool {
        let from = self.selection().end;
        self.select_found(searcher.find_next(&self.buffer, from))
    }

    /// 커서 앞(선택이 있으면 선택 시작 앞)의 이전 일치를 선택한다. 처음에 닿으면 끝부터.
    pub fn find_prev(&mut self, searcher: &Searcher) -> bool {
        let before = self.selection().start;
        self.select_found(searcher.find_prev(&self.buffer, before))
    }

    fn select_found(&mut self, found: Option<Range<usize>>) -> bool {
        match found {
            Some(m) => {
                self.select(m.start, m.end);
                true
            }
            None => false,
        }
    }

    /// 선택한 글자가 찾는 말이면 바꾸고, 다음 일치를 선택한다. 바꿨으면 true.
    pub fn replace_next(&mut self, searcher: &Searcher, replacement: &str) -> bool {
        let replaced = searcher.is_match(&self.selected_text());
        if replaced {
            let text = normalize_newlines(replacement, self.newline);
            self.replace(
                self.selection(),
                &text,
                Kind::Other,
                (self.anchor, self.head),
            );
        }
        self.find_next(searcher);
        replaced
    }

    /// 문서의 모든 일치를 바꾼다. 실행 취소 한 번에 되돌아간다. 바꾼 개수를 돌려준다.
    pub fn replace_all(&mut self, searcher: &Searcher, replacement: &str) -> usize {
        let matches = searcher.find_all(&self.buffer);
        if matches.is_empty() {
            return 0;
        }
        let text = normalize_newlines(replacement, self.newline);
        let before = (self.anchor, self.head);
        let batch: Vec<(Range<usize>, &str)> =
            matches.iter().map(|m| (m.clone(), text.as_str())).collect();
        let removed = self.buffer.replace_many(&batch);
        drop(batch);
        let count = matches.len();
        let first = matches[0].start;
        // into_iter().collect()는 matches의 큰 버퍼를 그대로 물려받으므로 줄여 둔다.
        let mut starts: Vec<usize> = matches.into_iter().map(|m| m.start).collect();
        starts.shrink_to_fit();
        let replacement = Replacement::new(starts, removed, searcher.needle_len(), text);
        (self.anchor, self.head) = (first, first);
        self.goal_column = None;
        self.history
            .record_replace(replacement, before, (first, first));
        count
    }

    /// 이 문서의 줄바꿈 방식("\n" 또는 "\r\n")으로 줄을 바꾼다.
    pub fn insert_newline(&mut self) {
        self.insert(self.newline);
    }

    /// 선택이 있으면 지우고, 없으면 `motion` 방향으로 늘린 범위를 지운다.
    fn delete_with(&mut self, motion: Motion) {
        let before = (self.anchor, self.head);
        let kind = if self.has_selection() {
            Kind::Other
        } else {
            self.move_cursor(motion, true);
            match motion {
                Motion::Left => Kind::DeleteBackward,
                Motion::Right => Kind::DeleteForward,
                _ => Kind::Other,
            }
        };
        self.replace(self.selection(), "", kind, before);
    }

    pub fn delete_backward(&mut self) {
        self.delete_with(Motion::Left);
    }

    pub fn delete_forward(&mut self) {
        self.delete_with(Motion::Right);
    }

    pub fn delete_word_backward(&mut self) {
        self.delete_with(Motion::WordLeft);
    }

    pub fn delete_to_line_start(&mut self) {
        self.delete_with(Motion::LineStart);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(text: &str) -> Editor {
        Editor::new(Buffer::from_bytes(text.as_bytes().to_vec()))
    }

    #[test]
    fn typing_and_backspace_korean() {
        let mut e = editor("");
        e.insert("안녕");
        e.insert("하세요");
        assert_eq!(e.buffer().text(), "안녕하세요");
        assert_eq!(e.head(), "안녕하세요".len());
        e.delete_backward();
        assert_eq!(e.buffer().text(), "안녕하세");
        e.move_cursor(Motion::DocStart, false);
        e.delete_forward();
        assert_eq!(e.buffer().text(), "녕하세");
        e.delete_backward(); // 맨 앞에서는 아무것도 안 지움
        assert_eq!(e.buffer().text(), "녕하세");
    }

    #[test]
    fn left_right_step_whole_chars() {
        let mut e = editor("a한🙂");
        e.move_cursor(Motion::Right, false);
        assert_eq!(e.head(), 1);
        e.move_cursor(Motion::Right, false);
        assert_eq!(e.head(), 4);
        e.move_cursor(Motion::Right, false);
        assert_eq!(e.head(), 8);
        e.move_cursor(Motion::Right, false);
        assert_eq!(e.head(), 8);
        e.move_cursor(Motion::Left, false);
        assert_eq!(e.head(), 4);
    }

    #[test]
    fn up_down_keeps_goal_column() {
        let mut e = editor("abcdef\nxy\n0123456");
        e.set_cursor(5, false); // 'f' 앞, 5칸
        e.move_cursor(Motion::Down, false);
        assert_eq!(e.head(), 7 + 2); // 짧은 줄 끝
        e.move_cursor(Motion::Down, false);
        assert_eq!(e.head(), 10 + 5); // 다시 5칸
        e.move_cursor(Motion::Down, false);
        assert_eq!(e.head(), e.buffer().len()); // 마지막 줄에서 아래 → 문서 끝
        e.move_cursor(Motion::DocStart, false);
        e.move_cursor(Motion::Up, false);
        assert_eq!(e.head(), 0);
    }

    #[test]
    fn up_down_with_wide_chars() {
        let mut e = editor("한글\nabcd");
        e.set_cursor(3, false); // '글' 앞 = 2칸
        e.move_cursor(Motion::Down, false);
        assert_eq!(e.head(), 7 + 2);
    }

    #[test]
    fn selection_extend_and_replace() {
        let mut e = editor("hello world");
        e.move_cursor(Motion::WordRight, true);
        assert_eq!(e.selection(), 0..5);
        e.insert("bye");
        assert_eq!(e.buffer().text(), "bye world");
        assert!(!e.has_selection());
        e.select_all();
        e.delete_backward();
        assert_eq!(e.buffer().text(), "");
    }

    #[test]
    fn left_right_collapse_selection() {
        let mut e = editor("abcdef");
        e.select(1, 4);
        e.move_cursor(Motion::Left, false);
        assert_eq!((e.head(), e.has_selection()), (1, false));
        e.select(1, 4);
        e.move_cursor(Motion::Right, false);
        assert_eq!((e.head(), e.has_selection()), (4, false));
    }

    #[test]
    fn word_motions() {
        let mut e = editor("foo  bar.baz\nnext");
        e.move_cursor(Motion::WordRight, false);
        assert_eq!(e.head(), 3);
        e.move_cursor(Motion::WordRight, false);
        assert_eq!(e.head(), 8);
        e.move_cursor(Motion::WordRight, false);
        assert_eq!(e.head(), 9);
        e.move_cursor(Motion::LineEnd, false);
        e.move_cursor(Motion::WordRight, false);
        assert_eq!(e.head(), 13); // 다음 줄 처음
        e.move_cursor(Motion::WordLeft, false);
        assert_eq!(e.head(), 12); // 이전 줄 끝
        e.move_cursor(Motion::WordLeft, false);
        assert_eq!(e.head(), 9);
        e.delete_word_backward();
        assert_eq!(e.buffer().text(), "foo  barbaz\nnext");
    }

    #[test]
    fn line_start_end_and_delete_to_line_start() {
        let mut e = editor("one\ntwo three");
        e.set_cursor(8, false);
        e.move_cursor(Motion::LineEnd, false);
        assert_eq!(e.head(), 13);
        e.move_cursor(Motion::LineStart, true);
        assert_eq!(e.selection(), 4..13);
        e.set_cursor(8, false);
        e.delete_to_line_start();
        assert_eq!(e.buffer().text(), "one\nthree");
        assert_eq!(e.head(), 4);
    }

    #[test]
    fn newline_insert_and_join() {
        let mut e = editor("ab");
        e.set_cursor(1, false);
        e.insert("\n");
        assert_eq!(e.buffer().line_count(), 2);
        e.delete_backward();
        assert_eq!(e.buffer().text(), "ab");
    }

    #[test]
    fn double_and_triple_click_selection() {
        let mut e = editor("foo 한글_x, bar\nnext");
        e.select_word_at(5);
        assert_eq!(e.selection(), 4..12); // "한글_x"
        e.select_word_at(3);
        assert_eq!(e.selection(), 3..4); // 공백
        e.select_word_at(17);
        assert_eq!(e.selection(), 14..17); // 줄 끝 → 왼쪽 단어 "bar"
        e.select_line_at(2);
        assert_eq!(e.selection(), 0..18); // 줄바꿈 포함
        e.select_line_at(20);
        assert_eq!(e.selection(), 18..22); // 마지막 줄
    }

    #[test]
    fn undo_groups_typing_and_restores_cursor() {
        let mut e = editor("abc");
        e.set_cursor(3, false);
        for ch in ["d", "e", "f"] {
            e.insert(ch);
        }
        e.insert_newline();
        e.insert("g");
        assert_eq!(e.buffer().text(), "abcdef\ng");
        e.undo(); // "g"
        assert_eq!(e.buffer().text(), "abcdef\n");
        e.undo(); // 줄바꿈
        assert_eq!(e.buffer().text(), "abcdef");
        e.undo(); // "def" 한 번에
        assert_eq!(e.buffer().text(), "abc");
        assert_eq!(e.head(), 3);
        assert!(!e.can_undo());
        e.redo();
        e.redo();
        assert_eq!(e.buffer().text(), "abcdef\n");
        assert_eq!(e.head(), 7);
    }

    #[test]
    fn undo_groups_backspaces_and_forward_deletes() {
        let mut e = editor("hello world");
        e.set_cursor(5, false);
        for _ in 0..3 {
            e.delete_backward();
        }
        assert_eq!(e.buffer().text(), "he world");
        e.delete_forward();
        e.delete_forward();
        assert_eq!(e.buffer().text(), "heorld");
        e.undo();
        assert_eq!(e.buffer().text(), "he world");
        e.undo();
        assert_eq!(e.buffer().text(), "hello world");
        assert_eq!(e.head(), 5);
    }

    #[test]
    fn moving_cursor_breaks_typing_group() {
        let mut e = editor("");
        e.insert("a");
        e.insert("b");
        e.set_cursor(0, false);
        e.insert("x");
        e.undo();
        assert_eq!(e.buffer().text(), "ab");
        e.undo();
        assert_eq!(e.buffer().text(), "");
    }

    #[test]
    fn replace_selection_is_one_step_and_new_edit_clears_redo() {
        let mut e = editor("hello world");
        e.select(0, 5);
        e.insert("H");
        e.insert("i");
        assert_eq!(e.buffer().text(), "Hi world");
        e.undo();
        assert_eq!(e.buffer().text(), "hello world");
        assert_eq!(e.selection(), 0..5);
        assert!(e.can_redo());
        e.insert("X");
        assert!(!e.can_redo());
    }

    #[test]
    fn modified_flag_follows_save_point() {
        let mut e = editor("a");
        assert!(!e.is_modified());
        e.insert("b");
        assert!(e.is_modified());
        e.mark_saved();
        assert!(!e.is_modified());
        e.insert("c"); // 저장 뒤 타이핑은 앞 단계에 합쳐지지 않아야 한다
        assert!(e.is_modified());
        e.undo();
        assert!(!e.is_modified());
        e.undo();
        assert!(e.is_modified());
        e.redo();
        assert!(!e.is_modified());
    }

    #[test]
    fn newline_follows_document_style() {
        let mut e = editor("a\r\nb");
        e.set_cursor(1, false);
        e.insert_newline();
        assert_eq!(e.buffer().text(), "a\r\n\r\nb");
        let mut e = editor("a\nb");
        e.insert_newline();
        assert_eq!(e.buffer().text(), "\na\nb");
    }

    /// 무작위 편집 후 전부 되돌리면 원래대로, 전부 다시 하면 마지막 상태로.
    #[test]
    fn random_undo_redo_round_trip() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut rand = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let original = "가나다\nabc def\n\n🙂 끝";
        let mut e = editor(original);
        for _ in 0..500 {
            let len = e.buffer().len();
            match rand(6) {
                0 => e.insert(["x", "한", "\n", "ab"][rand(4)]),
                1 => e.delete_backward(),
                2 => e.delete_forward(),
                3 => e.set_cursor(rand(len + 1), false),
                4 => e.select(rand(len + 1), rand(len + 1)),
                _ => e.move_cursor(Motion::WordRight, rand(2) == 0),
            }
        }
        let last = e.buffer().text();
        while e.can_undo() {
            e.undo();
        }
        assert_eq!(e.buffer().text(), original);
        assert!(!e.is_modified());
        while e.can_redo() {
            e.redo();
        }
        assert_eq!(e.buffer().text(), last);
    }

    /// 입력기가 앞 글자를 바꿔 넣는 방식(ㅎ → 하 → 한, 다음 글자에서 받침 이동).
    #[test]
    fn ime_replacement_composes_korean() {
        let mut e = editor("");
        e.insert("ㅎ");
        e.replace_range(0..3, "하");
        e.replace_range(0..3, "한");
        e.insert("ㄱ");
        e.replace_range(3..6, "그");
        e.replace_range(3..6, "글");
        assert_eq!(e.buffer().text(), "한글");
        assert_eq!(e.head(), 6);
        // 받침이 다음 글자로 넘어가는 경우: "감" + ㅏ → "가마"
        e.insert(" ");
        e.insert("감");
        e.replace_range(7..10, "가마");
        assert_eq!(e.buffer().text(), "한글 가마");
        // 이어서 친 글자이므로 실행 취소 한 번에 모두 되돌아간다.
        e.undo();
        assert_eq!(e.buffer().text(), "");
        e.redo();
        assert_eq!(e.buffer().text(), "한글 가마");
    }

    /// 이번에 친 글자가 아니라 원래 있던 글자를 바꾸면 되돌릴 때 원래 글자가 살아난다.
    #[test]
    fn replacing_existing_char_restores_it_on_undo() {
        let mut e = editor("하");
        e.set_cursor(3, false);
        e.replace_range(0..3, "한");
        assert_eq!(e.buffer().text(), "한");
        e.undo();
        assert_eq!(e.buffer().text(), "하");
    }

    #[test]
    fn ime_replacement_in_middle_of_text() {
        let mut e = editor("앞뒤");
        e.set_cursor(3, false);
        e.insert("ㄴ");
        e.replace_range(3..6, "나");
        assert_eq!(e.buffer().text(), "앞나뒤");
        assert_eq!(e.head(), 6);
        e.undo();
        assert_eq!(e.buffer().text(), "앞뒤");
    }

    #[test]
    fn paste_matches_document_newlines_and_is_one_step() {
        let mut e = editor("a\r\nb");
        e.set_cursor(1, false);
        e.paste("x\ny\r\nz\r");
        assert_eq!(e.buffer().text(), "ax\r\ny\r\nz\r\n\r\nb");
        e.undo();
        assert_eq!(e.buffer().text(), "a\r\nb");

        let mut e = editor("ab");
        e.select(0, 1);
        assert_eq!(e.selected_text(), "a");
        e.paste("1\r\n2");
        assert_eq!(e.buffer().text(), "1\n2b");
    }

    #[test]
    fn find_and_replace_one_by_one() {
        let mut e = editor("cat dog cat bird CAT");
        let s = Searcher::new("cat", false).unwrap();
        assert!(e.find_next(&s));
        assert_eq!(e.selection(), 0..3);
        assert!(e.replace_next(&s, "고양이"));
        assert_eq!(e.buffer().text(), "고양이 dog cat bird CAT");
        assert_eq!(e.selection(), 14..17); // 다음 일치가 선택됨
        assert!(e.find_prev(&s));
        assert_eq!(e.selection(), 23..26); // 앞에 없으니 끝으로 돌아감 → "CAT"
        e.set_cursor(0, false);
        assert!(!e.replace_next(&s, "x")); // 선택이 일치가 아니면 바꾸지 않고 찾기만
        assert_eq!(e.selection(), 14..17);
    }

    #[test]
    fn replace_all_shrinking_and_growing_round_trips() {
        let original = "가나 abAB 가나\n가나가나\nx가나";
        for (needle, repl) in [("가나", ""), ("가나", "다라마바"), ("ab", "Z\n")] {
            let mut e = editor(original);
            let s = Searcher::new(needle, false).unwrap();
            let n = e.replace_all(&s, repl);
            let expected = original
                .replace(needle, repl)
                .replace("AB", if needle == "ab" { "Z\n" } else { "AB" });
            assert_eq!(e.buffer().text(), expected, "{needle} → {repl}");
            assert!(n > 0);
            // 이어서 다른 편집, 그리고 되돌리기·다시 하기 여러 번.
            e.insert("끝");
            for _ in 0..2 {
                e.undo();
                e.undo();
                assert_eq!(e.buffer().text(), original);
                e.redo();
                assert_eq!(e.buffer().text(), expected);
                e.redo();
            }
        }
    }

    #[test]
    fn replace_all_is_one_undo_step() {
        let mut e = editor("a-b-c\nd-e");
        let s = Searcher::new("-", true).unwrap();
        assert_eq!(e.replace_all(&s, " → "), 3);
        assert_eq!(e.buffer().text(), "a → b → c\nd → e");
        assert!(e.is_modified());
        e.undo();
        assert_eq!(e.buffer().text(), "a-b-c\nd-e");
        assert!(!e.is_modified());
        e.redo();
        assert_eq!(e.buffer().text(), "a → b → c\nd → e");
        let none = Searcher::new("없음", true).unwrap();
        assert_eq!(e.replace_all(&none, "x"), 0);
    }

    #[test]
    fn page_motion() {
        let text = (0..100)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let mut e = editor(&text);
        e.move_cursor(Motion::LinesDown(30), false);
        assert_eq!(e.buffer().line_of_offset(e.head()), 30);
        e.move_cursor(Motion::LinesUp(100), false);
        assert_eq!(e.head(), 0);
    }
}
