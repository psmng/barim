//! 문서 하나의 편집 상태: 버퍼 + 커서/선택 + 이동·삭제 규칙.
//!
//! 플랫폼과 무관하게 여기서 모든 편집 규칙을 정하고 테스트한다.
//! 위치는 모두 버퍼의 UTF-8 바이트 오프셋이다.

use std::ops::Range;

use super::Buffer;
use super::layout::{byte_at_column, column_at};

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
        Self {
            buffer,
            anchor: 0,
            head: 0,
            goal_column: None,
        }
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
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
        let sel = self.selection();
        self.buffer.delete(sel.clone());
        self.buffer.insert(sel.start, text);
        self.set_cursor(sel.start + text.len(), false);
    }

    /// 선택이 있으면 지우고, 없으면 `motion` 방향으로 늘린 범위를 지운다.
    fn delete_with(&mut self, motion: Motion) {
        if !self.has_selection() {
            self.move_cursor(motion, true);
        }
        let sel = self.selection();
        self.buffer.delete(sel.clone());
        self.set_cursor(sel.start, false);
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
