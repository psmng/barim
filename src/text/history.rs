//! 실행 취소/다시 실행 기록.
//!
//! 편집 한 번은 "어디서 무엇을 지우고 무엇을 넣었나"([`Edit`])로 남긴다.
//! 커서가 여러 개면 한 번에 여러 곳을 고치므로, 한 번의 편집은 [`Edit`] 묶음이다.
//! 묶음 안의 위치는 모두 "고치기 전 문서" 기준이고 앞에서 뒤 순서다.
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

/// 편집 전후의 커서·선택 상태: (anchor, head) 목록과 주 선택 번호.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursors {
    pub sels: Box<[(usize, usize)]>,
    pub primary: usize,
}

/// 고치기 전 문서 기준의 편집 묶음을 적용할 (구간, 넣을 글자) 목록.
pub fn forward(edits: &[Edit]) -> Vec<(Range<usize>, &str)> {
    edits
        .iter()
        .map(|e| (e.offset..e.offset + e.deleted.len(), e.inserted.as_str()))
        .collect()
}

/// 편집 묶음을 되돌릴 (고친 뒤 문서 기준 구간, 되돌릴 글자) 목록.
pub fn backward(edits: &[Edit]) -> Vec<(Range<usize>, &str)> {
    let mut grown = 0isize;
    edits
        .iter()
        .map(|e| {
            let start = (e.offset as isize + grown) as usize;
            grown += e.inserted.len() as isize - e.deleted.len() as isize;
            (start..start + e.inserted.len(), e.deleted.as_str())
        })
        .collect()
}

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

/// 일치마다 다른 글로 바꾼 묶음 (정규식 모두 바꾸기, vi `:s`). 바꾼 곳이 백만 개여도
/// 글자열 하나씩 따로 두지 않고 이어 붙여 둔다. 위치는 바꾸기 전 문서 기준, 앞에서 뒤로
/// 겹치지 않는다. 찾을 때는 지운 글자 없이 만들고, 적용할 때 [`Spans::push_deleted`]로 채운다.
#[derive(Debug, Default)]
pub struct Spans {
    starts: Vec<usize>,
    /// 지울 구간의 끝.
    ends: Vec<usize>,
    inserted: String,
    /// `inserted` 안에서 각 글의 끝.
    ins_ends: Vec<usize>,
    deleted: String,
    del_ends: Vec<usize>,
}

impl Spans {
    pub fn push(&mut self, range: Range<usize>, inserted: &str) {
        debug_assert!(self.ends.last().is_none_or(|&e| e <= range.start));
        self.starts.push(range.start);
        self.ends.push(range.end);
        self.inserted.push_str(inserted);
        self.ins_ends.push(self.inserted.len());
    }

    pub fn len(&self) -> usize {
        self.starts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    pub fn range(&self, i: usize) -> Range<usize> {
        self.starts[i]..self.ends[i]
    }

    pub fn inserted(&self, i: usize) -> &str {
        let from = if i == 0 { 0 } else { self.ins_ends[i - 1] };
        &self.inserted[from..self.ins_ends[i]]
    }

    fn deleted(&self, i: usize) -> &str {
        let from = if i == 0 { 0 } else { self.del_ends[i - 1] };
        &self.deleted[from..self.del_ends[i]]
    }

    /// `keep(i, 구간)`이 true인 것만 남긴 새 묶음.
    pub fn filter(&self, mut keep: impl FnMut(usize, Range<usize>) -> bool) -> Spans {
        let mut out = Spans::default();
        for i in 0..self.len() {
            if keep(i, self.range(i)) {
                out.push(self.range(i), self.inserted(i));
            }
        }
        out
    }

    /// 바꾸기 전에 지울 글자를 차례로 채운다.
    pub fn push_deleted(&mut self, text: &str) {
        self.deleted.push_str(text);
        self.del_ends.push(self.deleted.len());
    }

    /// 다시 실행: 바꾸기 전 문서 기준 (구간, 넣을 글자).
    pub fn forward(&self) -> Vec<(Range<usize>, &str)> {
        (0..self.len())
            .map(|i| (self.range(i), self.inserted(i)))
            .collect()
    }

    /// 실행 취소: 바꾼 뒤 문서 기준 (구간, 되돌릴 글자).
    pub fn backward(&self) -> Vec<(Range<usize>, &str)> {
        let mut grown = 0isize;
        (0..self.len())
            .map(|i| {
                let start = (self.starts[i] as isize + grown) as usize;
                let ins = self.inserted(i).len();
                grown += ins as isize - (self.ends[i] - self.starts[i]) as isize;
                (start..start + ins, self.deleted(i))
            })
            .collect()
    }

    fn shrink(&mut self) {
        for v in [
            &mut self.starts,
            &mut self.ends,
            &mut self.ins_ends,
            &mut self.del_ends,
        ] {
            v.shrink_to_fit();
        }
        self.inserted.shrink_to_fit();
        self.deleted.shrink_to_fit();
    }
}

/// 한 단계에서 바뀐 내용.
#[derive(Debug)]
pub enum Change {
    /// 한꺼번에 적용한 편집 묶음 (타이핑 등). 고치기 전 문서 기준, 앞에서 뒤 순서.
    Edits(Vec<Edit>),
    Replace(Replacement),
    Spans(Spans),
    /// 문서 줄바꿈 방식 바꾸기 (LF ↔ CRLF). 바꾼 글자는 앞의 [`Change::Spans`]에 있다.
    Newline {
        from: &'static str,
        to: &'static str,
    },
    /// 여러 단계를 하나로 묶은 것 (vi 명령 하나 등). 앞에서 뒤 순서로 적용한다.
    Group(Vec<Change>),
}

#[derive(Debug)]
pub struct Step {
    id: u64,
    kind: Kind,
    /// 더는 뒤에 이어 붙이지 않는다 (저장 직후 등).
    sealed: bool,
    pub change: Change,
    pub before: Cursors,
    pub after: Cursors,
}

#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    next_id: u64,
    /// 저장했을 때의 상태 번호.
    saved: u64,
    /// 묶는 중이면 묶음이 시작할 때의 `undo` 길이.
    group: Option<usize>,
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

