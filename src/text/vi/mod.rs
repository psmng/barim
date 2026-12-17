//! vi 모드: 키를 vi 명령으로 해석해 [`Editor`]에 적용한다.
//!
//! - 노멀·비주얼(문자/줄/블록) 모드의 키는 모두 여기서 처리한다.
//! - 입력 모드에서는 글자 입력·입력기(IME)를 플랫폼이 평소처럼 처리하고,
//!   Esc만 여기로 보낸다. 입력한 글자는 Esc 때 버퍼에서 읽어 `.` 반복에 쓴다.
//! - 명령줄(`:` `/` `?`)의 글자도 여기로 보낸다 ([`Vi::command_text`]).
//!
//! 명령 하나(입력 모드에서 친 글자 포함)는 실행 취소 한 단계다.
//! 레지스터·마지막 찾기·`.` 반복은 문서(창)끼리 나눠 쓴다 ([`Shared`]).

mod parse;
pub mod pattern;
pub mod text;

use std::collections::HashMap;
use std::ops::Range;

use super::Editor;
use super::layout::{CELL, clusters, position_at};
use super::search::Searcher;
use parse::{
    Action, Command, Find, InsertAt, Motion, Object, ObjectKind, Op, Parse, Target, parse,
};
pub use parse::{ScrollTo, VisualKind};
use text::{
    char_end, clamp_normal, content, first_non_blank, indent_of, last_line, line_of, prev_in_line,
};

/// vi가 받는 키. 글자는 플랫폼이 입력기와 상관없이 영문 자판 글자로 바꿔 준다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// Ctrl + 글자 (소문자).
    Ctrl(char),
    Esc,
    Enter,
    Backspace,
    Tab,
    Delete,
    Insert,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    Visual(VisualKind),
    /// `:` `/` `?` 명령줄
    CommandLine,
}

/// 플랫폼이 해야 할 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    None,
    Beep,
    Save,
    Close { force: bool },
    SaveClose,
    Scroll(ScrollTo),
    ScrollLines(isize),
}

/// 플랫폼이 vi에 주는 것.
pub trait Host {
    fn clipboard(&mut self) -> Option<String>;
    fn set_clipboard(&mut self, text: &str);
    /// 화면에 보이는 줄 범위 (H M L, Ctrl-d 등).
    fn visible_lines(&self) -> Range<usize>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegKind {
    Char,
    Line,
    Block,
}

#[derive(Debug, Clone)]
struct Register {
    /// 줄바꿈은 늘 `\n`. 줄 단위면 `\n`으로 끝나고, 블록이면 줄들을 `\n`으로 잇는다.
    text: String,
    kind: RegKind,
}

/// `:set`으로 바꾸는 설정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub ignorecase: bool,
    pub smartcase: bool,
    /// 이름 없는 레지스터를 시스템 클립보드와 같이 쓴다 (`clipboard=unnamed`).
    pub clipboard: bool,
    pub shiftwidth: usize,
    pub expandtab: bool,
    /// `:set et`/`noet`/`sw=`을 쓴 적이 있다. 없으면 `>` `<`가 문서 들여쓰기를 따른다.
    pub indent_set: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            ignorecase: false,
            smartcase: false,
            clipboard: false,
            shiftwidth: 4,
            expandtab: false,
            indent_set: false,
        }
    }
}

#[derive(Debug, Clone)]
struct Search {
    pattern: String,
    forward: bool,
}

/// 문서끼리 나눠 쓰는 vi 상태.
#[derive(Default)]
pub struct Shared {
    registers: HashMap<char, Register>,
    search: Option<Search>,
    find: Option<(Find, char)>,
    /// `.`으로 되풀이할 마지막 변경과 그때 입력한 글자.
    repeat: Option<(Command, Option<String>)>,
    last_insert: String,
    /// 마지막 `:s`의 (vim 패턴, 바꿀 글).
    substitute: Option<(String, String)>,
    pub options: Options,
}

/// 상태 표시줄에 보일 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// `-- 입력 --` 등. 노멀 모드는 빈 문자열.
    pub mode: &'static str,
    /// 입력 중인 명령 키 (예: `2d`).
    pub keys: String,
    /// 명령줄 (앞 글자 포함, 예: `:wq`).
    pub command: Option<String>,
    /// 알림, 오류면 true.
    pub message: Option<(String, bool)>,
}

struct InsertSession {
    /// 입력을 시작한 자리 (주 커서).
    start: usize,
    count: usize,
    /// o / O: 되풀이할 때 앞에 붙일 줄바꿈 + 들여쓰기.
    open: Option<String>,
    /// `.`으로 되풀이할 명령.
    command: Option<Command>,
    /// 마지막으로 본 주 커서. 입력 없이 바뀌었으면 커서를 옮긴 것.
    head: usize,
    /// 커서를 옮기기 전에 친 글 (`.`용). 옮긴 뒤 아무것도 안 쳤으면 이것을 되풀이한다.
    before_move: Option<(Command, String)>,
}

/// 연산자가 다룰 곳.
enum Region {
    Chars(Range<usize>),
    /// 첫 줄, 끝 줄
    Lines(usize, usize),
    /// 줄마다 구간 (위에서 아래)
    Block(Vec<Range<usize>>),
}

/// 이동의 종류 (연산자가 다룰 범위를 정한다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Exclusive,
    Inclusive,
    Linewise,
}

/// `$`로 정한 가로 위치 (줄 끝).
const END: usize = usize::MAX;

/// 문서 하나의 vi 상태.
pub struct Vi {
    mode: Mode,
    keys: Vec<Key>,
    prefix: char,
    command: String,
    marked: String,
    message: Option<(String, bool)>,
    /// 위아래 이동에서 지킬 가로 위치 (layout 단위, [`END`]는 줄 끝).
    want: Option<usize>,
    /// 비주얼 모드의 (고정 끝, 커서). 둘 다 글자 시작 자리.
    visual: (usize, usize),
    /// 마우스 박스 선택·⌘D처럼 플랫폼이 만든 여러 구간. 그때의 `visual`과 함께
    /// 두고, 키로 `visual`이 바뀌면 (값이 달라지면) 쓰지 않는다.
    ranges: Option<MultiRanges>,
    last_visual: Option<(VisualKind, usize, usize)>,
    marks: HashMap<char, usize>,
    /// 마지막으로 건너뛰기 전 자리 ('' ``).
    jump: Option<usize>,
    insert: Option<InsertSession>,
    replaying: bool,
}

impl Default for Vi {
    fn default() -> Self {
        Self::new()
    }
}

