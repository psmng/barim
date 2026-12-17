use super::*;
use crate::text::Buffer;

struct FakeHost {
    clip: Option<String>,
    visible: Range<usize>,
}

impl Host for FakeHost {
    fn clipboard(&mut self) -> Option<String> {
        self.clip.clone()
    }
    fn set_clipboard(&mut self, text: &str) {
        self.clip = Some(text.to_string());
    }
    fn visible_lines(&self) -> Range<usize> {
        self.visible.clone()
    }
}

/// "<Esc>", "<CR>", "<BS>", "<C-x>" 표기를 키로.
fn keys(s: &str) -> Vec<Key> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if c == '<'
            && let Some(end) = rest.find('>')
            && end > 1
        {
            let name = &rest[1..end];
            let key = match name {
                "Esc" => Some(Key::Esc),
                "CR" => Some(Key::Enter),
                "BS" => Some(Key::Backspace),
                "Tab" => Some(Key::Tab),
                n if n.starts_with("C-") && n.len() == 3 => {
                    Some(Key::Ctrl(n.as_bytes()[2] as char))
                }
                _ => None,
            };
            if let Some(k) = key {
                out.push(k);
                rest = &rest[end + 1..];
                continue;
            }
        }
        out.push(Key::Char(c));
        rest = &rest[c.len_utf8()..];
    }
    out
}

struct T {
    vi: Vi,
    sh: Shared,
    ed: Editor,
    host: FakeHost,
}

impl T {
    fn new(text: &str) -> Self {
        let mut t = T {
            vi: Vi::new(),
            sh: Shared::default(),
            ed: Editor::new(Buffer::from_bytes(text.as_bytes().to_vec())),
            host: FakeHost {
                clip: None,
                visible: 0..10,
            },
        };
        t.vi.sync(&mut t.ed);
        t
    }

    fn feed(&mut self, s: &str) -> Effect {
        let mut last = Effect::None;
        for k in keys(s) {
            let e = self.vi.key(&mut self.sh, &mut self.ed, &mut self.host, k);
            if e != Effect::None {
                last = e;
            }
        }
        last
    }

    /// 입력 모드에서 플랫폼이 하듯 글자를 넣는다.
    fn typed(&mut self, s: &str) {
        assert_eq!(self.vi.mode(), Mode::Insert);
        self.ed.insert(s);
        self.vi.after_change(&self.ed, true);
    }

    /// 마우스·방향키로 커서를 옮긴 것처럼.
    fn moved(&mut self, at: usize) {
        self.ed.set_cursor(at, false);
        self.vi.sync(&mut self.ed);
        self.vi.after_change(&self.ed, false);
    }

    fn text(&self) -> String {
        self.ed.buffer().text()
    }

    fn cur(&self) -> usize {
        self.vi.cursor(&self.ed)
    }
}

fn run(text: &str, k: &str) -> (String, usize) {
    let mut t = T::new(text);
    t.feed(k);
    (t.text(), t.cur())
}

#[test]
fn basic_motions() {
    let mut t = T::new("hello world\nfoo bar\n\nlast line");
    t.feed("w");
    assert_eq!(t.cur(), 6);
    t.feed("$");
    assert_eq!(t.cur(), 10); // 마지막 글자 위
    t.feed("j");
    assert_eq!(t.cur(), 18); // "foo bar"의 r ($는 줄 끝을 따라간다)
    t.feed("0");
    assert_eq!(t.cur(), 12);
    t.feed("l");
    assert_eq!(t.cur(), 13);
    t.feed("G");
    assert_eq!(t.cur(), 21);
    t.feed("gg");
    assert_eq!(t.cur(), 0);
    t.feed("3G");
    assert_eq!(t.cur(), 20); // 빈 줄
    t.feed("k");
    assert_eq!(t.cur(), 12); // G는 줄 첫 글자 칸을 기억한다
    t.feed("fa");
    assert_eq!(t.cur(), 17);
    t.feed("F ");
    assert_eq!(t.cur(), 15);
    t.feed("^");
    assert_eq!(t.cur(), 12);
    t.feed("}");
    assert_eq!(t.cur(), 20);
    // 못 움직이면 삑
    t.feed("gg");
    assert_eq!(t.feed("k"), Effect::Beep);
    assert_eq!(t.feed("h"), Effect::Beep);
}

