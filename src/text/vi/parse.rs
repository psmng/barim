//! vi 노멀·비주얼 모드 키 해석.
//!
//! 누른 키를 모아 두었다가 키가 들어올 때마다 처음부터 다시 해석한다.
//! 덜 들어왔으면 [`Parse::Incomplete`], 말이 안 되면 [`Parse::Invalid`],
//! 명령 하나가 끝났으면 [`Parse::Done`].

use super::Key;

/// 이동. 횟수는 [`Command`]에 따로 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    /// w / W
    WordForward(bool),
    /// b / B
    WordBack(bool),
    /// e / E
    WordEnd(bool),
    /// ge / gE
    WordEndBack(bool),
    /// 0
    LineStart,
    /// ^
    FirstNonBlank,
    /// $
    LineEnd,
    /// g_
    LastNonBlank,
    /// |
    Column,
    /// G (횟수 = 줄 번호, 없으면 마지막 줄)
    GotoLine,
    /// gg (횟수 = 줄 번호, 없으면 첫 줄)
    FirstLine,
    /// f F t T
    Find(Find, char),
    /// ; (false) , (true)
    RepeatFind(bool),
    /// %
    MatchPair,
    /// } {
    ParagraphForward,
    ParagraphBack,
    /// H M L
    ScreenTop,
    ScreenMiddle,
    ScreenBottom,
    /// + Enter / -
    NextLineStart,
    PrevLineStart,
    /// n (false) N (true)
    SearchNext(bool),
    /// * (true) # (false)
    SearchWord(bool),
    /// 'a (줄) / `a (정확한 자리)
    Mark(char, bool),
    /// Ctrl-d Ctrl-u Ctrl-f Ctrl-b
    HalfPageDown,
    HalfPageUp,
    PageDown,
    PageUp,
}

/// f F t T 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Find {
    pub forward: bool,
    /// t/T: 글자 바로 앞(뒤)까지.
    pub till: bool,
}

/// 연산자.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Delete,
    Change,
    Yank,
    Indent,
    Outdent,
    ToggleCase,
    Lower,
    Upper,
}

/// 텍스트 객체 (iw, a" 등).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Object {
    /// i (false) / a (true)
    pub around: bool,
    pub kind: ObjectKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    /// w (false) / W (true)
    Word(bool),
    Quote(char),
    /// 여는 괄호, 닫는 괄호
    Bracket(char, char),
    Paragraph,
}

/// 연산자가 다룰 곳.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Motion(Motion),
    Object(Object),
    /// dd, cc, yy, >> 처럼 연산자를 두 번: 지금 줄부터 횟수만큼.
    Lines,
}

/// 입력 모드로 들어가는 자리.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertAt {
    /// i
    Cursor,
    /// a
    After,
    /// I
    LineStart,
    /// A
    LineEnd,
    /// o
    Below,
    /// O
    Above,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualKind {
    Char,
    Line,
    Block,
}

/// 화면 위치 맞추기 (zz zt zb).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollTo {
    Center,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Move(Motion),
    Operate(Op, Target),
    /// x
    DeleteChar,
    /// X
    DeleteCharBefore,
    /// D
    DeleteToEnd,
    /// C
    ChangeToEnd,
    /// Y
    YankLine,
    /// s
    Substitute,
    /// S
    SubstituteLine,
    /// r{c}
    Replace(char),
    /// ~
    ToggleCaseChar,
    /// J (true) / gJ (false)
    Join(bool),
    /// p (false) / P (true)
    Put(bool),
    Undo,
    Redo,
    /// .
    Repeat,
    Insert(InsertAt),
    Visual(VisualKind),
    /// gv
    Reselect,
    /// & : 마지막 :s를 이 줄에 다시
    RepeatSubstitute,
    /// : / ?
    CommandLine(char),
    /// m{c}
    SetMark(char),
    Scroll(ScrollTo),
    /// Ctrl-e (1) / Ctrl-y (-1)
    ScrollLines(isize),
    /// ZZ
    SaveClose,
    /// ZQ
    ForceClose,
    // 비주얼 모드 전용
    /// o: 선택의 반대쪽 끝으로
    SwapEnds,
    /// 비주얼에서 연산자 바로 적용 (d y c > < ~ u U), 줄 단위면 true (D X Y C S R).
    VisualOp(Op, bool),
    /// 비주얼에서 텍스트 객체로 선택 넓히기
    Select(Object),
    /// 비주얼 I (false) / A (true)
    VisualInsert(bool),
    Escape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    pub register: Option<char>,
    pub count: Option<usize>,
    pub action: Action,
}

