//! 실행 취소/다시 실행 기록.
//!
//! 편집 한 번은 "어디서 무엇을 지우고 무엇을 넣었나"([`Edit`])로 남긴다.
//! 이어서 치는 글자나 이어서 누르는 Backspace는 한 단계로 묶어서,
//! 실행 취소 한 번에 한 덩어리씩 되돌린다.

use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub offset: usize,
    pub deleted: String,
    pub inserted: String,
}

/// 묶을 수 있는 편집 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Typing,
    DeleteBackward,
    DeleteForward,
    /// 묶지 않는 편집 (줄바꿈, 선택 지우기 등).
    Other,
}

/// (anchor, head)
pub type Cursor = (usize, usize);

/// 모두 바꾸기 한 번. 바꾼 곳이 수십만 개여도 가볍게, 위치 목록과 글자만 남긴다.
/// 찾기는 ASCII 대소문자만 무시하므로 지운 글자는 모두 같은 바이트 길이다.
#[derive(Debug)]
pub struct Replacement {
    /// 바꾸기 전 문서에서 일치한 곳의 시작 위치 (앞에서 뒤로).
    pub starts: Vec<usize>,
    /// 지운 글자. 모두 같으면 하나, 아니면 `starts` 순서대로 이어 붙인 것.
    deleted: String,
    deleted_len: usize,
    pub inserted: String,
}

impl Replacement {
    /// `removed`는 지운 글자를 차례로 이어 붙인 것 (각 `deleted_len` 바이트).
    pub fn new(starts: Vec<usize>, removed: String, deleted_len: usize, inserted: String) -> Self {
        let first = &removed.as_bytes()[..deleted_len.min(removed.len())];
        let same = removed
            .as_bytes()
            .chunks(deleted_len.max(1))
            .all(|c| c == first);
        let deleted = if same {
            removed[..first.len()].to_string()
        } else {
            removed
        };
        Self {
            starts,
            deleted,
            deleted_len,
            inserted,
        }
    }

    fn deleted(&self, i: usize) -> &str {
        if self.deleted.len() == self.deleted_len {
            &self.deleted
        } else {
            &self.deleted[i * self.deleted_len..(i + 1) * self.deleted_len]
        }
    }

    /// 다시 실행: 바꾸기 전 문서 기준 (구간, 넣을 글자).
    pub fn forward(&self) -> Vec<(Range<usize>, &str)> {
        self.starts
            .iter()
            .map(|&s| (s..s + self.deleted_len, self.inserted.as_str()))
            .collect()
    }

    /// 실행 취소: 바꾼 뒤 문서 기준 (구간, 되돌릴 글자).
    pub fn backward(&self) -> Vec<(Range<usize>, &str)> {
        let (ins, del) = (self.inserted.len(), self.deleted_len);
        self.starts
            .iter()
            .enumerate()
            .map(|(i, &s)| {
                // 앞의 i곳이 각각 ins - del 만큼 늘거나 줄었다.
                let start = s + i * ins - i * del;
                (start..start + ins, self.deleted(i))
            })
            .collect()
    }
}

/// 한 단계에서 바뀐 내용.
#[derive(Debug)]
pub enum Change {
    /// 적용한 순서대로의 편집 (타이핑 등).
    Edits(Vec<Edit>),
    Replace(Replacement),
}

#[derive(Debug)]
pub struct Step {
    id: u64,
    kind: Kind,
    /// 더는 뒤에 이어 붙이지 않는다 (저장 직후 등).
    sealed: bool,
    pub change: Change,
    pub before: Cursor,
    pub after: Cursor,
}

#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    next_id: u64,
    /// 저장했을 때의 상태 번호.
    saved: u64,
}

impl History {
    /// 지금 문서 상태를 가리키는 번호 (맨 위 단계의 id, 처음은 0).
    fn state(&self) -> u64 {
        self.undo.last().map_or(0, |s| s.id)
    }

    pub fn is_modified(&self) -> bool {
        self.state() != self.saved
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.state();
        if let Some(top) = self.undo.last_mut() {
            top.sealed = true;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// 새 편집을 기록한다. 바로 앞 단계와 이어지는 같은 종류면 거기에 합친다.
    pub fn record(&mut self, edit: Edit, kind: Kind, before: Cursor, after: Cursor) {
        self.redo.clear();
        if let Some(top) = self.undo.last_mut()
            && !top.sealed
            && kind != Kind::Other
            && top.kind == kind
            && top.after == before
            && let Change::Edits(edits) = &mut top.change
            && merge(
                edits.last_mut().expect("단계에는 편집이 하나 이상"),
                &edit,
                kind,
            )
        {
            top.after = after;
            return;
        }
        self.next_id += 1;
        self.undo.push(Step {
            id: self.next_id,
            kind,
            sealed: false,
            change: Change::Edits(vec![edit]),
            before,
            after,
        });
    }

    /// 모두 바꾸기를 한 단계로 기록한다.
    pub fn record_replace(&mut self, replacement: Replacement, before: Cursor, after: Cursor) {
        if replacement.starts.is_empty() {
            return;
        }
        self.redo.clear();
        self.next_id += 1;
        self.undo.push(Step {
            id: self.next_id,
            kind: Kind::Other,
            sealed: true,
            change: Change::Replace(replacement),
            before,
            after,
        });
    }

    pub fn pop_undo(&mut self) -> Option<Step> {
        self.undo.pop()
    }

    pub fn pop_redo(&mut self) -> Option<Step> {
        self.redo.pop()
    }

    /// 되돌린 단계를 다시 실행 목록에 넣는다.
    pub fn push_redo(&mut self, step: Step) {
        self.redo.push(step);
    }

    /// 다시 실행한 단계를 실행 취소 목록에 되돌려 놓는다. 다시는 합치지 않는다.
    pub fn push_undo(&mut self, mut step: Step) {
        step.sealed = true;
        self.undo.push(step);
    }
}

/// `next`를 `last`에 이어 붙일 수 있으면 붙이고 true.
fn merge(last: &mut Edit, next: &Edit, kind: Kind) -> bool {
    match kind {
        Kind::Typing
            if next.deleted.is_empty() && next.offset == last.offset + last.inserted.len() =>
        {
            last.inserted.push_str(&next.inserted);
            true
        }
        // 방금 친 글자의 끝부분을 고쳐 쓰는 경우 (입력기가 "ㅎ"을 "하"로 바꿈).
        Kind::Typing
            if next.offset >= last.offset
                && next.offset + next.deleted.len() == last.offset + last.inserted.len()
                && last.inserted.ends_with(next.deleted.as_str()) =>
        {
            let keep = last.inserted.len() - next.deleted.len();
            last.inserted.truncate(keep);
            last.inserted.push_str(&next.inserted);
            true
        }
        Kind::DeleteBackward
            if next.inserted.is_empty()
                && last.inserted.is_empty()
                && next.offset + next.deleted.len() == last.offset =>
        {
            last.deleted.insert_str(0, &next.deleted);
            last.offset = next.offset;
            true
        }
        Kind::DeleteForward
            if next.inserted.is_empty()
                && last.inserted.is_empty()
                && next.offset == last.offset =>
        {
            last.deleted.push_str(&next.deleted);
            true
        }
        _ => false,
    }
}
