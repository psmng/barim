//! vim 패턴을 regex-lite 식으로 바꾼다.
//!
//! vim 기본(magic) 문법: `\( \) \| \+ \? \= \{n,m}` 이 특수 글자이고 `( ) | + ? {` 는
//! 글자 그대로. `\<` `\>` 는 단어 경계, `\v` 는 이후를 거의 정규식 그대로(very magic),
//! `\c` `\C` 는 대소문자 무시/구분. `\zs` 같은 vim 전용 표기는 지원하지 않는다
//! (regex-lite가 잘못된 식으로 알린다).

/// 바꾼 패턴과 `\c`(Some(false)) / `\C`(Some(true)) 대소문자 지정, 대문자가 있는지
/// (smartcase용, `\S` 같은 표기의 글자는 세지 않는다).
pub struct Translated {
    pub regex: String,
    pub case_sensitive: Option<bool>,
    pub has_upper: bool,
    /// 맨 앞 `\<` / 맨 뒤 `\>`: regex-lite의 `\b`는 영문만 알아서, 한글 낱말도 맞게
    /// 찾은 뒤에 따로 본다 (가운데의 `\<` `\>`는 `\b`로 바꾼다).
    pub word_start: bool,
    pub word_end: bool,
    /// 특수 글자가 없으면 그 글자 그대로 (빠른 그대로 찾기를 쓸 수 있다).
    pub literal: Option<String>,
}

