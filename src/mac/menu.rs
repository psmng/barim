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
    let app_menu = add_submenu(
        &bar,
        mtm,
        ns_string!(""),
        &[
            Some((
                barim::tr!("barim에 관하여", "About barim"),
                sel!(orderFrontStandardAboutPanel:),
                "",
            )),
            None,
            Some((barim::tr!("barim 가리기", "Hide barim"), sel!(hide:), "h")),
            Some((
                barim::tr!("기타 가리기", "Hide Others"),
                sel!(hideOtherApplications:),
                "h",
            )),
            Some((
                barim::tr!("모두 보기", "Show All"),
                sel!(unhideAllApplications:),
                "",
            )),
            None,
            Some((
                barim::tr!("barim 종료", "Quit barim"),
                sel!(terminate:),
                "q",
            )),
        ],
    );

    // 기타 가리기는 ⌥⌘H. 서비스 하위 메뉴는 정보 밑에 두고 macOS가 채운다.
    if let Some(item) = app_menu.itemAtIndex(3) {
        item.setKeyEquivalentModifierMask(
            NSEventModifierFlags::Option | NSEventModifierFlags::Command,
        );
    }
    let services = NSMenu::initWithTitle(
        NSMenu::alloc(mtm),
        &NSString::from_str(barim::tr!("서비스", "Services")),
    );
    let services_item = NSMenuItem::new(mtm);
    services_item.setTitle(&services.title());
    services_item.setSubmenu(Some(&services));
    app_menu.insertItem_atIndex(&services_item, 2);
    app_menu.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), 3);
    app.setServicesMenu(Some(&services));

    let file_menu = add_submenu(
        &bar,
        mtm,
        &NSString::from_str(barim::tr!("파일", "File")),
        &[
            Some((barim::tr!("새로 만들기", "New"), sel!(newDocument:), "n")),
            Some((barim::tr!("열기…", "Open…"), sel!(openDocument:), "o")),
            None,
            Some((barim::tr!("닫기", "Close"), sel!(performClose:), "w")),
            Some((barim::tr!("저장", "Save"), sel!(saveDocument:), "s")),
            Some((
                barim::tr!("다른 이름으로 저장…", "Save As…"),
                sel!(saveDocumentAs:),
                "S",
            )),
            Some((
                barim::tr!("저장된 상태로 되돌리기", "Revert to Saved"),
                sel!(revertDocumentToSaved:),
                "",
            )),
        ],
    );
    // "열기…" 바로 밑에 최근 사용한 파일.
    file_menu.insertItem_atIndex(&recent_menu::install(mtm), 2);
    file_menu.addItem(&NSMenuItem::separatorItem(mtm));
    file_menu.addItem(&encoding_menu(
        mtm,
        barim::tr!("인코딩 지정해서 다시 열기", "Reopen with Encoding"),
        sel!(reopenWithEncoding:),
    ));
    file_menu.addItem(&encoding_menu(
        mtm,
        barim::tr!("저장할 인코딩", "Save with Encoding"),
        sel!(setSaveEncoding:),
    ));
    file_menu.addItem(&line_ending_menu(mtm));
    file_menu.addItem(&NSMenuItem::separatorItem(mtm));
    // SAFETY: 앱 델리게이트에 정의된 셀렉터.
    let restore = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(barim::tr!(
                "끝낼 때 열린 파일 기억",
                "Reopen Files at Launch"
            )),
            Some(sel!(toggleRestoreSession:)),
            ns_string!(""),
        )
    };
    file_menu.addItem(&restore);
    file_menu.addItem(&NSMenuItem::separatorItem(mtm));
    for (label, action, key) in [
        (
            barim::tr!("페이지 설정…", "Page Setup…"),
            sel!(runPageLayout:),
            "P",
        ),
        (barim::tr!("인쇄…", "Print…"), sel!(printDocument:), "p"),
    ] {
        // SAFETY: 페이지 설정은 NSApplication, 인쇄는 문서(창 델리게이트)가 받는다.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(label),
                Some(action),
                &NSString::from_str(key),
            )
        };
        file_menu.addItem(&item);
    }

    let edit_menu = add_submenu(
        &bar,
        mtm,
        &NSString::from_str(barim::tr!("편집", "Edit")),
        &[
            Some((barim::tr!("실행 취소", "Undo"), sel!(undo:), "z")),
            Some((barim::tr!("다시 실행", "Redo"), sel!(redo:), "Z")),
            None,
            Some((barim::tr!("오려두기", "Cut"), sel!(cut:), "x")),
            Some((barim::tr!("복사하기", "Copy"), sel!(copy:), "c")),
            Some((barim::tr!("붙이기", "Paste"), sel!(paste:), "v")),
            Some((barim::tr!("전체 선택", "Select All"), sel!(selectAll:), "a")),
            Some((
                barim::tr!(
                    "다른 기기와 클립보드 공유",
                    "Share Clipboard with Other Devices"
                ),
                sel!(toggleShareClipboard:),
                "",
            )),
            None,
            Some((barim::tr!("찾기…", "Find…"), sel!(showFindPanel:), "f")),
            Some((barim::tr!("다음 찾기", "Find Next"), sel!(findNext:), "g")),
            Some((
                barim::tr!("이전 찾기", "Find Previous"),
                sel!(findPrevious:),
                "G",
            )),
            Some((
                barim::tr!("선택한 내용으로 찾기", "Use Selection for Find"),
                sel!(useSelectionForFind:),
                "e",
            )),
            None,
            Some((
                barim::tr!("줄로 이동…", "Go to Line…"),
                sel!(goToLine:),
                "l",
            )),
            None,
            Some((barim::tr!("들여쓰기", "Indent"), sel!(indentLines:), "]")),
            Some((barim::tr!("내어쓰기", "Outdent"), sel!(outdentLines:), "[")),
            Some((
                barim::tr!("주석 넣기/빼기", "Toggle Comment"),
                sel!(toggleComment:),
                "/",
            )),
            Some((
                barim::tr!("줄 복제", "Duplicate Line"),
                sel!(duplicateLines:),
                "D",
            )),
            Some((
                barim::tr!("줄을 위로", "Move Line Up"),
                sel!(moveLinesUp:),
                "\u{F700}",
            )),
            Some((
                barim::tr!("줄을 아래로", "Move Line Down"),
                sel!(moveLinesDown:),
                "\u{F701}",
            )),
            None,
            Some((
                barim::tr!("자동 들여쓰기", "Auto Indent"),
                sel!(toggleAutoIndent:),
                "",
            )),
            Some((barim::tr!("vi 모드", "vi Mode"), sel!(toggleViMode:), "")),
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
        &NSString::from_str(barim::tr!("선택", "Selection")),
        &[
            Some((
                barim::tr!("다음 일치 항목도 선택", "Add Next Occurrence"),
                sel!(addNextOccurrence:),
                "d",
            )),
            Some((
                barim::tr!("위에 커서 추가", "Add Cursor Above"),
                sel!(addCursorAbove:),
                "\u{F700}",
            )),
            Some((
                barim::tr!("아래에 커서 추가", "Add Cursor Below"),
                sel!(addCursorBelow:),
                "\u{F701}",
            )),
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
        &NSString::from_str(barim::tr!("보기", "View")),
        &[
            Some((
                barim::tr!("글자 크게", "Bigger"),
                sel!(makeTextBigger:),
                "+",
            )),
            Some((
                barim::tr!("글자 작게", "Smaller"),
                sel!(makeTextSmaller:),
                "-",
            )),
            Some((
                barim::tr!("기본 크기", "Actual Size"),
                sel!(makeTextStandardSize:),
                "0",
            )),
            Some((barim::tr!("글꼴…", "Font…"), sel!(showFonts:), "t")),
            None,
            Some((
                barim::tr!("자동 줄바꿈", "Wrap Lines"),
                sel!(toggleSoftWrap:),
                "",
            )),
            Some((
                barim::tr!("공백 보기", "Show Whitespace"),
                sel!(toggleWhitespace:),
                "",
            )),
        ],
    );
    view_menu.addItem(&NSMenuItem::separatorItem(mtm));
    view_menu.addItem(&tagged_menu(
        mtm,
        barim::tr!("탭 너비", "Tab Width"),
        sel!(setTabWidth:),
        &[
            (barim::tr!("2칸", "2 Columns"), 2),
            (barim::tr!("4칸", "4 Columns"), 4),
            (barim::tr!("8칸", "8 Columns"), 8),
        ],
    ));
    view_menu.addItem(&tagged_menu(
        mtm,
        barim::tr!("들여쓰기", "Indent"),
        sel!(setIndent:),
        &[
            (barim::tr!("탭", "Tabs"), 0),
            (barim::tr!("공백 2칸", "2 Spaces"), 2),
            (barim::tr!("공백 4칸", "4 Spaces"), 4),
            (barim::tr!("공백 8칸", "8 Spaces"), 8),
        ],
    ));

    let window_menu = add_submenu(
        &bar,
        mtm,
        &NSString::from_str(barim::tr!("윈도우", "Window")),
        &[
            Some((
                barim::tr!("최소화", "Minimize"),
                sel!(performMiniaturize:),
                "m",
            )),
            Some((barim::tr!("확대/축소", "Zoom"), sel!(performZoom:), "")),
            None,
            Some((
                barim::tr!("모두 앞으로 가져오기", "Bring All to Front"),
                sel!(arrangeInFront:),
                "",
            )),
        ],
    );

    // 도움말: macOS가 맨 위에 메뉴 검색 칸을 붙인다. 문서는 웹에 있다 (앱은 네트워크를
    // 쓰지 않고, 브라우저가 연다).
    let help_menu = add_submenu(
        &bar,
        mtm,
        &NSString::from_str(barim::tr!("도움말", "Help")),
        &[
            Some((
                barim::tr!("barim 도움말", "barim Help"),
                sel!(openHelp:),
                "?",
            )),
            None,
            Some((
                barim::tr!("문제 신고·문의…", "Report a Problem…"),
                sel!(openIssues:),
                "",
            )),
            Some((
                barim::tr!("개인정보 처리방침", "Privacy Policy"),
                sel!(openPrivacy:),
                "",
            )),
        ],
    );

    app.setMainMenu(Some(&bar));
    app.setWindowsMenu(Some(&window_menu));
    app.setHelpMenu(Some(&help_menu));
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
        barim::tr!("줄바꿈", "Line Endings"),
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