impl Command {
    pub fn count(&self) -> usize {
        self.count.unwrap_or(1)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parse {
    Incomplete,
    Invalid,
    Done(Command),
}

/// 레지스터 이름으로 쓸 수 있는 글자.
pub fn is_register(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '"' | '-' | '_' | '+' | '*' | '.' | '/')
}

/// 앞에서부터 횟수를 읽는다. 0으로 시작하면 횟수가 아니다 (0은 줄 처음 이동).
fn count(keys: &[Key]) -> (Option<usize>, usize) {
    let mut n: Option<usize> = None;
    let mut used = 0;
    for key in keys {
        match key {
            Key::Char(c @ '0'..='9') if n.is_some() || *c != '0' => {
                let d = *c as usize - '0' as usize;
                n = Some(
                    n.unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(d)
                        .min(999_999),
                );
                used += 1;
            }
            _ => break,
        }
    }
    (n, used)
}

/// 횟수 둘(연산자 앞, 뒤)을 곱한다.
fn times(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(1).saturating_mul(b.unwrap_or(1)).min(999_999)),
    }
}

enum MotionParse {
    Incomplete,
    Invalid,
    Done(Motion, usize),
}

fn motion(keys: &[Key]) -> MotionParse {
    use Motion::*;
    let Some(&key) = keys.first() else {
        return MotionParse::Incomplete;
    };
    let arg = |f: fn(char) -> Motion| match keys.get(1) {
        None => MotionParse::Incomplete,
        Some(Key::Char(c)) => MotionParse::Done(f(*c), 2),
        Some(_) => MotionParse::Invalid,
    };
    let m = match key {
        Key::Char('h') | Key::Left | Key::Backspace | Key::Ctrl('h') => Left,
        Key::Char('l') | Key::Right | Key::Char(' ') => Right,
        Key::Char('j') | Key::Down | Key::Ctrl('j') | Key::Ctrl('n') => Down,
        Key::Char('k') | Key::Up | Key::Ctrl('p') => Up,
        Key::Char('w') => WordForward(false),
        Key::Char('W') => WordForward(true),
        Key::Char('b') => WordBack(false),
        Key::Char('B') => WordBack(true),
        Key::Char('e') => WordEnd(false),
        Key::Char('E') => WordEnd(true),
        Key::Char('0') | Key::Home => LineStart,
        Key::Char('^') => FirstNonBlank,
        Key::Char('$') | Key::End => LineEnd,
        Key::Char('|') => Column,
        Key::Char('G') => GotoLine,
        Key::Char('%') => MatchPair,
        Key::Char('}') => ParagraphForward,
        Key::Char('{') => ParagraphBack,
        Key::Char('H') => ScreenTop,
        Key::Char('M') => ScreenMiddle,
        Key::Char('L') => ScreenBottom,
        Key::Char('+') | Key::Enter | Key::Ctrl('m') => NextLineStart,
        Key::Char('-') => PrevLineStart,
        Key::Char('n') => SearchNext(false),
        Key::Char('N') => SearchNext(true),
        Key::Char('*') => SearchWord(true),
        Key::Char('#') => SearchWord(false),
        Key::Char(';') => RepeatFind(false),
        Key::Char(',') => RepeatFind(true),
        Key::Ctrl('d') => HalfPageDown,
        Key::Ctrl('u') => HalfPageUp,
        Key::Ctrl('f') | Key::PageDown => PageDown,
        Key::Ctrl('b') | Key::PageUp => PageUp,
        Key::Char('f') => {
            return arg(|c| {
                Find(
                    self::Find {
                        forward: true,
                        till: false,
                    },
                    c,
                )
            });
        }
        Key::Char('F') => {
            return arg(|c| {
                Find(
                    self::Find {
                        forward: false,
                        till: false,
                    },
                    c,
                )
            });
        }
        Key::Char('t') => {
            return arg(|c| {
                Find(
                    self::Find {
                        forward: true,
                        till: true,
                    },
                    c,
                )
            });
        }
        Key::Char('T') => {
            return arg(|c| {
                Find(
                    self::Find {
                        forward: false,
                        till: true,
                    },
                    c,
                )
            });
        }
        Key::Char('\'') => return arg(|c| Mark(c, false)),
        Key::Char('`') => return arg(|c| Mark(c, true)),
        Key::Char('g') => {
            return match keys.get(1) {
                None => MotionParse::Incomplete,
                Some(Key::Char('g')) => MotionParse::Done(FirstLine, 2),
                Some(Key::Char('e')) => MotionParse::Done(WordEndBack(false), 2),
                Some(Key::Char('E')) => MotionParse::Done(WordEndBack(true), 2),
                Some(Key::Char('_')) => MotionParse::Done(LastNonBlank, 2),
                Some(Key::Char('j')) | Some(Key::Down) => MotionParse::Done(Down, 2),
                Some(Key::Char('k')) | Some(Key::Up) => MotionParse::Done(Up, 2),
                Some(Key::Char('0')) => MotionParse::Done(LineStart, 2),
                Some(Key::Char('$')) => MotionParse::Done(LineEnd, 2),
                _ => MotionParse::Invalid,
            };
        }
        _ => return MotionParse::Invalid,
    };
    MotionParse::Done(m, 1)
}

