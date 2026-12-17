//! 메인 메뉴바. 동작은 AppKit 표준 셀렉터를 응답 체인으로 보낸다.

use barim::text::encoding::Encoding;
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{NSString, ns_string};

use super::recent_menu;

/// 메뉴바를 만들어 앱에 붙인다.
pub fn install(app: &NSApplication, mtm: MainThreadMarker) {
    let bar = NSMenu::new(mtm);

    // 앱 메뉴 (제목은 macOS가 프로세스 이름으로 채운다)
    add_submenu(
        &bar,
        mtm,
        ns_string!(""),
        &[
            Some(("barim에 관하여", sel!(orderFrontStandardAboutPanel:), "")),
            None,
            Some(("barim 가리기", sel!(hide:), "h")),
            Some(("모두 보기", sel!(unhideAllApplications:), "")),
            None,
            Some(("barim 종료", sel!(terminate:), "q")),
        ],
    );

    let file_menu = add_submenu(
        &bar,
        mtm,
        ns_string!("파일"),
        &[
            Some(("새로 만들기", sel!(newDocument:), "n")),
            Some(("열기…", sel!(openDocument:), "o")),
            None,
            Some(("닫기", sel!(performClose:), "w")),
            Some(("저장", sel!(saveDocument:), "s")),
            Some(("다른 이름으로 저장…", sel!(saveDocumentAs:), "S")),
        ],
    );
    // "열기…" 바로 밑에 최근 사용한 파일.
    file_menu.insertItem_atIndex(&recent_menu::install(mtm), 2);
    file_menu.addItem(&NSMenuItem::separatorItem(mtm));
    file_menu.addItem(&encoding_menu(
        mtm,
        "인코딩 지정해서 다시 열기",
        sel!(reopenWithEncoding:),
    ));
    file_menu.addItem(&encoding_menu(mtm, "저장할 인코딩", sel!(setSaveEncoding:)));
    file_menu.addItem(&line_ending_menu(mtm));
    file_menu.addItem(&NSMenuItem::separatorItem(mtm));
    // SAFETY: 앱 델리게이트에 정의된 셀렉터.
    let restore = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            ns_string!("끝낼 때 열린 파일 기억"),
            Some(sel!(toggleRestoreSession:)),
            ns_string!(""),
        )
    };
    file_menu.addItem(&restore);

    let edit_menu = add_submenu(
        &bar,
        mtm,
        ns_string!("편집"),
        &[
            Some(("실행 취소", sel!(undo:), "z")),
            Some(("다시 실행", sel!(redo:), "Z")),
            None,
            Some(("오려두기", sel!(cut:), "x")),
            Some(("복사하기", sel!(copy:), "c")),
            Some(("붙이기", sel!(paste:), "v")),
            Some(("전체 선택", sel!(selectAll:), "a")),
            None,
            Some(("찾기…", sel!(showFindPanel:), "f")),
            Some(("다음 찾기", sel!(findNext:), "g")),
            Some(("이전 찾기", sel!(findPrevious:), "G")),
            Some(("선택한 내용으로 찾기", sel!(useSelectionForFind:), "e")),
            None,
            Some(("줄로 이동…", sel!(goToLine:), "l")),
            None,
            Some(("들여쓰기", sel!(indentLines:), "]")),
            Some(("내어쓰기", sel!(outdentLines:), "[")),
            Some(("주석 넣기/빼기", sel!(toggleComment:), "/")),
            Some(("줄 복제", sel!(duplicateLines:), "D")),
            Some(("줄을 위로", sel!(moveLinesUp:), "\u{F700}")),
            Some(("줄을 아래로", sel!(moveLinesDown:), "\u{F701}")),
            None,
            Some(("자동 들여쓰기", sel!(toggleAutoIndent:), "")),
            Some(("vi 모드", sel!(toggleViMode:), "")),
        ],
    );
    // 줄 옮기기는 ⌥↑/⌥↓ (⌥⌘↑/↓는 커서 추가).
    for index in 0..edit_menu.numberOfItems() {
        if let Some(item) = edit_menu.itemAtIndex(index)
            && matches!(item.action(), Some(a) if a == sel!(moveLinesUp:) || a == sel!(moveLinesDown:))
        {
            item.setKeyEquivalentModifierMask(NSEventModifierFlags::Option);
        }
    }

    // 다중 커서. ↑/↓는 AppKit 기능 키 글자(NSUpArrowFunctionKey 등)로 단다.
    let selection_menu = add_submenu(
        &bar,
        mtm,
        ns_string!("선택"),
        &[
            Some(("다음 일치 항목도 선택", sel!(addNextOccurrence:), "d")),
            Some(("위에 커서 추가", sel!(addCursorAbove:), "\u{F700}")),
            Some(("아래에 커서 추가", sel!(addCursorBelow:), "\u{F701}")),
        ],
    );
    for index in [1, 2] {
        if let Some(item) = selection_menu.itemAtIndex(index) {
            item.setKeyEquivalentModifierMask(
                NSEventModifierFlags::Option | NSEventModifierFlags::Command,
            );
        }
    }

    let view_menu = add_submenu(
        &bar,
        mtm,
        ns_string!("보기"),
        &[
            Some(("글자 크게", sel!(makeTextBigger:), "+")),
            Some(("글자 작게", sel!(makeTextSmaller:), "-")),
            Some(("기본 크기", sel!(makeTextStandardSize:), "0")),
            Some(("글꼴…", sel!(showFonts:), "t")),
            None,
            Some(("자동 줄바꿈", sel!(toggleSoftWrap:), "")),
            Some(("공백 보기", sel!(toggleWhitespace:), "")),
        ],
    );
    view_menu.addItem(&NSMenuItem::separatorItem(mtm));
    view_menu.addItem(&tagged_menu(
        mtm,
        "탭 너비",
        sel!(setTabWidth:),
        &[("2칸", 2), ("4칸", 4), ("8칸", 8)],
    ));
    view_menu.addItem(&tagged_menu(
        mtm,
        "들여쓰기",
        sel!(setIndent:),
        &[("탭", 0), ("공백 2칸", 2), ("공백 4칸", 4), ("공백 8칸", 8)],
    ));

    let window_menu = add_submenu(
        &bar,
        mtm,
        ns_string!("윈도우"),
        &[
            Some(("최소화", sel!(performMiniaturize:), "m")),
            Some(("확대/축소", sel!(performZoom:), "")),
        ],
    );

    app.setMainMenu(Some(&bar));
    app.setWindowsMenu(Some(&window_menu));
}

