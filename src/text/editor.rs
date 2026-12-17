//! 문서 하나의 편집 상태: 버퍼 + 커서/선택 + 이동·삭제 규칙.
//!
//! 플랫폼과 무관하게 여기서 모든 편집 규칙을 정하고 테스트한다.
//! 위치는 모두 버퍼의 UTF-8 바이트 오프셋이다.
//!
//! 커서(선택)는 여러 개일 수 있다 (다중 커서, 박스 선택). 늘 하나 이상이고,
//! 시작 위치 순으로 정렬되어 서로 겹치지 않는다. 그중 하나가 "주 선택"으로,
//! 입력기 위치와 화면 따라가기의 기준이다. 커서가 하나일 때는 예전과 똑같이 움직인다.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use super::Buffer;
use super::history::{self, Change, Cursors, Edit, History, Kind, Replacement, Spans};
use super::layout::{byte_at_position, clusters, is_extending, position_at};
use super::search::Searcher;
use super::wrap::{Wrap, row_at, row_ranges, wrap_points};

mod lines;

pub use lines::detect_indent;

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

/// 선택 하나. `anchor == head`면 그냥 커서.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    /// 고정된 끝.
    pub anchor: usize,
    /// 커서 위치 (움직이는 끝).
    pub head: usize,
    /// 위·아래로 움직일 때 유지할 가로 위치 ([`layout`](super::layout) 단위).
    /// 좌우 이동이나 입력을 하면 잊는다.
    goal: Option<usize>,
}

impl Selection {
    fn new(anchor: usize, head: usize) -> Self {
        Self {
            anchor,
            head,
            goal: None,
        }
    }

    fn cursor(at: usize) -> Self {
        Self::new(at, at)
    }

    /// 앞→뒤 순서의 범위.
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

pub struct Editor {
    buffer: Buffer,
    /// 시작 위치 순으로 정렬, 서로 겹치지 않음, 하나 이상.
    sels: Vec<Selection>,
    /// 주 선택의 번호 (`sels` 안).
    primary: usize,
    history: History,
    /// 이 문서의 줄바꿈 ("\n" 또는 "\r\n"). 첫 줄을 보고 정한다.
    newline: &'static str,
    /// 줄을 바꿀 때 윗줄 들여쓰기를 따른다.
    auto_indent: bool,
    /// 들여쓰기 한 단계 (탭 또는 공백들).
    indent_unit: String,
    /// 자동 줄바꿈 (켜져 있을 때만). 위·아래 이동이 화면 줄 단위가 된다.
    wrap: Option<Wrap>,
    /// 아주 긴 줄 하나의 끊는 자리: (줄, 문서 판, 폭, 자리). 수십 MB짜리 한 줄에서
    /// 키를 누르거나 그릴 때마다 줄 전체를 다시 세지 않게 한다.
    row_cache: RefCell<Option<RowCache>>,
}

/// (줄, 문서 판, 폭, 끊는 자리).
type RowCache = (usize, u64, usize, Rc<[usize]>);

/// 이보다 긴 줄만 끊는 자리를 기억해 둔다.
const ROW_CACHE_BYTES: usize = 64 * 1024;

/// `\r\n`, `\r`, `\n`을 모두 `newline`으로 바꾼다.
/// 좌우 이동에서 글자 묶음을 찾을 때 커서 앞뒤로 보는 바이트 수.
const CLUSTER_WINDOW: usize = 256;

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
    /// 앞 글자에 붙는 글자 (결합 악센트 등): 앞 글자와 같은 종류로 본다.
    Mark,
}