pub fn translate(pattern: &str) -> Translated {
    let mut out = String::with_capacity(pattern.len() + 8);
    let mut case_sensitive = None;
    let mut has_upper = false;
    let mut very_magic = false;
    // `\{` 다음의 `}` (또는 `\}`)는 반복 횟수를 닫는다.
    let mut in_count = false;
    let mut word_start = false;
    let mut word_end = false;
    // 글자 그대로인 동안 모은 글. 특수한 것이 하나라도 나오면 None.
    let mut literal = Some(String::new());
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        let before = out.len();
        let mut plain: Option<char> = None;
        match c {
            '\\' => {
                let Some(n) = chars.next() else {
                    out.push_str("\\\\");
                    literal = None;
                    break;
                };
                match n {
                    'v' => very_magic = true,
                    'm' | 'M' | 'V' => very_magic = false,
                    'c' => case_sensitive = Some(false),
                    'C' => case_sensitive = Some(true),
                    '<' if !very_magic && out.is_empty() && !word_start => word_start = true,
                    '>' if !very_magic && only_flags_left(&mut chars.clone()) => word_end = true,
                    '<' | '>' if !very_magic => out.push_str("\\b"),
                    // magic에서 특수 글자
                    '{' if !very_magic => {
                        in_count = true;
                        out.push('{');
                    }
                    '}' if in_count => {
                        in_count = false;
                        out.push('}');
                    }
                    '(' | ')' | '|' | '+' if !very_magic => out.push(n),
                    '?' | '=' if !very_magic => out.push('?'),
                    // very magic에서는 반대로 글자 그대로
                    '(' | ')' | '|' | '+' | '{' | '}' | '?' | '=' | '<' | '>' | '@' | '%' => {
                        push_literal(&mut out, n)
                    }
                    // 줄바꿈은 \r\n 문서에서도 줄바꿈 하나로.
                    'n' => out.push_str("(?:\\r?\\n)"),
                    // vim의 \s \d \w 는 영문 자리만, 부정형도 줄바꿈과는 맞지 않는다.
                    's' => out.push_str("[ \\t]"),
                    'S' => out.push_str("[^ \\t\\r\\n]"),
                    'd' => out.push_str("[0-9]"),
                    'D' => out.push_str("[^0-9\\r\\n]"),
                    'w' => out.push_str("[0-9A-Za-z_]"),
                    'W' => out.push_str("[^0-9A-Za-z_\\r\\n]"),
                    't' | 'r' | 'b' | 'B' => {
                        out.push('\\');
                        out.push(n);
                    }
                    'e' => out.push_str("\\x1B"),
                    'a' => out.push_str("[A-Za-z]"),
                    'A' => out.push_str("[^A-Za-z]"),
                    'l' => out.push_str("[a-z]"),
                    'L' => out.push_str("[^a-z]"),
                    'u' => out.push_str("[A-Z]"),
                    'U' => out.push_str("[^A-Z]"),
                    'x' => out.push_str("[0-9A-Fa-f]"),
                    'X' => out.push_str("[^0-9A-Fa-f]"),
                    'o' => out.push_str("[0-7]"),
                    'h' => out.push_str("[A-Za-z_]"),
                    // `\.` `\*` `\[` `\/` `\\` `\^` `\$` `\~` 등: 글자 그대로
                    n if !n.is_ascii_alphanumeric() => {
                        push_literal(&mut out, n);
                        plain = Some(n);
                    }
                    // 나머지(\z, \%, \_ 등)는 그대로 넘겨 regex-lite가 알린다.
                    n => {
                        out.push('\\');
                        out.push(n);
                    }
                }
            }
            '[' => {
                // 글자 모음: 끝 ']'까지 옮기되, 안의 '[' 는 regex에서 중첩이므로 글자로.
                let mut class = String::from("[");
                let mut closed = false;
                if chars.peek() == Some(&'^') {
                    // vim의 [^…]는 줄바꿈과 맞지 않는다.
                    class.push_str("^\\r\\n");
                    chars.next();
                }
                if chars.peek() == Some(&']') {
                    class.push_str("\\]");
                    chars.next();
                }
                while let Some(k) = chars.next() {
                    match k {
                        ']' => {
                            class.push(']');
                            closed = true;
                            break;
                        }
                        '\\' => match chars.next() {
                            Some(
                                e @ ('n' | 't' | 'r' | 'd' | 's' | 'w' | '\\' | ']' | '^' | '-'),
                            ) => {
                                class.push('\\');
                                class.push(e);
                            }
                            Some(e) => push_literal(&mut class, e),
                            None => class.push_str("\\\\"),
                        },
                        '[' if chars.peek() == Some(&':') => {
                            // [:alpha:] 같은 이름 모음은 그대로
                            class.push('[');
                            for k in chars.by_ref() {
                                class.push(k);
                                if k == ']' {
                                    break;
                                }
                            }
                        }
                        '[' | '&' | '~' => {
                            class.push('\\');
                            class.push(k);
                        }
                        k => {
                            has_upper |= k.is_uppercase();
                            class.push(k);
                        }
                    }
                }
                if closed {
                    out.push_str(&class);
                } else {
                    // 닫히지 않은 '[' 는 vim처럼 글자 그대로.
                    out.push_str("\\[");
                    out.push_str(&escape_all(&class[1..]));
                }
            }
            '}' if in_count => {
                in_count = false;
                out.push('}');
            }
            '(' | ')' | '|' | '+' | '?' | '{' | '}' if !very_magic => {
                push_literal(&mut out, c);
                plain = Some(c);
            }
            '=' if very_magic => out.push('?'),
            '<' | '>' if very_magic => out.push_str("\\b"),
            '~' => push_literal(&mut out, c),
            c => {
                has_upper |= c.is_uppercase();
                out.push(c);
                // . * ^ $ 는 regex에서도 특수 글자.
                if !matches!(c, '.' | '*' | '^' | '$') {
                    plain = Some(c);
                }
            }
        }
        // 글자 그대로가 아닌 것을 regex에 썼으면 그대로 찾기는 못 쓴다.
        match plain {
            Some(c) => {
                if let Some(l) = literal.as_mut() {
                    l.push(c);
                }
            }
            None if out.len() != before => literal = None,
            None => {}
        }
    }
    // `\<a\|b\>`처럼 고르기가 있으면 경계가 전체에 걸리므로 \b로 둔다 (영문만 맞는다).
    let alternation =
        pattern.contains("\\|") || (very_magic_used(pattern) && pattern.contains('|'));
    if alternation && word_start {
        out.insert_str(0, "\\b");
        word_start = false;
    }
    if alternation && word_end {
        out.push_str("\\b");
        word_end = false;
    }
    let literal = literal.filter(|l| !l.is_empty() && !very_magic_used(pattern));
    Translated {
        regex: out,
        case_sensitive,
        has_upper,
        word_start,
        word_end,
        literal,
    }
}

/// 남은 것이 `\c` `\C` 같은 표시뿐인지 (맨 뒤 `\>`를 알아보려고).
fn only_flags_left(rest: &mut std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    loop {
        match rest.next() {
            None => return true,
            Some('\\') if matches!(rest.next(), Some('c' | 'C')) => {}
            Some(_) => return false,
        }
    }
}

fn very_magic_used(pattern: &str) -> bool {
    pattern.contains("\\v")
}

