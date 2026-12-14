//! 실행 취소/다시 실행 기록.
//!
//! 편집 한 번은 "어디서 무엇을 지우고 무엇을 넣었나"([`Edit`])로 남긴다.
//! 이어서 치는 글자나 이어서 누르는 Backspace는 한 단계로 묶어서,
//! 실행 취소 한 번에 한 덩어리씩 되돌린다.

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

#[derive(Debug)]
pub struct Step {
    id: u64,
    kind: Kind,
    /// 더는 뒤에 이어 붙이지 않는다 (저장 직후 등).
    sealed: bool,
    pub edits: Vec<Edit>,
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
            && merge(
                top.edits.last_mut().expect("단계에는 편집이 하나 이상"),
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
            edits: vec![edit],
            before,
            after,
        });
    }

    /// 여러 편집을 한 단계로 기록한다 (모두 바꾸기). `edits`는 적용한 순서대로.
    pub fn record_group(&mut self, edits: Vec<Edit>, before: Cursor, after: Cursor) {
        if edits.is_empty() {
            return;
        }
        self.redo.clear();
        self.next_id += 1;
        self.undo.push(Step {
            id: self.next_id,
            kind: Kind::Other,
            sealed: true,
            edits,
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
