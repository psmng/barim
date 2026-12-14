//! 메인 메뉴바. 동작은 AppKit 표준 셀렉터를 응답 체인으로 보낸다.

use objc2::runtime::Sel;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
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

    add_submenu(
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
        ],
    );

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
) -> objc2::rc::Retained<NSMenu> {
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