/// vim `:s`의 바꿀 글을 regex-lite 표기로: `\1`..`\9` `\0` `&` → 그룹, `\&` → `&`,
/// `\r` `\n` → 줄바꿈, `\t` → 탭, `$` → 글자 `$`.
pub fn translate_replacement(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(d @ '0'..='9') => {
                    out.push_str("${");
                    out.push(d);
                    out.push('}');
                }
                Some('r' | 'n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('$') => out.push_str("$$"),
                Some(o) => out.push(o),
                None => out.push('\\'),
            },
            '&' => out.push_str("${0}"),
            '$' => out.push_str("$$"),
            c => out.push(c),
        }
    }
    out
}

/// 글자 하나를 regex에서 글자 그대로 뜻하게.
fn push_literal(out: &mut String, c: char) {
    if "\\.+*?()|[]{}^$#&-~".contains(c) {
        out.push('\\');
    }
    out.push(c);
}

fn escape_all(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        push_literal(&mut out, c);
    }
    out
}

/// vim 패턴 안에서 글자 그대로 찾게 한다 (`*` `#`의 단어).
pub fn escape_vim(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\/.*$^~[".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(p: &str) -> String {
        translate(p).regex
    }

    #[test]
    fn magic_syntax() {
        assert_eq!(t(r"foo\(bar\)\+"), "foo(bar)+");
        assert_eq!(t(r"a\|b"), "a|b");
        assert_eq!(t("(x)+?{2}|"), r"\(x\)\+\?\{2\}\|");
        assert_eq!(t(r"x\{2,3}"), "x{2,3}");
        assert_eq!(t(r"a\<word\>b"), r"a\bword\bb");
        assert_eq!(t(r"a\=b\?"), "a?b?");
        assert_eq!(t(r"^\s*\d\+$"), r"^[ \t]*[0-9]+$");
        assert_eq!(t(r"\.\*\/\~"), r"\.\*/\~");
        assert_eq!(t(r"\a\u\l"), "[A-Za-z][A-Z][a-z]");
        assert_eq!(t(r"\v(a|b)+<x>"), r"(a|b)+\bx\b");
        assert_eq!(t("[[]x[^]a-z]"), r"[\[]x[^\r\n\]a-z]");
        assert_eq!(t("[[:alpha:]_]"), "[[:alpha:]_]");
        assert_eq!(t("[abc"), r"\[abc");
        assert_eq!(t("한글.*끝"), "한글.*끝");
    }

    #[test]
    fn case_flags_and_upper() {
        let x = translate(r"\cFoo");
        assert_eq!(
            (x.regex.as_str(), x.case_sensitive, x.has_upper),
            ("Foo", Some(false), true)
        );
        let x = translate(r"\Sfoo\C");
        assert_eq!((x.case_sensitive, x.has_upper), (Some(true), false));
    }

    #[test]
    fn literal_and_word_edges() {
        let x = translate(r"\<사과\>");
        assert_eq!(
            (x.regex.as_str(), x.word_start, x.word_end),
            ("사과", true, true)
        );
        assert_eq!(x.literal.as_deref(), Some("사과"));
        let x = translate(r"\<a\>\c");
        assert!(x.word_start && x.word_end);
        assert_eq!(translate(r"a\.b(c)").literal.as_deref(), Some("a.b(c)"));
        for special in [
            "a.b", "a*", "^a", "a$", r"a\+", "[a]", "a~", r"\vab", r"a\sb",
        ] {
            assert_eq!(translate(special).literal, None, "{special}");
        }
    }

    #[test]
    fn replacement() {
        assert_eq!(translate_replacement(r"\2-\1"), "${2}-${1}");
        assert_eq!(translate_replacement(r"[&] \& $5"), "[${0}] & $$5");
        assert_eq!(translate_replacement(r"a\rb\nc\td\\"), "a\nb\nc\td\\");
    }

    #[test]
    fn translated_patterns_compile_and_match() {
        for (p, hay, want) in [
            (r"foo\(\d\+\)", "x foo12 y", Some("foo12")),
            (r"\<is\>", "this is", Some("is")),
            ("a+b", "aab a+b", Some("a+b")),
            (r"\v\d{2}", "a123", Some("12")),
            ("[[]", "a[b", Some("[")),
            ("a.c", "abc", Some("abc")),
            ("x~y", "x~y", Some("x~y")),
            (r"\c한글", "한글", Some("한글")),
        ] {
            let re = regex_lite::Regex::new(&t(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
            assert_eq!(re.find(hay).map(|m| m.as_str()), want, "{p}");
        }
        let re = regex_lite::Regex::new(&t(&escape_vim("a.b*[c]$"))).unwrap();
        assert_eq!(re.find("xa.b*[c]$").map(|m| m.as_str()), Some("a.b*[c]$"));
    }
}