impl Vi {
    pub fn new() -> Self {
        Self {
            mode: Mode::Normal,
            keys: Vec::new(),
            prefix: ':',
            command: String::new(),
            marked: String::new(),
            message: None,
            want: None,
            visual: (0, 0),
            ranges: None,
            last_visual: None,
            marks: HashMap::new(),
            jump: None,
            insert: None,
            replaying: false,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// 블록 커서를 그릴 자리 (노멀·비주얼), 입력 모드에서는 편집기 커서.
    pub fn cursor(&self, ed: &Editor) -> usize {
        match self.mode {
            Mode::Visual(_) => self.visual.1,
            _ => ed.head(),
        }
    }

    pub fn status(&self) -> Status {
        let mode = match self.mode {
            Mode::Normal | Mode::CommandLine => "",
            Mode::Insert => crate::tr!("-- 입력 --", "-- INSERT --"),
            Mode::Visual(VisualKind::Char) => crate::tr!("-- 비주얼 --", "-- VISUAL --"),
            Mode::Visual(VisualKind::Line) => crate::tr!("-- 비주얼 줄 --", "-- VISUAL LINE --"),
            Mode::Visual(VisualKind::Block) => {
                crate::tr!("-- 비주얼 블록 --", "-- VISUAL BLOCK --")
            }
        };
        let keys = self.keys.iter().map(|k| key_name(*k)).collect();
        let command = (self.mode == Mode::CommandLine)
            .then(|| format!("{}{}{}", self.prefix, self.command, self.marked));
        Status {
            mode,
            keys,
            command,
            message: self.message.clone(),
        }
    }

    /// 알림을 보인다 (플랫폼이 저장 결과 등을 알릴 때).
    pub fn notify(&mut self, text: impl Into<String>, error: bool) {
        self.message = Some((text.into(), error));
    }

    /// vi를 켜거나 마우스·메뉴로 커서가 바뀐 뒤 상태를 맞춘다.
    pub fn sync(&mut self, ed: &mut Editor) {
        match self.mode {
            Mode::Normal | Mode::Visual(_) => {
                let sel = ed.selections()[ed.primary()];
                self.ranges = None;
                if let Some((corners, ranges)) = multi_ranges(ed) {
                    // ⌥-드래그 박스·⌘D로 고른 여러 곳은 비주얼 블록으로, 구간은 그대로
                    // (짧은 줄에서 끝나는 박스도 좁아지지 않게).
                    self.visual = corners;
                    self.ranges = Some((corners, ranges));
                    self.mode = Mode::Visual(VisualKind::Block);
                } else if sel.is_empty() {
                    if matches!(self.mode, Mode::Visual(_)) {
                        self.mode = Mode::Normal;
                    }
                    if ed.selections().len() == 1 {
                        let at = clamp_normal(ed.buffer(), ed.head());
                        ed.set_cursor(at, false);
                    }
                } else {
                    // 마우스로 고른 곳은 글자 단위 비주얼 모드로 (vim과 같음).
                    // 선택은 그대로 둔다: 다시 만들면 한 글자를 오른쪽에서 왼쪽으로
                    // 끌 때 방향이 뒤집혀 끄는 시작점이 따라 움직인다.
                    let buf = ed.buffer();
                    let r = sel.range();
                    // 줄 처음에서 끝나는 선택(줄을 통째로 고른 것)은 윗줄 끝(줄바꿈)까지:
                    // 다음 줄 첫 글자를 넣지 않는다. 줄 끝에서 시작하면 그 줄바꿈부터.
                    let end_line = line_of(buf, r.end);
                    let last = if end_line > 0 && r.end == buf.line_start(end_line) {
                        content(buf, end_line - 1).end
                    } else {
                        clamp_normal(buf, prev_cell(buf, r.end).max(r.start))
                    };
                    let start = if r.start == content(buf, line_of(buf, r.start)).end {
                        r.start
                    } else {
                        clamp_normal(buf, r.start)
                    };
                    self.visual = if sel.head >= sel.anchor {
                        (start, last.max(start))
                    } else {
                        (last.max(start), start)
                    };
                    self.mode = Mode::Visual(VisualKind::Char);
                }
            }
            Mode::Insert | Mode::CommandLine => {}
        }
    }

    /// 명령줄에 글자를 넣는다 (입력기로 친 글자 포함).
    pub fn command_text(&mut self, text: &str) {
        if self.mode == Mode::CommandLine {
            self.command.push_str(text);
            self.marked.clear();
        }
    }

    /// 명령줄 글자 (앞 글자 `:` 등은 빼고, 조합 중인 글자도 뺀다).
    pub fn command_line(&self) -> &str {
        &self.command
    }

    /// 명령줄의 UTF-16 구간을 바꾼다 (입력기가 앞 글자를 고쳐 쓸 때).
    pub fn replace_command(&mut self, utf16: Range<usize>, text: &str) {
        let byte_at = |u: usize| {
            let mut n = 0;
            for (i, c) in self.command.char_indices() {
                if n >= u {
                    return i;
                }
                n += c.len_utf16();
            }
            self.command.len()
        };
        let (a, b) = (byte_at(utf16.start), byte_at(utf16.end.max(utf16.start)));
        self.command.replace_range(a..b, text);
        self.marked.clear();
    }

    /// 명령줄에서 조합 중인 글자.
    pub fn set_marked(&mut self, text: &str) {
        self.marked = text.to_string();
    }

    /// 명령줄에서 조합 중인 글자.
    pub fn marked(&self) -> &str {
        &self.marked
    }

    /// 키 하나를 처리한다.
    pub fn key(
        &mut self,
        sh: &mut Shared,
        ed: &mut Editor,
        host: &mut dyn Host,
        key: Key,
    ) -> Effect {
        self.message = None;
        let effect = self.key_inner(sh, ed, host, key);
        if !matches!(self.mode, Mode::Visual(VisualKind::Block)) {
            self.ranges = None;
        }
        effect
    }

    fn key_inner(
        &mut self,
        sh: &mut Shared,
        ed: &mut Editor,
        host: &mut dyn Host,
        key: Key,
    ) -> Effect {
        match self.mode {
            Mode::Insert => self.insert_key(sh, ed, key),
            Mode::CommandLine => self.command_key(sh, ed, host, key),
            Mode::Normal | Mode::Visual(_) => {
                if matches!(key, Key::Esc | Key::Ctrl('c') | Key::Ctrl('['))
                    && !self.keys.is_empty()
                {
                    self.keys.clear();
                    return Effect::None;
                }
                self.keys.push(key);
                let visual = matches!(self.mode, Mode::Visual(_));
                match parse(&self.keys, visual) {
                    Parse::Incomplete => Effect::None,
                    Parse::Invalid => {
                        self.keys.clear();
                        Effect::Beep
                    }
                    Parse::Done(cmd) => {
                        self.keys.clear();
                        let effect = self.run(sh, ed, host, cmd);
                        self.settle(ed);
                        effect
                    }
                }
            }
        }
    }

    /// 명령 뒤 커서·선택을 모드에 맞춘다.
    fn settle(&mut self, ed: &mut Editor) {
        match self.mode {
            Mode::Normal => {
                let at = clamp_normal(ed.buffer(), ed.head());
                ed.set_cursor(at, false);
            }
            Mode::Visual(_) => self.show_visual(ed),
            Mode::Insert | Mode::CommandLine => {}
        }
    }

    // ---- 입력 모드 ----

    fn insert_key(&mut self, sh: &mut Shared, ed: &mut Editor, key: Key) -> Effect {
        match key {
            Key::Esc | Key::Ctrl('c') | Key::Ctrl('[') => {
                self.end_insert(sh, ed);
                self.settle(ed);
            }
            Key::Char(c) => ed.insert(c.encode_utf8(&mut [0; 4])),
            Key::Tab => ed.insert("\t"),
            Key::Enter => ed.break_line(false),
            Key::Backspace | Key::Ctrl('h') => ed.delete_backward(),
            Key::Delete => ed.delete_forward(),
            Key::Ctrl('w') => ed.delete_word_backward(),
            Key::Ctrl('u') => ed.delete_to_line_start(),
            Key::Left | Key::Right | Key::Up | Key::Down => {
                let m = match key {
                    Key::Left => super::Motion::Left,
                    Key::Right => super::Motion::Right,
                    Key::Up => super::Motion::Up,
                    _ => super::Motion::Down,
                };
                ed.move_cursor(m, false);
                self.after_change(ed, false);
                return Effect::None;
            }
            _ => return Effect::Beep,
        }
        self.after_change(ed, true);
        Effect::None
    }

    fn begin_insert(
        &mut self,
        ed: &Editor,
        count: usize,
        open: Option<String>,
        command: Option<Command>,
    ) {
        self.mode = Mode::Insert;
        self.want = None;
        self.insert = Some(InsertSession {
            start: ed.head(),
            count,
            open,
            command,
            head: ed.head(),
            before_move: None,
        });
    }

    /// 입력 모드에서 바깥(입력기·마우스·메뉴)이 문서나 커서를 바꾼 뒤 부른다.
    /// `edited`가 아닌데 커서가 움직였으면 vim처럼 입력을 거기서 끊는다:
    /// `.`과 숫자 반복은 옮긴 뒤에 친 글만 되풀이한다.
    pub fn after_change(&mut self, ed: &Editor, edited: bool) {
        if self.mode != Mode::Insert {
            return;
        }
        let head = ed.head();
        if let Some(session) = self.insert.as_mut() {
            if !edited && session.head != head {
                let buf = ed.buffer();
                let typed = (session.start < session.head
                    && session.head <= buf.len()
                    && buf.is_char_boundary(session.start))
                .then(|| buf.slice(session.start..session.head).replace("\r\n", "\n"));
                let before_move = match (session.command, typed) {
                    (Some(cmd), Some(text)) => Some((cmd, text)),
                    _ => session.before_move.take(),
                };
                *session = InsertSession {
                    before_move,
                    start: head,
                    count: 1,
                    open: None,
                    command: session.command.as_ref().map(|_| Command {
                        register: None,
                        count: None,
                        action: Action::Insert(InsertAt::Cursor),
                    }),
                    head,
                };
            }
            session.head = head;
        }
    }

    fn end_insert(&mut self, sh: &mut Shared, ed: &mut Editor) {
        self.mode = Mode::Normal;
        let Some(session) = self.insert.take() else {
            return;
        };
        let head = ed.head();
        let buf = ed.buffer();
        let inserted = if session.start <= head && buf.is_char_boundary(session.start) {
            buf.slice(session.start..head)
        } else {
            String::new()
        };
        if session.count > 1 && !inserted.is_empty() && ed.selections().len() == 1 {
            let unit = match &session.open {
                Some(prefix) => format!("{prefix}{inserted}"),
                None => inserted.clone(),
            };
            ed.insert(&unit.repeat(session.count - 1));
        }
        let normalized = inserted.replace("\r\n", "\n");
        if normalized.is_empty()
            && let Some((cmd, text)) = session.before_move
        {
            // i X → Esc: 옮긴 뒤 친 글이 없으면 옮기기 전 입력을 되풀이 (vim과 같음).
            if !self.replaying {
                sh.repeat = Some((cmd, Some(text.clone())));
            }
            sh.last_insert = text;
        } else {
            if !self.replaying
                && let Some(cmd) = session.command
            {
                sh.repeat = Some((cmd, Some(normalized.clone())));
            }
            sh.last_insert = normalized;
        }
        // 여러 줄에 넣었으면 첫 줄 넣은 자리로, 아니면 한 글자 앞으로 (vim과 같음).
        let at = if ed.selections().len() > 1 {
            ed.selections()[0].head - inserted.len().min(ed.selections()[0].head)
        } else {
            prev_in_line(ed.buffer(), ed.head()).unwrap_or(ed.head())
        };
        ed.set_cursor(at, false);
        ed.end_group();
    }

    // ---- 명령줄 ----

    fn command_key(
        &mut self,
        sh: &mut Shared,
        ed: &mut Editor,
        host: &mut dyn Host,
        key: Key,
    ) -> Effect {
        match key {
            Key::Esc | Key::Ctrl('c') | Key::Ctrl('[') => {
                self.mode = Mode::Normal;
                self.command.clear();
                self.marked.clear();
            }
            Key::Enter | Key::Ctrl('m') => {
                self.mode = Mode::Normal;
                let line = std::mem::take(&mut self.command);
                self.marked.clear();
                let effect = if self.prefix == ':' {
                    self.ex(sh, ed, &line)
                } else {
                    self.search_command(sh, ed, &line)
                };
                self.settle(ed);
                return effect;
            }
            Key::Backspace | Key::Ctrl('h') => {
                if self.command.pop().is_none() {
                    self.mode = Mode::Normal;
                }
            }
            Key::Ctrl('u') => self.command.clear(),
            Key::Ctrl('w') => {
                let t = self.command.trim_end();
                let cut = t
                    .char_indices()
                    .rev()
                    .find(|(_, c)| c.is_whitespace())
                    .map_or(0, |(i, c)| i + c.len_utf8());
                self.command.truncate(cut);
            }
            Key::Char(c) => self.command.push(c),
            Key::Tab => self.command.push('\t'),
            _ => {}
        }
        let _ = host;
        Effect::None
    }

    fn search_command(&mut self, sh: &mut Shared, ed: &mut Editor, pattern: &str) -> Effect {
        let forward = self.prefix == '/';
        if !pattern.is_empty() {
            sh.search = Some(Search {
                pattern: pattern.to_string(),
                forward,
            });
        } else if let Some(s) = &mut sh.search {
            s.forward = forward;
        }
        let from = ed.head();
        match self.search(sh, ed, from, false, 1) {
            Some(at) => {
                self.jump = Some(from);
                ed.set_cursor(at, false);
                Effect::None
            }
            None => Effect::Beep,
        }
    }

    fn ex(&mut self, sh: &mut Shared, ed: &mut Editor, line: &str) -> Effect {
        let cmd = line.trim().trim_start_matches(':').trim();
        if cmd.is_empty() {
            return Effect::None;
        }
        // 한글 자판인 채로 친 명령 (`:ㅈ` = `:w`, `:%ㄴ/사과/귤/`)은 명령 이름을 영문
        // 자리로 바꿔 읽는다. `:s`의 패턴·바꿀 글 속 한글은 그대로 둔다.
        let converted = korean_command(cmd);
        let cmd = converted.as_str();
        let (range, used) = match self.parse_range(ed, cmd) {
            Ok(r) => r,
            Err(e) => {
                self.notify(e, true);
                return Effect::Beep;
            }
        };
        let cmd = cmd[used..].trim_start();
        if cmd.is_empty() {
            // `:12`, `:$`, `:'a` 처럼 범위만 있으면 그 줄로.
            if let Some((_, line)) = range {
                self.jump = Some(ed.head());
                ed.set_cursor(first_non_blank(ed.buffer(), line), false);
            }
            return Effect::None;
        }
        let name_len = cmd
            .char_indices()
            .find(|(_, c)| !c.is_ascii_alphabetic())
            .map_or(cmd.len(), |(i, _)| i);
        let name = &cmd[..name_len];
        let rest = &cmd[name_len..];
        let bang = rest.starts_with('!');
        let arg = rest.trim_start_matches('!').trim();
        if matches!(name, "s" | "su" | "substitute") || cmd.starts_with('&') {
            let line = line_of(ed.buffer(), ed.head());
            let range = range.unwrap_or((line, line));
            let rest = if cmd.starts_with('&') { "" } else { rest };
            return self.substitute_command(sh, ed, range, rest);
        }
        if range.is_some() {
            self.notify(
                crate::trf!("범위를 쓸 수 없는 명령: {cmd}", "No range allowed: {cmd}"),
                true,
            );
            return Effect::Beep;
        }
        match name {
            "w" | "write" | "wa" | "wall" if arg.is_empty() => Effect::Save,
            "q" | "quit" | "clo" | "close" | "qa" | "qall" | "quitall" if arg.is_empty() => {
                Effect::Close { force: bang }
            }
            "wq" | "x" | "xit" | "exi" | "exit" | "wqa" | "xa" if arg.is_empty() => {
                Effect::SaveClose
            }
            "u" | "undo" => {
                self.undo(ed, 1);
                Effect::None
            }
            "red" | "redo" => {
                self.redo(ed, 1);
                Effect::None
            }
            "noh" | "nohlsearch" => Effect::None,
            "se" | "set" => {
                self.set_options(sh, arg);
                Effect::None
            }
            _ => {
                self.notify(
                    crate::trf!("지원하지 않는 명령: {cmd}", "Not an editor command: {cmd}"),
                    true,
                );
                Effect::Beep
            }
        }
    }

    /// ex 줄 범위 (`%`, `.`, `$`, `12`, `'a`, `'<,'>`, `.+2`, `-1` 등). 0부터 센
    /// (첫 줄, 끝 줄)과 읽은 길이. 범위가 없으면 None.
    #[allow(clippy::type_complexity)]
    fn parse_range(
        &self,
        ed: &Editor,
        cmd: &str,
    ) -> Result<(Option<(usize, usize)>, usize), String> {
        let buf = ed.buffer();
        let last = last_line(buf);
        if cmd.starts_with('%') {
            return Ok((Some((0, last_real_line(buf))), 1));
        }
        let cur = line_of(buf, ed.head());
        let (a, mut used) = self.parse_address(ed, cmd)?;
        let mut range = a.map(|a| (a, a));
        if cmd[used..].starts_with([',', ';']) {
            used += 1;
            let (b, n) = self.parse_address(ed, &cmd[used..])?;
            used += n;
            range = Some((a.unwrap_or(cur), b.unwrap_or(cur)));
        }
        Ok((
            range.map(|(a, b)| (a.min(b).min(last), a.max(b).min(last))),
            used,
        ))
    }

    /// 줄 주소 하나: 바탕(숫자 . $ 'x)과 +n -n. 없으면 (None, 0).
    fn parse_address(&self, ed: &Editor, text: &str) -> Result<(Option<usize>, usize), String> {
        let buf = ed.buffer();
        let cur = line_of(buf, ed.head()) as isize;
        let b = text.as_bytes();
        let mut i = 0;
        let digits = |i: &mut usize| -> Option<isize> {
            let start = *i;
            while *i < b.len() && b[*i].is_ascii_digit() {
                *i += 1;
            }
            text[start..*i].parse::<isize>().ok()
        };
        let mut line: Option<isize> = match b.first() {
            Some(b'0'..=b'9') => digits(&mut i).map(|n| n - 1),
            Some(b'.') => {
                i = 1;
                Some(cur)
            }
            Some(b'$') => {
                i = 1;
                Some(last_real_line(buf) as isize)
            }
            Some(b'\'') => {
                let Some(c) = text[1..].chars().next() else {
                    return Err(crate::tr!("표시 이름이 없습니다", "Missing mark name").into());
                };
                i = 1 + c.len_utf8();
                let at = match c {
                    '<' | '>' => {
                        let Some((_, a, h)) = self.last_visual else {
                            return Err(crate::tr!(
                                "고른 적이 없습니다 ('<, '>)",
                                "No previous selection ('<, '>)"
                            )
                            .into());
                        };
                        if c == '<' { a.min(h) } else { a.max(h) }
                    }
                    '\'' | '`' => self.jump.unwrap_or(ed.head()),
                    c if c.is_ascii_alphabetic() => match self.marks.get(&c.to_ascii_lowercase()) {
                        Some(&at) => at,
                        None => {
                            return Err(crate::trf!("표시가 없습니다: '{c}", "Mark not set: '{c}"));
                        }
                    },
                    c => return Err(crate::trf!("알 수 없는 표시: '{c}", "Unknown mark: '{c}")),
                };
                Some(line_of(buf, at.min(buf.len())) as isize)
            }
            _ => None,
        };
        while i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            let sign = if b[i] == b'+' { 1 } else { -1 };
            i += 1;
            let n = digits(&mut i).unwrap_or(1);
            line = Some(line.unwrap_or(cur) + sign * n);
        }
        Ok((line.map(|l| l.max(0) as usize), i))
    }

    /// `:s/패턴/바꿀 글/플래그`. 빈 인자면 마지막 `:s`를 다시 (플래그 없이).
    fn substitute_command(
        &mut self,
        sh: &mut Shared,
        ed: &mut Editor,
        range: (usize, usize),
        rest: &str,
    ) -> Effect {
        let rest = rest.trim_start();
        let Some(delim) = rest.chars().next().filter(|c| {
            !c.is_alphanumeric() && !c.is_whitespace() && !matches!(c, '\\' | '"' | '|')
        }) else {
            // `:s`, `:&`, `:s g` 등: 마지막 :s를 다시
            let Some((pat, rep)) = sh.substitute.clone() else {
                self.notify(
                    crate::tr!("앞서 바꾼 것이 없습니다", "No previous substitute"),
                    true,
                );
                return Effect::Beep;
            };
            let flags = rest.trim_start_matches('&').trim().to_string();
            return self.substitute(sh, ed, range, &pat, &rep, &flags);
        };
        let body = &rest[delim.len_utf8()..];
        let (pat, after) = split_unescaped(body, delim);
        let (rep, flags) = match after {
            Some(after) => {
                let (rep, flags) = split_unescaped(after, delim);
                (rep, flags.unwrap_or(""))
            }
            None => (String::new(), ""),
        };
        // 다른 구분자를 `\구분자`로 쓴 것은 글자 그대로.
        let rep = if delim == '/' {
            rep
        } else {
            rep.replace(&format!("\\{delim}"), &delim.to_string())
        };
        let pat = if pat.is_empty() {
            match &sh.search {
                Some(s) => s.pattern.clone(),
                None => {
                    self.notify(
                        crate::tr!("찾을 말이 없습니다", "No previous search pattern"),
                        true,
                    );
                    return Effect::Beep;
                }
            }
        } else {
            pat
        };
        let flags = dubeolsik_to_qwerty(flags.trim());
        self.substitute(sh, ed, range, &pat, &rep, &flags)
    }

    /// `range` 줄들에서 vim 패턴 `pat`을 `rep`로 바꾼다. 플래그: g(줄마다 모두),
    /// i/I(대소문자 무시/구분), n(세기만), e(없어도 오류 아님), c는 묻지 않고 바꾼다.
    fn substitute(
        &mut self,
        sh: &mut Shared,
        ed: &mut Editor,
        range: (usize, usize),
        pat: &str,
        rep: &str,
        flags: &str,
    ) -> Effect {
        if let Some(bad) = flags.chars().find(|c| !"gciIne&".contains(*c)) {
            self.notify(
                crate::trf!("알 수 없는 플래그: {bad}", "Unknown flag: {bad}"),
                true,
            );
            return Effect::Beep;
        }
        let mut options = sh.options.clone();
        if flags.contains('i') {
            options.ignorecase = true;
            options.smartcase = false;
        } else if flags.contains('I') {
            options.ignorecase = false;
        }
        let searcher = match vim_searcher(pat, &options, false) {
            Ok(s) => s,
            Err(e) => {
                self.notify(e, true);
                return Effect::Beep;
            }
        };
        sh.search = Some(Search {
            pattern: pat.to_string(),
            forward: true,
        });
        sh.substitute = Some((pat.to_string(), rep.to_string()));
        let buf = ed.buffer();
        // 파일 끝 줄바꿈 뒤의 빈 "줄"은 vim처럼 줄로 치지 않는다.
        // (그 줄 하나만 고른 경우는 그대로: 커서가 그 빈 줄에 있을 때.)
        let last = last_real_line(buf);
        let range = if range.0 < range.1 {
            (range.0.min(last), range.1.min(last))
        } else {
            range
        };
        // 시작은 줄 끝까지, 끝은 줄바꿈까지 (`\n`으로 줄을 합칠 수 있게).
        let starts = buf.line_start(range.0)..content(buf, range.1).end;
        let end_limit = if range.1 < last_line(buf) {
            buf.line_start(range.1 + 1)
        } else {
            buf.len()
        };
        let template = pattern::translate_replacement(rep);
        let found = searcher
            .searcher
            .replacements(buf, starts, end_limit, &template, false);
        let global = flags.contains('g');
        let mut last_line_seen = None;
        let plan = found.filter(|_, r| {
            if !searcher.accepts(buf, &r) {
                return false;
            }
            let l = buf.line_of_offset(r.start);
            let keep = global || last_line_seen != Some(l);
            last_line_seen = Some(l);
            keep
        });
        if plan.is_empty() {
            if flags.contains('e') {
                return Effect::None;
            }
            self.notify(
                crate::trf!("찾을 수 없음: {pat}", "Pattern not found: {pat}"),
                true,
            );
            return Effect::Beep;
        }
        let count = plan.len();
        let mut lines: Vec<usize> = (0..count)
            .map(|i| buf.line_of_offset(plan.range(i).start))
            .collect();
        lines.dedup();
        if flags.contains('n') {
            self.notify(
                crate::trf!(
                    "{count}곳 일치 ({}줄)",
                    "{count} matches on {} lines",
                    lines.len()
                ),
                false,
            );
            return Effect::None;
        }
        // 바꾼 뒤 마지막으로 바꾼 줄의 첫 글자로 (vim과 같음).
        let shift: isize = (0..count - 1)
            .map(|i| plan.inserted(i).len() as isize - plan.range(i).len() as isize)
            .sum();
        let last_start = (plan.range(count - 1).start as isize + shift).max(0) as usize;
        self.jump = Some(ed.head());
        ed.begin_group();
        ed.apply_replacements(plan);
        ed.end_group();
        let buf = ed.buffer();
        let line = line_of(buf, last_start.min(buf.len()));
        ed.set_cursor(first_non_blank(buf, line), false);
        if count > 1 {
            self.notify(
                crate::trf!(
                    "{count}곳을 바꿨습니다 ({}줄)",
                    "{count} substitutions on {} lines",
                    lines.len()
                ),
                false,
            );
        }
        Effect::None
    }

    fn set_options(&mut self, sh: &mut Shared, arg: &str) {
        let o = &mut sh.options;
        if arg.is_empty() {
            let text = format!(
                "{}ignorecase {}smartcase {}expandtab shiftwidth={} clipboard={}",
                if o.ignorecase { "" } else { "no" },
                if o.smartcase { "" } else { "no" },
                if o.expandtab { "" } else { "no" },
                o.shiftwidth,
                if o.clipboard { "unnamed" } else { "" },
            );
            self.notify(text, false);
            return;
        }
        for item in arg.split_whitespace() {
            let ok = match item {
                "ic" | "ignorecase" => {
                    o.ignorecase = true;
                    true
                }
                "noic" | "noignorecase" => {
                    o.ignorecase = false;
                    true
                }
                "scs" | "smartcase" => {
                    o.smartcase = true;
                    true
                }
                "noscs" | "nosmartcase" => {
                    o.smartcase = false;
                    true
                }
                "et" | "expandtab" => {
                    o.expandtab = true;
                    o.indent_set = true;
                    true
                }
                "noet" | "noexpandtab" => {
                    o.expandtab = false;
                    o.indent_set = true;
                    true
                }
                "nu" | "number" | "nonu" | "nonumber" => true,
                _ => match item.split_once('=') {
                    Some(("sw" | "shiftwidth", v)) => match v.parse::<usize>() {
                        Ok(n) if (1..=16).contains(&n) => {
                            o.shiftwidth = n;
                            o.indent_set = true;
                            true
                        }
                        _ => false,
                    },
                    Some(("cb" | "clipboard", v)) => match v {
                        "unnamed" | "unnamedplus" => {
                            o.clipboard = true;
                            true
                        }
                        "" => {
                            o.clipboard = false;
                            true
                        }
                        _ => false,
                    },
                    _ => false,
                },
            };
            if !ok {
                self.notify(
                    crate::trf!("알 수 없는 설정: {item}", "Unknown option: {item}"),
                    true,
                );
                return;
            }
        }
    }

    // ---- 명령 실행 ----

    fn run(
        &mut self,
        sh: &mut Shared,
        ed: &mut Editor,
        host: &mut dyn Host,
        cmd: Command,
    ) -> Effect {
        let n = cmd.count();
        let cur = match self.mode {
            Mode::Visual(_) => self.visual.1,
            _ => ed.head(),
        };
        match cmd.action {
            Action::Move(m) => {
                let Some((at, _)) = self.target(sh, ed, host, m, cmd.count, cur, false) else {
                    return Effect::Beep;
                };
                if is_jump(m) {
                    self.jump = Some(cur);
                }
                let at = clamp_normal(ed.buffer(), at);
                match self.mode {
                    Mode::Visual(_) => self.visual.1 = at,
                    _ => ed.set_cursor(at, false),
                }
                return self.take_scroll(m, host);
            }
            Action::Operate(op, target) => {
                let Some(region) = self.region(sh, ed, host, op, target, cmd.count, cur) else {
                    return Effect::Beep;
                };
                self.apply(sh, ed, host, op, region, cmd, cur);
            }
            Action::DeleteChar | Action::DeleteCharBefore | Action::Substitute => {
                let buf = ed.buffer();
                let r = content(buf, line_of(buf, cur));
                let range = if cmd.action == Action::DeleteCharBefore {
                    let mut a = cur;
                    for _ in 0..n {
                        match prev_in_line(buf, a) {
                            Some(p) => a = p,
                            None => break,
                        }
                    }
                    a..cur
                } else {
                    let mut b = cur;
                    for _ in 0..n {
                        if b >= r.end {
                            break;
                        }
                        b = char_end(buf, b).min(r.end);
                    }
                    cur..b
                };
                let op = if cmd.action == Action::Substitute {
                    Op::Change
                } else {
                    Op::Delete
                };
                if range.is_empty() && op == Op::Delete {
                    return Effect::Beep;
                }
                self.apply(sh, ed, host, op, Region::Chars(range), cmd, cur);
            }
            Action::DeleteToEnd | Action::ChangeToEnd => {
                let buf = ed.buffer();
                let line = (line_of(buf, cur) + n - 1).min(last_line(buf));
                let end = content(buf, line).end;
                let op = if cmd.action == Action::DeleteToEnd {
                    Op::Delete
                } else {
                    Op::Change
                };
                self.apply(sh, ed, host, op, Region::Chars(cur..end.max(cur)), cmd, cur);
            }
            Action::YankLine | Action::SubstituteLine => {
                let buf = ed.buffer();
                let line = line_of(buf, cur);
                let end = (line + n - 1).min(last_line(buf));
                let op = if cmd.action == Action::YankLine {
                    Op::Yank
                } else {
                    Op::Change
                };
                self.apply(sh, ed, host, op, Region::Lines(line, end), cmd, cur);
            }
            Action::Replace(c) => return self.replace_chars(sh, ed, cmd, c, cur),
            Action::ToggleCaseChar => {
                let buf = ed.buffer();
                let r = content(buf, line_of(buf, cur));
                if cur >= r.end {
                    return Effect::Beep;
                }
                let mut b = cur;
                for _ in 0..n {
                    if b >= r.end {
                        break;
                    }
                    b = char_end(buf, b).min(r.end);
                }
                let t = toggle_case(&buf.slice(cur..b));
                ed.replace_ranges(&[(cur..b, &t)]);
                ed.set_cursor(b.min(r.end + t.len() - (b - cur)), false);
                let at = clamp_normal(ed.buffer(), cur + t.len());
                ed.set_cursor(at, false);
                self.record(sh, cmd);
            }
            Action::Join(spaces) => {
                if let Mode::Visual(_) = self.mode {
                    let (a, b) = self.visual_lines(ed);
                    self.exit_visual();
                    return self.join(sh, ed, cmd, a, (b - a + 1).max(2), spaces);
                }
                let line = line_of(ed.buffer(), cur);
                return self.join(sh, ed, cmd, line, n.max(2), spaces);
            }
            Action::Put(before) => return self.put(sh, ed, host, cmd, before, cur),
            Action::Undo => self.undo(ed, n),
            Action::Redo => self.redo(ed, n),
            Action::Repeat => {
                let Some((mut c, inserted)) = sh.repeat.clone() else {
                    return Effect::Beep;
                };
                if cmd.count.is_some() {
                    c.count = cmd.count;
                }
                self.replaying = true;
                let effect = self.run(sh, ed, host, c);
                if self.mode == Mode::Insert {
                    if let Some(t) = inserted {
                        ed.insert(&t.replace('\n', ed.newline()));
                    }
                    self.end_insert(sh, ed);
                }
                self.replaying = false;
                return effect;
            }
            Action::Insert(at) => self.insert_at(ed, cmd, at, cur),
            Action::Visual(kind) => match self.mode {
                Mode::Visual(k) if k == kind => self.exit_visual(),
                Mode::Visual(_) => {
                    self.mode = Mode::Visual(kind);
                }
                _ => {
                    self.visual = (cur, cur);
                    self.mode = Mode::Visual(kind);
                }
            },
            Action::Reselect => {
                let Some((kind, a, h)) = self.last_visual else {
                    return Effect::Beep;
                };
                let buf = ed.buffer();
                self.visual = (clamp_normal(buf, a), clamp_normal(buf, h));
                self.mode = Mode::Visual(kind);
            }
            Action::CommandLine(prefix) => {
                let from_visual = matches!(self.mode, Mode::Visual(_));
                if from_visual {
                    self.exit_visual();
                    ed.set_cursor(cur, false);
                }
                self.mode = Mode::CommandLine;
                self.prefix = prefix;
                self.command.clear();
                self.marked.clear();
                // 비주얼에서 `:`면 고른 줄 범위를 미리 채운다 (vim과 같음).
                if from_visual && prefix == ':' {
                    self.command.push_str("'<,'>");
                }
            }
            Action::RepeatSubstitute => {
                let Some((pat, rep)) = sh.substitute.clone() else {
                    self.notify(
                        crate::tr!("앞서 바꾼 것이 없습니다", "No previous substitute"),
                        true,
                    );
                    return Effect::Beep;
                };
                let line = line_of(ed.buffer(), cur);
                return self.substitute(sh, ed, (line, line), &pat, &rep, "");
            }
            Action::SetMark(c) => {
                if !c.is_ascii_alphabetic() {
                    return Effect::Beep;
                }
                self.marks.insert(c.to_ascii_lowercase(), cur);
            }
            Action::Scroll(to) => return Effect::Scroll(to),
            Action::ScrollLines(d) => return Effect::ScrollLines(d * n as isize),
            Action::SaveClose => return Effect::SaveClose,
            Action::ForceClose => return Effect::Close { force: true },
            Action::SwapEnds => self.visual = (self.visual.1, self.visual.0),
            Action::VisualOp(op, lines) => {
                let Mode::Visual(kind) = self.mode else {
                    return Effect::Beep;
                };
                let region = self.visual_region(ed, kind, lines && op != Op::Yank, lines);
                let start = match &region {
                    Region::Chars(r) => r.start,
                    Region::Lines(a, _) => ed.buffer().line_start(*a),
                    Region::Block(rs) => rs.first().map_or(cur, |r| r.start),
                };
                self.exit_visual();
                ed.set_cursor(start, false);
                let cmd = Command {
                    count: if matches!(op, Op::Indent | Op::Outdent) {
                        cmd.count
                    } else {
                        None
                    },
                    ..cmd
                };
                self.apply(sh, ed, host, op, region, cmd, start);
            }
            Action::Select(obj) => {
                let Mode::Visual(_) = self.mode else {
                    return Effect::Beep;
                };
                let Some(region) = self.object(ed, obj, n, cur) else {
                    return Effect::Beep;
                };
                let buf = ed.buffer();
                match region {
                    Region::Chars(r) if !r.is_empty() => {
                        self.visual = (r.start, prev_cell(buf, r.end).max(r.start));
                    }
                    Region::Lines(a, b) => {
                        self.mode = Mode::Visual(VisualKind::Line);
                        self.visual = (buf.line_start(a), buf.line_start(b));
                    }
                    _ => return Effect::Beep,
                }
            }
            Action::VisualInsert(append) => return self.visual_insert(ed, append),
            Action::Escape => {
                if let Mode::Visual(_) = self.mode {
                    self.exit_visual();
                    ed.set_cursor(cur, false);
                }
            }
        }
        Effect::None
    }

    fn take_scroll(&mut self, m: Motion, host: &dyn Host) -> Effect {
        let page = host.visible_lines().len().max(2);
        match m {
            Motion::HalfPageDown => Effect::ScrollLines((page / 2) as isize),
            Motion::HalfPageUp => Effect::ScrollLines(-((page / 2) as isize)),
            Motion::PageDown => Effect::ScrollLines(page.saturating_sub(2).max(1) as isize),
            Motion::PageUp => Effect::ScrollLines(-(page.saturating_sub(2).max(1) as isize)),
            _ => Effect::None,
        }
    }

    fn record(&self, sh: &mut Shared, cmd: Command) {
        if !self.replaying && !matches!(self.mode, Mode::Visual(_)) {
            sh.repeat = Some((cmd, None));
        }
    }

    fn undo(&mut self, ed: &mut Editor, n: usize) {
        for _ in 0..n {
            if !ed.can_undo() {
                self.notify(
                    crate::tr!("더 되돌릴 것이 없습니다", "Already at oldest change"),
                    false,
                );
                break;
            }
            ed.undo();
        }
        let at = ed.selections()[0].range().start;
        ed.set_cursor(clamp_normal(ed.buffer(), at), false);
    }

    fn redo(&mut self, ed: &mut Editor, n: usize) {
        for _ in 0..n {
            if !ed.can_redo() {
                self.notify(
                    crate::tr!("다시 할 것이 없습니다", "Already at newest change"),
                    false,
                );
                break;
            }
            ed.redo();
        }
        let at = ed.selections()[0].range().start;
        ed.set_cursor(clamp_normal(ed.buffer(), at), false);
    }

    // ---- 이동 ----

    /// 이동 결과 자리와 종류. 못 움직이면 None. `op`면 연산자가 쓸 자리 (줄 끝 허용).
    #[allow(clippy::too_many_arguments)]
    fn target(
        &mut self,
        sh: &mut Shared,
        ed: &Editor,
        host: &dyn Host,
        m: Motion,
        count: Option<usize>,
        from: usize,
        op: bool,
    ) -> Option<(usize, Kind)> {
        let buf = ed.buffer();
        let n = count.unwrap_or(1);
        let line = line_of(buf, from);
        let last = last_line(buf);
        let r = content(buf, line);
        // 줄바꿈(\r\n 사이 포함) 위에서 시작하지 않게.
        let from = from.min(r.end);
        let keep_want = matches!(
            m,
            Motion::Up
                | Motion::Down
                | Motion::HalfPageDown
                | Motion::HalfPageUp
                | Motion::PageDown
                | Motion::PageUp
        );
        if !keep_want {
            self.want = None;
        }
        let vertical = |vi: &mut Vi, target: usize| -> (usize, Kind) {
            let want = vi.want.unwrap_or_else(|| {
                let t = buf.slice(r.start..from.clamp(r.start, r.end));
                position_at(&t, t.len())
            });
            vi.want = Some(want);
            let t = text::text(buf, target);
            (
                content(buf, target).start + byte_covering(&t, want),
                Kind::Linewise,
            )
        };
        let result = match m {
            Motion::Left => {
                if from <= r.start {
                    return None;
                }
                let mut at = from;
                for _ in 0..n {
                    match prev_in_line(buf, at) {
                        Some(p) => at = p,
                        None => break,
                    }
                }
                (at, Kind::Exclusive)
            }
            Motion::Right => {
                if from >= r.end {
                    return None;
                }
                let mut at = from;
                for _ in 0..n {
                    if at >= r.end {
                        break;
                    }
                    at = char_end(buf, at).min(r.end);
                }
                if !op && at >= r.end {
                    at = prev_cell(buf, r.end).max(r.start);
                    if at == from {
                        return None;
                    }
                }
                (at, Kind::Exclusive)
            }
            Motion::Up => {
                if line == 0 {
                    return None;
                }
                vertical(self, line.saturating_sub(n))
            }
            Motion::Down => {
                if line == last {
                    return None;
                }
                vertical(self, (line + n).min(last))
            }
            Motion::HalfPageDown | Motion::PageDown | Motion::HalfPageUp | Motion::PageUp => {
                let page = host.visible_lines().len().max(2);
                let step = match m {
                    Motion::HalfPageDown | Motion::HalfPageUp => (page / 2).max(1),
                    _ => page.saturating_sub(2).max(1),
                } * n;
                let down = matches!(m, Motion::HalfPageDown | Motion::PageDown);
                if (down && line == last) || (!down && line == 0) {
                    return None;
                }
                let t = if down {
                    (line + step).min(last)
                } else {
                    line.saturating_sub(step)
                };
                vertical(self, t)
            }
            Motion::WordForward(big) => {
                let mut t = text::word_forward(buf, from, big, n);
                // 줄 끝 단어를 지울 때 다음 줄까지 지우지 않는다 (vim의 dw 규칙).
                if op && t < buf.len() {
                    let tl = line_of(buf, t);
                    if tl > line && t == first_non_blank(buf, tl) {
                        t = content(buf, tl - 1).end;
                    }
                }
                if t == from {
                    return None;
                }
                (t, Kind::Exclusive)
            }
            Motion::WordBack(big) => {
                let t = text::word_back(buf, from, big, n);
                if t == from {
                    return None;
                }
                (t, Kind::Exclusive)
            }
            Motion::WordEnd(big) => (text::word_end(buf, from, big, n), Kind::Inclusive),
            Motion::WordEndBack(big) => (text::word_end_back(buf, from, big, n), Kind::Inclusive),
            Motion::LineStart => (r.start, Kind::Exclusive),
            Motion::FirstNonBlank => (first_non_blank(buf, line), Kind::Exclusive),
            Motion::LineEnd => {
                self.want = Some(END);
                let l = (line + n - 1).min(last);
                (content(buf, l).end, Kind::Exclusive)
            }
            Motion::LastNonBlank => {
                let l = (line + n - 1).min(last);
                let c = content(buf, l);
                // 뒤에서부터 공백이 아닌 글자를 찾는다 (긴 줄 전체를 복사하지 않게).
                let mut end = c.end;
                while end > c.start && matches!(buf.byte_at(end - 1), Some(b' ' | b'\t')) {
                    end -= 1;
                }
                (
                    text::cell_before(buf, c.start, end).min(end),
                    Kind::Inclusive,
                )
            }
            Motion::Column => {
                let t = text::text(buf, line);
                (r.start + byte_covering(&t, (n - 1) * CELL), Kind::Exclusive)
            }
            Motion::GotoLine | Motion::FirstLine => {
                // vim처럼 파일 끝 줄바꿈 뒤의 빈 줄은 줄로 치지 않는다. 단 이미 그
                // 빈 줄에 있으면 (마우스 등) 거기를 끝으로 본다: dG가 윗줄을 지우지 않게.
                let real = last_real_line(buf);
                let last = if line > real { last } else { real };
                let default = if m == Motion::GotoLine { last } else { 0 };
                let l = count.map_or(default, |c| c.saturating_sub(1)).min(last);
                (first_non_blank(buf, l), Kind::Linewise)
            }
            Motion::Find(f, c) => {
                sh.find = Some((f, c));
                find_in_line(buf, from, f, c, n, false)?
            }
            Motion::RepeatFind(reverse) => {
                let (f, c) = sh.find?;
                let f = Find {
                    forward: f.forward != reverse,
                    till: f.till,
                };
                find_in_line(buf, from, f, c, n, true)?
            }
            Motion::MatchPair => {
                let t = buf.slice(from..r.end);
                let k = t.bytes().position(|b| b"()[]{}".contains(&b))?;
                (text::match_bracket(buf, from + k)?, Kind::Inclusive)
            }
            Motion::ParagraphForward => (text::paragraph_forward(buf, from, n), Kind::Exclusive),
            Motion::ParagraphBack => (text::paragraph_back(buf, from, n), Kind::Exclusive),
            Motion::ScreenTop | Motion::ScreenMiddle | Motion::ScreenBottom => {
                let v = host.visible_lines();
                // 맨 위에 마지막 줄 중간이 걸리면 v.start가 마지막 줄을 넘을 수 있다.
                let top = v.start.min(last);
                let bottom = v.end.saturating_sub(1).clamp(top, last);
                let l = match m {
                    Motion::ScreenTop => (top + n - 1).min(bottom),
                    Motion::ScreenBottom => bottom.saturating_sub(n - 1).max(top),
                    _ => top + (bottom - top) / 2,
                };
                (first_non_blank(buf, l), Kind::Linewise)
            }
            Motion::NextLineStart => {
                if line == last {
                    return None;
                }
                (first_non_blank(buf, (line + n).min(last)), Kind::Linewise)
            }
            Motion::PrevLineStart => {
                if line == 0 {
                    return None;
                }
                (first_non_blank(buf, line.saturating_sub(n)), Kind::Linewise)
            }
            Motion::SearchNext(reverse) => {
                (self.search(sh, ed, from, reverse, n)?, Kind::Exclusive)
            }
            Motion::SearchWord(forward) => {
                let (_, word) = text::keyword_at(buf, from)?;
                sh.search = Some(Search {
                    pattern: format!("\\<{}\\>", pattern::escape_vim(&word)),
                    forward,
                });
                (self.search(sh, ed, from, false, n)?, Kind::Exclusive)
            }
            Motion::Mark(c, exact) => {
                let at = match c {
                    '\'' | '`' => self.jump?,
                    c if c.is_ascii_alphabetic() => *self.marks.get(&c.to_ascii_lowercase())?,
                    _ => return None,
                }
                .min(buf.len());
                let at = clamp_boundary(buf, at);
                if exact {
                    (at, Kind::Exclusive)
                } else {
                    (first_non_blank(buf, line_of(buf, at)), Kind::Linewise)
                }
            }
        };
        Some(result)
    }

    /// 찾기 (n N * # /). `reverse`면 마지막 찾기와 반대 방향.
    fn search(
        &mut self,
        sh: &Shared,
        ed: &Editor,
        from: usize,
        reverse: bool,
        count: usize,
    ) -> Option<usize> {
        let buf = ed.buffer();
        let Some(s) = sh.search.as_ref() else {
            self.notify(
                crate::tr!("찾을 말이 없습니다", "No previous search pattern"),
                true,
            );
            return None;
        };
        let forward = s.forward != reverse;
        let o = &sh.options;
        let searcher = match vim_searcher(&s.pattern, o, true) {
            Ok(searcher) => searcher,
            Err(e) => {
                self.notify(e, true);
                return None;
            }
        };
        let mut at = from;
        let mut wrapped = false;
        for _ in 0..count {
            // `\<` `\>` 조건은 찾는 동안 함께 본다 (한 번만 훑는다).
            let accept = |m: &Range<usize>| searcher.accepts(buf, m);
            let m = if forward {
                searcher
                    .searcher
                    .find_next_by(buf, char_end(buf, at).min(buf.len()), accept)
            } else {
                searcher.searcher.find_prev_start_by(buf, at, accept)
            };
            let Some(m) = m else {
                self.notify(
                    crate::trf!("찾을 수 없음: {}", "Pattern not found: {}", s.pattern),
                    true,
                );
                return None;
            };
            if (forward && m.start <= at) || (!forward && m.start >= at) {
                wrapped = true;
            }
            at = m.start;
        }
        if wrapped {
            let text = if forward {
                crate::tr!(
                    "끝까지 찾아서 처음부터 계속합니다",
                    "Search hit BOTTOM, continuing at TOP"
                )
            } else {
                crate::tr!(
                    "처음까지 찾아서 끝부터 계속합니다",
                    "Search hit TOP, continuing at BOTTOM"
                )
            };
            self.notify(text, false);
        }
        Some(at)
    }

    // ---- 연산자 ----

    #[allow(clippy::too_many_arguments)]
    fn region(
        &mut self,
        sh: &mut Shared,
        ed: &Editor,
        host: &dyn Host,
        op: Op,
        target: Target,
        count: Option<usize>,
        from: usize,
    ) -> Option<Region> {
        let buf = ed.buffer();
        let n = count.unwrap_or(1);
        let line = line_of(buf, from);
        match target {
            Target::Lines => {
                let last = last_line(buf);
                if line + n - 1 > last && n > 1 && line == last {
                    return None;
                }
                Some(Region::Lines(line, (line + n - 1).min(last)))
            }
            Target::Object(obj) => self.object(ed, obj, n, from),
            Target::Motion(m) => {
                // cw는 ce처럼 (공백 위가 아니면).
                if op == Op::Change
                    && let Motion::WordForward(big) = m
                {
                    let w = text::Walker::new(buf, from, big);
                    let c = w.class();
                    if !matches!(c, text::Class::Space | text::Class::Empty) {
                        let end = if w.peek_next() == Some(c) {
                            text::word_end(buf, from, big, n)
                        } else if n == 1 {
                            from
                        } else {
                            text::word_end(buf, from, big, n - 1)
                        };
                        return Some(Region::Chars(from..char_end_in_line(buf, end)));
                    }
                }
                let (t, kind) = self.target(sh, ed, host, m, count, from, true)?;
                if is_jump(m) {
                    self.jump = Some(from);
                }
                match kind {
                    Kind::Linewise => {
                        let tl = line_of(buf, t);
                        Some(Region::Lines(line.min(tl), line.max(tl)))
                    }
                    Kind::Inclusive => {
                        let (a, b) = (from.min(t), from.max(t));
                        Some(Region::Chars(a..char_end_in_line(buf, b)))
                    }
                    Kind::Exclusive => {
                        let (a, mut b) = (from.min(t), from.max(t));
                        let (la, lb) = (line_of(buf, a), line_of(buf, b));
                        // 끝이 다음 줄 맨 앞이면 앞 줄 끝까지 (vim 규칙),
                        // 시작이 줄 첫 글자 앞이면 줄 단위로.
                        if lb > la && b == buf.line_start(lb) {
                            if a <= first_non_blank(buf, la) {
                                return Some(Region::Lines(la, lb - 1));
                            }
                            b = content(buf, lb - 1).end;
                        }
                        Some(Region::Chars(a..b))
                    }
                }
            }
        }
    }

    fn object(&self, ed: &Editor, obj: Object, n: usize, at: usize) -> Option<Region> {
        let buf = ed.buffer();
        let range = match obj.kind {
            ObjectKind::Word(big) => text::word_object(buf, at, big, obj.around)?,
            ObjectKind::Quote(q) => text::quote_object(buf, at, q, obj.around)?,
            ObjectKind::Bracket(o, c) => text::bracket_object(buf, at, o, c, obj.around, n)?,
            ObjectKind::Paragraph => {
                let (a, b) = text::paragraph_object(buf, at, obj.around, n);
                return Some(Region::Lines(a, b));
            }
        };
        Some(Region::Chars(range))
    }

    /// 지울 구간들 (앞에서 뒤).
    fn ranges(ed: &Editor, region: &Region) -> Vec<Range<usize>> {
        let buf = ed.buffer();
        match region {
            Region::Chars(r) => vec![r.clone()],
            Region::Lines(a, b) => {
                let last = last_line(buf);
                let range = if *b < last {
                    buf.line_start(*a)..buf.line_start(b + 1)
                } else if *a > 0 {
                    // 마지막 줄들을 지우면 앞 줄의 줄바꿈도 지운다.
                    content(buf, a - 1).end..buf.len()
                } else {
                    0..buf.len()
                };
                vec![range]
            }
            Region::Block(rs) => rs.clone(),
        }
    }

    fn region_text(ed: &Editor, region: &Region) -> (String, RegKind) {
        let buf = ed.buffer();
        match region {
            Region::Chars(r) => (buf.slice(r.clone()).replace("\r\n", "\n"), RegKind::Char),
            Region::Lines(a, b) => {
                let mut t = String::new();
                for l in *a..=*b {
                    t.push_str(&text::text(buf, l));
                    t.push('\n');
                }
                (t, RegKind::Line)
            }
            Region::Block(rs) => {
                let lines: Vec<String> = rs.iter().map(|r| buf.slice(r.clone())).collect();
                (lines.join("\n"), RegKind::Block)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply(
        &mut self,
        sh: &mut Shared,
        ed: &mut Editor,
        host: &mut dyn Host,
        op: Op,
        region: Region,
        cmd: Command,
        from: usize,
    ) {
        let buf = ed.buffer();
        match op {
            Op::Yank => {
                let (t, kind) = Self::region_text(ed, &region);
                self.write_register(sh, host, cmd.register, t, kind, false);
                let at = match &region {
                    Region::Chars(r) => r.start,
                    Region::Lines(a, _) if *a < line_of(buf, from) => first_non_blank(buf, *a),
                    Region::Lines(..) => from,
                    Region::Block(rs) => rs.first().map_or(from, |r| r.start),
                };
                ed.set_cursor(at, false);
            }
            Op::Delete => {
                let (t, kind) = Self::region_text(ed, &region);
                self.write_register(sh, host, cmd.register, t, kind, true);
                let ranges = Self::ranges(ed, &region);
                let edits: Vec<(Range<usize>, &str)> =
                    ranges.iter().map(|r| (r.clone(), "")).collect();
                ed.replace_ranges(&edits);
                let start = ranges.first().map_or(from, |r| r.start);
                let buf = ed.buffer();
                let at = match region {
                    Region::Lines(..) => first_non_blank(buf, line_of(buf, start.min(buf.len()))),
                    _ => start.min(buf.len()),
                };
                ed.set_cursor(at, false);
                self.record(sh, cmd);
            }
            Op::Change => {
                let (t, kind) = Self::region_text(ed, &region);
                self.write_register(sh, host, cmd.register, t, kind, true);
                let lines = match &region {
                    Region::Lines(a, b) => {
                        Some((indent_of(buf, *a), buf.line_start(*a)..content(buf, *b).end))
                    }
                    _ => None,
                };
                ed.begin_group();
                match &region {
                    Region::Lines(..) => {
                        let (indent, range) = lines.expect("줄 단위");
                        ed.replace_ranges(&[(range, &indent)]);
                    }
                    _ => {
                        let ranges = Self::ranges(ed, &region);
                        let edits: Vec<(Range<usize>, &str)> =
                            ranges.iter().map(|r| (r.clone(), "")).collect();
                        if !edits.iter().all(|(r, _)| r.is_empty()) {
                            ed.replace_ranges(&edits);
                        } else {
                            let heads: Vec<usize> = ranges.iter().map(|r| r.start).collect();
                            ed.set_cursors(&heads, 0);
                        }
                    }
                }
                let repeat = (!matches!(self.mode, Mode::Visual(_))).then_some(cmd);
                self.begin_insert(ed, 1, None, repeat);
            }
            Op::Indent | Op::Outdent => {
                let (a, b) = match &region {
                    Region::Chars(r) => (
                        line_of(buf, r.start),
                        line_of(buf, r.end.max(r.start + 1) - 1),
                    ),
                    Region::Lines(a, b) => (*a, *b),
                    Region::Block(rs) => (
                        line_of(buf, rs.first().map_or(from, |r| r.start)),
                        line_of(buf, rs.last().map_or(from, |r| r.start)),
                    ),
                };
                let times = match region {
                    Region::Lines(..) if matches!(self.mode, Mode::Visual(_)) => cmd.count(),
                    _ if cmd.count.is_some() && matches!(region, Region::Block(_)) => cmd.count(),
                    _ => 1,
                };
                self.shift_lines(sh, ed, a, b, op == Op::Indent, times);
                ed.set_cursor(first_non_blank(ed.buffer(), a), false);
                self.record(sh, cmd);
            }
            Op::ToggleCase | Op::Lower | Op::Upper => {
                let ranges = Self::ranges(ed, &region);
                let texts: Vec<String> = ranges
                    .iter()
                    .map(|r| {
                        let t = buf.slice(r.clone());
                        match op {
                            Op::Lower => t.to_lowercase(),
                            Op::Upper => t.to_uppercase(),
                            _ => toggle_case(&t),
                        }
                    })
                    .collect();
                let edits: Vec<(Range<usize>, &str)> = ranges
                    .iter()
                    .zip(&texts)
                    .map(|(r, t)| (r.clone(), t.as_str()))
                    .collect();
                let start = ranges.first().map_or(from, |r| r.start);
                ed.replace_ranges(&edits);
                let at = match region {
                    Region::Lines(a, _) => ed.buffer().line_start(a).max(start.min(from)),
                    _ => start,
                };
                ed.set_cursor(at.min(ed.buffer().len()), false);
                self.record(sh, cmd);
            }
        }
    }

    fn shift_lines(
        &self,
        sh: &Shared,
        ed: &mut Editor,
        a: usize,
        b: usize,
        indent: bool,
        times: usize,
    ) {
        let buf = ed.buffer();
        let o = &sh.options;
        // :set으로 정하지 않았으면 문서 들여쓰기(탭 / 공백 n칸)를 따른다.
        let (unit, shiftwidth) = if o.indent_set {
            let unit = if o.expandtab {
                " ".repeat(o.shiftwidth)
            } else {
                "\t".to_string()
            };
            (unit, o.shiftwidth)
        } else {
            let unit = ed.indent_unit().to_string();
            let width = if unit.starts_with('\t') {
                crate::text::layout::tab_width()
            } else {
                unit.len()
            };
            (unit, width)
        };
        let unit = unit.repeat(times);
        let width = shiftwidth * times;
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        for l in a..=b {
            let r = content(buf, l);
            if r.is_empty() {
                continue;
            }
            if indent {
                edits.push((r.start..r.start, unit.clone()));
            } else {
                // 앞 공백에서 shiftwidth 칸만큼 지운다 (탭은 탭 너비만큼).
                let t = buf.slice(r.clone());
                let mut cols = 0;
                let mut bytes = 0;
                for ch in t.chars() {
                    let w = match ch {
                        ' ' => 1,
                        '\t' => {
                            crate::text::layout::tab_width()
                                - cols % crate::text::layout::tab_width()
                        }
                        _ => break,
                    };
                    if cols + w > width && cols > 0 {
                        break;
                    }
                    cols += w;
                    bytes += 1;
                    if cols >= width {
                        break;
                    }
                }
                if bytes > 0 {
                    edits.push((r.start..r.start + bytes, String::new()));
                }
            }
        }
        let edits: Vec<(Range<usize>, &str)> =
            edits.iter().map(|(r, t)| (r.clone(), t.as_str())).collect();
        ed.replace_ranges(&edits);
    }

    fn write_register(
        &self,
        sh: &mut Shared,
        host: &mut dyn Host,
        name: Option<char>,
        text: String,
        kind: RegKind,
        delete: bool,
    ) {
        let reg = Register { text, kind };
        match name {
            Some('_') => return,
            Some(c @ 'a'..='z') => {
                sh.registers.insert(c, reg.clone());
            }
            Some(c @ 'A'..='Z') => {
                let lower = c.to_ascii_lowercase();
                let entry = sh.registers.entry(lower).or_insert(Register {
                    text: String::new(),
                    kind: reg.kind,
                });
                if (entry.kind == RegKind::Line || reg.kind == RegKind::Line)
                    && !entry.text.is_empty()
                    && !entry.text.ends_with('\n')
                {
                    entry.text.push('\n');
                }
                entry.text.push_str(&reg.text);
                if reg.kind == RegKind::Line {
                    entry.kind = RegKind::Line;
                }
                let merged = entry.clone();
                sh.registers.insert('"', merged);
                return;
            }
            Some('+' | '*') => host.set_clipboard(&reg.text),
            Some('"') | None => {
                if delete {
                    if reg.kind == RegKind::Line || reg.text.contains('\n') {
                        for i in (1..9).rev() {
                            let from = char::from(b'0' + i);
                            let to = char::from(b'0' + i + 1);
                            if let Some(r) = sh.registers.remove(&from) {
                                sh.registers.insert(to, r);
                            }
                        }
                        sh.registers.insert('1', reg.clone());
                    } else {
                        sh.registers.insert('-', reg.clone());
                    }
                } else {
                    sh.registers.insert('0', reg.clone());
                }
                if sh.options.clipboard {
                    host.set_clipboard(&reg.text);
                }
            }
            Some(_) => {}
        }
        sh.registers.insert('"', reg);
    }

    fn read_register(
        &self,
        sh: &Shared,
        host: &mut dyn Host,
        name: Option<char>,
    ) -> Option<Register> {
        let from_clipboard = |host: &mut dyn Host| {
            let text = host.clipboard()?.replace("\r\n", "\n");
            if let Some(r) = sh.registers.get(&'"')
                && r.text == text
            {
                return Some(r.clone());
            }
            let kind = if text.ends_with('\n') {
                RegKind::Line
            } else {
                RegKind::Char
            };
            Some(Register { text, kind })
        };
        match name.unwrap_or('"') {
            '+' | '*' => from_clipboard(host),
            '"' if sh.options.clipboard => from_clipboard(host),
            '.' => Some(Register {
                text: sh.last_insert.clone(),
                kind: RegKind::Char,
            }),
            '/' => sh.search.as_ref().map(|s| Register {
                text: s.pattern.clone(),
                kind: RegKind::Char,
            }),
            c => sh.registers.get(&c.to_ascii_lowercase()).cloned(),
        }
        .filter(|r| !r.text.is_empty())
    }

    fn put(
        &mut self,
        sh: &mut Shared,
        ed: &mut Editor,
        host: &mut dyn Host,
        cmd: Command,
        before: bool,
        cur: usize,
    ) -> Effect {
        let Some(reg) = self.read_register(sh, host, cmd.register) else {
            self.notify(
                crate::tr!("레지스터가 비어 있습니다", "Nothing in register"),
                true,
            );
            return Effect::Beep;
        };
        let n = cmd.count();
        let nl = ed.newline();
        // 비주얼: 선택을 지우고 그 자리에 넣는다.
        if let Mode::Visual(kind) = self.mode {
            let region = self.visual_region(ed, kind, false, false);
            let (old, old_kind) = Self::region_text(ed, &region);
            let ranges = Self::ranges(ed, &region);
            self.exit_visual();
            if matches!(region, Region::Block(_)) && reg.kind == RegKind::Line {
                // 줄 단위 글: 블록을 지우고 블록 아래 줄에 넣는다.
                let below = line_of(ed.buffer(), ranges[ranges.len() - 1].start) + 1;
                let edits: Vec<(Range<usize>, &str)> =
                    ranges.iter().map(|r| (r.clone(), "")).collect();
                ed.begin_group();
                ed.replace_ranges(&edits);
                let buf = ed.buffer();
                let lines = reg.text.repeat(n).replace('\n', nl);
                let at = if below <= last_line(buf) {
                    let at = buf.line_start(below);
                    ed.replace_ranges(&[(at..at, &lines)]);
                    at
                } else {
                    let end = buf.len();
                    let t = format!("{nl}{}", lines.strip_suffix(nl).unwrap_or(&lines));
                    ed.replace_ranges(&[(end..end, &t)]);
                    end + nl.len()
                };
                ed.end_group();
                ed.set_cursor(
                    first_non_blank(ed.buffer(), line_of(ed.buffer(), at)),
                    false,
                );
                self.write_register(sh, host, None, old, old_kind, true);
                return Effect::None;
            }
            if matches!(region, Region::Block(_)) {
                // 블록: 구간마다 따로 바꾼다 (사이의 글은 그대로).
                // 한 줄 글이면 모든 구간에, 블록 레지스터면 줄마다 차례로 (vim과 같음).
                let single = reg.kind == RegKind::Char && !reg.text.contains('\n');
                let pieces: Vec<String> = if single {
                    vec![reg.text.repeat(n); ranges.len()]
                } else {
                    reg.text.split('\n').map(|l| l.repeat(n)).collect()
                };
                let mut edits: Vec<(Range<usize>, String)> = (0..ranges.len())
                    .map(|i| {
                        (
                            ranges[i].clone(),
                            pieces.get(i).cloned().unwrap_or_default(),
                        )
                    })
                    .collect();
                // 블록보다 줄이 많으면 남은 줄은 블록 아래 줄들에 같은 가로 위치로.
                if pieces.len() > ranges.len() {
                    let buf = ed.buffer();
                    let r0 = &ranges[0];
                    let c0 = content(buf, line_of(buf, r0.start));
                    let col = position_at(&buf.slice(c0.start..r0.start.min(c0.end)), usize::MAX);
                    let below = line_of(buf, ranges[ranges.len() - 1].start) + 1;
                    edits.extend(block_insert_edits(
                        buf,
                        below,
                        col,
                        &pieces[ranges.len()..],
                        nl,
                    ));
                }
                let edits: Vec<(Range<usize>, &str)> =
                    edits.iter().map(|(r, t)| (r.clone(), t.as_str())).collect();
                let first = ranges[0].start;
                ed.begin_group();
                ed.replace_ranges(&edits);
                ed.end_group();
                ed.set_cursor(clamp_normal(ed.buffer(), first), false);
                self.write_register(sh, host, None, old, old_kind, true);
                return Effect::None;
            }
            let range = ranges[0].start..ranges.last().map_or(0, |r| r.end);
            let lines_region = matches!(region, Region::Lines(..));
            let mut t = reg.text.repeat(n);
            if reg.kind == RegKind::Line && !lines_region {
                t = format!("\n{t}");
            } else if reg.kind != RegKind::Line && lines_region {
                t.push('\n');
            }
            let t = t.replace('\n', nl);
            ed.begin_group();
            let range = if lines_region {
                let buf = ed.buffer();
                let (a, b) = match region {
                    Region::Lines(a, b) => (a, b),
                    _ => unreachable!(),
                };
                let end = if b < last_line(buf) {
                    buf.line_start(b + 1)
                } else {
                    buf.len()
                };
                if b == last_line(buf) && t.ends_with(nl) {
                    let t = t.trim_end_matches(nl).to_string();
                    ed.replace_ranges(&[(buf.line_start(a)..end, &t)]);
                    ed.end_group();
                    let at = first_non_blank(ed.buffer(), a);
                    ed.set_cursor(at, false);
                    self.write_register(sh, host, None, old, old_kind, true);
                    return Effect::None;
                }
                buf.line_start(a)..end
            } else {
                range
            };
            ed.replace_ranges(&[(range.clone(), &t)]);
            ed.end_group();
            let at = if reg.kind == RegKind::Line {
                let buf = ed.buffer();
                let l = line_of(buf, range.start) + usize::from(!lines_region);
                first_non_blank(buf, l.min(last_line(buf)))
            } else {
                prev_in_line(ed.buffer(), range.start + t.len()).unwrap_or(range.start)
            };
            ed.set_cursor(at, false);
            self.write_register(sh, host, None, old, old_kind, true);
            return Effect::None;
        }
        let buf = ed.buffer();
        let line = line_of(buf, cur);
        match reg.kind {
            RegKind::Char => {
                let t = reg.text.repeat(n).replace('\n', nl);
                let at = if before {
                    cur
                } else {
                    char_end_in_line(buf, cur)
                };
                ed.replace_ranges(&[(at..at, &t)]);
                let end = at + t.len();
                let cursor = if t.contains(nl) {
                    at
                } else {
                    prev_in_line(ed.buffer(), end).unwrap_or(at)
                };
                ed.set_cursor(cursor, false);
            }
            RegKind::Line => {
                let t = reg.text.repeat(n).replace('\n', nl);
                let last = last_line(buf);
                let (at, t, first) = if before {
                    (buf.line_start(line), t, line)
                } else if line < last {
                    (buf.line_start(line + 1), t, line + 1)
                } else {
                    let body = t.strip_suffix(nl).unwrap_or(&t);
                    (buf.len(), format!("{nl}{body}"), line + 1)
                };
                ed.replace_ranges(&[(at..at, &t)]);
                let at = first_non_blank(ed.buffer(), first.min(last_line(ed.buffer())));
                ed.set_cursor(at, false);
            }
            RegKind::Block => {
                let t = text::text(buf, line);
                let start = content(buf, line).start;
                let mut col = position_at(&t, cur - start);
                if !before && cur < content(buf, line).end {
                    col = position_at(&t, char_end_in_line(buf, cur) - start);
                }
                let pieces: Vec<String> = reg.text.split('\n').map(|p| p.repeat(n)).collect();
                let edits = block_insert_edits(buf, line, col, &pieces, nl);
                let first = edits.first().map_or(cur, |(r, _)| r.start);
                let edits: Vec<(Range<usize>, &str)> =
                    edits.iter().map(|(r, t)| (r.clone(), t.as_str())).collect();
                ed.replace_ranges(&edits);
                ed.set_cursor(first, false);
            }
        }
        self.record(sh, cmd);
        Effect::None
    }

    fn replace_chars(
        &mut self,
        sh: &mut Shared,
        ed: &mut Editor,
        cmd: Command,
        c: char,
        cur: usize,
    ) -> Effect {
        let buf = ed.buffer();
        if let Mode::Visual(kind) = self.mode {
            let region = self.visual_region(ed, kind, false, false);
            let ranges = Self::ranges(ed, &region);
            let texts: Vec<String> = ranges
                .iter()
                .map(|r| {
                    buf.slice(r.clone())
                        .split('\n')
                        .map(|line| {
                            let cr = line.ends_with('\r');
                            let body = line.strip_suffix('\r').unwrap_or(line);
                            let mut s: String = clusters(body).map(|_| c).collect();
                            if cr {
                                s.push('\r');
                            }
                            s
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .collect();
            let edits: Vec<(Range<usize>, &str)> = ranges
                .iter()
                .zip(&texts)
                .map(|(r, t)| (r.clone(), t.as_str()))
                .collect();
            let start = ranges.first().map_or(cur, |r| r.start);
            self.exit_visual();
            ed.replace_ranges(&edits);
            ed.set_cursor(start, false);
            return Effect::None;
        }
        let r = content(buf, line_of(buf, cur));
        let n = cmd.count();
        let mut b = cur;
        for _ in 0..n {
            if b >= r.end {
                return Effect::Beep;
            }
            b = char_end(buf, b).min(r.end);
        }
        if c == '\n' {
            let nl = ed.newline();
            ed.replace_ranges(&[(cur..b, nl)]);
            ed.set_cursor(cur + nl.len(), false);
        } else {
            let t: String = std::iter::repeat_n(c, n).collect();
            ed.replace_ranges(&[(cur..b, &t)]);
            let end = cur + t.len();
            ed.set_cursor(prev_in_line(ed.buffer(), end).unwrap_or(cur), false);
        }
        self.record(sh, cmd);
        Effect::None
    }

    fn join(
        &mut self,
        sh: &mut Shared,
        ed: &mut Editor,
        cmd: Command,
        line: usize,
        count: usize,
        spaces: bool,
    ) -> Effect {
        let buf = ed.buffer();
        let last = last_line(buf);
        if line >= last {
            return Effect::Beep;
        }
        let end = (line + count - 1).min(last);
        let mut edits: Vec<(Range<usize>, &str)> = Vec::new();
        for l in line..end {
            let a = content(buf, l).end;
            if spaces {
                let fnb = first_non_blank(buf, l + 1);
                let next = content(buf, l + 1);
                let cur_text = text::text(buf, l);
                let next_starts_paren = buf.byte_at(fnb) == Some(b')');
                let space = if fnb >= next.end
                    || cur_text.ends_with([' ', '\t'])
                    || cur_text.is_empty()
                    || next_starts_paren
                {
                    ""
                } else {
                    " "
                };
                edits.push((a..fnb, space));
            } else {
                edits.push((a..buf.line_start(l + 1), ""));
            }
        }
        let last_space = edits.last().map_or("", |e| e.1);
        ed.replace_ranges(&edits);
        let head = ed.selections().last().map_or(0, |s| s.head);
        let at = head - last_space.len();
        ed.set_cursor(clamp_normal(ed.buffer(), at), false);
        if !matches!(self.mode, Mode::Visual(_)) {
            self.record(sh, cmd);
        }
        Effect::None
    }

    fn insert_at(&mut self, ed: &mut Editor, cmd: Command, at: InsertAt, cur: usize) {
        ed.begin_group();
        let buf = ed.buffer();
        let line = line_of(buf, cur);
        let n = cmd.count();
        let repeat = Some(cmd);
        match at {
            InsertAt::Cursor => {}
            InsertAt::After => {
                let heads: Vec<usize> = ed
                    .selections()
                    .iter()
                    .map(|s| char_end_in_line(buf, s.head))
                    .collect();
                let primary = ed.primary();
                ed.set_cursors(&heads, primary);
            }
            InsertAt::LineStart => ed.set_cursor(first_non_blank(buf, line), false),
            InsertAt::LineEnd => ed.set_cursor(content(buf, line).end, false),
            InsertAt::Below | InsertAt::Above => {
                let indent = indent_of(buf, line);
                let nl = ed.newline();
                if at == InsertAt::Below {
                    let end = content(buf, line).end;
                    let t = format!("{nl}{indent}");
                    ed.replace_ranges(&[(end..end, &t)]);
                    self.begin_insert(ed, n, Some(t), repeat);
                } else {
                    let start = buf.line_start(line);
                    let t = format!("{indent}{nl}");
                    ed.replace_ranges(&[(start..start, &t)]);
                    ed.set_cursor(start + indent.len(), false);
                    self.begin_insert(ed, n, Some(format!("{nl}{indent}")), repeat);
                }
                return;
            }
        }
        self.begin_insert(ed, n, None, repeat);
    }

    // ---- 비주얼 ----

    fn exit_visual(&mut self) {
        if let Mode::Visual(kind) = self.mode {
            self.last_visual = Some((kind, self.visual.0, self.visual.1));
        }
        self.mode = Mode::Normal;
    }

    fn visual_lines(&self, ed: &Editor) -> (usize, usize) {
        let buf = ed.buffer();
        let (a, b) = (line_of(buf, self.visual.0), line_of(buf, self.visual.1));
        (a.min(b), a.max(b))
    }

    /// 비주얼 선택의 구간. `to_eol`: 블록을 줄 끝까지, `lines`: 줄 단위로.
    fn visual_region(&self, ed: &Editor, kind: VisualKind, to_eol: bool, lines: bool) -> Region {
        let buf = ed.buffer();
        let (a, h) = self.visual;
        let (lo, hi) = (a.min(h), a.max(h));
        match kind {
            _ if lines && !(kind == VisualKind::Block && to_eol) => {
                let (la, lb) = self.visual_lines(ed);
                Region::Lines(la, lb)
            }
            VisualKind::Char => Region::Chars(lo..char_end(buf, hi).min(buf.len())),
            VisualKind::Line => {
                let (la, lb) = self.visual_lines(ed);
                Region::Lines(la, lb)
            }
            VisualKind::Block => Region::Block(self.block_ranges(ed, to_eol)),
        }
    }

    /// 비주얼 블록의 줄마다 구간 (넓은 글자가 걸치면 통째로).
    fn block_ranges(&self, ed: &Editor, to_eol: bool) -> Vec<Range<usize>> {
        if let Some((snapshot, ranges)) = &self.ranges
            && *snapshot == self.visual
            && !to_eol
            && self.want != Some(END)
        {
            return ranges.clone();
        }
        let buf = ed.buffer();
        let (a, h) = self.visual;
        let col = |off: usize| {
            let l = line_of(buf, off);
            let c = content(buf, l);
            let off = off.clamp(c.start, c.end);
            let t = buf.slice(c.clone());
            let x = position_at(&t, off - c.start);
            let w = clusters(&t[off - c.start..])
                .next()
                .map_or(CELL, |(_, _, _, w)| w.max(1));
            (x, x + w)
        };
        let (ax, aw) = col(a);
        let (hx, hw) = col(h);
        let left = ax.min(hx);
        let right = aw.max(hw);
        let dollar = to_eol || self.want == Some(END);
        let (la, lb) = self.visual_lines(ed);
        let mut out = Vec::with_capacity(lb - la + 1);
        buf.for_each_line(la..lb + 1, |start, t| {
            let t = t.strip_suffix('\r').unwrap_or(t);
            let mut s = None;
            let mut e = 0;
            for (cs, ce, x, w) in clusters(t) {
                if s.is_none() && x + w.max(1) > left {
                    s = Some(cs);
                }
                if x < right || dollar {
                    e = ce;
                } else {
                    break;
                }
            }
            let s = s.unwrap_or(t.len());
            let e = if dollar { t.len() } else { e.max(s) };
            out.push(start + s..start + e);
        });
        out
    }

    fn show_visual(&self, ed: &mut Editor) {
        let Mode::Visual(kind) = self.mode else {
            return;
        };
        let buf = ed.buffer();
        let (a, h) = self.visual;
        match kind {
            VisualKind::Char => {
                if h >= a {
                    ed.select(a, char_end(buf, h).min(buf.len()));
                } else {
                    ed.select(char_end(buf, a).min(buf.len()), h);
                }
            }
            VisualKind::Line => {
                let (la, lh) = (line_of(buf, a), line_of(buf, h));
                let end = |l: usize| {
                    if l < last_line(buf) {
                        buf.line_start(l + 1)
                    } else {
                        buf.len()
                    }
                };
                if lh >= la {
                    ed.select(buf.line_start(la), end(lh));
                } else {
                    ed.select(end(la), buf.line_start(lh));
                }
            }
            VisualKind::Block => {
                let ranges = self.block_ranges(ed, false);
                let up = line_of(buf, h) < line_of(buf, a);
                let sels: Vec<(usize, usize)> = ranges.iter().map(|r| (r.start, r.end)).collect();
                let primary = if up { 0 } else { sels.len() - 1 };
                ed.set_selections(&sels, primary);
            }
        }
    }

    fn visual_insert(&mut self, ed: &mut Editor, append: bool) -> Effect {
        let Mode::Visual(kind) = self.mode else {
            return Effect::Beep;
        };
        let (lo, hi) = (
            self.visual.0.min(self.visual.1),
            self.visual.0.max(self.visual.1),
        );
        ed.begin_group();
        let buf = ed.buffer();
        match kind {
            VisualKind::Block => {
                let ranges = self.block_ranges(ed, false);
                let dollar = self.want == Some(END);
                let (a, h) = self.visual;
                let right = {
                    let c = |off: usize| {
                        let l = line_of(buf, off);
                        let cs = content(buf, l);
                        let off = off.clamp(cs.start, cs.end);
                        let t = buf.slice(cs.clone());
                        let x = position_at(&t, off - cs.start);
                        x + clusters(&t[off - cs.start..])
                            .next()
                            .map_or(CELL, |(_, _, _, w)| w.max(1))
                    };
                    c(a).max(c(h))
                };
                // ⌘D·박스로 고른 구간이면 그 앞(I)·뒤(A)에 그대로 넣는다.
                let explicit = self
                    .ranges
                    .as_ref()
                    .is_some_and(|(snap, _)| *snap == self.visual && !dollar);
                self.exit_visual();
                let mut heads = Vec::new();
                let mut pads: Vec<(Range<usize>, String)> = Vec::new();
                for r in &ranges {
                    let c = content(buf, line_of(buf, r.start));
                    if explicit {
                        heads.push(if append { r.end } else { r.start });
                    } else if append {
                        if dollar {
                            heads.push(c.end);
                        } else if r.end >= c.end {
                            // 짧은 줄은 공백으로 채운다.
                            let t = buf.slice(c.clone());
                            let width = position_at(&t, t.len());
                            if width < right {
                                pads.push((
                                    c.end..c.end,
                                    " ".repeat((right - width).div_ceil(CELL)),
                                ));
                            }
                            heads.push(c.end);
                        } else {
                            heads.push(r.end);
                        }
                    } else if !r.is_empty() || r.start < c.end {
                        heads.push(r.start);
                    }
                }
                if heads.is_empty() {
                    ed.end_group();
                    return Effect::Beep;
                }
                if !pads.is_empty() {
                    // 채운 만큼 뒤 커서를 민다.
                    let pad_edits: Vec<(Range<usize>, &str)> =
                        pads.iter().map(|(r, t)| (r.clone(), t.as_str())).collect();
                    let mut shifted = Vec::with_capacity(heads.len());
                    let mut grown = 0;
                    let mut p = 0;
                    for h in &heads {
                        while p < pads.len() && pads[p].0.start <= *h {
                            grown += pads[p].1.len();
                            p += 1;
                        }
                        shifted.push(h + grown);
                    }
                    ed.replace_ranges(&pad_edits);
                    heads = shifted;
                }
                ed.set_cursors(&heads, 0);
            }
            _ => {
                let at = if append {
                    match kind {
                        VisualKind::Line => content(buf, line_of(buf, hi)).end,
                        _ => char_end_in_line(buf, hi),
                    }
                } else {
                    match kind {
                        VisualKind::Line => buf.line_start(line_of(buf, lo)),
                        _ => lo,
                    }
                };
                self.exit_visual();
                ed.set_cursor(at, false);
            }
        }
        self.begin_insert(ed, 1, None, None);
        Effect::None
    }
}

fn is_jump(m: Motion) -> bool {
    matches!(
        m,
        Motion::GotoLine
            | Motion::FirstLine
            | Motion::MatchPair
            | Motion::ParagraphForward
            | Motion::ParagraphBack
            | Motion::ScreenTop
            | Motion::ScreenMiddle
            | Motion::ScreenBottom
            | Motion::SearchNext(_)
            | Motion::SearchWord(_)
            | Motion::Mark(..)
    )
}

/// 줄 안에서 `off` 글자의 끝 (줄 끝이면 그대로).
fn char_end_in_line(buf: &crate::text::Buffer, off: usize) -> usize {
    let r = content(buf, line_of(buf, off));
    if off >= r.end {
        off
    } else {
        char_end(buf, off).min(r.end)
    }
}

/// `text`를 앞쪽의 역슬래시 없는 `delim`에서 나눈다 (앞, 뒤). 앞쪽의 `\delim`은 그대로 둔다.
fn split_unescaped(text: &str, delim: char) -> (String, Option<&str>) {
    let mut out = String::new();
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            out.push(c);
            if let Some((_, n)) = chars.next() {
                out.push(n);
            }
        } else if c == delim {
            return (out, Some(&text[i + c.len_utf8()..]));
        } else {
            out.push(c);
        }
    }
    (out, None)
}

/// 마지막 줄 번호. 문서가 줄바꿈으로 끝나면 그 뒤의 빈 줄은 빼고 센다 (vim의 `$`).
fn last_real_line(buf: &crate::text::Buffer) -> usize {
    let last = last_line(buf);
    if last > 0 && buf.line_start(last) == buf.len() {
        last - 1
    } else {
        last
    }
}

/// vim 패턴으로 만든 찾기와, 정규식으로 못 나타내는 맨 앞·뒤 낱말 경계.
struct VimSearch {
    searcher: Searcher,
    word_start: bool,
    word_end: bool,
}

impl VimSearch {
    /// 일치가 `\<` `\>` 조건에 맞는지. 한글 등 영문 아닌 낱말도, 글자 종류가 바뀌는
    /// 곳(`foo는`의 foo 뒤)도 낱말 경계로 본다 (vim과 같음).
    fn accepts(&self, buf: &crate::text::Buffer, m: &Range<usize>) -> bool {
        let edge = |outside: Option<char>, inside: Option<char>| match (outside, inside) {
            (_, None) => false,
            (None, Some(a)) => is_word(a),
            (Some(b), Some(a)) => {
                is_word(a) && (!is_word(b) || text::class_of(b, false) != text::class_of(a, false))
            }
        };
        (!self.word_start || edge(char_before(buf, m.start), char_at(buf, m.start)))
            && (!self.word_end || edge(char_at(buf, m.end), char_before(buf, m.end)))
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `at` 앞 글자 (바이트로 읽어 글자열을 만들지 않는다).
fn char_before(buf: &crate::text::Buffer, at: usize) -> Option<char> {
    let at = at.min(buf.len());
    if at == 0 {
        return None;
    }
    // 바로 앞 글자 하나의 시작까지만 (UTF-8 글자는 4바이트 이하).
    let from = clamp_boundary(buf, at - 1);
    decode(buf, from..at, true)
}

/// `at`의 글자.
fn char_at(buf: &crate::text::Buffer, at: usize) -> Option<char> {
    let at = at.min(buf.len());
    let mut end = (at + 4).min(buf.len());
    while end > at && !buf.is_char_boundary(end) {
        end -= 1;
    }
    decode(buf, at..end, false)
}

fn decode(buf: &crate::text::Buffer, r: Range<usize>, last: bool) -> Option<char> {
    let mut bytes = [0u8; 4];
    let mut n = 0;
    for b in buf.bytes_in(r).take(4) {
        bytes[n] = b;
        n += 1;
    }
    let t = std::str::from_utf8(&bytes[..n]).ok()?;
    if last {
        t.chars().next_back()
    } else {
        t.chars().next()
    }
}

/// vim 패턴으로 찾기를 만든다 (`ignorecase`·`smartcase`, `\c` `\C` 반영).
/// `literal`이면 특수 글자가 없는 말은 빠른 그대로 찾기로 (바꾸기에는 못 쓴다).
fn vim_searcher(vim_pattern: &str, o: &Options, literal: bool) -> Result<VimSearch, String> {
    let tr = pattern::translate(vim_pattern);
    let case_sensitive = tr
        .case_sensitive
        .unwrap_or(!o.ignorecase || (o.smartcase && tr.has_upper));
    let fast = tr
        .literal
        .as_deref()
        .filter(|_| literal)
        .and_then(|l| Searcher::new(l, case_sensitive));
    let searcher = match fast {
        Some(s) => s,
        None => Searcher::regex(&tr.regex, case_sensitive)
            .or_else(|e| {
                // `\<\>`처럼 경계만 있으면 빈 식이 된다.
                if tr.regex.is_empty() {
                    Searcher::regex("(?:)", case_sensitive)
                } else {
                    Err(e)
                }
            })
            .map_err(|e| {
                e.replace("정규식", "패턴")
                    .replace("regular expression", "pattern")
            })?,
    };
    Ok(VimSearch {
        searcher,
        word_start: tr.word_start,
        word_end: tr.word_end,
    })
}

/// 한글 자판으로 친 ex 명령의 이름(과 `:s`가 아니면 나머지)을 영문 자리로.
fn korean_command(cmd: &str) -> String {
    let Some(start) = cmd.find(is_hangul) else {
        return cmd.to_string();
    };
    // 이미 영문 이름이 앞에 있으면 (`:s/사과/귤/`) 그대로.
    if cmd[..start].chars().any(|c| c.is_ascii_alphabetic()) {
        return cmd.to_string();
    }
    let end = cmd[start..]
        .find(|c: char| !is_hangul(c))
        .map_or(cmd.len(), |i| start + i);
    let name = dubeolsik_to_qwerty(&cmd[start..end]);
    let rest = &cmd[end..];
    let pattern_command = matches!(name.as_str(), "s" | "su" | "substitute")
        && rest.starts_with(|c: char| !c.is_alphanumeric() && !c.is_whitespace());
    let rest = if pattern_command {
        rest.to_string()
    } else {
        dubeolsik_to_qwerty(rest)
    };
    format!("{}{name}{rest}", &cmd[..start])
}

fn is_hangul(c: char) -> bool {
    matches!(c, '\u{3131}'..='\u{318E}' | '\u{AC00}'..='\u{D7A3}')
}

/// 두벌식 자판으로 친 한글을 같은 자리의 영문 키로 (`ㅈㅂ` → `wq`, `퍋` → `vjt`).
fn dubeolsik_to_qwerty(text: &str) -> String {
    const LEAD: [&str; 19] = [
        "r", "R", "s", "e", "E", "f", "a", "q", "Q", "t", "T", "d", "w", "W", "c", "z", "x", "v",
        "g",
    ];
    const VOWEL: [&str; 21] = [
        "k", "o", "i", "O", "j", "p", "u", "P", "h", "hk", "ho", "hl", "y", "n", "nj", "np", "nl",
        "b", "m", "ml", "l",
    ];
    const TAIL: [&str; 28] = [
        "", "r", "R", "rt", "s", "sw", "sg", "e", "f", "fr", "fa", "fq", "ft", "fx", "fv", "fg",
        "a", "q", "qt", "t", "T", "d", "w", "c", "z", "x", "v", "g",
    ];
    // 호환용 자모 U+3131..U+3163 (ㄱ..ㅣ) 순서.
    const JAMO: [&str; 51] = [
        "r", "R", "rt", "s", "sw", "sg", "e", "E", "f", "fr", "fa", "fq", "ft", "fx", "fv", "fg",
        "a", "q", "Q", "qt", "t", "T", "d", "w", "W", "c", "z", "x", "v", "g", "k", "o", "i", "O",
        "j", "p", "u", "P", "h", "hk", "ho", "hl", "y", "n", "nj", "np", "nl", "b", "m", "ml", "l",
    ];
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let u = c as u32;
        match u {
            0xAC00..=0xD7A3 => {
                let s = (u - 0xAC00) as usize;
                out.push_str(LEAD[s / 588]);
                out.push_str(VOWEL[s % 588 / 28]);
                out.push_str(TAIL[s % 28]);
            }
            0x3131..=0x3163 => out.push_str(JAMO[(u - 0x3131) as usize]),
            _ => out.push(c),
        }
    }
    out
}

/// 블록 글 `pieces`를 `line`줄부터 한 줄에 하나씩 가로 위치 `col`(단위)에 넣는 편집.
/// 짧은 줄은 공백으로 채우고, 문서 끝을 넘으면 줄을 새로 만든다.
fn block_insert_edits(
    buf: &crate::text::Buffer,
    line: usize,
    col: usize,
    pieces: &[String],
    nl: &str,
) -> Vec<(Range<usize>, String)> {
    let last = last_line(buf);
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut tail = String::new();
    for (i, piece) in pieces.iter().enumerate() {
        let l = line + i;
        if l <= last {
            let lt = text::text(buf, l);
            let ls = content(buf, l).start;
            let width = position_at(&lt, lt.len());
            if width < col {
                let pad = " ".repeat((col - width).div_ceil(CELL));
                edits.push((ls + lt.len()..ls + lt.len(), format!("{pad}{piece}")));
            } else {
                let b = byte_covering_exact(&lt, col);
                edits.push((ls + b..ls + b, piece.clone()));
            }
        } else {
            tail.push_str(nl);
            tail.push_str(&" ".repeat(col / CELL));
            tail.push_str(piece);
        }
    }
    if !tail.is_empty() {
        edits.push((buf.len()..buf.len(), tail));
    }
    edits
}

/// (비주얼 두 모서리, 각 구간)
type MultiRanges = ((usize, usize), Vec<Range<usize>>);

/// 선택이 여럿이고 빈 것만 있지 않으면 (⌥-드래그 박스, ⌘D) 비주얼 블록의 두 모서리
/// (고정 끝, 움직이는 끝)와 각 구간. 주 선택이 움직이는 쪽.
fn multi_ranges(ed: &Editor) -> Option<MultiRanges> {
    let sels = ed.selections();
    if sels.len() < 2 || sels.iter().all(|s| s.is_empty()) {
        return None;
    }
    let buf = ed.buffer();
    let primary = ed.primary();
    let far = if primary == 0 { sels.len() - 1 } else { 0 };
    // 구간의 오른쪽 끝은 그 앞 글자 (비주얼은 끝 글자를 포함하므로).
    let corner = |at: usize, other: usize| {
        if at > other {
            prev_cell(buf, at).max(other)
        } else {
            at
        }
    };
    let (p, f) = (sels[primary], sels[far]);
    let corners = (
        clamp_normal(buf, corner(f.anchor, f.head)),
        clamp_normal(buf, corner(p.head, p.anchor)),
    );
    Some((corners, sels.iter().map(|s| s.range()).collect()))
}

/// `end` 앞 글자 묶음의 시작 (같은 줄, 줄 처음이면 그대로).
fn prev_cell(buf: &crate::text::Buffer, end: usize) -> usize {
    prev_in_line(buf, end).unwrap_or(end)
}

fn clamp_boundary(buf: &crate::text::Buffer, mut at: usize) -> usize {
    while at > 0 && !buf.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// 가로 위치 `want`를 덮는 글자의 시작 (줄 끝을 넘으면 마지막 글자).
fn byte_covering(text: &str, want: usize) -> usize {
    let mut last = 0;
    for (s, _, x, w) in clusters(text) {
        if x + w > want {
            return s;
        }
        last = s;
    }
    last
}

/// 가로 위치 `want`에 넣을 자리: 그 위치에서 시작하거나 덮는 글자의 시작, 줄 끝이면 줄 끝.
fn byte_covering_exact(text: &str, want: usize) -> usize {
    for (s, _, x, w) in clusters(text) {
        if x + w > want {
            return s;
        }
    }
    text.len()
}

fn find_in_line(
    buf: &crate::text::Buffer,
    from: usize,
    f: Find,
    c: char,
    n: usize,
    repeat: bool,
) -> Option<(usize, Kind)> {
    let line = line_of(buf, from);
    let r = content(buf, line);
    let t = buf.slice(r.clone());
    let cells = text::cells(&t);
    // 줄 끝(여러 커서일 때 생긴다)이면 마지막 글자에서 찾는다.
    let i = text::cell_index(&cells, from.min(r.end) - r.start).min(cells.len().saturating_sub(1));
    let mut found = 0;
    if f.forward {
        let skip = if f.till && repeat { 2 } else { 1 };
        for k in i + skip..cells.len() {
            if cells[k].2 == c {
                found += 1;
                if found == n {
                    let k = if f.till { k - 1 } else { k };
                    return Some((r.start + cells[k].0, Kind::Inclusive));
                }
            }
        }
    } else {
        let skip = if f.till && repeat { 2 } else { 1 };
        for k in (0..i.saturating_sub(skip - 1)).rev() {
            if k >= i {
                continue;
            }
            if cells[k].2 == c {
                found += 1;
                if found == n {
                    let k = if f.till { k + 1 } else { k };
                    return Some((r.start + cells[k].0, Kind::Exclusive));
                }
            }
        }
    }
    None
}

fn toggle_case(t: &str) -> String {
    t.chars()
        .flat_map(|c| {
            if c.is_lowercase() {
                c.to_uppercase().collect::<Vec<_>>()
            } else if c.is_uppercase() {
                c.to_lowercase().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

fn key_name(k: Key) -> String {
    match k {
        Key::Char(c) => c.to_string(),
        Key::Ctrl(c) => format!("^{}", c.to_ascii_uppercase()),
        Key::Esc => "<Esc>".into(),
        Key::Enter => "<CR>".into(),
        Key::Backspace => "<BS>".into(),
        Key::Tab => "<Tab>".into(),
        Key::Delete => "<Del>".into(),
        Key::Insert => "<Insert>".into(),
        Key::Left => "<Left>".into(),
        Key::Right => "<Right>".into(),
        Key::Up => "<Up>".into(),
        Key::Down => "<Down>".into(),
        Key::Home => "<Home>".into(),
        Key::End => "<End>".into(),
        Key::PageUp => "<PageUp>".into(),
        Key::PageDown => "<PageDown>".into(),
    }
}

#[cfg(test)]
mod tests;