#[test]
fn delete_change_yank_put() {
    assert_eq!(run("one two three", "dw"), ("two three".into(), 0));
    assert_eq!(run("one two three", "wdw"), ("one three".into(), 4));
    assert_eq!(run("one two\nthree", "wdw"), ("one \nthree".into(), 3));
    assert_eq!(run("one two three", "d2w"), ("three".into(), 0));
    assert_eq!(run("one two three", "2dw"), ("three".into(), 0));
    assert_eq!(run("one two three", "de"), (" two three".into(), 0));
    assert_eq!(run("one two three", "wd$"), ("one ".into(), 3));
    assert_eq!(run("one two three", "wD"), ("one ".into(), 3));
    assert_eq!(run("abc", "x"), ("bc".into(), 0));
    assert_eq!(run("abc", "$x"), ("ab".into(), 1));
    assert_eq!(run("abc", "3x"), ("".into(), 0));
    assert_eq!(run("abc", "$X"), ("ac".into(), 1));
    assert_eq!(run("a\nb\nc", "dd"), ("b\nc".into(), 0));
    assert_eq!(run("a\nb\nc", "jdd"), ("a\nc".into(), 2));
    assert_eq!(run("a\nb\nc", "Gdd"), ("a\nb".into(), 2));
    assert_eq!(run("a\nb\nc", "2dd"), ("c".into(), 0));
    assert_eq!(run("a\nb\nc", "dj"), ("c".into(), 0));
    assert_eq!(run("a\nb\nc", "jdk"), ("c".into(), 0));
    assert_eq!(run("  a\nb", "jdk"), ("".into(), 0));
    assert_eq!(run("a\nb\nc", "ddp"), ("b\na\nc".into(), 2));
    assert_eq!(run("a\nb\nc", "yyP"), ("a\na\nb\nc".into(), 0));
    assert_eq!(run("a\nb", "jyyp"), ("a\nb\nb".into(), 4));
    assert_eq!(run("abc", "xp"), ("bac".into(), 1));
    assert_eq!(run("abc def", "yiwP"), ("abcabc def".into(), 2));
    assert_eq!(run("abc def", "yw$p"), ("abc defabc ".into(), 10));
    assert_eq!(run("abc", "yl3p"), ("aaaabc".into(), 3));
    assert_eq!(run("foo(a, b)", "f(ci(x<Esc>"), ("foo(x)".into(), 4));
    assert_eq!(run("say \"hi\" ok", "di\""), ("say \"\" ok".into(), 5));
    assert_eq!(run("say \"hi\" ok", "da\""), ("say ok".into(), 4));
    assert_eq!(run("a b c", "wcwX<Esc>"), ("a X c".into(), 2));
    assert_eq!(run("abc def", "cwX<Esc>"), ("X def".into(), 0));
    assert_eq!(run("abc def", "$cwX<Esc>"), ("abc deX".into(), 6));
    assert_eq!(run("  abc\ndef", "ccX<Esc>"), ("  X\ndef".into(), 2));
    assert_eq!(run("abc def", "wCX<Esc>"), ("abc X".into(), 4));
    assert_eq!(run("abc", "sX<Esc>"), ("Xbc".into(), 0));
    assert_eq!(run("a\nb", "SX<Esc>"), ("X\nb".into(), 0));
    assert_eq!(run("abc", "rx"), ("xbc".into(), 0));
    assert_eq!(run("abc", "2rx"), ("xxc".into(), 1));
    assert_eq!(run("abc", "4rx"), ("abc".into(), 0));
    assert_eq!(run("aBc", "~~~"), ("AbC".into(), 2));
    assert_eq!(run("abc def", "gUiw"), ("ABC def".into(), 0));
    assert_eq!(run("ABC", "guu"), ("abc".into(), 0));
    assert_eq!(run("a\n  b\nc", "J"), ("a b\nc".into(), 1));
    assert_eq!(run("a\n  b\nc", "3J"), ("a b c".into(), 3));
    assert_eq!(run("a\nb", "gJ"), ("ab".into(), 1));
    assert_eq!(run("a\nb", ">>"), ("\ta\nb".into(), 1));
    assert_eq!(run("\t\ta\nb", "<<"), ("\ta\nb".into(), 1));
    assert_eq!(run("a\nb", "2>>"), ("\ta\n\tb".into(), 1));
}

#[test]
fn insert_commands_and_repeat() {
    let mut t = T::new("abc");
    t.feed("i");
    t.typed("X");
    t.feed("<Esc>");
    assert_eq!((t.text(), t.cur()), ("Xabc".into(), 0));
    t.feed("A");
    t.typed("!");
    t.feed("<Esc>");
    assert_eq!((t.text(), t.cur()), ("Xabc!".into(), 4));
    t.feed("0.");
    assert_eq!(t.text(), "Xabc!!");
    t.feed("o");
    t.typed("next");
    t.feed("<Esc>");
    assert_eq!(t.text(), "Xabc!!\nnext");
    t.feed("u");
    assert_eq!(t.text(), "Xabc!!");
    t.feed("<C-r>");
    assert_eq!(t.text(), "Xabc!!\nnext");
    t.feed("O");
    t.typed("above");
    t.feed("<Esc>");
    assert_eq!(t.text(), "Xabc!!\nabove\nnext");
    // 3ix<Esc>
    let mut t = T::new("");
    t.feed("3i");
    t.typed("ab");
    t.feed("<Esc>");
    assert_eq!(t.text(), "ababab");
    // cw + . 은 한 단계씩 되돌린다
    let mut t = T::new("one two three");
    t.feed("cw");
    t.typed("1");
    t.feed("<Esc>w.");
    assert_eq!(t.text(), "1 1 three");
    t.feed("u");
    assert_eq!(t.text(), "1 two three");
    t.feed("u");
    assert_eq!(t.text(), "one two three");
    // dd 반복
    let mut t = T::new("a\nb\nc\nd");
    t.feed("dd..");
    assert_eq!(t.text(), "d");
    // x + 3.
    let mut t = T::new("abcdef");
    t.feed("x3.");
    assert_eq!(t.text(), "ef");
    // a 다음 글자 뒤
    let mut t = T::new("ab");
    t.feed("a");
    t.typed("X");
    t.feed("<Esc>");
    assert_eq!(t.text(), "aXb");
}

#[test]
fn visual_modes() {
    assert_eq!(run("hello world", "vlld"), ("lo world".into(), 0));
    assert_eq!(run("hello world", "wvey0P"), ("worldhello world".into(), 4));
    assert_eq!(run("a\nb\nc", "Vjd"), ("c".into(), 0));
    assert_eq!(run("a\nb\nc", "jVd"), ("a\nc".into(), 2));
    assert_eq!(run("abc def", "viwc"), (" def".into(), 0)); // 지우고 입력 중
    assert_eq!(run("abc\ndef\nghi", "l<C-v>jjld"), ("a\nd\ng".into(), 0));
    assert_eq!(run("abc\ndef", "vjU"), ("ABC\nDef".into(), 0));
    assert_eq!(run("abcd", "lvlrx"), ("axxd".into(), 1));
    assert_eq!(run("a\nb\nc", "Vj>"), ("\ta\n\tb\nc".into(), 1));
    assert_eq!(run("a\nb\nc", "VjJ"), ("a b\nc".into(), 1));
    // 비주얼 붙이기: 선택을 바꾸고 지운 글자는 레지스터로
    let mut t = T::new("one two");
    t.feed("yiwwviwp");
    assert_eq!(t.text(), "one one");
    t.feed("0viwp");
    assert_eq!(t.text(), "two one");
    // gv 다시 고르기
    let mut t = T::new("abc def");
    t.feed("vl<Esc>gvd");
    assert_eq!(t.text(), "c def");
    // o 반대쪽
    let mut t = T::new("abcdef");
    t.feed("llvlohd");
    assert_eq!(t.text(), "aef");
    // Esc는 노멀로
    let mut t = T::new("abc");
    t.feed("vl<Esc>");
    assert_eq!(t.vi.mode(), Mode::Normal);
    assert!(!t.ed.has_selection());
}

