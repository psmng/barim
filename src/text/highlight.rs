//! 가벼운 구문 강조. 언어마다 작은 규칙표(주석, 문자열, 키워드)만 두고
//! 한 줄씩 훑는다. 정규식도, 외부 문법 파일도 쓰지 않는다.
//!
//! 여러 줄에 걸친 주석·문자열 때문에 줄을 칠하려면 그 줄이 시작할 때의 상태가
//! 필요하다. [`Highlighter`]는 64줄마다 상태를 기억해 두고, 화면에 보이는 줄을
//! 칠할 때 가장 가까운 앞 기억점부터 훑는다. 편집하면 그 줄 뒤의 기억만 버린다.

use std::ops::Range;
use std::path::Path;

use super::Buffer;
use super::layout::snap_forward;

/// 칠하는 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Keyword,
    String,
    Comment,
    Number,
}

/// 줄 안 바이트 구간과 그 종류.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub kind: Kind,
}

/// 줄이 시작(끝)할 때 열려 있는 것.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    #[default]
    Normal,
    /// 블록 주석 안 (중첩 깊이).
    Comment(u8),
    /// 여러 줄 문자열 안 (`Syntax::strings` 번호).
    Str(u8),
}

pub struct StrRule {
    pub open: &'static str,
    pub close: &'static str,
    /// 백슬래시로 다음 글자를 건너뛰는지.
    pub escape: bool,
    /// 줄을 넘어 이어지는지.
    pub multiline: bool,
    /// 글자 하나짜리 ('a', '\n'): 가까이에서 닫혀야 문자열로 본다 (Rust의 'a 수명 구분).
    pub short: bool,
}

pub struct Syntax {
    pub name: &'static str,
    extensions: &'static [&'static str],
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    nested_comments: bool,
    strings: &'static [StrRule],
    keywords: &'static [&'static str],
    /// 키워드 대소문자 무시 (SQL).
    ignore_case: bool,
    /// 줄 주석이 줄 처음이나 공백 뒤에서만 시작한다 (셸의 `$#`, `${a#b}`, YAML의 `a#b`).
    comment_after_space: bool,
}

/// 이보다 긴 줄은 칠하지 않는다 (한 줄짜리 수 MB 파일에서 멈추지 않게).
const MAX_LINE: usize = 64 * 1024;
/// 상태 기억 간격 (줄).
const STRIDE: usize = 64;