fn class_of(ch: char) -> CharClass {
    if is_extending(ch) {
        CharClass::Mark
    } else if ch.is_whitespace() {
        CharClass::Space
    } else if ch.is_alphanumeric() || ch == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

/// `text` 끝에서 거꾸로 `class` 글자가 이어지는 곳의 시작. 붙는 글자는 앞 글자를 따른다.
fn start_of_run(text: &str, class: &CharClass) -> usize {
    let mut start = text.len();
    for (i, c) in text.char_indices().rev() {
        if is_extending(c) {
            continue;
        }
        if class_of(c) != *class {
            break;
        }
        start = i;
    }
    start
}

/// `ch`가 `class` 단어에 들어가는지. 붙는 글자는 앞 글자를 따른다.
fn in_class(ch: char, class: &CharClass) -> bool {
    let c = class_of(ch);
    c == *class || c == CharClass::Mark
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
            sels: vec![Selection::cursor(0)],
            primary: 0,
            history: History::default(),
            newline,
            auto_indent: false,
            indent_unit: "\t".to_string(),
            wrap: None,
            row_cache: RefCell::new(None),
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

    /// 저장한 적 없는 것으로 표시한다 (되살린 글).
    pub fn mark_unsaved(&mut self) {
        self.history.mark_unsaved();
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
        self.apply_change(&step.change, false);
        self.restore(&step.before);
        self.history.push_redo(step);
    }

    pub fn redo(&mut self) {
        let Some(step) = self.history.pop_redo() else {
            return;
        };
        self.apply_change(&step.change, true);
        self.restore(&step.after);
        self.history.push_undo(step);
    }

    /// 기록한 변경을 다시 하거나(`forward`) 되돌린다.
    fn apply_change(&mut self, change: &Change, forward: bool) {
        match change {
            Change::Edits(edits) if forward => self.apply_to_buffer(&history::forward(edits)),
            Change::Edits(edits) => self.apply_to_buffer(&history::backward(edits)),
            Change::Replace(r) if forward => {
                self.buffer.replace_many(&r.forward());
            }
            Change::Replace(r) => {
                self.buffer.replace_many(&r.backward());
            }
            Change::Spans(r) if forward => self.apply_to_buffer(&r.forward()),
            Change::Spans(r) => self.apply_to_buffer(&r.backward()),
            Change::Newline { to, .. } if forward => self.newline = to,
            Change::Newline { from, .. } => self.newline = from,
            Change::Group(changes) if forward => {
                for c in changes {
                    self.apply_change(c, true);
                }
            }
            Change::Group(changes) => {
                for c in changes.iter().rev() {
                    self.apply_change(c, false);
                }
            }
        }
    }

    /// 지금부터 [`Editor::end_group`]까지의 편집을 실행 취소 한 단계로 묶는다 (vi 명령 등).
    pub fn begin_group(&mut self) {
        self.history.begin_group();
    }

    pub fn end_group(&mut self) {
        self.history.end_group();
    }

    /// 여러 구간을 한꺼번에 바꾸고 한 단계로 기록한다. 구간은 앞에서 뒤 순서로
    /// 겹치지 않아야 한다. 바꾼 뒤에는 구간마다 넣은 글자 뒤에 커서가 하나씩 남는다.
    pub fn replace_ranges(&mut self, edits: &[(Range<usize>, &str)]) {
        if edits.is_empty() {
            return;
        }
        let before = self.cursors();
        self.sels = edits
            .iter()
            .map(|(r, _)| Selection::new(r.start, r.end))
            .collect();
        self.primary = 0;
        self.edit(edits.to_vec(), Kind::Other, before);
    }

    /// 커서를 여러 개 둔다 (선택 없음). `primary`는 `heads` 안의 번호.
    pub fn set_cursors(&mut self, heads: &[usize], primary: usize) {
        if heads.is_empty() {
            return;
        }
        let len = self.buffer.len();
        self.sels = heads
            .iter()
            .map(|&h| Selection::cursor(self.clamp_to_boundary(h.min(len))))
            .collect();
        self.primary = primary.min(heads.len() - 1);
        self.normalize();
    }

    /// 선택을 여러 개 둔다: (anchor, head) 목록. `primary`는 그 안의 번호.
    pub fn set_selections(&mut self, sels: &[(usize, usize)], primary: usize) {
        if sels.is_empty() {
            return;
        }
        let len = self.buffer.len();
        self.sels = sels
            .iter()
            .map(|&(a, h)| {
                Selection::new(
                    self.clamp_to_boundary(a.min(len)),
                    self.clamp_to_boundary(h.min(len)),
                )
            })
            .collect();
        self.primary = primary.min(sels.len() - 1);
        self.normalize();
    }

    /// 실행 취소 기록용 커서 상태.
    fn cursors(&self) -> Cursors {
        Cursors {
            sels: self.sels.iter().map(|s| (s.anchor, s.head)).collect(),
            primary: self.primary,
        }
    }

    fn restore(&mut self, cursors: &Cursors) {
        self.sels = cursors
            .sels
            .iter()
            .map(|&(anchor, head)| Selection::new(anchor, head))
            .collect();
        self.primary = cursors.primary;
    }

    /// (고치기 전 문서 기준 구간, 넣을 글자) 목록을 버퍼에 적용한다. 앞에서 뒤 순서.
    fn apply_to_buffer(&mut self, edits: &[(Range<usize>, &str)]) {
        if let [(range, text)] = edits {
            self.buffer.delete(range.clone());
            self.buffer.insert(range.start, text);
        } else {
            self.buffer.replace_many(edits);
        }
    }

    /// 선택마다 (지울 구간, 넣을 글자)를 받아 한꺼번에 고치고 한 단계로 기록한다.
    /// `edits`는 `sels` 순서대로 하나씩이고, 겹치는 구간은 하나로 합친다.
    /// 고친 뒤에는 구간마다 넣은 글자 뒤에 커서가 하나씩 남는다.
    fn edit(&mut self, edits: Vec<(Range<usize>, &str)>, kind: Kind, before: Cursors) {
        debug_assert_eq!(edits.len(), self.sels.len());
        let primary = self.primary;
        let mut items: Vec<(Range<usize>, &str, bool)> = edits
            .into_iter()
            .enumerate()
            .map(|(i, (range, text))| (range, text, i == primary))
            .collect();
        // 선택과 Backspace가 섞이면 순서가 바뀔 수 있다.
        if !items.is_sorted_by_key(|item| item.0.start) {
            items.sort_by_key(|item| item.0.start);
        }
        let mut merged: Vec<(Range<usize>, &str, bool)> = Vec::with_capacity(items.len());
        for (range, text, is_primary) in items {
            if let Some(last) = merged.last_mut()
                && range.start < last.0.end
            {
                last.0.end = last.0.end.max(range.end);
                last.2 |= is_primary;
                continue;
            }
            merged.push((range, text, is_primary));
        }

        // 아무것도 바뀌지 않는 편집(문서 처음에서 Backspace 등)은 뺀다.
        let real: Vec<(Range<usize>, &str)> = merged
            .iter()
            .filter(|(range, text, _)| !(range.is_empty() && text.is_empty()))
            .map(|(range, text, _)| (range.clone(), *text))
            .collect();
        if real.is_empty() {
            return;
        }
        let record: Vec<Edit> = real
            .iter()
            .map(|(range, text)| Edit {
                offset: range.start,
                deleted: self.buffer.slice(range.clone()),
                inserted: text.to_string(),
            })
            .collect();
        self.apply_to_buffer(&real);

        let mut grown = 0isize;
        self.sels = Vec::with_capacity(merged.len());
        for (i, (range, text, is_primary)) in merged.iter().enumerate() {
            let at = (range.start as isize + grown) as usize + text.len();
            grown += text.len() as isize - range.len() as isize;
            self.sels.push(Selection::cursor(at));
            if *is_primary {
                self.primary = i;
            }
        }
        self.normalize();
        let after = self.cursors();
        self.history.record(record, kind, before, after);
    }

    /// 선택들을 시작 위치 순으로 정렬하고, 겹치거나 맞닿은 커서는 하나로 합친다.
    /// 맞닿은 두 선택(둘 다 비어 있지 않음)은 따로 둔다.
    fn normalize(&mut self) {
        if self.sels.len() == 1 {
            self.primary = 0;
            return;
        }
        let primary = self.primary;
        let mut items: Vec<(Selection, bool)> = self
            .sels
            .drain(..)
            .enumerate()
            .map(|(i, s)| (s, i == primary))
            .collect();
        let key = |item: &(Selection, bool)| {
            let r = item.0.range();
            (r.start, r.end)
        };
        if !items.is_sorted_by_key(key) {
            items.sort_by_key(key);
        }
        for (sel, is_primary) in items {
            if let Some(last) = self.sels.last_mut() {
                let (a, b) = (last.range(), sel.range());
                if b.start < a.end || (b.start == a.end && (last.is_empty() || sel.is_empty())) {
                    let end = a.end.max(b.end);
                    // 방향과 위·아래 칸은 주 선택 것을 따른다.
                    let keep = if is_primary { sel } else { *last };
                    let (anchor, head) = if keep.head >= keep.anchor {
                        (a.start, end)
                    } else {
                        (end, a.start)
                    };
                    *last = Selection {
                        anchor,
                        head,
                        goal: keep.goal,
                    };
                    if is_primary {
                        self.primary = self.sels.len() - 1;
                    }
                    continue;
                }
            }
            if is_primary {
                self.primary = self.sels.len();
            }
            self.sels.push(sel);
        }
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

    /// 주 커서 위치.
    pub fn head(&self) -> usize {
        self.sels[self.primary].head
    }

    /// 주 선택 범위 (앞→뒤 순서). 선택이 없으면 빈 범위.
    pub fn selection(&self) -> Range<usize> {
        self.sels[self.primary].range()
    }

    /// 비어 있지 않은 선택이 하나라도 있는지.
    pub fn has_selection(&self) -> bool {
        self.sels.iter().any(|s| !s.is_empty())
    }

    /// 모든 선택 (시작 위치 순, 서로 겹치지 않음).
    pub fn selections(&self) -> &[Selection] {
        &self.sels
    }

    /// 주 선택의 번호 (`selections()` 안).
    pub fn primary(&self) -> usize {
        self.primary
    }

    /// 커서를 `offset`으로 옮긴다. 커서가 여럿이면 하나만 남는다.
    /// `extend`면 주 선택만 늘리고 다른 커서는 그대로 둔다.
    pub fn set_cursor(&mut self, offset: usize, extend: bool) {
        let offset = self.clamp_to_boundary(offset);
        if extend {
            let sel = &mut self.sels[self.primary];
            sel.head = offset;
            sel.goal = None;
            self.normalize();
        } else {
            self.sels = vec![Selection::cursor(offset)];
            self.primary = 0;
        }
    }

    /// 두 위치 사이를 선택한다 (선택 하나만 남는다).
    pub fn select(&mut self, anchor: usize, head: usize) {
        self.sels = vec![Selection::new(
            self.clamp_to_boundary(anchor),
            self.clamp_to_boundary(head),
        )];
        self.primary = 0;
    }

    /// `offset`에 커서를 하나 더 둔다 (⌘-클릭). 그 자리에 이미 커서가 있으면
    /// 그 커서를 없앤다. 다만 마지막 하나는 남긴다. 없앴으면 false.
    pub fn add_cursor(&mut self, offset: usize) -> bool {
        let offset = self.clamp_to_boundary(offset);
        if self.sels.len() > 1
            && let Some(i) = self
                .sels
                .iter()
                .position(|s| s.is_empty() && s.head == offset)
        {
            self.sels.remove(i);
            if self.primary > i {
                self.primary -= 1;
            }
            self.primary = self.primary.min(self.sels.len() - 1);
            return false;
        }
        self.sels.push(Selection::cursor(offset));
        self.primary = self.sels.len() - 1;
        self.normalize();
        true
    }

    /// 박스(열) 선택: (줄, 가로 위치) `anchor`에서 `head`까지, 줄마다 두 위치 사이를
    /// 선택한다. 위치는 [`layout`](super::layout) 단위이고, 줄 끝을 넘으면 줄 끝까지.
    /// 두 위치가 같으면 줄마다 커서만 둔다.
    pub fn select_box(&mut self, anchor: (usize, usize), head: (usize, usize)) {
        let last = self.buffer.line_count() - 1;
        let (from, to) = (anchor.0.min(last), head.0.min(last));
        let mut sels = Vec::with_capacity(from.abs_diff(to) + 1);
        self.buffer
            .for_each_line(from.min(to)..from.max(to) + 1, |start, text| {
                let text = text.strip_suffix('\r').unwrap_or(text);
                sels.push(Selection {
                    anchor: start + byte_at_position(text, anchor.1),
                    head: start + byte_at_position(text, head.1),
                    goal: Some(head.1),
                });
            });
        self.sels = sels;
        self.primary = if to >= from { self.sels.len() - 1 } else { 0 };
    }

    /// 주 커서 위(`delta` < 0)나 아래 줄의 같은 가로 위치에 커서를 하나 더 둔다.
    /// 새 커서가 주 커서가 되므로 거듭 누르면 계속 늘어난다.
    pub fn add_cursor_vertically(&mut self, delta: isize) {
        let sel = self.sels[self.primary];
        let (line, byte) = self.line_and_byte(sel.head);
        let Some(target) = line
            .checked_add_signed(delta)
            .filter(|&l| l < self.buffer.line_count())
        else {
            return;
        };
        let goal = sel
            .goal
            .unwrap_or_else(|| position_at(&self.buffer.line(line), byte));
        let start = self.buffer.line_start(target);
        let text = self.buffer.line(target);
        let at = start + byte_at_position(text.strip_suffix('\r').unwrap_or(&text), goal);
        self.sels[self.primary].goal = Some(goal);
        self.sels.push(Selection {
            anchor: at,
            head: at,
            goal: Some(goal),
        });
        self.primary = self.sels.len() - 1;
        self.normalize();
    }

    /// 주 선택과 같은 글자가 다음에 나오는 곳을 선택에 더한다 (⌘D).
    /// 주 선택이 비어 있으면 먼저 커서 자리 단어를 선택한다. 무언가 했으면 true.
    pub fn add_next_occurrence(&mut self) -> bool {
        let sel = self.sels[self.primary];
        if sel.is_empty() {
            let word = self.word_at(sel.head);
            let text = self.buffer.slice(word.clone());
            if text.trim().is_empty() {
                return false;
            }
            self.sels[self.primary] = Selection::new(word.start, word.end);
            self.normalize();
            return true;
        }
        let range = sel.range();
        let Some(searcher) = Searcher::new(&self.buffer.slice(range.clone()), true) else {
            return false;
        };
        let mut from = range.end;
        let mut wrapped = false;
        while let Some(found) = searcher.find_next(&self.buffer, from) {
            if found.start < from {
                if wrapped {
                    break;
                }
                wrapped = true;
            }
            if wrapped && found.start >= range.start {
                break;
            }
            let taken = self
                .sels
                .iter()
                .any(|s| s.range().start < found.end && found.start < s.range().end);
            if !taken {
                self.sels.push(Selection::new(found.start, found.end));
                self.primary = self.sels.len() - 1;
                self.normalize();
                return true;
            }
            from = found.end;
        }
        false
    }

    /// Esc: 커서가 여럿이면 주 선택만 남기고, 하나면 선택을 푼다.
    pub fn cancel(&mut self) {
        let sel = self.sels[self.primary];
        self.sels = if self.sels.len() > 1 {
            vec![sel]
        } else {
            vec![Selection::cursor(sel.head)]
        };
        self.primary = 0;
    }

    /// `offset`이 있는 단어(또는 공백·기호 덩어리)의 범위.
    fn word_at(&self, offset: usize) -> Range<usize> {
        let offset = self.clamp_to_boundary(offset);
        let (line, byte) = self.line_and_byte(offset);
        let text = self.buffer.line(line);
        let start = offset - byte;
        // 커서 오른쪽 글자 기준, 줄 끝이면 왼쪽 글자 기준.
        let Some(ch) = text[byte..]
            .chars()
            .next()
            .or_else(|| text[..byte].chars().rev().find(|&c| !is_extending(c)))
        else {
            return offset..offset;
        };
        let class = class_of(ch);
        let left = start_of_run(&text[..byte], &class);
        let right = text[byte..]
            .char_indices()
            .find(|&(_, c)| !in_class(c, &class))
            .map_or(text.len(), |(i, _)| byte + i);
        start + left..start + right
    }

    /// `offset`이 있는 단어(또는 공백·기호 덩어리)를 선택한다. 더블클릭용.
    pub fn select_word_at(&mut self, offset: usize) {
        let word = self.word_at(offset);
        self.select(word.start, word.end);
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

    /// 앞쪽 글자 묶음 경계 (←, Backspace). 풀어 쓴 한글·결합 문자·이모지 이음
    /// 시퀀스 중간에 서지 않는다. 줄 맨 앞이면 이전 줄로.
    fn prev_cluster(&self, offset: usize) -> usize {
        let (_, byte) = self.line_and_byte(offset);
        if byte == 0 {
            return self.prev_char(offset);
        }
        // 묶음은 짧으니 커서 앞 일부만 본다 (한 줄이 수백 MB여도 빠르게).
        let from = self.clamp_to_boundary(offset.saturating_sub(CLUSTER_WINDOW).max(offset - byte));
        let text = self.buffer.slice(from..offset);
        from + clusters(&text).last().map_or(0, |(start, ..)| start)
    }

    /// 뒤쪽 글자 묶음 경계 (→, Delete). 줄 끝이면 다음 줄로.
    fn next_cluster(&self, offset: usize) -> usize {
        let line_end = self
            .buffer
            .line_range(self.buffer.line_of_offset(offset))
            .end;
        if offset >= line_end {
            return self.next_char(offset);
        }
        let to = self.clamp_to_boundary((offset + CLUSTER_WINDOW).min(line_end));
        let text = self.buffer.slice(offset..to);
        offset
            + clusters(&text)
                .next()
                .map_or(text.len(), |(_, end, ..)| end)
    }

    /// 줄 번호와 그 줄 안의 바이트 위치.
    fn line_and_byte(&self, offset: usize) -> (usize, usize) {
        let line = self.buffer.line_of_offset(offset);
        (line, offset - self.buffer.line_start(line))
    }

    /// 모든 커서를 옮긴다. 같은 자리에 모인 커서는 하나로 합친다.
    /// 자동 줄바꿈 폭(단위)을 정한다. None이면 끈다.
    pub fn set_wrap_width(&mut self, width: Option<usize>) {
        self.buffer.take_edit_span();
        // 폭이 같아도 글꼴·탭 너비가 바뀌었을 수 있으니 기억도 버린다.
        self.row_cache.replace(None);
        self.wrap = width.map(|w| Wrap::new(&self.buffer, w));
    }

    /// 고친 줄의 화면 줄 수를 다시 센다. 문서를 고친 뒤, 화면 줄을 묻기 전에 부른다.
    pub fn sync_wrap(&mut self) {
        let span = self.buffer.take_edit_span();
        if let (Some(wrap), Some((from, tail))) = (self.wrap.as_mut(), span) {
            wrap.update(&self.buffer, from, tail);
        }
    }

    /// 줄 `line`(글자 `text`, `\n` 제외)의 화면 줄 끊는 자리. 자동 줄바꿈이 꺼져 있으면
    /// 비어 있다. 아주 긴 줄은 문서가 바뀔 때까지 기억해 둔다.
    pub fn wrap_points_of(&self, line: usize, text: &str) -> Rc<[usize]> {
        let Some(wrap) = &self.wrap else {
            return Rc::from([]);
        };
        let width = wrap.width();
        if text.len() < ROW_CACHE_BYTES {
            return wrap_points(text, width).into();
        }
        let rev = self.buffer.rev();
        if let Some((l, r, w, points)) = &*self.row_cache.borrow()
            && (*l, *r, *w) == (line, rev, width)
        {
            return points.clone();
        }
        let points: Rc<[usize]> = wrap_points(text, width).into();
        self.row_cache
            .replace(Some((line, rev, width, points.clone())));
        points
    }

    /// 자동 줄바꿈 상태 ([`Editor::sync_wrap`] 뒤에 본다).
    pub fn wrap(&self) -> Option<&Wrap> {
        self.wrap.as_ref()
    }

    pub fn move_cursor(&mut self, motion: Motion, extend: bool) {
        self.sync_wrap();
        for i in 0..self.sels.len() {
            self.sels[i] = self.moved(self.sels[i], motion, extend);
        }
        self.normalize();
    }

    /// 선택 하나를 `motion`대로 옮긴 결과.
    fn moved(&self, sel: Selection, motion: Motion, extend: bool) -> Selection {
        // 선택이 있는 채로 좌우 이동(늘리기 아님)을 하면 선택의 그쪽 끝으로 간다.
        if !extend && !sel.is_empty() {
            match motion {
                Motion::Left => return Selection::cursor(sel.range().start),
                Motion::Right => return Selection::cursor(sel.range().end),
                _ => {}
            }
        }
        let head = sel.head;
        let target = match motion {
            Motion::Left => self.prev_cluster(head),
            Motion::Right => self.next_cluster(head),
            Motion::Up => return self.vertical(sel, -1, extend),
            Motion::Down => return self.vertical(sel, 1, extend),
            Motion::LinesUp(n) => return self.vertical(sel, -(n as isize), extend),
            Motion::LinesDown(n) => return self.vertical(sel, n as isize, extend),
            Motion::WordLeft => self.word_left(head),
            Motion::WordRight => self.word_right(head),
            Motion::LineStart => self.row_edge(head, false),
            Motion::LineEnd => self.row_edge(head, true),
            Motion::DocStart => 0,
            Motion::DocEnd => self.buffer.len(),
        };
        let anchor = if extend { sel.anchor } else { target };
        Selection::new(anchor, target)
    }

    fn vertical(&self, sel: Selection, delta: isize, extend: bool) -> Selection {
        if let Some(wrap) = &self.wrap {
            return self.vertical_rows(wrap, sel, delta, extend);
        }
        let (line, byte) = self.line_and_byte(sel.head);
        let text = self.buffer.line(line);
        let goal = sel.goal.unwrap_or_else(|| position_at(&text, byte));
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
            start + byte_at_position(target_text, goal)
        };
        Selection {
            anchor: if extend { sel.anchor } else { target },
            head: target,
            goal: Some(goal),
        }
    }

    /// 줄 처음/끝. 자동 줄바꿈 중이면 화면 줄의 처음/끝.
    /// 끊긴 화면 줄의 끝은 다음 화면 줄 처음과 같은 자리라, 그 줄 마지막 글자 앞에 선다.
    fn row_edge(&self, offset: usize, end: bool) -> usize {
        let line = self.buffer.line_of_offset(offset);
        let range = self.buffer.line_range(line);
        if self.wrap.is_none() {
            return if end { range.end } else { range.start };
        }
        let text = self.buffer.line(line);
        let points = self.wrap_points_of(line, &text);
        if points.is_empty() {
            return if end { range.end } else { range.start };
        }
        let ranges = row_ranges(text.len(), &points);
        let sub = row_at(&points, offset - range.start).min(ranges.len() - 1);
        let r = ranges[sub].clone();
        if !end {
            return range.start + r.start;
        }
        if sub + 1 == ranges.len() {
            return range.end;
        }
        let row = &text[r.clone()];
        range.start + r.start + clusters(row).last().map_or(0, |c| c.0)
    }

    /// 자동 줄바꿈 중 위·아래: 화면 줄 단위로, 화면 줄 안 가로 위치를 지킨다.
    fn vertical_rows(&self, wrap: &Wrap, sel: Selection, delta: isize, extend: bool) -> Selection {
        let (line, byte) = self.line_and_byte(sel.head);
        let text = self.buffer.line(line);
        let points = self.wrap_points_of(line, &text);
        let sub = row_at(&points, byte);
        let ranges = row_ranges(text.len(), &points);
        let r = ranges[sub.min(ranges.len() - 1)].clone();
        let goal = sel
            .goal
            .unwrap_or_else(|| position_at(&text[r.clone()], byte - r.start));
        let row = wrap.first_row(line) + sub;
        let last = wrap.total_rows().saturating_sub(1);
        let target = if delta < 0 && row == 0 {
            0
        } else if delta > 0 && row >= last {
            self.buffer.len()
        } else {
            let (target_line, target_sub) =
                wrap.line_of_row(row.saturating_add_signed(delta).min(last));
            let target_text = self.buffer.line(target_line);
            let target_points = self.wrap_points_of(target_line, &target_text);
            let target_ranges = row_ranges(target_text.len(), &target_points);
            let tr = target_ranges[target_sub.min(target_ranges.len() - 1)].clone();
            let row_text = &target_text[tr.clone()];
            let row_text = row_text.strip_suffix('\r').unwrap_or(row_text);
            let mut b = byte_at_position(row_text, goal);
            // 끊긴 화면 줄의 끝은 다음 화면 줄 처음이라, 그 줄 마지막 글자 앞에 선다.
            if target_sub + 1 < target_ranges.len() && b >= row_text.len() {
                b = clusters(row_text).last().map_or(0, |c| c.0);
            }
            self.buffer.line_start(target_line) + tr.start + b
        };
        Selection {
            anchor: if extend { sel.anchor } else { target },
            head: target,
            goal: Some(goal),
        }
    }

    /// 앞 단어의 시작. 줄 맨 앞이면 이전 줄 끝으로.
    fn word_left(&self, offset: usize) -> usize {
        let (line, byte) = self.line_and_byte(offset);
        if byte == 0 {
            return self.prev_char(offset);
        }
        let text = self.buffer.line(line);
        let start = offset - byte;
        // 앞 공백은 건너뛴다.
        let before = text[..byte].trim_end_matches(char::is_whitespace).len();
        // 붙는 글자는 건너뛰고 그 앞 글자로 단어 종류를 정한다.
        match text[..before].chars().rev().find(|&c| !is_extending(c)) {
            Some(base) => start + start_of_run(&text[..before], &class_of(base)),
            None => start + before,
        }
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
            while iter.next_if(|&(_, c)| in_class(c, &class)).is_some() {}
        }
        start + byte + iter.peek().map_or(text.len() - byte, |&(b, _)| b)
    }

    /// 선택마다 지우고 그 자리에 글자를 넣는다. 커서는 넣은 글자 뒤로.
    pub fn insert(&mut self, text: &str) {
        // 이어서 친 글자는 묶되, 줄바꿈에서는 끊는다.
        let kind = if text.is_empty() || text.contains('\n') {
            Kind::Other
        } else {
            Kind::Typing
        };
        let edits = self.sels.iter().map(|s| (s.range(), text)).collect();
        self.edit(edits, kind, self.cursors());
    }

    /// 지정한 범위를 글자로 바꾼다. 입력기가 앞 글자를 고쳐 쓸 때 쓴다
    /// (예: 한글 두벌식이 "ㅎ"을 "하"로 바꿈). 이어서 치는 글자로 취급해 묶는다.
    /// 범위는 주 커서 기준이고, 다른 커서에서는 그 앞뒤로 같은 글자 수만큼 바꾼다.
    pub fn replace_range(&mut self, range: Range<usize>, text: &str) {
        let start = self.clamp_to_boundary(range.start);
        let end = self.clamp_to_boundary(range.end.max(start));
        let kind = if text.contains('\n') {
            Kind::Other
        } else {
            Kind::Typing
        };
        let before = self.cursors();
        let head = self.head();
        if self.sels.len() == 1 || !(start..=end).contains(&head) {
            self.sels = vec![self.sels[self.primary]];
            self.primary = 0;
            return self.edit(vec![(start..end, text)], kind, before);
        }
        let back = self.buffer.slice(start..head).chars().count();
        let ahead = self.buffer.slice(head..end).chars().count();
        let edits = self
            .sels
            .iter()
            .enumerate()
            .map(|(i, s)| {
                if i == self.primary {
                    return (start..end, text);
                }
                let (mut a, mut b) = (s.head, s.head);
                for _ in 0..back {
                    a = self.prev_char(a);
                }
                for _ in 0..ahead {
                    b = self.next_char(b);
                }
                (a..b, text)
            })
            .collect();
        self.edit(edits, kind, before);
    }

    /// 선택된 글자 (복사용). 선택이 여럿이면 줄바꿈으로 잇는다.
    /// 박스 선택에서 짧은 줄은 빈 줄로 들어가 줄 수가 맞는다.
    pub fn selected_text(&self) -> String {
        if !self.has_selection() {
            return String::new();
        }
        if let [sel] = self.sels.as_slice() {
            return self.buffer.slice(sel.range());
        }
        let parts: Vec<String> = self
            .sels
            .iter()
            .map(|s| self.buffer.slice(s.range()))
            .collect();
        parts.join(self.newline)
    }

    /// 붙여넣기. 줄바꿈은 이 문서 방식으로 맞추고, 한 단계로 기록한다.
    /// 커서가 여럿이고 붙일 글자의 줄 수가 커서 수와 같으면 한 줄씩 나눠 넣는다.
    pub fn paste(&mut self, text: &str) {
        let text = normalize_newlines(text, self.newline);
        let before = self.cursors();
        if self.sels.len() > 1 {
            // 끝 줄바꿈은 줄 하나로 세거나(박스 마지막 줄이 빈 경우), 붙은 것으로 본다.
            let mut lines: Vec<&str> = text.split(self.newline).collect();
            if lines.len() == self.sels.len() + 1 && lines.last() == Some(&"") {
                lines.pop();
            }
            if lines.len() == self.sels.len() {
                let edits = self
                    .sels
                    .iter()
                    .zip(lines)
                    .map(|(s, line)| (s.range(), line))
                    .collect();
                return self.edit(edits, Kind::Other, before);
            }
        }
        let edits = self
            .sels
            .iter()
            .map(|s| (s.range(), text.as_str()))
            .collect();
        self.edit(edits, Kind::Other, before);
    }

    /// 주 커서 뒤(선택이 있으면 선택 끝 뒤)의 다음 일치를 선택한다. 끝에 닿으면 처음부터.
    pub fn find_next(&mut self, searcher: &Searcher) -> bool {
        let from = self.selection().end;
        self.select_found(searcher.find_next(&self.buffer, from))
    }

    /// 주 커서 앞(선택이 있으면 선택 시작 앞)의 이전 일치를 선택한다. 처음에 닿으면 끝부터.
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

    /// 주 선택이 찾는 말이면 바꾸고, 다음 일치를 선택한다. (바꿨는지, 다음을 찾았는지)
    /// 정규식이면 `$1` 등을 펼친다.
    pub fn replace_next(&mut self, searcher: &Searcher, replacement: &str) -> (bool, bool) {
        let sel = self.sels[self.primary];
        let text = (!sel.is_empty() || searcher.is_regex())
            .then(|| searcher.replacement_at(&self.buffer, sel.range(), replacement))
            .flatten();
        let replaced = text.is_some();
        if let Some(text) = text {
            let text = normalize_newlines(&text, self.newline);
            let before = self.cursors();
            self.sels = vec![sel];
            self.primary = 0;
            self.edit(vec![(sel.range(), &text)], Kind::Other, before);
        }
        let found = self.find_next(searcher);
        (replaced, found)
    }

    /// 문서의 모든 일치를 바꾼다. 실행 취소 한 번에 되돌아간다. 바꾼 개수를 돌려준다.
    pub fn replace_all(&mut self, searcher: &Searcher, replacement: &str) -> usize {
        let range = 0..self.buffer.len();
        if searcher.is_regex() {
            return self.replace_each(searcher, range, replacement);
        }
        let matches = searcher.find_all(&self.buffer);
        if matches.is_empty() {
            return 0;
        }
        let text = normalize_newlines(replacement, self.newline);
        let before = self.cursors();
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
        self.sels = vec![Selection::cursor(first)];
        self.primary = 0;
        let after = self.cursors();
        self.history.record_replace(replacement, before, after);
        count
    }

    /// `range` 안의 일치를 일치마다 다른 글로 바꾼다 (정규식).
    /// 실행 취소 한 번. 커서는 첫 바꾼 곳으로. 바꾼 개수.
    pub fn replace_each(
        &mut self,
        searcher: &Searcher,
        range: Range<usize>,
        replacement: &str,
    ) -> usize {
        let plan = searcher.replacements(&self.buffer, range.clone(), range.end, replacement, true);
        self.apply_replacements(plan)
    }

    /// 바꿀 묶음을 한꺼번에 적용하고 한 단계로 기록한다. 넣는 글의 줄바꿈은 이 문서
    /// 방식으로 바꾼다. 커서는 첫 구간 자리로. 바꾼 개수.
    pub fn apply_replacements(&mut self, plan: Spans) -> usize {
        let needs_newlines = (0..plan.len()).any(|i| {
            plan.inserted(i).contains('\r')
                || (self.newline != "\n" && plan.inserted(i).contains('\n'))
        });
        let mut spans = if needs_newlines {
            let mut out = Spans::default();
            for i in 0..plan.len() {
                out.push(
                    plan.range(i),
                    &normalize_newlines(plan.inserted(i), self.newline),
                );
            }
            out
        } else {
            plan
        };
        let spans_kept = spans.filter(|i, r| !(r.is_empty() && spans.inserted(i).is_empty()));
        spans = spans_kept;
        if spans.is_empty() {
            return 0;
        }
        let before = self.cursors();
        for i in 0..spans.len() {
            let deleted = self.buffer.slice(spans.range(i));
            spans.push_deleted(&deleted);
        }
        self.apply_to_buffer(&spans.forward());
        let first = spans.range(0).start;
        let count = spans.len();
        self.sels = vec![Selection::cursor(first)];
        self.primary = 0;
        let after = self.cursors();
        self.history.record_spans(spans, before, after);
        count
    }

    /// 선택이 하나라도 있으면 선택들만 지우고 (박스 선택의 짧은 줄에 있는 빈 커서는
    /// 그대로 둔다), 모두 커서면 커서마다 `motion` 방향으로 늘린 범위를 지운다.
    fn delete_with(&mut self, motion: Motion) {
        let selected = self.has_selection();
        let kind = if selected {
            Kind::Other
        } else {
            match motion {
                Motion::Left => Kind::DeleteBackward,
                Motion::Right => Kind::DeleteForward,
                _ => Kind::Other,
            }
        };
        let edits = self
            .sels
            .iter()
            .map(|&s| {
                let range = if selected {
                    s.range()
                } else {
                    self.moved(s, motion, true).range()
                };
                (range, "")
            })
            .collect();
        self.edit(edits, kind, self.cursors());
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
    use crate::text::layout::CELL;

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
    fn left_right_and_delete_step_whole_clusters() {
        // 풀어 쓴(NFD) "한글", e + 결합 악센트, 가족 이모지(ZWJ), 국기 둘.
        let nfd = "\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}";
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let flags = "\u{1F1F0}\u{1F1F7}\u{1F1EF}\u{1F1F5}";
        let text = format!("{nfd}e\u{301}{family}{flags}");
        let mut e = editor(&text);
        let mut stops = vec![0];
        for _ in 0..8 {
            e.move_cursor(Motion::Right, false);
            stops.push(e.head());
        }
        let b = |s: &str| s.len();
        let expected = [
            0,
            9,
            18,
            21,
            21 + b(family),
            29 + b(family),
            37 + b(family),
            37 + b(family),
            37 + b(family),
        ];
        assert_eq!(stops, expected);
        for &want in expected[..6].iter().rev() {
            e.move_cursor(Motion::Left, false);
            assert_eq!(e.head(), want);
        }
        // Backspace와 Delete도 묶음째 지운다.
        e.move_cursor(Motion::DocEnd, false);
        e.delete_backward();
        assert_eq!(
            e.buffer().text(),
            format!("{nfd}e\u{301}{family}\u{1F1F0}\u{1F1F7}")
        );
        e.move_cursor(Motion::DocStart, false);
        e.delete_forward();
        assert!(e.buffer().text().starts_with("\u{1100}\u{1173}\u{11AF}e"));
    }

    #[test]
    fn word_motions_keep_combining_marks_with_their_letter() {
        // "café éx" (é = e + 결합 악센트).
        let text = "cafe\u{301} e\u{301}x";
        let mut e = editor(text);
        e.move_cursor(Motion::DocEnd, false);
        e.delete_word_backward();
        assert_eq!(e.buffer().text(), "cafe\u{301} ");
        e.move_cursor(Motion::WordLeft, false);
        assert_eq!(e.head(), 0);
        e.move_cursor(Motion::WordRight, false);
        assert_eq!(e.head(), 6);
        e.select_word_at(2);
        assert_eq!(e.selection(), 0..6);
        e.select_word_at(6); // 단어 끝(공백 앞)
        assert_eq!(e.selection(), 6..7);
        // 기호 앞의 é에서 단어 이동이 é 중간에 서지 않는다.
        let mut e = editor("e\u{301}..");
        e.move_cursor(Motion::DocEnd, false);
        e.move_cursor(Motion::WordLeft, false);
        assert_eq!(e.head(), 3);
        e.move_cursor(Motion::WordLeft, false);
        assert_eq!(e.head(), 0);
    }

    #[test]
    fn box_on_decomposed_hangul_keeps_syllables_whole() {
        // 풀어 쓴 "한글파일"에서 둘째 글자만 박스로 지우면 "한파일".
        let nfd = "\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}\u{1111}\u{1161}\u{110B}\u{1175}\u{11AF}";
        let mut e = editor(&format!("{nfd}\n{nfd}"));
        e.select_box((0, 2 * CELL), (1, 4 * CELL));
        e.delete_backward();
        let left = "\u{1112}\u{1161}\u{11AB}\u{1111}\u{1161}\u{110B}\u{1175}\u{11AF}";
        assert_eq!(e.buffer().text(), format!("{left}\n{left}"));
        // 묶음 중간을 가리키는 위치도 경계로 맞춘다.
        e.select_box((0, 2 * CELL + 1), (1, 2 * CELL + 1));
        assert!(e.selections().iter().all(|s| s.head == s.anchor));
        assert_eq!(e.selections()[0].head, 9);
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
        assert!(e.replace_next(&s, "고양이").0);
        assert_eq!(e.buffer().text(), "고양이 dog cat bird CAT");
        assert_eq!(e.selection(), 14..17); // 다음 일치가 선택됨
        assert!(e.find_prev(&s));
        assert_eq!(e.selection(), 23..26); // 앞에 없으니 끝으로 돌아감 → "CAT"
        e.set_cursor(0, false);
        assert!(!e.replace_next(&s, "x").0); // 선택이 일치가 아니면 바꾸지 않고 찾기만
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

    fn heads(e: &Editor) -> Vec<usize> {
        e.selections().iter().map(|s| s.head).collect()
    }

    #[test]
    fn multi_cursor_typing_and_backspace_undo_as_one() {
        let mut e = editor("one\ntwo\nthree");
        e.set_cursor(0, false);
        e.add_cursor(4);
        e.add_cursor(8);
        assert_eq!(heads(&e), [0, 4, 8]);
        for ch in ["-", " ", "한"] {
            e.insert(ch);
        }
        assert_eq!(e.buffer().text(), "- 한one\n- 한two\n- 한three");
        assert_eq!(heads(&e), [5, 14, 23]);
        e.delete_backward();
        e.delete_backward();
        assert_eq!(e.buffer().text(), "-one\n-two\n-three");
        e.undo(); // Backspace 두 번
        assert_eq!(e.buffer().text(), "- 한one\n- 한two\n- 한three");
        e.undo(); // 친 글자 한 번에
        assert_eq!(e.buffer().text(), "one\ntwo\nthree");
        assert_eq!(heads(&e), [0, 4, 8]);
        e.redo();
        e.redo();
        assert_eq!(e.buffer().text(), "-one\n-two\n-three");
        assert_eq!(heads(&e), [1, 6, 11]);
    }

    #[test]
    fn cursors_that_meet_become_one() {
        let mut e = editor("ab\ncd");
        e.set_cursor(1, false);
        e.add_cursor(2);
        e.move_cursor(Motion::LineStart, false);
        assert_eq!(heads(&e), [0]);
        // Backspace로 서로 닿으면 합쳐진다.
        let mut e = editor("abcd");
        e.set_cursor(2, false);
        e.add_cursor(3);
        e.delete_backward();
        assert_eq!(e.buffer().text(), "ad");
        assert_eq!(heads(&e), [1]);
        // 단어 지우기가 앞 커서를 넘어가도 한 번만 지운다.
        let mut e = editor("foo bar");
        e.set_cursor(5, false);
        e.add_cursor(6);
        e.delete_word_backward();
        assert_eq!(e.buffer().text(), "foo r");
        e.undo();
        assert_eq!(e.buffer().text(), "foo bar");
    }

    #[test]
    fn add_cursor_toggles_and_escape_keeps_primary() {
        let mut e = editor("abcdef");
        e.set_cursor(1, false);
        e.add_cursor(3);
        e.add_cursor(5);
        assert!(!e.add_cursor(3)); // 이미 있으면 없앤다
        assert_eq!(heads(&e), [1, 5]);
        assert_eq!(e.head(), 5);
        e.cancel();
        assert_eq!(heads(&e), [5]);
        e.add_cursor(5); // 하나뿐이면 남긴다
        assert_eq!(heads(&e), [5]);
    }

    #[test]
    fn box_selection_copy_delete_and_paste_back() {
        let mut e = editor("abcd\nef\r\nghij");
        // CRLF 문서지만 둘째 줄 끝 \r은 칸에 넣지 않는다.
        e.select_box((0, CELL), (2, 3 * CELL));
        let ranges: Vec<_> = e.selections().iter().map(|s| s.range()).collect();
        assert_eq!(ranges, [1..3, 6..7, 10..12]);
        assert_eq!(e.head(), 12);
        let copied = e.selected_text();
        assert_eq!(copied, "bc\nf\nhi");
        e.delete_backward();
        assert_eq!(e.buffer().text(), "ad\ne\r\ngj");
        // 줄 수가 커서 수와 같으니 한 줄씩 되돌려 넣는다.
        e.paste(&copied);
        assert_eq!(e.buffer().text(), "abcd\nef\r\nghij");
    }

    /// 박스에 짧은 줄·빈 줄이 끼어도 지우기는 박스 안만, 붙이기는 줄마다.
    #[test]
    fn box_with_short_and_empty_rows_round_trips() {
        let original = "apple\nbanana\nab\n\ncherry";
        for key in ["backspace", "delete", "cut"] {
            let mut e = editor(original);
            e.select_box((0, CELL), (4, 5 * CELL));
            let copied = e.selected_text();
            assert_eq!(copied, "pple\nanan\nb\n\nherr");
            match key {
                "backspace" => e.delete_backward(),
                "delete" => e.delete_forward(),
                _ => e.paste(""),
            }
            assert_eq!(e.buffer().text(), "a\nba\na\n\ncy", "{key}");
            e.paste(&copied);
            assert_eq!(e.buffer().text(), original, "{key}");
        }
        // 마지막 줄이 짧아 복사한 글이 줄바꿈으로 끝나는 경우.
        let mut e = editor("apple\nbanana\na");
        e.select_box((0, CELL), (2, 5 * CELL));
        let copied = e.selected_text();
        assert_eq!(copied, "pple\nanan\n");
        e.paste("");
        e.paste(&copied);
        assert_eq!(e.buffer().text(), "apple\nbanana\na");
    }

    #[test]
    fn zero_width_box_types_on_every_line() {
        let mut e = editor("a\tb\nxy\n\n한글z");
        // 2칸: 탭(1~4칸) 안이면 가까운 쪽인 탭 앞, "xy" 끝, 빈 줄, "한" 뒤
        e.select_box((0, 2 * CELL), (3, 2 * CELL));
        assert_eq!(e.selections().len(), 4);
        e.insert("|");
        assert_eq!(e.buffer().text(), "a|\tb\nxy|\n|\n한|글z");
        // 위에서 아래로 끌었으니 주 커서는 맨 아래.
        assert_eq!(e.buffer().line_of_offset(e.head()), 3);
    }

    #[test]
    fn paste_distributes_lines_only_when_counts_match() {
        let mut e = editor("a\nb\nc");
        e.set_cursor(1, false);
        e.add_cursor(3);
        e.add_cursor(5);
        e.paste("1\n2\n3\n");
        assert_eq!(e.buffer().text(), "a1\nb2\nc3");
        e.paste("xy");
        assert_eq!(e.buffer().text(), "a1xy\nb2xy\nc3xy");
        e.paste("p\nq");
        assert_eq!(e.buffer().text(), "a1xyp\nq\nb2xyp\nq\nc3xyp\nq");
    }

    #[test]
    fn add_cursor_above_and_below_keeps_column() {
        let mut e = editor("abcdef\nxy\n0123456\nz");
        e.set_cursor(12, false); // 셋째 줄 2칸
        e.add_cursor_vertically(-1);
        assert_eq!(heads(&e), [9, 12]); // 짧은 줄 끝
        e.add_cursor_vertically(-1);
        assert_eq!(heads(&e), [2, 9, 12]); // 다시 2칸
        e.add_cursor_vertically(-1); // 첫 줄 위는 없음
        assert_eq!(heads(&e), [2, 9, 12]);
        e.insert("_");
        assert_eq!(e.buffer().text(), "ab_cdef\nxy_\n01_23456\nz");
    }

    #[test]
    fn add_next_occurrence_like_cmd_d() {
        let mut e = editor("foo bar foo baz foo");
        e.set_cursor(1, false);
        assert!(e.add_next_occurrence()); // 단어 선택
        assert_eq!(e.selection(), 0..3);
        assert!(e.add_next_occurrence());
        assert!(e.add_next_occurrence());
        let ranges: Vec<_> = e.selections().iter().map(|s| s.range()).collect();
        assert_eq!(ranges, [0..3, 8..11, 16..19]);
        assert!(!e.add_next_occurrence()); // 더 없음
        e.insert("X");
        assert_eq!(e.buffer().text(), "X bar X baz X");
        // 끝에서 시작하면 처음으로 돌아가서 찾는다.
        let mut e = editor("ab ab ab");
        e.select(3, 5);
        assert!(e.add_next_occurrence());
        assert!(e.add_next_occurrence());
        assert_eq!(e.selections().len(), 3);
        assert!(!e.add_next_occurrence());
    }

    #[test]
    fn ime_replacement_with_many_cursors() {
        let mut e = editor("가\n나");
        e.set_cursor(3, false);
        e.add_cursor(7);
        e.insert("ㅎ");
        // 주 커서(아래 줄) 기준으로 입력기가 앞 글자를 바꾼다.
        let h = e.head();
        e.replace_range(h - 3..h, "하");
        let h = e.head();
        e.replace_range(h - 3..h, "한");
        assert_eq!(e.buffer().text(), "가한\n나한");
        e.undo();
        assert_eq!(e.buffer().text(), "가\n나");
    }

    #[test]
    fn extend_selection_with_many_cursors() {
        let mut e = editor("abc abc");
        e.set_cursor(0, false);
        e.add_cursor(4);
        e.move_cursor(Motion::WordRight, true);
        assert_eq!(e.selected_text(), "abc\nabc");
        e.move_cursor(Motion::Left, false);
        assert_eq!(heads(&e), [0, 4]);
    }

    /// 여러 커서로 무작위 편집 후, 되돌린 상태가 모두 실제로 있었던 상태이고
    /// 끝까지 되돌리면 원래대로, 끝까지 다시 하면 마지막 상태로 돌아온다.
    #[test]
    fn random_multi_cursor_undo_redo_round_trip() {
        for seed in 1..=8u64 {
            random_multi_cursor_run(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        }
    }

    fn random_multi_cursor_run(mut seed: u64) {
        let mut rand = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let original = "가나다\nabc def\n\n🙂 끝\nxyz";
        let mut e = editor(original);
        e.set_auto_indent(true);
        let mut seen = std::collections::HashSet::new();
        seen.insert(original.to_string());
        for _ in 0..3000 {
            let len = e.buffer().len();
            let lines = e.buffer().line_count();
            let op = rand(20);
            let before_text = e.buffer().text();
            let before_sels = e.selections().to_vec();
            match op {
                11 => {
                    e.indent_lines();
                }
                12 => {
                    e.outdent_lines();
                }
                13 => {
                    e.toggle_comment(["//", "#"][rand(2)]);
                }
                14 if len < 400 => e.duplicate_lines(),
                15 => {
                    e.move_lines(rand(2) == 0);
                }
                16 => {
                    e.convert_newlines(["\n", "\r\n"][rand(2)]);
                }
                17 => e.insert_newline(),
                18 => e.go_to_line(rand(lines + 2), rand(5)),
                19 => e.insert(["  ", "\t"][rand(2)]),
                14 => e.select_all(),
                0 if len < 2000 => e.insert(["x", "한", "\n", "ab"][rand(4)]),
                0 => e.select_box((0, 0), (lines, 99 * CELL)),
                1 => e.delete_backward(),
                2 => e.delete_forward(),
                3 => {
                    e.add_cursor(rand(len + 1));
                }
                4 => e.select_box((rand(lines), rand(6) * CELL), (rand(lines), rand(6) * CELL)),
                5 => e.paste(["1\n2", "q", "a\nb\nc\n"][rand(3)]),
                6 => e.delete_word_backward(),
                7 => e.add_cursor_vertically(if rand(2) == 0 { -1 } else { 1 }),
                8 => {
                    e.add_next_occurrence();
                }
                9 => {
                    let h = e.head();
                    if h >= 3 && e.buffer().is_char_boundary(h - 3) {
                        e.replace_range(h - 3..h, "한");
                    }
                }
                _ => e.move_cursor(Motion::WordRight, rand(2) == 0),
            }
            let sels = e.selections();
            assert!(
                sels.windows(2)
                    .all(|w| w[0].range().end <= w[1].range().start)
            );
            assert!(e.primary() < sels.len());
            let buf = e.buffer();
            assert!(
                sels.iter().all(|s| s.range().end <= buf.len()
                    && buf.is_char_boundary(s.anchor)
                    && buf.is_char_boundary(s.head)),
                "op {op}: {before_text:?} {before_sels:?} -> {:?} {sels:?}",
                buf.text()
            );
            seen.insert(e.buffer().text());
        }
        let last = e.buffer().text();
        while e.can_undo() {
            e.undo();
            assert!(seen.contains(&e.buffer().text()), "없던 상태로 되돌아감");
        }
        assert_eq!(e.buffer().text(), original);
        while e.can_redo() {
            e.redo();
        }
        assert_eq!(e.buffer().text(), last);
    }
}