#[test]
fn visual_block_insert_append_and_change() {
    let mut t = T::new("abc\ndef\nghi");
    t.feed("l<C-v>jjI");
    assert_eq!(t.ed.selections().len(), 3);
    t.typed("-");
    t.feed("<Esc>");
    assert_eq!(t.text(), "a-bc\nd-ef\ng-hi");
    assert_eq!(t.vi.mode(), Mode::Normal);
    t.feed("u");
    assert_eq!(t.text(), "abc\ndef\nghi");
    // A: 짧은 줄은 공백으로 채운다
    let mut t = T::new("abc\nd\nghi");
    t.feed("l<C-v>jjlA");
    t.typed("|");
    t.feed("<Esc>");
    assert_eq!(t.text(), "abc|\nd  |\nghi|");
    // $A: 줄 끝마다
    let mut t = T::new("ab\nabcd");
    t.feed("<C-v>j$A");
    t.typed(";");
    t.feed("<Esc>");
    assert_eq!(t.text(), "ab;\nabcd;");
    // c: 블록을 지우고 줄마다 입력
    let mut t = T::new("abc\ndef");
    t.feed("l<C-v>jc");
    t.typed("X");
    t.feed("<Esc>");
    assert_eq!(t.text(), "aXc\ndXf");
    // 블록 복사·붙이기
    let mut t = T::new("ab\ncd\nef");
    t.feed("<C-v>jy$p");
    assert_eq!(t.text(), "aba\ncdc\nef");
    // 한글이 섞인 블록 (한글 한 글자 = 2칸)
    let mut t = T::new("가나다\nabcdef");
    t.feed("l<C-v>jd");
    assert_eq!(t.text(), "가다\nabef");
}

#[test]
fn registers_and_clipboard() {
    let mut t = T::new("one two");
    t.feed("\"ayiww\"byiw");
    t.feed("0\"aP");
    assert_eq!(t.text(), "oneone two");
    t.feed("$\"bp");
    assert_eq!(t.text(), "oneone twotwo");
    // 대문자는 덧붙이기
    let mut t = T::new("a b");
    t.feed("\"xyl w\"Xyl $\"xp");
    assert_eq!(t.text(), "a bab");
    // 지운 줄은 1번, 복사는 0번
    let mut t = T::new("a\nb\nc");
    t.feed("yyjddj\"0p");
    assert_eq!(t.text(), "a\nc\na");
    t.feed("\"1p");
    assert_eq!(t.text(), "a\nc\na\nb");
    // _ 는 버린다
    let mut t = T::new("a\nb");
    t.feed("yyj\"_ddP");
    assert_eq!(t.text(), "a\na");
    // + 는 시스템 클립보드
    let mut t = T::new("hi there");
    t.feed("\"+yiw");
    assert_eq!(t.host.clip.as_deref(), Some("hi"));
    t.host.clip = Some("X\n".into());
    t.feed("\"+p");
    assert_eq!(t.text(), "hi there\nX");
    // clipboard=unnamed
    let mut t = T::new("abc");
    t.feed(":set clipboard=unnamed<CR>");
    assert!(t.sh.options.clipboard);
    t.feed("yl");
    assert_eq!(t.host.clip.as_deref(), Some("a"));
    t.host.clip = Some("Z".into());
    t.feed("p");
    assert_eq!(t.text(), "aZbc");
}

#[test]
fn search_and_ex_commands() {
    let mut t = T::new("foo bar\nbaz foo\nfoobar");
    t.feed("/foo<CR>");
    assert_eq!(t.cur(), 12);
    t.feed("n");
    assert_eq!(t.cur(), 16);
    t.feed("n");
    assert_eq!(t.cur(), 0); // 처음으로 돌아감
    assert!(t.vi.status().message.is_some());
    t.feed("N");
    assert_eq!(t.cur(), 16);
    t.feed("gg*");
    assert_eq!(t.cur(), 12); // 낱말 전체만 (foobar는 아님)
    t.feed("n");
    assert_eq!(t.cur(), 0);
    t.feed("?bar<CR>");
    assert_eq!(t.cur(), 19);
    t.feed("/nothing<CR>");
    assert_eq!(t.cur(), 19);
    assert!(t.vi.status().message.unwrap().1);
    t.feed(":2<CR>");
    assert_eq!(t.cur(), 8);
    assert_eq!(t.feed(":w<CR>"), Effect::Save);
    assert_eq!(t.feed(":q!<CR>"), Effect::Close { force: true });
    assert_eq!(t.feed(":wq<CR>"), Effect::SaveClose);
    assert_eq!(t.feed("ZZ"), Effect::SaveClose);
    assert_eq!(t.feed(":bogus<CR>"), Effect::Beep);
    t.feed(":set ic<CR>/FOO<CR>");
    assert!(t.sh.options.ignorecase);
    // 명령줄 표시와 지우기
    t.feed(":ab");
    assert_eq!(t.vi.status().command.as_deref(), Some(":ab"));
    t.vi.command_text("한");
    assert_eq!(t.vi.status().command.as_deref(), Some(":ab한"));
    t.feed("<BS><BS><BS><BS>");
    assert_eq!(t.vi.mode(), Mode::Normal);
}

#[test]
fn marks_counts_and_pending_keys() {
    let mut t = T::new("a\nb\nc\nd");
    t.feed("jjma");
    t.feed("gg'a");
    assert_eq!(t.cur(), 4);
    t.feed("''");
    assert_eq!(t.cur(), 0);
    t.feed("2");
    assert_eq!(t.vi.status().keys, "2");
    t.feed("d");
    assert_eq!(t.vi.status().keys, "2d");
    t.feed("<Esc>");
    assert_eq!(t.vi.status().keys, "");
    assert_eq!(t.text(), "a\nb\nc\nd");
    t.feed("d'a");
    assert_eq!(t.text(), "d");
}