/// i/a 다음 글자로 텍스트 객체.
fn object(around: bool, key: Option<&Key>) -> Option<Option<Object>> {
    let Some(key) = key else {
        return Some(None);
    };
    let kind = match key {
        Key::Char('w') => ObjectKind::Word(false),
        Key::Char('W') => ObjectKind::Word(true),
        Key::Char(c @ ('"' | '\'' | '`')) => ObjectKind::Quote(*c),
        Key::Char('(' | ')' | 'b') => ObjectKind::Bracket('(', ')'),
        Key::Char('{' | '}' | 'B') => ObjectKind::Bracket('{', '}'),
        Key::Char('[' | ']') => ObjectKind::Bracket('[', ']'),
        Key::Char('<' | '>') => ObjectKind::Bracket('<', '>'),
        Key::Char('p') => ObjectKind::Paragraph,
        _ => return None,
    };
    Some(Some(Object { around, kind }))
}

/// 노멀 모드 키 묶음을 해석한다. `visual`이면 비주얼 모드 규칙.
pub fn parse(keys: &[Key], visual: bool) -> Parse {
    let mut i = 0;
    let mut register = None;
    if keys.first() == Some(&Key::Char('"')) {
        match keys.get(1) {
            None => return Parse::Incomplete,
            Some(Key::Char(c)) if is_register(*c) => {
                register = Some(*c);
                i = 2;
            }
            _ => return Parse::Invalid,
        }
    }
    let (count1, used) = count(&keys[i..]);
    i += used;
    let Some(&key) = keys.get(i) else {
        return Parse::Incomplete;
    };
    let done = |action| {
        Parse::Done(Command {
            register,
            count: count1,
            action,
        })
    };
    let rest = &keys[i + 1..];

    if visual {
        let action = match key {
            Key::Char('d' | 'x') | Key::Delete => Some(Action::VisualOp(Op::Delete, false)),
            Key::Char('X' | 'D') => Some(Action::VisualOp(Op::Delete, true)),
            Key::Char('y') => Some(Action::VisualOp(Op::Yank, false)),
            Key::Char('Y') => Some(Action::VisualOp(Op::Yank, true)),
            Key::Char('c' | 's') => Some(Action::VisualOp(Op::Change, false)),
            Key::Char('C' | 'S' | 'R') => Some(Action::VisualOp(Op::Change, true)),
            Key::Char('>') => Some(Action::VisualOp(Op::Indent, true)),
            Key::Char('<') => Some(Action::VisualOp(Op::Outdent, true)),
            Key::Char('~') => Some(Action::VisualOp(Op::ToggleCase, false)),
            Key::Char('u') => Some(Action::VisualOp(Op::Lower, false)),
            Key::Char('U') => Some(Action::VisualOp(Op::Upper, false)),
            Key::Char('J') => Some(Action::Join(true)),
            Key::Char('p') => Some(Action::Put(false)),
            Key::Char('P') => Some(Action::Put(true)),
            Key::Char('o' | 'O') => Some(Action::SwapEnds),
            Key::Char('I') => Some(Action::VisualInsert(false)),
            Key::Char('A') => Some(Action::VisualInsert(true)),
            Key::Char(':') => Some(Action::CommandLine(':')),
            Key::Char('v') => Some(Action::Visual(VisualKind::Char)),
            Key::Char('V') => Some(Action::Visual(VisualKind::Line)),
            Key::Ctrl('v') => Some(Action::Visual(VisualKind::Block)),
            Key::Esc | Key::Ctrl('c') | Key::Ctrl('[') => Some(Action::Escape),
            Key::Char('r') => {
                return match rest.first() {
                    None => Parse::Incomplete,
                    Some(Key::Char(c)) => done(Action::Replace(*c)),
                    Some(Key::Enter) => done(Action::Replace('\n')),
                    _ => Parse::Invalid,
                };
            }
            Key::Char(c @ ('i' | 'a')) => {
                return match object(c == 'a', rest.first()) {
                    None => Parse::Invalid,
                    Some(None) => Parse::Incomplete,
                    Some(Some(obj)) => done(Action::Select(obj)),
                };
            }
            Key::Char('g') if rest.first() == Some(&Key::Char('J')) => Some(Action::Join(false)),
            _ => None,
        };
        if let Some(action) = action {
            if matches!(action, Action::Join(false)) && rest.len() > 1 {
                return Parse::Invalid;
            }
            return done(action);
        }
        // 나머지는 이동.
        return match motion(&keys[i..]) {
            MotionParse::Incomplete => Parse::Incomplete,
            MotionParse::Invalid => Parse::Invalid,
            MotionParse::Done(m, _) => done(Action::Move(m)),
        };
    }

    // 연산자: d c y > < g~ gu gU
    let (op, op_len) = match (key, rest.first()) {
        (Key::Char('d'), _) => (Some(Op::Delete), 1),
        (Key::Char('c'), _) => (Some(Op::Change), 1),
        (Key::Char('y'), _) => (Some(Op::Yank), 1),
        (Key::Char('>'), _) => (Some(Op::Indent), 1),
        (Key::Char('<'), _) => (Some(Op::Outdent), 1),
        (Key::Char('g'), Some(Key::Char('~'))) => (Some(Op::ToggleCase), 2),
        (Key::Char('g'), Some(Key::Char('u'))) => (Some(Op::Lower), 2),
        (Key::Char('g'), Some(Key::Char('U'))) => (Some(Op::Upper), 2),
        _ => (None, 0),
    };
    if let Some(op) = op {
        let after = &keys[i + op_len..];
        let (count2, used) = count(after);
        let after = &after[used..];
        let count = times(count1, count2);
        let operate = |target| {
            Parse::Done(Command {
                register,
                count,
                action: Action::Operate(op, target),
            })
        };
        let Some(&next) = after.first() else {
            return Parse::Incomplete;
        };
        // 두 번: dd, cc, yy, >>, <<, g~~, guu, gUU (g~g~ 등도)
        let doubled = match op {
            Op::Delete => next == Key::Char('d'),
            Op::Change => next == Key::Char('c'),
            Op::Yank => next == Key::Char('y'),
            Op::Indent => next == Key::Char('>'),
            Op::Outdent => next == Key::Char('<'),
            Op::ToggleCase => next == Key::Char('~'),
            Op::Lower => next == Key::Char('u'),
            Op::Upper => next == Key::Char('U'),
        };
        if doubled {
            return if after.len() == 1 {
                operate(Target::Lines)
            } else {
                Parse::Invalid
            };
        }
        if matches!(op, Op::ToggleCase | Op::Lower | Op::Upper) && next == Key::Char('g') {
            let second = match op {
                Op::ToggleCase => '~',
                Op::Lower => 'u',
                _ => 'U',
            };
            match after.get(1) {
                None => return Parse::Incomplete,
                Some(Key::Char(c)) if *c == second => {
                    return if after.len() == 2 {
                        operate(Target::Lines)
                    } else {
                        Parse::Invalid
                    };
                }
                _ => {}
            }
        }
        if let Key::Char(c @ ('i' | 'a')) = next {
            return match object(c == 'a', after.get(1)) {
                None => Parse::Invalid,
                Some(None) => Parse::Incomplete,
                Some(Some(obj)) if after.len() == 2 => operate(Target::Object(obj)),
                Some(Some(_)) => Parse::Invalid,
            };
        }
        if matches!(next, Key::Esc | Key::Ctrl('c') | Key::Ctrl('[')) {
            return Parse::Invalid;
        }
        return match motion(after) {
            MotionParse::Incomplete => Parse::Incomplete,
            MotionParse::Invalid => Parse::Invalid,
            MotionParse::Done(m, used) if used == after.len() => operate(Target::Motion(m)),
            MotionParse::Done(..) => Parse::Invalid,
        };
    }

    let simple = match key {
        Key::Char('x') | Key::Delete => Some(Action::DeleteChar),
        Key::Char('X') => Some(Action::DeleteCharBefore),
        Key::Char('D') => Some(Action::DeleteToEnd),
        Key::Char('C') => Some(Action::ChangeToEnd),
        Key::Char('Y') => Some(Action::YankLine),
        Key::Char('s') => Some(Action::Substitute),
        Key::Char('S') => Some(Action::SubstituteLine),
        Key::Char('~') => Some(Action::ToggleCaseChar),
        Key::Char('&') => Some(Action::RepeatSubstitute),
        Key::Char('J') => Some(Action::Join(true)),
        Key::Char('p') => Some(Action::Put(false)),
        Key::Char('P') => Some(Action::Put(true)),
        Key::Char('u') => Some(Action::Undo),
        Key::Ctrl('r') => Some(Action::Redo),
        Key::Char('.') => Some(Action::Repeat),
        Key::Char('i') | Key::Insert => Some(Action::Insert(InsertAt::Cursor)),
        Key::Char('a') => Some(Action::Insert(InsertAt::After)),
        Key::Char('I') => Some(Action::Insert(InsertAt::LineStart)),
        Key::Char('A') => Some(Action::Insert(InsertAt::LineEnd)),
        Key::Char('o') => Some(Action::Insert(InsertAt::Below)),
        Key::Char('O') => Some(Action::Insert(InsertAt::Above)),
        Key::Char('v') => Some(Action::Visual(VisualKind::Char)),
        Key::Char('V') => Some(Action::Visual(VisualKind::Line)),
        Key::Ctrl('v') => Some(Action::Visual(VisualKind::Block)),
        Key::Char(c @ (':' | '/' | '?')) => Some(Action::CommandLine(c)),
        Key::Ctrl('e') => Some(Action::ScrollLines(1)),
        Key::Ctrl('y') => Some(Action::ScrollLines(-1)),
        Key::Esc | Key::Ctrl('c') | Key::Ctrl('[') => Some(Action::Escape),
        _ => None,
    };
    if let Some(action) = simple {
        return done(action);
    }
    let with_arg = |f: fn(char) -> Action| match rest.first() {
        None => Parse::Incomplete,
        Some(Key::Char(c)) if rest.len() == 1 => done(f(*c)),
        _ => Parse::Invalid,
    };
    match key {
        Key::Char('r') => {
            return match rest.first() {
                None => Parse::Incomplete,
                Some(Key::Char(c)) => done(Action::Replace(*c)),
                Some(Key::Enter) => done(Action::Replace('\n')),
                _ => Parse::Invalid,
            };
        }
        Key::Char('m') => return with_arg(Action::SetMark),
        Key::Char('z') => {
            return match rest.first() {
                None => Parse::Incomplete,
                Some(Key::Char('z' | '.')) => done(Action::Scroll(ScrollTo::Center)),
                Some(Key::Char('t') | Key::Enter) => done(Action::Scroll(ScrollTo::Top)),
                Some(Key::Char('b' | '-')) => done(Action::Scroll(ScrollTo::Bottom)),
                _ => Parse::Invalid,
            };
        }
        Key::Char('Z') => {
            return match rest.first() {
                None => Parse::Incomplete,
                Some(Key::Char('Z')) => done(Action::SaveClose),
                Some(Key::Char('Q')) => done(Action::ForceClose),
                _ => Parse::Invalid,
            };
        }
        Key::Char('g') => match rest.first() {
            None => return Parse::Incomplete,
            Some(Key::Char('J')) => return done(Action::Join(false)),
            Some(Key::Char('v')) => return done(Action::Reselect),
            Some(Key::Char('I')) => return done(Action::Insert(InsertAt::Cursor)),
            _ => {}
        },
        _ => {}
    }
    match motion(&keys[i..]) {
        MotionParse::Incomplete => Parse::Incomplete,
        MotionParse::Invalid => Parse::Invalid,
        MotionParse::Done(m, used) if i + used == keys.len() => done(Action::Move(m)),
        MotionParse::Done(..) => Parse::Invalid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(s: &str) -> Vec<Key> {
        s.chars().map(Key::Char).collect()
    }

    fn cmd(s: &str) -> Command {
        match parse(&keys(s), false) {
            Parse::Done(c) => c,
            other => panic!("{s}: {other:?}"),
        }
    }

    #[test]
    fn counts_registers_operators_and_motions() {
        assert_eq!(parse(&keys("2"), false), Parse::Incomplete);
        assert_eq!(parse(&keys("d"), false), Parse::Incomplete);
        assert_eq!(parse(&keys("d2"), false), Parse::Incomplete);
        let c = cmd("\"a3d2w");
        assert_eq!(c.register, Some('a'));
        assert_eq!(c.count, Some(6));
        assert_eq!(
            c.action,
            Action::Operate(Op::Delete, Target::Motion(Motion::WordForward(false)))
        );
        assert_eq!(cmd("dd").action, Action::Operate(Op::Delete, Target::Lines));
        assert_eq!(cmd("gUU").action, Action::Operate(Op::Upper, Target::Lines));
        assert_eq!(
            cmd("gUgU").action,
            Action::Operate(Op::Upper, Target::Lines)
        );
        assert_eq!(cmd("0").action, Action::Move(Motion::LineStart));
        assert_eq!(cmd("10j").count, Some(10));
        assert_eq!(
            cmd("ci\"").action,
            Action::Operate(
                Op::Change,
                Target::Object(Object {
                    around: false,
                    kind: ObjectKind::Quote('"')
                })
            )
        );
        assert_eq!(
            cmd("dt)").action,
            Action::Operate(
                Op::Delete,
                Target::Motion(Motion::Find(
                    Find {
                        forward: true,
                        till: true
                    },
                    ')'
                ))
            )
        );
        assert_eq!(cmd("gg").action, Action::Move(Motion::FirstLine));
        assert_eq!(cmd("ZZ").action, Action::SaveClose);
        assert_eq!(cmd("ra").action, Action::Replace('a'));
        assert_eq!(parse(&keys("dz"), false), Parse::Invalid);
        assert_eq!(parse(&keys("q"), false), Parse::Invalid);
        assert_eq!(parse(&keys("\"!"), false), Parse::Invalid);
    }

    #[test]
    fn visual_keys() {
        let v = |s: &str| match parse(&keys(s), true) {
            Parse::Done(c) => c.action,
            other => panic!("{s}: {other:?}"),
        };
        assert_eq!(v("d"), Action::VisualOp(Op::Delete, false));
        assert_eq!(v("Y"), Action::VisualOp(Op::Yank, true));
        assert_eq!(v("j"), Action::Move(Motion::Down));
        assert_eq!(
            v("iw"),
            Action::Select(Object {
                around: false,
                kind: ObjectKind::Word(false)
            })
        );
        assert_eq!(v("o"), Action::SwapEnds);
    }
}