impl Syntax {
    /// 화면에 보일 이름 (지금 언어로).
    pub fn label(&self) -> &'static str {
        match self.name {
            "셸" => crate::tr!("셸", "Shell"),
            name => name,
        }
    }

    /// 줄 주석 표시 (주석 토글용). 없으면 None.
    pub fn line_comment(&self) -> Option<&'static str> {
        self.line_comments.first().copied()
    }

    /// 파일 이름(확장자)으로 언어를 고른다.
    pub fn for_path(path: &Path) -> Option<&'static Syntax> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        SYNTAXES
            .iter()
            .find(|s| s.extensions.contains(&ext.as_str()))
    }

    /// 주석이나 문자열이 이 바이트로 시작할 수 있는지.
    fn opens_with(&self, b: u8) -> bool {
        let first = |s: &str| s.as_bytes().first() == Some(&b);
        self.line_comments.iter().any(|c| first(c))
            || self.block_comment.is_some_and(|(open, _)| first(open))
            || self.strings.iter().any(|r| first(r.open))
    }

    fn is_keyword(&self, word: &str) -> bool {
        if self.ignore_case {
            self.keywords.iter().any(|k| k.eq_ignore_ascii_case(word))
        } else {
            self.keywords.contains(&word)
        }
    }

    /// 한 줄을 칠한다. `state`는 줄이 시작할 때의 상태, 돌려주는 상태는 줄 끝의 상태.
    pub fn line(&self, line: &str, state: State) -> (Vec<Span>, State) {
        let bytes = line.as_bytes();
        let mut spans = Vec::new();
        let mut state = state;
        let mut i = 0;
        loop {
            // 앞 줄에서 이어진 주석·문자열을 마저 닫는다.
            match state {
                State::Comment(depth) => {
                    let (end, depth) = self.scan_comment(line, i, depth);
                    push(&mut spans, i..end, Kind::Comment);
                    i = end;
                    if depth > 0 {
                        return (spans, State::Comment(depth));
                    }
                    state = State::Normal;
                }
                State::Str(n) => {
                    let rule = &self.strings[usize::from(n)];
                    let (end, closed) = scan_string(line, i, rule);
                    push(&mut spans, i..end, Kind::String);
                    i = end;
                    if !closed {
                        let next = if rule.multiline { state } else { State::Normal };
                        return (spans, next);
                    }
                    state = State::Normal;
                }
                State::Normal => {}
            }
            if i >= bytes.len() {
                return (spans, State::Normal);
            }
            // 빠른 길: 공백·기호처럼 아무것도 시작하지 않는 ASCII는 바로 넘긴다.
            let b = bytes[i];
            if b < 0x80 && !b.is_ascii_alphanumeric() && b != b'_' && !self.opens_with(b) {
                i += 1;
                continue;
            }
            let rest = &line[i..];

            let comment_ok =
                !self.comment_after_space || i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b';');
            if comment_ok && self.line_comments.iter().any(|c| rest.starts_with(c)) {
                push(&mut spans, i..line.len(), Kind::Comment);
                return (spans, State::Normal);
            }
            if let Some((open, _)) = self.block_comment
                && rest.starts_with(open)
            {
                let (end, depth) = self.scan_comment(line, i + open.len(), 1);
                push(&mut spans, i..end, Kind::Comment);
                if depth > 0 {
                    return (spans, State::Comment(depth));
                }
                i = end;
                continue;
            }
            if let Some((n, rule)) = self
                .strings
                .iter()
                .enumerate()
                .find(|(_, r)| rest.starts_with(r.open))
            {
                let body = i + rule.open.len();
                let (end, closed) = scan_string(line, body, rule);
                if rule.short && !is_char_literal(&line[body..], rule.close) {
                    // 'a, 'static 같은 수명 표시: 따옴표와 이름을 칠하지 않고 넘긴다.
                    i = body + word_len(&line[body..], |c| c.is_alphanumeric() || c == '_');
                    continue;
                }
                push(&mut spans, i..end, Kind::String);
                if !closed {
                    let next = if rule.multiline {
                        State::Str(n as u8)
                    } else {
                        State::Normal
                    };
                    return (spans, next);
                }
                i = end;
                continue;
            }

            let c = rest.chars().next().expect("줄 끝이 아니다");
            if c.is_ascii_digit() {
                let end = i + word_len(rest, |c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
                push(&mut spans, i..end, Kind::Number);
                i = end;
            } else if c.is_alphabetic() || c == '_' {
                let end = i + word_len(rest, |c| c.is_alphanumeric() || c == '_');
                if self.is_keyword(&line[i..end]) {
                    push(&mut spans, i..end, Kind::Keyword);
                }
                i = end;
            } else {
                i += c.len_utf8();
            }
        }
    }

    /// `from`부터 블록 주석 끝을 찾는다. (끝난 위치, 남은 깊이) — 깊이 0이면 닫혔다.
    fn scan_comment(&self, line: &str, from: usize, depth: u8) -> (usize, u8) {
        let (open, close) = self.block_comment.expect("블록 주석이 있는 언어");
        let mut depth = depth;
        let mut i = from;
        while i < line.len() {
            let rest = &line[i..];
            if rest.starts_with(close) {
                depth -= 1;
                i += close.len();
                if depth == 0 {
                    return (i, 0);
                }
            } else if self.nested_comments && rest.starts_with(open) {
                depth = depth.saturating_add(1);
                i += open.len();
            } else {
                i += rest.chars().next().map_or(1, char::len_utf8);
            }
        }
        (line.len(), depth)
    }
}