#[test]
fn korean_and_crlf() {
    // 한글 단어는 영문과 다른 단어
    assert_eq!(run("한글abc 끝", "dw"), ("abc 끝".into(), 0));
    assert_eq!(run("한글 끝", "x"), ("글 끝".into(), 0));
    assert_eq!(run("한글", "$"), ("한글".into(), 3));
    // 풀어 쓴 한글은 묶음째
    let nfd = "\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}";
    assert_eq!(run(nfd, "x"), ("\u{1100}\u{1173}\u{11AF}".into(), 0));
    assert_eq!(run(nfd, "l").1, 9);
    // CRLF 문서: 줄 단위 복사·붙이기가 CRLF를 지킨다
    assert_eq!(run("a\r\nb", "yyp"), ("a\r\na\r\nb".into(), 3));
    assert_eq!(run("a\r\nb", "$"), ("a\r\nb".into(), 0));
    assert_eq!(run("ab\r\ncd", "J"), ("ab cd".into(), 2));
    assert_eq!(run("a\r\nb", "o"), ("a\r\n\r\nb".into(), 3));
}

#[test]
fn undo_is_one_step_per_command() {
    let mut t = T::new("abc");
    t.feed("cw");
    t.typed("x");
    t.typed("y");
    t.feed("<Esc>");
    assert_eq!(t.text(), "xy");
    t.feed("u");
    assert_eq!(t.text(), "abc");
    assert!(!t.ed.can_undo());
}

#[test]
fn mouse_selection_becomes_visual() {
    let mut t = T::new("hello world");
    t.ed.select(0, 5);
    t.vi.sync(&mut t.ed);
    assert_eq!(t.vi.mode(), Mode::Visual(VisualKind::Char));
    t.feed("d");
    assert_eq!(t.text(), " world");
    // 줄 끝 클릭은 마지막 글자로
    t.ed.set_cursor(6, false);
    t.vi.sync(&mut t.ed);
    assert_eq!(t.cur(), 5);
}

#[test]
fn moving_in_insert_mode_starts_a_new_insert() {
    // vim: i →→→ X Esc . → X만 되풀이
    let mut t = T::new("hello");
    t.feed("i");
    t.typed("A");
    t.moved(4);
    t.typed("X");
    t.feed("<Esc>");
    assert_eq!(t.text(), "AhelXlo");
    assert_eq!(t.cur(), 4);
    t.feed(".");
    assert_eq!(t.text(), "AhelXXlo");
    // 숫자 반복도 옮긴 뒤 글만
    let mut t = T::new("ab");
    t.feed("3i");
    t.typed("x");
    t.moved(3);
    t.typed("y");
    t.feed("<Esc>");
    assert_eq!(t.text(), "xaby");
    // 입력하는 동안 커서가 따라가는 것은 옮긴 것이 아니다
    let mut t = T::new("");
    t.feed("i");
    t.typed("ab");
    t.vi.after_change(&t.ed, false); // 조합 글자만 바뀐 경우
    t.typed("c");
    t.feed("<Esc>0.");
    assert_eq!(t.text(), "abcabc");
}

#[test]
fn mouse_drag_keeps_direction_and_box_becomes_block() {
    // 오른쪽에서 왼쪽으로 한 글자: 선택 방향을 뒤집지 않는다
    let mut t = T::new("hello world");
    t.ed.select(6, 5);
    t.vi.sync(&mut t.ed);
    let s = t.ed.selections()[0];
    assert_eq!((s.anchor, s.head), (6, 5));
    assert_eq!(t.vi.mode(), Mode::Visual(VisualKind::Char));
    t.feed("d");
    assert_eq!(t.text(), "helloworld");

    // ⌥-드래그 박스 (세 줄, 1..3칸) → 비주얼 블록
    let mut t = T::new("abcd\nefgh\nijkl");
    t.ed.set_selections(&[(1, 3), (6, 8), (11, 13)], 2);
    t.vi.sync(&mut t.ed);
    assert_eq!(t.vi.mode(), Mode::Visual(VisualKind::Block));
    assert_eq!(t.ed.selections().len(), 3);
    t.feed("d");
    assert_eq!(t.text(), "ad\neh\nil");

    // 짧은 줄에서 끝나는 박스도 좁아지지 않는다 (플랫폼이 만든 구간 그대로)
    let mut t = T::new("abcdef\nabcdef\nab");
    t.ed.set_selections(&[(1, 5), (8, 12), (16, 16)], 2);
    t.vi.sync(&mut t.ed);
    assert_eq!(t.vi.mode(), Mode::Visual(VisualKind::Block));
    t.feed("d");
    assert_eq!(t.text(), "af\naf\nab");

    // ⌘D로 고른 곳은 고른 글자만 지운다
    let mut t = T::new("foo a\nx foo b");
    t.ed.set_selections(&[(0, 3), (8, 11)], 1);
    t.vi.sync(&mut t.ed);
    t.feed("d");
    assert_eq!(t.text(), " a\nx  b");
    // 키로 비주얼 블록을 다시 열면 지난 구간을 쓰지 않는다
    let mut t = T::new("abcd\nabcd");
    t.ed.set_selections(&[(0, 2), (5, 7)], 1);
    t.vi.sync(&mut t.ed);
    t.feed("<Esc>gg<C-v>jd");
    assert_eq!(t.text(), "bcd\nbcd");
}

#[test]
fn dot_after_insert_then_move_without_typing() {
    // i X → Esc . : 옮기기 전 입력(X)을 되풀이
    let mut t = T::new("hello");
    t.feed("i");
    t.typed("X");
    t.moved(3);
    t.feed("<Esc>");
    assert_eq!(t.text(), "Xhello");
    t.feed("0.");
    assert_eq!(t.text(), "XXhello");
}