    /// 저장한 적 없는 상태로 표시한다 (되살린 글: 실행 취소로 어디까지 가도 고친 것).
    pub fn mark_unsaved(&mut self) {
        self.saved = u64::MAX;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// 새 편집 묶음을 기록한다. 바로 앞 단계와 이어지는 같은 종류면 거기에 합친다.
    pub fn record(&mut self, edits: Vec<Edit>, kind: Kind, before: Cursors, after: Cursors) {
        self.redo.clear();
        if let Some(top) = self.undo.last_mut()
            && !top.sealed
            && kind != Kind::Other
            && top.kind == kind
            && top.after == before
            && let Change::Edits(last) = &mut top.change
            && merge_batch(last, &edits, kind)
        {
            top.after = after;
            return;
        }
        self.next_id += 1;
        self.undo.push(Step {
            id: self.next_id,
            kind,
            sealed: false,
            change: Change::Edits(edits),
            before,
            after,
        });
    }

    /// 모두 바꾸기를 한 단계로 기록한다.
    pub fn record_replace(&mut self, replacement: Replacement, before: Cursors, after: Cursors) {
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

    /// 일치마다 다른 글로 바꾼 묶음을 한 단계로 남긴다 (이어 붙이지 않는다).
    pub fn record_spans(&mut self, mut spans: Spans, before: Cursors, after: Cursors) {
        if spans.is_empty() {
            return;
        }
        spans.shrink();
        self.redo.clear();
        self.next_id += 1;
        self.undo.push(Step {
            id: self.next_id,
            kind: Kind::Other,
            sealed: true,
            change: Change::Spans(spans),
            before,
            after,
        });
    }

    /// 줄바꿈 변환을 한 단계로 기록한다: 줄 끝 글자 바꾸기 + 문서 줄바꿈 방식.
    pub fn record_newline(
        &mut self,
        mut spans: Spans,
        from: &'static str,
        to: &'static str,
        before: Cursors,
        after: Cursors,
    ) {
        spans.shrink();
        self.redo.clear();
        self.next_id += 1;
        self.undo.push(Step {
            id: self.next_id,
            kind: Kind::Other,
            sealed: true,
            change: Change::Group(vec![Change::Spans(spans), Change::Newline { from, to }]),
            before,
            after,
        });
    }

    /// 지금부터 [`History::end_group`]까지의 편집을 실행 취소 한 단계로 묶는다.
    /// 이미 묶는 중이면 아무것도 하지 않는다 (바깥 묶음에 들어간다).
    pub fn begin_group(&mut self) {
        if self.group.is_none() {
            // 묶음 앞 단계에 이어 붙지 않게 한다.
            if let Some(top) = self.undo.last_mut() {
                top.sealed = true;
            }
            self.group = Some(self.undo.len());
        }
    }

    /// 묶음을 끝낸다. 두 단계 이상이면 하나로 합친다.
    pub fn end_group(&mut self) {
        let Some(start) = self.group.take() else {
            return;
        };
        if let Some(top) = self.undo.last_mut() {
            top.sealed = true;
        }
        if self.undo.len() <= start + 1 {
            return;
        }
        let steps: Vec<Step> = self.undo.drain(start..).collect();
        let before = steps[0].before.clone();
        let last = steps.last().expect("두 단계 이상");
        let (id, after) = (last.id, last.after.clone());
        self.undo.push(Step {
            id,
            kind: Kind::Other,
            sealed: true,
            change: Change::Group(steps.into_iter().map(|s| s.change).collect()),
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

/// 이어지는 편집 묶음 `next`를 앞 묶음 `last`에 합칠 수 있으면 합치고 true.
/// 커서마다 하나씩, 같은 개수일 때만 짝지어 합친다. `next`의 위치는 `last`를 적용한
/// 뒤 문서 기준이므로, 앞 편집들이 늘리거나 줄인 만큼 빼서 `last` 기준으로 옮긴다.
/// 커서가 수십만 개여도 글자를 복사하지 않도록, 먼저 모두 합칠 수 있는지 본 뒤 합친다.
fn merge_batch(last: &mut [Edit], next: &[Edit], kind: Kind) -> bool {
    if last.len() != next.len() {
        return false;
    }
    // 1) `next`를 `last` 기준 위치로 옮기며 모두 합칠 수 있는지, 합친 뒤에도
    //    서로 겹치지 않는지 본다.
    let mut moved = Vec::with_capacity(next.len());
    let mut grown = 0isize;
    // 앞 편집이 끝난 자리 (last를 적용한 뒤 문서 기준).
    let mut prev_end = 0;
    // 합친 앞 편집이 끝나는 자리 (last를 적용하기 전 문서 기준).
    let mut prev_span_end = 0;
    for (m, n) in last.iter().zip(next) {
        if n.offset < prev_end {
            return false;
        }
        prev_end = (m.offset as isize + grown) as usize + m.inserted.len();
        let Some(offset) = n.offset.checked_add_signed(-grown) else {
            return false;
        };
        grown += m.inserted.len() as isize - m.deleted.len() as isize;
        let Some((start, deleted)) = merged_span(m, n, offset, kind) else {
            return false;
        };
        if start < prev_span_end {
            return false;
        }
        prev_span_end = start + deleted;
        moved.push(offset);
    }
    // 2) 합친다.
    for ((m, n), offset) in last.iter_mut().zip(next).zip(moved) {
        merge(m, n, offset, kind);
    }
    true
}

/// `next`(위치는 `offset`으로 옮긴 것)를 `last`에 이어 붙일 수 있으면,
/// 합친 편집의 (위치, 지운 길이).
fn merged_span(last: &Edit, next: &Edit, offset: usize, kind: Kind) -> Option<(usize, usize)> {
    let total = last.deleted.len() + next.deleted.len();
    match kind {
        Kind::Typing if next.deleted.is_empty() && offset == last.offset + last.inserted.len() => {
            Some((last.offset, last.deleted.len()))
        }
        // 방금 친 글자의 끝부분을 고쳐 쓰는 경우 (입력기가 "ㅎ"을 "하"로 바꿈).
        Kind::Typing
            if offset >= last.offset
                && offset + next.deleted.len() == last.offset + last.inserted.len()
                && last.inserted.ends_with(next.deleted.as_str()) =>
        {
            Some((last.offset, last.deleted.len()))
        }
        Kind::DeleteBackward
            if next.inserted.is_empty()
                && last.inserted.is_empty()
                && offset + next.deleted.len() == last.offset =>
        {
            Some((offset, total))
        }
        Kind::DeleteForward
            if next.inserted.is_empty() && last.inserted.is_empty() && offset == last.offset =>
        {
            Some((last.offset, total))
        }
        _ => None,
    }
}

/// `next`(위치는 `offset`)를 `last`에 이어 붙일 수 있으면 붙이고 true.
fn merge(last: &mut Edit, next: &Edit, offset: usize, kind: Kind) -> bool {
    if merged_span(last, next, offset, kind).is_none() {
        return false;
    }
    match kind {
        Kind::Typing => {
            // 이어 친 글자면 덧붙이고, 고쳐 쓴 것이면 끝부분을 바꾼다.
            let keep = last.inserted.len() - next.deleted.len();
            last.inserted.truncate(keep);
            last.inserted.push_str(&next.inserted);
        }
        Kind::DeleteBackward => {
            last.deleted.insert_str(0, &next.deleted);
            last.offset = offset;
        }
        Kind::DeleteForward => last.deleted.push_str(&next.deleted),
        Kind::Other => unreachable!("묶지 않는 편집"),
    }
    true
}