/// 문자열 본문을 `from`부터 훑는다. (끝난 위치, 닫혔는지).
fn scan_string(line: &str, from: usize, rule: &StrRule) -> (usize, bool) {
    let mut i = from;
    while i < line.len() {
        let rest = &line[i..];
        if rule.escape && rest.starts_with('\\') {
            i += 1;
            i += line[i..].chars().next().map_or(0, char::len_utf8);
        } else if rest.starts_with(rule.close) {
            return (i + rule.close.len(), true);
        } else {
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    (line.len(), false)
}

/// 글자 하나짜리 리터럴인지: 'a', '한', '\n', '\u{1F600}', '\''.
fn is_char_literal(body: &str, close: &str) -> bool {
    let mut chars = body.chars();
    match chars.next() {
        Some('\\') => {
            // 이스케이프: 닫는 따옴표가 가까이 있어야 한다.
            let rest = &body[1..];
            let skip = rest.chars().next().map_or(0, char::len_utf8);
            rest[skip..].find(close).is_some_and(|at| at <= 10)
        }
        Some(c) => body[c.len_utf8()..].starts_with(close),
        None => false,
    }
}

fn word_len(s: &str, part: impl Fn(char) -> bool) -> usize {
    s.char_indices()
        .find(|&(_, c)| !part(c))
        .map_or(s.len(), |(i, _)| i)
}

/// 색 구간 경계가 글자 묶음(1️⃣ = 1 + U+FE0F + U+20E3 등)을 나누지 않게 묶음 끝으로 민다.
/// 나뉘면 CoreText가 이모지로 그리지 못한다.
fn snap_spans(line: &str, mut spans: Vec<Span>) -> Vec<Span> {
    if line.is_ascii() {
        return spans;
    }
    for span in &mut spans {
        span.range = snap_forward(line, span.range.start)..snap_forward(line, span.range.end);
    }
    spans.retain(|s| !s.range.is_empty());
    spans
}

fn push(spans: &mut Vec<Span>, range: Range<usize>, kind: Kind) {
    if !range.is_empty() {
        spans.push(Span { range, kind });
    }
}

/// 문서 하나의 강조 상태 (줄 시작 상태 기억).
pub struct Highlighter {
    syntax: &'static Syntax,
    /// `checkpoints[k]`는 `k * STRIDE`번째 줄이 시작할 때의 상태.
    checkpoints: Vec<State>,
}

impl Highlighter {
    pub fn new(syntax: &'static Syntax) -> Self {
        Self {
            syntax,
            checkpoints: vec![State::Normal],
        }
    }

    pub fn syntax(&self) -> &'static Syntax {
        self.syntax
    }

    /// `line`번째 줄이나 그 뒤를 고쳤다. 그 뒤 줄들의 기억을 버린다.
    /// (줄이 시작할 때의 상태는 앞 줄들에만 달려 있다.)
    pub fn invalidate_from(&mut self, line: usize) {
        self.checkpoints.truncate(line / STRIDE + 1);
    }

    /// `lines` 범위의 줄들을 칠한다.
    pub fn spans(&mut self, buffer: &Buffer, lines: Range<usize>) -> Vec<Vec<Span>> {
        let end = lines.end.min(buffer.line_count());
        let start = lines.start.min(end);
        let k = (start / STRIDE).min(self.checkpoints.len() - 1);
        let mut state = self.checkpoints[k];
        let mut out = Vec::with_capacity(end - start);
        if end == 0 {
            return out;
        }
        // 기억점부터 보이는 줄 끝까지 한 번에 꺼내 줄로 나눈다
        // (줄마다 위치를 찾으면 큰 파일에서 느리다).
        let from = k * STRIDE;
        let text = buffer.slice(buffer.line_start(from)..buffer.line_range(end - 1).end);
        for (line, content) in (from..end).zip(text.split('\n')) {
            if line % STRIDE == 0 && line / STRIDE == self.checkpoints.len() {
                self.checkpoints.push(state);
            }
            let (spans, next) = if content.len() > MAX_LINE {
                (Vec::new(), state)
            } else {
                self.syntax.line(content, state)
            };
            state = next;
            if line >= start {
                out.push(snap_spans(content, spans));
            }
        }
        out
    }
}

const fn s(open: &'static str, close: &'static str, escape: bool, multiline: bool) -> StrRule {
    StrRule {
        open,
        close,
        escape,
        multiline,
        short: false,
    }
}

const CHAR: StrRule = StrRule {
    open: "'",
    close: "'",
    escape: true,
    multiline: false,
    short: true,
};

static SYNTAXES: &[Syntax] = &[
    Syntax {
        name: "Rust",
        extensions: &["rs"],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        nested_comments: true,
        strings: &[
            // 원시 문자열 (r"C:\", r#"say "hi""#): 이스케이프가 없다.
            s("r##\"", "\"##", false, true),
            s("r#\"", "\"#", false, true),
            s("br#\"", "\"#", false, true),
            s("br\"", "\"", false, true),
            s("r\"", "\"", false, true),
            s("\"", "\"", true, true),
            CHAR,
        ],
        keywords: &[
            "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
            "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod",
            "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
            "trait", "true", "type", "unsafe", "use", "where", "while",
        ],
        ignore_case: false,
        comment_after_space: false,
    },
    Syntax {
        name: "C/C++",
        extensions: &["c", "h", "cc", "cpp", "cxx", "hpp", "hh", "hxx", "m", "mm"],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        nested_comments: false,
        strings: &[s("\"", "\"", true, false), s("'", "'", true, false)],
        keywords: &[
            "auto",
            "bool",
            "break",
            "case",
            "catch",
            "char",
            "class",
            "const",
            "constexpr",
            "continue",
            "default",
            "define",
            "delete",
            "do",
            "double",
            "else",
            "endif",
            "enum",
            "extern",
            "false",
            "float",
            "for",
            "goto",
            "if",
            "ifdef",
            "ifndef",
            "include",
            "inline",
            "int",
            "long",
            "namespace",
            "new",
            "nullptr",
            "override",
            "pragma",
            "private",
            "protected",
            "public",
            "return",
            "short",
            "signed",
            "sizeof",
            "static",
            "struct",
            "switch",
            "template",
            "this",
            "throw",
            "true",
            "try",
            "typedef",
            "typename",
            "union",
            "unsigned",
            "using",
            "virtual",
            "void",
            "volatile",
            "while",
        ],
        ignore_case: false,
        comment_after_space: false,
    },
    Syntax {
        name: "JavaScript/TypeScript",
        extensions: &["js", "mjs", "cjs", "jsx", "ts", "tsx"],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        nested_comments: false,
        strings: &[
            s("\"", "\"", true, false),
            s("'", "'", true, false),
            s("`", "`", true, true),
        ],
        keywords: &[
            "as",
            "async",
            "await",
            "break",
            "case",
            "catch",
            "class",
            "const",
            "continue",
            "debugger",
            "default",
            "delete",
            "do",
            "else",
            "enum",
            "export",
            "extends",
            "false",
            "finally",
            "for",
            "from",
            "function",
            "if",
            "implements",
            "import",
            "in",
            "instanceof",
            "interface",
            "let",
            "new",
            "null",
            "of",
            "private",
            "protected",
            "public",
            "readonly",
            "return",
            "static",
            "super",
            "switch",
            "this",
            "throw",
            "true",
            "try",
            "type",
            "typeof",
            "undefined",
            "var",
            "void",
            "while",
            "with",
            "yield",
        ],
        ignore_case: false,
        comment_after_space: false,
    },
    Syntax {
        name: "Python",
        extensions: &["py", "pyw", "pyi"],
        line_comments: &["#"],
        block_comment: None,
        nested_comments: false,
        strings: &[
            s("\"\"\"", "\"\"\"", true, true),
            s("'''", "'''", true, true),
            s("\"", "\"", true, false),
            s("'", "'", true, false),
        ],
        keywords: &[
            "False", "None", "True", "and", "as", "assert", "async", "await", "break", "case",
            "class", "continue", "def", "del", "elif", "else", "except", "finally", "for", "from",
            "global", "if", "import", "in", "is", "lambda", "match", "nonlocal", "not", "or",
            "pass", "raise", "return", "self", "try", "while", "with", "yield",
        ],
        ignore_case: false,
        comment_after_space: false,
    },
    Syntax {
        name: "Go",
        extensions: &["go"],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        nested_comments: false,
        strings: &[
            s("\"", "\"", true, false),
            s("`", "`", false, true),
            s("'", "'", true, false),
        ],
        keywords: &[
            "break",
            "case",
            "chan",
            "const",
            "continue",
            "default",
            "defer",
            "else",
            "fallthrough",
            "false",
            "for",
            "func",
            "go",
            "goto",
            "if",
            "import",
            "interface",
            "iota",
            "map",
            "nil",
            "package",
            "range",
            "return",
            "select",
            "struct",
            "switch",
            "true",
            "type",
            "var",
        ],
        ignore_case: false,
        comment_after_space: false,
    },
    Syntax {
        name: "Java",
        extensions: &["java"],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        nested_comments: false,
        strings: &[
            s("\"\"\"", "\"\"\"", true, true),
            s("\"", "\"", true, false),
            s("'", "'", true, false),
        ],
        keywords: &[
            "abstract",
            "assert",
            "boolean",
            "break",
            "byte",
            "case",
            "catch",
            "char",
            "class",
            "const",
            "continue",
            "default",
            "do",
            "double",
            "else",
            "enum",
            "extends",
            "false",
            "final",
            "finally",
            "float",
            "for",
            "if",
            "implements",
            "import",
            "instanceof",
            "int",
            "interface",
            "long",
            "native",
            "new",
            "null",
            "package",
            "private",
            "protected",
            "public",
            "record",
            "return",
            "short",
            "static",
            "super",
            "switch",
            "synchronized",
            "this",
            "throw",
            "throws",
            "true",
            "try",
            "var",
            "void",
            "volatile",
            "while",
        ],
        ignore_case: false,
        comment_after_space: false,
    },
    Syntax {
        name: "셸",
        extensions: &["sh", "bash", "zsh"],
        line_comments: &["#"],
        block_comment: None,
        nested_comments: false,
        strings: &[s("\"", "\"", true, true), s("'", "'", false, true)],
        keywords: &[
            "break", "case", "continue", "do", "done", "echo", "elif", "else", "esac", "exit",
            "export", "fi", "for", "function", "if", "in", "local", "readonly", "return", "then",
            "until", "while",
        ],
        ignore_case: false,
        comment_after_space: true,
    },
    Syntax {
        name: "JSON",
        extensions: &["json", "jsonc"],
        line_comments: &["//"],
        block_comment: Some(("/*", "*/")),
        nested_comments: false,
        strings: &[s("\"", "\"", true, false)],
        keywords: &["false", "null", "true"],
        ignore_case: false,
        comment_after_space: false,
    },
    Syntax {
        name: "TOML/INI",
        extensions: &["toml", "ini", "cfg", "conf"],
        line_comments: &["#", ";"],
        block_comment: None,
        nested_comments: false,
        strings: &[
            s("\"\"\"", "\"\"\"", true, true),
            s("'''", "'''", false, true),
            s("\"", "\"", true, false),
            s("'", "'", false, false),
        ],
        keywords: &["false", "true"],
        ignore_case: false,
        comment_after_space: false,
    },
    Syntax {
        name: "YAML",
        extensions: &["yaml", "yml"],
        line_comments: &["#"],
        block_comment: None,
        nested_comments: false,
        strings: &[s("\"", "\"", true, false), s("'", "'", false, false)],
        keywords: &["false", "no", "null", "off", "on", "true", "yes"],
        ignore_case: false,
        comment_after_space: true,
    },
    Syntax {
        name: "SQL",
        extensions: &["sql"],
        line_comments: &["--"],
        block_comment: Some(("/*", "*/")),
        nested_comments: false,
        strings: &[s("'", "'", false, true), s("\"", "\"", false, false)],
        keywords: &[
            "all",
            "alter",
            "and",
            "as",
            "asc",
            "between",
            "by",
            "case",
            "create",
            "default",
            "delete",
            "desc",
            "distinct",
            "drop",
            "else",
            "end",
            "exists",
            "foreign",
            "from",
            "group",
            "having",
            "in",
            "index",
            "inner",
            "insert",
            "into",
            "is",
            "join",
            "key",
            "left",
            "like",
            "limit",
            "not",
            "null",
            "on",
            "or",
            "order",
            "outer",
            "primary",
            "references",
            "right",
            "select",
            "set",
            "table",
            "then",
            "union",
            "update",
            "values",
            "when",
            "where",
        ],
        ignore_case: true,
        comment_after_space: false,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn syntax(ext: &str) -> &'static Syntax {
        Syntax::for_path(Path::new(&format!("a.{ext}"))).unwrap()
    }

    /// 줄을 칠해 (글자, 종류) 목록으로.
    fn kinds<'a>(syntax: &Syntax, line: &'a str, state: State) -> (Vec<(&'a str, Kind)>, State) {
        let (spans, state) = syntax.line(line, state);
        let list = spans
            .iter()
            .map(|s| (&line[s.range.clone()], s.kind))
            .collect();
        (list, state)
    }

    #[test]
    fn picks_language_by_extension() {
        assert_eq!(syntax("rs").name, "Rust");
        assert_eq!(syntax("TSX").name, "JavaScript/TypeScript");
        assert!(Syntax::for_path(Path::new("a.txt")).is_none());
        assert!(Syntax::for_path(Path::new("Makefile")).is_none());
    }

    #[test]
    fn rust_line() {
        let (k, state) = kinds(syntax("rs"), "let x = 42; // 답 \"아님\"", State::Normal);
        use Kind::*;
        assert_eq!(
            k,
            [
                ("let", Keyword),
                ("42", Number),
                ("// 답 \"아님\"", Comment)
            ]
        );
        assert_eq!(state, State::Normal);
    }

    #[test]
    fn strings_with_escapes_and_lifetimes() {
        let rs = syntax("rs");
        let (k, _) = kinds(rs, r#"f("a\"b", 'c', '\n') where 'a: x"#, State::Normal);
        use Kind::*;
        assert_eq!(
            k,
            [
                (r#""a\"b""#, String),
                ("'c'", String),
                (r"'\n'", String),
                ("where", Keyword)
            ]
        );
    }

    #[test]
    fn block_comment_spans_lines_and_nests_in_rust() {
        let rs = syntax("rs");
        let (k, state) = kinds(rs, "a /* 하나 /* 둘", State::Normal);
        assert_eq!(k, [("/* 하나 /* 둘", Kind::Comment)]);
        assert_eq!(state, State::Comment(2));
        let (k, state) = kinds(rs, "*/ 아직 */ fn", state);
        assert_eq!(k, [("*/ 아직 */", Kind::Comment), ("fn", Kind::Keyword)]);
        assert_eq!(state, State::Normal);
        // C는 중첩하지 않는다.
        let (_, state) = kinds(syntax("c"), "/* a /* b */ int", State::Normal);
        assert_eq!(state, State::Normal);
    }

    #[test]
    fn rust_raw_strings_and_lifetimes() {
        let rs = syntax("rs");
        use Kind::*;
        let line = r##"a(r"C:\", r#"say "hi" now"#, b'x') fn"##;
        let (k, state) = kinds(rs, line, State::Normal);
        let expected = [
            (r#"r"C:\""#, String),
            (r###"r#"say "hi" now"#"###, String),
            ("'x'", String),
            ("fn", Keyword),
        ];
        assert_eq!(k, expected);
        assert_eq!(state, State::Normal);
        let line = r"fn f<'a, 'b>(x: &'a str) -> char { '\'' }";
        let (k, _) = kinds(rs, line, State::Normal);
        assert_eq!(k, [("fn", Keyword), (r"'\''", String)]);
        let (k, _) = kinds(rs, "x: &'static str", State::Normal);
        assert!(k.is_empty());
    }

    #[test]
    fn shell_hash_inside_words_is_not_a_comment() {
        let sh = syntax("sh");
        let (k, _) = kinds(sh, "echo $# ${name#x} # 진짜 주석", State::Normal);
        assert_eq!(k, [("echo", Kind::Keyword), ("# 진짜 주석", Kind::Comment)]);
        let (k, _) = kinds(sh, "ls;# 주석", State::Normal);
        assert_eq!(k, [("# 주석", Kind::Comment)]);
    }

    #[test]
    fn multiline_strings() {
        let py = syntax("py");
        let (k, state) = kinds(py, "x = \"\"\"doc", State::Normal);
        assert_eq!(k, [("\"\"\"doc", Kind::String)]);
        assert!(matches!(state, State::Str(_)));
        let (k, state) = kinds(py, "end\"\"\" if x", state);
        assert_eq!(k, [("end\"\"\"", Kind::String), ("if", Kind::Keyword)]);
        assert_eq!(state, State::Normal);
        // 한 줄짜리 문자열은 닫히지 않아도 다음 줄로 넘어가지 않는다.
        let (_, state) = kinds(py, "'열린 채", State::Normal);
        assert_eq!(state, State::Normal);
    }

    #[test]
    fn identifiers_are_not_split_into_numbers_or_keywords() {
        let (k, _) = kinds(syntax("js"), "x1 = format_if(1.5e3) ifx", State::Normal);
        assert_eq!(k, [("1.5e3", Kind::Number)]);
    }

    #[test]
    fn sql_keywords_ignore_case() {
        let (k, _) = kinds(syntax("sql"), "SELECT a FROM t -- 끝", State::Normal);
        use Kind::*;
        assert_eq!(
            k,
            [("SELECT", Keyword), ("FROM", Keyword), ("-- 끝", Comment)]
        );
    }

    #[test]
    fn highlighter_resumes_from_checkpoints() {
        let mut text = String::from("/* 시작\n");
        for i in 0..200 {
            text.push_str(&format!("줄 {i}\n"));
        }
        text.push_str("*/ fn\n");
        let mut buffer = Buffer::from_bytes(text.into_bytes());
        let mut h = Highlighter::new(syntax("rs"));
        // 뒤쪽 줄만 먼저 물어도 앞 상태를 따라온다.
        let last = buffer.line_count() - 2;
        let spans = h.spans(&buffer, last..last + 1);
        assert_eq!(spans[0].last().unwrap().kind, Kind::Keyword);
        let mid = h.spans(&buffer, 100..101);
        assert_eq!(mid[0][0].kind, Kind::Comment);

        // 첫 줄의 주석을 닫으면 그 뒤 기억을 버리고 다시 칠한다.
        buffer.insert(buffer.line_range(0).end, " */");
        h.invalidate_from(0);
        let mid = h.spans(&buffer, 100..101);
        assert_eq!(
            mid[0],
            [Span {
                range: 4..6,
                kind: Kind::Number
            }]
        ); // "줄 99"
    }

    #[test]
    fn spans_do_not_split_emoji_keycaps() {
        let buffer = Buffer::from_bytes("x = 1\u{FE0F}\u{20E3};\n".as_bytes().to_vec());
        let mut h = Highlighter::new(syntax("rs"));
        let spans = h.spans(&buffer, 0..1);
        let number = spans[0].iter().find(|s| s.kind == Kind::Number).unwrap();
        assert_eq!(number.range, 4..11); // 1 + FE0F + 20E3 전체
    }

    /// 아무 글(깨진 주석, 끝나지 않은 문자열, 이모지 조합)로도 모든 언어에서 멈추지 않고,
    /// 칠한 범위는 늘 줄 안의 글자 경계다. 악성 파일을 열어도 앱이 꺼지지 않게.
    #[test]
    fn random_text_never_panics_in_any_syntax() {
        let pieces = [
            "/*",
            "*/",
            "//",
            "#",
            "--",
            "\"",
            "'",
            "`",
            "\"\"\"",
            "'''",
            "r#\"",
            "\"#",
            "<!--",
            "-->",
            "\\",
            "\\\"",
            "0x",
            "1e",
            ".5",
            "_",
            "a",
            "fn",
            "if",
            " ",
            "\t",
            "한",
            "👍🏽",
            "e\u{301}",
            "\u{FE0F}\u{20E3}",
            "\r",
            "${",
            "}",
            "[[",
            "]]",
            "=",
            "@",
            "$",
            "%",
        ];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for syntax in SYNTAXES {
            let mut state = State::default();
            for _ in 0..300 {
                let mut line = String::new();
                for _ in 0..(next() % 24) {
                    line.push_str(pieces[(next() % pieces.len() as u64) as usize]);
                }
                let (spans, end) = syntax.line(&line, state);
                for span in &spans {
                    assert!(span.range.start <= span.range.end && span.range.end <= line.len());
                    assert!(line.is_char_boundary(span.range.start));
                    assert!(line.is_char_boundary(span.range.end));
                }
                state = end;
            }
        }
    }
}