#[test]
fn hangul_layout_ex_commands() {
    assert_eq!(dubeolsik_to_qwerty("ㅈㅂ"), "wq");
    assert_eq!(
        dubeolsik_to_qwerty("ㄴㄷㅅ ㅊㅠ=ㅕㅜㅜ믇ㅇ"),
        "set cb=unnamed"
    );
    assert_eq!(dubeolsik_to_qwerty("ㅜㅐㅗ"), "noh");
    let mut t = T::new("a");
    assert_eq!(t.feed(":ㅈ<CR>"), Effect::Save);
    assert_eq!(t.feed(":ㅈㅂ<CR>"), Effect::SaveClose);
    t.feed(":ㄴㄷㅅ ㄴㅈ=2<CR>");
    assert_eq!(t.sh.options.shiftwidth, 2);
}

#[test]
fn long_lines_stay_local_and_correct() {
    // 아주 긴 줄에서도 줄 끝·처음·글자 묶음이 맞다
    let mut line = "a".repeat(300_000);
    line.push_str("e\u{301}x e\u{301}");
    let mut t = T::new(&line);
    t.feed("$");
    assert_eq!(t.cur(), 300_000 + 5); // 마지막 묶음 "é" 시작
    t.feed("h");
    assert_eq!(t.cur(), 300_000 + 4); // 공백
    t.feed("h");
    assert_eq!(t.cur(), 300_000 + 3); // x
    t.feed("h");
    assert_eq!(t.cur(), 300_000); // e + 결합 부호
    t.feed("l");
    assert_eq!(t.cur(), 300_000 + 3);
    t.feed("g_");
    assert_eq!(t.cur(), 300_000 + 5);
    t.feed("0");
    assert_eq!(t.cur(), 0);
    // 한글만 길게 (ASCII 없음)
    let mut t = T::new(&"가".repeat(100_000));
    t.feed("$");
    assert_eq!(t.cur(), 299_997);
    t.feed("h");
    assert_eq!(t.cur(), 299_994);
    let start = std::time::Instant::now();
    for _ in 0..100 {
        t.feed("l$0");
    }
    // 키마다 줄 전체를 훑으면 몇 초가 걸린다.
    assert!(start.elapsed().as_millis() < 2000, "{:?}", start.elapsed());
}

#[test]
fn multi_selection_insert_append_on_their_own_lines() {
    // 한 줄에 ⌘D 세 개 → I / A (전에는 줄 수를 넘어 멈췄다)
    let mut t = T::new("foo foo foo");
    t.ed.set_selections(&[(0, 3), (4, 7), (8, 11)], 2);
    t.vi.sync(&mut t.ed);
    t.feed("I");
    t.typed("<");
    t.feed("<Esc>");
    assert_eq!(t.text(), "<foo <foo <foo");
    let mut t = T::new("foo foo foo");
    t.ed.set_selections(&[(0, 3), (4, 7), (8, 11)], 2);
    t.vi.sync(&mut t.ed);
    t.feed("A");
    t.typed(">");
    t.feed("<Esc>");
    assert_eq!(t.text(), "foo> foo> foo>");
    // 떨어진 줄: 고른 줄에만
    let mut t = T::new("foo\nbar\nfoo");
    t.ed.set_selections(&[(0, 3), (8, 11)], 1);
    t.vi.sync(&mut t.ed);
    t.feed("A");
    t.typed("X");
    t.feed("<Esc>");
    assert_eq!(t.text(), "fooX\nbar\nfooX");
}

#[test]
fn visual_block_put_replaces_each_range() {
    // 한 글자 레지스터 → 블록 줄마다
    let (text, _) = run("abcd\nefgh\nijkl", "yllj<C-v>jp");
    assert_eq!(text, "abcd\neagh\niakl");
    let (text, _) = run("abcd\nefgh\nijkl", "yl<C-v>jjp");
    assert_eq!(text, "abcd\nafgh\najkl");
    // 블록 레지스터 → 줄마다 차례로
    let (text, _) = run("ab\ncd\nxy\nzw", "<C-v>jy2jl<C-v>jp");
    assert_eq!(text, "ab\ncd\nxa\nzc");
    // 블록보다 줄이 많은 레지스터 → 남은 줄은 블록 아래에 같은 가로 위치로
    let (text, _) = run("ab\ncd\nef\nxy\nzw\nuv", "<C-v>jjy3jl<C-v>jp");
    assert_eq!(text, "ab\ncd\nef\nxa\nzc\nuev");
    // 문서 끝을 넘으면 줄을 새로 만든다
    let (text, _) = run("ab\ncd\nef\nxy", "<C-v>jjy3jl<C-v>p");
    assert_eq!(text, "ab\ncd\nef\nxa\n c\n e");
    // 줄 레지스터 → 블록을 지우고 아래 줄에
    let (text, _) = run("one\nabcd\nefgh", "yyjl<C-v>jlp");
    assert_eq!(text, "one\nad\neh\none");
    // 되돌리기는 한 번에
    let mut t = T::new("abcd\nefgh\nijkl");
    t.feed("yl<C-v>jjp");
    t.feed("u");
    assert_eq!(t.text(), "abcd\nefgh\nijkl");
}

