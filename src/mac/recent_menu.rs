//! 파일 > 최근 사용한 파일 하위 메뉴. 목록은 코어(`barim::recent`)가 다루고,
//! 여기서는 메뉴를 다시 그리고 파일에 남기기만 한다.

use std::cell::{OnceCell, RefCell};
use std::path::{Path, PathBuf};

use barim::recent::{self, Recent};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{NSMenu, NSMenuItem};
use objc2_foundation::{NSString, ns_string};

thread_local! {
    static RECENT: RefCell<Option<Recent>> = const { RefCell::new(None) };
    static MENU: OnceCell<Retained<NSMenu>> = const { OnceCell::new() };
}

/// 파일 메뉴에 넣을 "최근 사용한 파일" 항목을 만든다.
pub fn install(mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let menu = NSMenu::initWithTitle(
        NSMenu::alloc(mtm),
        &NSString::from_str(barim::tr!("최근 사용한 파일", "Open Recent")),
    );
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(barim::tr!(
        "최근 사용한 파일",
        "Open Recent"
    )));
    item.setSubmenu(Some(&menu));
    MENU.with(|m| {
        let _ = m.set(menu);
    });
    RECENT.with_borrow_mut(|r| {
        *r = Some(
            recent::default_file()
                .map(|f| Recent::load(&f))
                .unwrap_or_default(),
        );
    });
    rebuild(mtm);
    item
}

/// 열었거나 저장한 파일을 목록 맨 앞에 넣는다. 다음에 켰을 때도 열 수 있게
/// 보안 범위 북마크도 남긴다 (App Sandbox).
pub fn note(path: &Path) {
    super::sandbox::remember(path);
    change(|r| r.add(path));
}

/// 열 수 없게 된 파일을 뺀다.
pub fn remove(path: &Path) {
    change(|r| r.remove(path));
}

/// 목록을 비운다. 지금 열려 있는 파일 말고는 북마크도 지운다.
pub fn clear() {
    change(Recent::clear);
    let open: Vec<PathBuf> = super::document::all()
        .iter()
        .filter_map(|d| d.path())
        .collect();
    super::sandbox::forget_except(|p| open.iter().any(|o| o == p));
}

/// 메뉴 항목 번호(tag)에 해당하는 경로.
pub fn path_at(index: isize) -> Option<PathBuf> {
    let index = usize::try_from(index).ok()?;
    RECENT.with_borrow(|r| r.as_ref()?.paths().get(index).cloned())
}

fn change(f: impl FnOnce(&mut Recent)) {
    let changed = RECENT.with_borrow_mut(|r| {
        let Some(r) = r.as_mut() else {
            return false;
        };
        f(r);
        if let Some(file) = recent::default_file() {
            // 목록을 못 남겨도 편집에는 지장이 없으니 조용히 넘긴다.
            let _ = r.save(&file);
        }
        true
    });
    if changed && let Some(mtm) = MainThreadMarker::new() {
        rebuild(mtm);
    }
}

/// 목록대로 메뉴 항목을 다시 만든다. 항목의 tag가 목록 번호다.
fn rebuild(mtm: MainThreadMarker) {
    let Some(menu) = MENU.with(|m| m.get().cloned()) else {
        return;
    };
    menu.removeAllItems();
    let paths: Vec<PathBuf> =
        RECENT.with_borrow(|r| r.as_ref().map(|r| r.paths().to_vec()).unwrap_or_default());
    for (i, path) in paths.iter().enumerate() {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let item = menu_item(mtm, &name, Some(sel!(openRecent:)));
        item.setTag(i as isize);
        item.setToolTip(Some(&NSString::from_str(&path.to_string_lossy())));
        menu.addItem(&item);
    }
    if !paths.is_empty() {
        menu.addItem(&NSMenuItem::separatorItem(mtm));
    }
    menu.addItem(&menu_item(
        mtm,
        barim::tr!("메뉴 지우기", "Clear Menu"),
        Some(sel!(clearRecent:)),
    ));
}

fn menu_item(
    mtm: MainThreadMarker,
    title: &str,
    action: Option<objc2::runtime::Sel>,
) -> Retained<NSMenuItem> {
    // SAFETY: 앱 델리게이트에 정의된 셀렉터만 쓴다.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            ns_string!(""),
        )
    }
}

pub fn is_empty() -> bool {
    RECENT.with_borrow(|r| r.as_ref().is_none_or(|r| r.paths().is_empty()))
}