/// (제목, 동작, 단축키). `None`은 구분선. 단축키 대문자는 Shift 포함.
type Item = Option<(&'static str, Sel, &'static str)>;

fn add_submenu(
    bar: &NSMenu,
    mtm: MainThreadMarker,
    title: &NSString,
    items: &[Item],
) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), title);
    for item in items {
        let entry = match item {
            Some((label, action, key)) => {
                // SAFETY: 표준 AppKit 셀렉터만 사용한다.
                unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm),
                        &NSString::from_str(label),
                        Some(*action),
                        &NSString::from_str(key),
                    )
                }
            }
            None => NSMenuItem::separatorItem(mtm),
        };
        menu.addItem(&entry);
    }
    let holder = NSMenuItem::new(mtm);
    holder.setSubmenu(Some(&menu));
    bar.addItem(&holder);
    menu
}

/// 인코딩 목록 하위 메뉴. 항목의 tag가 `Encoding::ALL` 번호다.
fn encoding_menu(mtm: MainThreadMarker, title: &str, action: Sel) -> Retained<NSMenuItem> {
    let title = NSString::from_str(title);
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &title);
    for (i, encoding) in Encoding::ALL.iter().enumerate() {
        // SAFETY: 문서(창 델리게이트)에 정의된 셀렉터.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(encoding.name()),
                Some(action),
                ns_string!(""),
            )
        };
        item.setTag(i as isize);
        menu.addItem(&item);
    }
    let holder = NSMenuItem::new(mtm);
    holder.setTitle(&title);
    holder.setSubmenu(Some(&menu));
    holder
}

/// 줄바꿈 바꾸기 하위 메뉴. tag 0 = LF, 1 = CRLF.
fn line_ending_menu(mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    tagged_menu(
        mtm,
        "줄바꿈",
        sel!(setLineEnding:),
        &[("LF (macOS·Linux)", 0), ("CRLF (Windows)", 1)],
    )
}

/// 항목마다 tag가 다른 하위 메뉴 (같은 동작).
fn tagged_menu(
    mtm: MainThreadMarker,
    title: &str,
    action: Sel,
    items: &[(&str, isize)],
) -> Retained<NSMenuItem> {
    let title = NSString::from_str(title);
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &title);
    for &(label, tag) in items {
        // SAFETY: 편집 뷰나 앱 델리게이트에 정의된 셀렉터.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(label),
                Some(action),
                ns_string!(""),
            )
        };
        item.setTag(tag);
        menu.addItem(&item);
    }
    let holder = NSMenuItem::new(mtm);
    holder.setTitle(&title);
    holder.setSubmenu(Some(&menu));
    holder
}