/// 무작위 키·커서·여러 곳 선택으로 멈추지(panic) 않는지 본다. 오래 걸려서 평소엔 건너뛴다:
/// `cargo test --release --lib fuzz_keys -- --ignored`
#[test]
#[ignore]
fn fuzz_keys() {
    let texts = [
        "",
        "a",
        "foo foo foo",
        "abcd\nefgh\nij",
        "한글 단어\r\n둘째 줄\r\n",
        "e\u{301}x 👍🏽 🇰🇷\n\n\tindent (x [y] {z}) \"q\" 'r'\nlast",
        "foo\nbar\nfoo\n",
    ];
    let alphabet: Vec<&str> = vec![
        "Fa",
        "t한",
        ":%s/\\n/ /<CR>",
        ":%s/\\<a\\>/x/g<CR>",
        "/\\<한<CR>",
        ":%ㄴ/a/b/<CR>",
        ":%s/\\s*$//<CR>",
        "/\\<x*<CR>",
        "/x*\\><CR>",
        "?\\<\\><CR>",
        ":s/\\<\\d*/#/g<CR>",
        "/\\<a\\|b\\><CR>",
        "h",
        "j",
        "k",
        "l",
        "w",
        "b",
        "e",
        "W",
        "B",
        "E",
        "0",
        "^",
        "$",
        "g_",
        "gg",
        "G",
        "{",
        "}",
        "%",
        "f",
        "t",
        "F",
        "T",
        ";",
        ",",
        "x",
        "X",
        "d",
        "c",
        "y",
        "p",
        "P",
        "u",
        "<C-r>",
        ".",
        "i",
        "a",
        "I",
        "A",
        "o",
        "O",
        "v",
        "V",
        "<C-v>",
        "<Esc>",
        "r",
        "J",
        "gJ",
        "~",
        "g~",
        "gu",
        "gU",
        ">",
        "<",
        "s",
        "S",
        "D",
        "C",
        "Y",
        "\"a",
        "\"A",
        "\"_",
        "\"+",
        "1",
        "2",
        "3",
        "iw",
        "aw",
        "i\"",
        "a(",
        "i{",
        "ip",
        "ap",
        "*",
        "#",
        "n",
        "N",
        "/o<CR>",
        ":%s/a/bb/g<CR>",
        ":s/\\w\\+/[&]/<CR>",
        ":'<,'>s/^/# /<CR>",
        "&",
        ":s/$/\\r/<CR>",
        "/^\\s*$<CR>",
        ":.,+2s/x*/-/g<CR>",
        ":%s/\\n//<CR>",
        "/[<CR>",
        ":s/(/)/<CR>",
        "?a<CR>",
        ":2<CR>",
        ":$<CR>",
        ":set et<CR>",
        ":u<CR>",
        "ma",
        "`a",
        "'a",
        "H",
        "M",
        "L",
        "<C-d>",
        "<C-u>",
        "zz",
        "<BS>",
        "<CR>",
        "<Tab>",
        "Z",
        "gv",
        "o",
        " ",
        "q",
        "é",
        "한",
    ];
    let mut seed: u64 = 0x5eed_1234_abcd_0042;
    let mut rnd = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let start = std::time::Instant::now();
    let mut iters = 0;
    while start.elapsed().as_secs() < 20 {
        let text = texts[rnd(texts.len())];
        let mut t = T::new(text);
        let mut log = String::new();
        if rnd(2) == 0 {
            t.ed.set_auto_indent(true);
            log.push_str("[ai]");
        }
        if rnd(3) == 0 {
            t.ed.set_wrap_width(Some(5 * crate::text::layout::CELL));
            log.push_str("[wrap]");
        }
        // 가끔 여러 곳 선택으로 시작
        if rnd(4) == 0 && t.ed.buffer().len() > 4 {
            let len = t.ed.buffer().len();
            let mut pts: Vec<usize> = (0..rnd(3) + 2).map(|_| rnd(len + 1)).collect();
            pts.sort();
            pts.dedup();
            let pts: Vec<usize> = pts
                .into_iter()
                .filter(|&p| t.ed.buffer().is_char_boundary(p))
                .collect();
            if pts.len() >= 2 {
                let sels: Vec<(usize, usize)> = pts
                    .chunks(2)
                    .filter(|c| c.len() == 2)
                    .map(|c| (c[0], c[1]))
                    .collect();
                if !sels.is_empty() {
                    let n = sels.len();
                    t.ed.set_selections(&sels, n - 1);
                    log.push_str(&format!("[sels {sels:?}]"));
                    t.vi.sync(&mut t.ed);
                }
            }
        }
        // 가끔 줄 끝마다 빈 커서 (박스 선택이 짧은 줄 끝에 남기는 것)
        if rnd(6) == 0 && t.ed.buffer().line_count() > 1 {
            let b = t.ed.buffer();
            let cursors: Vec<(usize, usize)> = (0..b.line_count())
                .map(|l| {
                    let e = b.line_range(l).end;
                    (e, e)
                })
                .collect();
            let n = cursors.len();
            t.ed.set_selections(&cursors, n - 1);
            log.push_str("[eol cursors]");
            t.vi.sync(&mut t.ed);
        }
        for _ in 0..40 {
            let k = alphabet[rnd(alphabet.len())];
            log.push_str(k);
            log.push('|');
            let choice = rnd(45);
            let len = t.ed.buffer().len();
            let mut p = rnd(len + 1);
            while !t.ed.buffer().is_char_boundary(p) {
                p -= 1;
            }
            let ext = rnd(2) == 0;
            if t.vi.mode() == Mode::Insert && choice < 15 {
                log.push_str("[ins]");
            } else if choice < 3 {
                log.push_str(&format!("[cur {p} {ext}]"));
            } else if choice < 6 {
                log.push_str(&format!("[line op {} {ext}]", p % 7));
            }
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if t.vi.mode() == Mode::Insert && choice < 15 {
                    t.ed.insert("z한");
                    t.vi.after_change(&t.ed, true);
                } else if choice < 3 {
                    t.ed.set_cursor(p, ext);
                    t.vi.sync(&mut t.ed);
                    t.vi.after_change(&t.ed, false);
                } else if choice < 6 {
                    // 메뉴의 줄 편집 (vi 모드에서도 쓸 수 있다)
                    match p % 7 {
                        0 => drop(t.ed.indent_lines()),
                        1 => drop(t.ed.outdent_lines()),
                        2 => drop(t.ed.toggle_comment("//")),
                        3 => t.ed.duplicate_lines(),
                        4 => drop(t.ed.move_lines(ext)),
                        5 => drop(t.ed.convert_newlines(if ext { "\r\n" } else { "\n" })),
                        _ => t.ed.go_to_line(p % 5, p % 3),
                    }
                    t.vi.sync(&mut t.ed);
                    t.vi.after_change(&t.ed, true);
                } else {
                    t.feed(k);
                }
                t.ed.sync_wrap();
                if let Some(w) = t.ed.wrap() {
                    assert_eq!(w, &crate::text::wrap::Wrap::new(t.ed.buffer(), w.width()));
                }
                let b = t.ed.buffer();
                assert!(t.vi.cursor(&t.ed) <= b.len());
            }));
            if r.is_err() {
                panic!("text={text:?} keys={log}");
            }
        }
        iters += 1;
    }
    eprintln!("iters {iters}");
}

#[test]
fn whole_line_selection_from_outside_keeps_next_line() {
    // 마우스나 메뉴 편집으로 줄 처음부터 다음 줄 처음까지 고른 뒤 d/y.
    let cases: [(&str, (usize, usize), &str, &str); 6] = [
        ("aa\nbb\ncc", (0, 6), "d", "cc"),
        ("aa\nbb\ncc", (6, 0), "d", "cc"),
        ("aa\nbb\ncc", (0, 3), "d", "bb\ncc"),
        ("aa\r\nbb\r\ncc", (0, 8), "d", "cc"),
        ("aa\nbb", (1, 3), "d", "abb"),
        ("aa\nbb", (2, 4), "d", "aab"),
    ];
    for (text, (a, h), keys, want) in cases {
        let mut t = T::new(text);
        t.ed.select(a, h);
        t.vi.sync(&mut t.ed);
        t.feed(keys);
        assert_eq!(t.text(), want, "{text:?} {a}..{h}");
    }
    let mut t = T::new("aa\nbb\ncc");
    t.ed.select(0, 6);
    t.vi.sync(&mut t.ed);
    t.feed("yGp");
    assert_eq!(t.text(), "aa\nbb\ncaa\nbb\nc");
    // 들여쓰기 메뉴 뒤 d (Vj 다음 줄 편집)
    let mut t = T::new("aa\nbb\ncc");
    t.feed("Vj");
    t.ed.indent_lines();
    t.vi.sync(&mut t.ed);
    t.feed("d");
    assert_eq!(t.text(), "cc");
}

#[test]
fn shift_follows_document_indent_until_set() {
    let mut t = T::new("a\n    b");
    t.ed.set_indent_unit("    ");
    t.feed(">>");
    assert_eq!(t.text(), "    a\n    b");
    t.feed("j<<");
    assert_eq!(t.text(), "    a\nb");
    // :set et sw=2 이후로는 vi 설정대로
    t.feed(":set et sw=2<CR>k>>");
    assert_eq!(t.text(), "      a\nb");
}

#[test]
fn substitute_commands() {
    // 이 줄 첫 번째만 / g
    let (text, _) = run("a a a\na a", ":s/a/b/<CR>");
    assert_eq!(text, "b a a\na a");
    let (text, _) = run("a a a\na a", ":s/a/b/g<CR>");
    assert_eq!(text, "b b b\na a");
    // 전체, 그룹, &
    let (text, _) = run("key=value\nx=1", r":%s/\(\w\+\)=\(\w\+\)/\2:\1 [&]/<CR>");
    assert_eq!(text, "value:key [key=value]\n1:x [x=1]");
    // 범위 숫자, $, ., +n
    let (text, _) = run("x\nx\nx\nx", ":2,3s/x/y/<CR>");
    assert_eq!(text, "x\ny\ny\nx");
    let (text, _) = run("x\nx\nx\nx", "j:.,$s/x/z/<CR>");
    assert_eq!(text, "x\nz\nz\nz");
    let (text, _) = run("x\nx\nx\nx", ":.,+1s/x/w/<CR>");
    assert_eq!(text, "w\nw\nx\nx");
    // 비주얼 줄 범위 '<,'> 가 미리 채워진다
    let (text, _) = run("a\na\na", "jVj:s/a/b/<CR>");
    assert_eq!(text, "a\nb\nb");
    // 다른 구분자, 줄 끝 $, 줄바꿈 넣기 \r
    let (text, _) = run("/usr/bin\n/opt", r":%s#/#\\#g<CR>");
    assert_eq!(text, "\\usr\\bin\n\\opt");
    let (text, _) = run("a\nb", ":%s/$/;/<CR>");
    assert_eq!(text, "a;\nb;");
    let (text, _) = run("a,b", r":s/,/\r/<CR>");
    assert_eq!(text, "a\nb");
    // CRLF 문서: 줄바꿈은 문서 방식으로, $ 는 \r 앞
    let (text, _) = run("a,b\r\nc\r\n", r":%s/$/!/<CR>:1s/,/\r/<CR>");
    assert_eq!(text, "a\r\nb!\r\nc!\r\n");
    // 대소문자 플래그, 빈 패턴은 마지막 찾기, & 와 :& 로 다시
    let (text, _) = run("Foo foo", ":s/foo/x/gi<CR>");
    assert_eq!(text, "x x");
    let (text, _) = run("ab ab\nab ab", "/b<CR>:s//c/<CR>j&");
    assert_eq!(text, "ac ab\nac ab");
    let (text, _) = run("ab ab\nab ab", ":s/a/z/<CR>j:&&<CR>");
    assert_eq!(text, "zb ab\nzb ab");
    // 한글
    let (text, _) = run("사과 배 사과", ":s/사과/귤/g<CR>");
    assert_eq!(text, "귤 배 귤");
    // 실행 취소 한 번, 커서는 마지막으로 바꾼 줄
    let mut t = T::new("x\n  x\nx");
    t.feed(":%s/x/y/<CR>");
    assert_eq!(t.text(), "y\n  y\ny");
    assert_eq!(t.cur(), 6);
    assert_eq!(t.vi.status().message.unwrap().0, "3곳을 바꿨습니다 (3줄)");
    t.feed("u");
    assert_eq!(t.text(), "x\n  x\nx");
    // 세기만, 없으면 알림, e 플래그
    let mut t = T::new("a a\na");
    t.feed(":%s/a//gn<CR>");
    assert_eq!(t.text(), "a a\na");
    assert_eq!(t.vi.status().message.unwrap().0, "3곳 일치 (2줄)");
    assert_eq!(t.feed(":s/zzz/y/<CR>"), Effect::Beep);
    assert_eq!(t.feed(":s/zzz/y/e<CR>"), Effect::None);
    assert_eq!(t.feed(r":s/\(/y/<CR>"), Effect::Beep);
    assert!(t.vi.status().message.unwrap().0.starts_with("잘못된 패턴"));
}

#[test]
fn substitute_lines_words_and_korean_keys() {
    // \n 으로 줄 합치기 (CRLF도)
    let (text, _) = run("a\nb\nc", r":%s/\n/ /<CR>");
    assert_eq!(text, "a b c");
    let (text, _) = run("a\r\nb\r\nc\r\n", r":1,2s/\n/,/<CR>");
    assert_eq!(text, "a,b,c\r\n");
    // \s 는 줄바꿈과 맞지 않는다: 빈 줄을 지우지 않는다
    let (text, _) = run("a  \n\n  \nb", r":%s/\s*$//<CR>");
    assert_eq!(text, "a\n\n\nb");
    // [^…] 도 줄바꿈과 맞지 않는다
    let (text, _) = run("ab\ncd", ":%s/[^x]*$/-/<CR>");
    assert_eq!(text, "-\n-");
    // 한글 낱말 경계
    let (text, _) = run("사과 사과나무 풋사과 사과", r":s/\<사과\>/귤/g<CR>");
    assert_eq!(text, "귤 사과나무 풋사과 귤");
    let mut t = T::new("사과나무 사과");
    t.feed(r"/\<사과\><CR>");
    assert_eq!(t.cur(), 13);
    // 한글 자판 그대로 친 명령 이름 (패턴 속 한글은 그대로)
    let (text, _) = run("사과 사과\n사과", ":ㄴ/사과/귤/ㅎ<CR>");
    assert_eq!(text, "귤 귤\n사과");
    let (text, _) = run("사과\n사과", ":%ㄴ/사과/귤/<CR>");
    assert_eq!(text, "귤\n귤");
    let (text, _) = run("a\na\na", "jVj:<BS><BS><BS><BS><BS>'<,'>ㄴ/a/b/<CR>");
    assert_eq!(text, "a\nb\nb");
    // 범위 $ 는 파일 끝 줄바꿈 뒤 빈 줄이 아니다
    let mut t = T::new("a\nb\n");
    t.feed(":$<CR>");
    assert_eq!(t.cur(), 2);
}

#[test]
fn empty_matches_with_word_edges_do_not_hang() {
    // 빈 일치 + \< \> (전에는 끝없이 돌았다)
    for p in [r"\<x*", r"\<\>", r"x*\>", r"\<\d*"] {
        let mut t = T::new("foo bar");
        t.feed("l");
        t.feed(&format!("/{p}<CR>"));
        t.feed("n");
        t.feed("N");
    }
    let mut t = T::new("foo bar");
    t.feed(r"l/\<x*<CR>");
    assert_eq!(t.cur(), 4);
    // 글자 종류가 바뀌는 곳도 낱말 경계 (foo는)
    let mut t = T::new("xfoo foo는");
    t.feed(r"/\<foo\><CR>");
    assert_eq!(t.cur(), 5);
    // 고르기와 함께면 \b 로
    let mut t = T::new("xx ab");
    t.feed(r"/\<a\|b\><CR>");
    assert_eq!(t.cur(), 3);
    // 마지막 빈 줄(마우스로 갈 수 있다)에서 :s 는 윗줄을 바꾸지 않는다
    let mut t = T::new("x\nx\n");
    t.ed.set_cursor(4, false);
    t.feed(":s/x/y/<CR>");
    assert_eq!(t.text(), "x\nx\n");
    // G 는 vim처럼 파일 끝 줄바꿈 뒤 빈 줄이 아니라 글자가 있는 마지막 줄로
    let mut t = T::new("a\n  b\n");
    t.feed("G");
    assert_eq!(t.cur(), 4);
    t.feed("gg9G");
    assert_eq!(t.cur(), 4);
    // 끝 빈 줄에 있으면 G는 그 자리: dG yG >G 가 윗줄을 건드리지 않는다
    let mut t = T::new("a\nb\n");
    t.feed("jjdG");
    assert_eq!(t.text(), "a\nb");
    let mut t = T::new("a\nb\n");
    t.feed("jj>G");
    assert_eq!(t.text(), "a\nb\n");
    // 보이는 줄이 문서 끝을 넘어도 (긴 마지막 줄 중간이 맨 위) H M L 은 마지막 줄로
    for key in ["H", "M", "L", "3H", "3L"] {
        let mut t = T::new("a\nlong");
        t.host.visible = 2..3;
        t.feed(key);
        assert_eq!(t.cur(), 2, "{key}");
    }
}

#[test]
fn vim_patterns_in_search() {
    let mut t = T::new("foo12 bar foo7\nend");
    t.feed(r"/foo\d\+<CR>");
    assert_eq!(t.cur(), 10);
    t.feed("n");
    assert_eq!(t.cur(), 0);
    t.feed(r"/^end<CR>");
    assert_eq!(t.cur(), 15);
    t.feed(r"?\<bar\><CR>");
    assert_eq!(t.cur(), 6);
    // 범위만 있으면 그 줄로
    t.feed(":1<CR>:+1<CR>");
    assert_eq!(t.cur(), 15);
    // * 는 글자 그대로 (점 등)
    let mut t = T::new("a.b x a.b axb");
    t.feed("*");
    assert_eq!(t.cur(), 6);
}

#[test]
fn find_char_from_line_end_cursor() {
    // 박스 선택으로 줄 끝에 커서가 여럿일 때 To / Fo (전에는 멈췄다)
    let mut t = T::new("foo\nfoo");
    t.ed.set_selections(&[(3, 3), (7, 7)], 1);
    t.vi.sync(&mut t.ed);
    t.feed("To");
    t.feed("Fo");
    t.feed(";,");
    let mut t = T::new("foo");
    t.ed.set_selections(&[(3, 3), (3, 3)], 0);
    t.feed("tx");
}

#[test]
fn empty_match_search_over_large_text_is_bounded() {
    // 빈 일치만 있고 받아들일 곳이 없는 경우도 한 번 훑고 끝난다
    let mut t = T::new(&" ".repeat(2_000_000));
    let start = std::time::Instant::now();
    t.feed(r"/x*\><CR>");
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}
