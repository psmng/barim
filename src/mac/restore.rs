//! 갑자기 꺼졌을 때 저장하지 않은 글 되살리기, 다시 켤 때 창·탭·커서 복원.
//! 파일 형식은 코어(`barim::session`)가 다룬다.

use std::path::{Path, PathBuf};

use barim::session::{self, TabState, WindowState};
use barim::text::file;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, Message};
use objc2_app_kit::{NSApplication, NSScreen, NSWindow, NSWindowTabbingMode};
use objc2_foundation::{
    NSNumber, NSPoint, NSRect, NSSize, NSString, NSURL, NSURLIsExcludedFromBackupKey,
};

use super::codec::CfCodec;
use super::document::{self, Document};
use super::mapper::SnapshotMapper;

/// 복구 파일 폴더.
fn recovery_dir() -> Option<PathBuf> {
    Some(session::data_dir()?.join("recovery"))
}

/// 데이터 폴더를 나만 들어갈 수 있게(700) 만들고, 복구 폴더는 Time Machine 백업에서
/// 뺀다 (저장하지 않은 글, 비밀이 든 글의 사본이 백업에 남지 않게).
fn prepare_dirs(recovery: &Path) {
    if let Some(data) = recovery.parent() {
        let _ = session::private_dir(data);
    }
    if session::private_dir(recovery).is_err() {
        return;
    }
    let Some(path) = recovery.to_str() else {
        return;
    };
    let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path), true);
    let yes = NSNumber::new_bool(true);
    // SAFETY: Foundation 상수 키에 그 키가 받는 NSNumber(BOOL)를 넘긴다.
    let _ = unsafe { url.setResourceValue_forKey_error(Some(&yes), NSURLIsExcludedFromBackupKey) };
}

thread_local! {
    /// 이 실행의 이름표 (복구 폴더의 잠금). 켤 때 [`recover`]가 잡는다. 못 잡으면
    /// 복구 파일을 남기지 않는다 (다른 실행이 주인 없는 것으로 보고 가져가지 않게).
    static OWNER: std::cell::OnceCell<Option<session::Owner>> = const { std::cell::OnceCell::new() };
}

/// 정상으로 끝날 때 이 실행의 잠금 파일을 지운다. 남은 복구 파일이 있으면 (지우지 못한
/// 것) 다음 실행이 주인 없는 것으로 알아보도록 그대로 둔다 (잠금은 프로세스가 끝나면 풀린다).
pub fn release_owner() {
    let Some(dir) = recovery_dir() else {
        return;
    };
    OWNER.with(|o| {
        let Some(Some(owner)) = o.get() else {
            return;
        };
        let prefix = format!("{}-", owner.name());
        let left = std::fs::read_dir(&dir).is_ok_and(|entries| {
            entries
                .filter_map(|e| e.ok())
                .any(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        });
        if !left {
            let _ = std::fs::remove_file(dir.join(format!("{}.lock", owner.name())));
        }
    });
}

/// 이 실행의 문서 `id`의 복구 파일.
pub fn recovery_file(id: u64) -> Option<PathBuf> {
    let dir = recovery_dir()?;
    let name = OWNER.with(|o| {
        o.get_or_init(|| session::Owner::claim(&dir).ok())
            .as_ref()
            .map(|owner| session::recovery_name(owner.name(), id))
    })?;
    Some(dir.join(name))
}

fn session_file() -> Option<PathBuf> {
    Some(session::data_dir()?.join("session"))
}

/// 갑자기 꺼진 앱이 남긴 글을 새 탭들로 되살린다. 되살린 문서 수.
pub fn recover(mtm: MainThreadMarker) -> usize {
    let Some(dir) = recovery_dir() else {
        return 0;
    };
    prepare_dirs(&dir);
    // 내 이름표를 먼저 잡는다. 새 이름이라 아래 주인 없는 파일과 겹치지 않는다.
    let _ = recovery_file(0);
    let alive = |owner: &str| session::owner_alive(&dir, owner);
    for temp in session::stale_temps(&dir, alive) {
        let _ = std::fs::remove_file(temp);
    }
    // 다 읽어 둔 뒤에 문서를 만든다: 되살린 파일을 이 실행의 이름으로 옮길 때 아직
    // 안 읽은 다른 파일을 덮어쓰지 않게.
    let found: Vec<_> = session::orphans(&dir, alive)
        .into_iter()
        .map(|file| (session::read_recovery(&file), file))
        .collect();
    for lock in session::stale_locks(&dir, alive) {
        let _ = std::fs::remove_file(lock);
    }
    let mut count = 0;
    for (recovered, file) in found {
        let Ok(recovered) = recovered else {
            // 못 읽는 것은 켤 때마다 걸리지 않게 옆으로 치우되, 지우지는 않는다
            // (글이 들어 있을 수 있다).
            let mut bad = file.clone().into_os_string();
            bad.push(".bad");
            let _ = std::fs::rename(&file, bad);
            continue;
        };
        let host = document::current(mtm);
        let doc = Document::new(mtm);
        doc.set_recovered(recovered, &file);
        doc.show(host.as_ref().map(|h| h.window()));
        count += 1;
    }
    count
}

/// 열린 창과 탭, 커서 위치를 남긴다 (끝날 때). 새 문서(경로 없음)는 빼고,
/// 남길 것이 없으면 빈 세션을 쓴다.
pub fn save_session() {
    let Some(file) = session_file() else {
        return;
    };
    let docs = document::all();
    let mut seen: Vec<*const NSWindow> = Vec::new();
    let mut windows = Vec::new();
    for doc in &docs {
        let window = doc.window();
        if seen.contains(&(window as *const NSWindow)) {
            continue;
        }
        // 탭 순서대로. 탭이 없는 창이면 자기 하나.
        let group: Vec<Retained<NSWindow>> = match window.tabbedWindows() {
            Some(list) => (0..list.count()).map(|i| list.objectAtIndex(i)).collect(),
            None => vec![window.retain()],
        };
        let selected_window = window.tabGroup().and_then(|g| g.selectedWindow());
        let mut tabs = Vec::new();
        let mut selected = 0;
        for w in &group {
            seen.push(&**w as *const NSWindow);
            let Some(doc) = docs.iter().find(|d| std::ptr::eq(d.window(), &**w)) else {
                continue;
            };
            let Some(path) = doc.path() else {
                continue;
            };
            if selected_window
                .as_deref()
                .is_some_and(|s| std::ptr::eq(s, &**w))
            {
                selected = tabs.len();
            }
            let (caret, top) = doc.editor().view_state();
            tabs.push(TabState { path, caret, top });
        }
        // 뒤에 있는 탭의 창은 예전 크기를 갖고 있으므로 보이는 탭의 크기를 남긴다.
        let f = selected_window.as_deref().unwrap_or(window).frame();
        windows.push(WindowState {
            frame: [f.origin.x, f.origin.y, f.size.width, f.size.height].map(|v| v.round() as i64),
            tabs,
            selected,
        });
    }
    let text = session::serialize_session(&windows);
    let _ = session::write_private(&file, |out| out.write_all(text.as_bytes()));
}

/// 지금 탭 묶음마다 앞에 보이는 창과 key 창. 끝낼 때 저장을 묻느라 다른 탭을
/// 앞으로 꺼내도, 묻기가 끝나면 [`reselect`]로 되돌려 그대로 기억한다.
pub fn selection(mtm: MainThreadMarker) -> (Vec<Retained<NSWindow>>, Option<Retained<NSWindow>>) {
    let mut selected = Vec::new();
    for doc in document::all() {
        if let Some(w) = doc.window().tabGroup().and_then(|g| g.selectedWindow())
            && !selected
                .iter()
                .any(|s: &Retained<NSWindow>| std::ptr::eq(&**s, &*w))
        {
            selected.push(w);
        }
    }
    // 주 창이 없으면 (화면 잠김, 다른 앱 사용 중) 아무것도 앞으로 내지 않는다.
    // document::current는 그때 마지막 문서를 고르므로 쓰지 않는다.
    let key = NSApplication::sharedApplication(mtm).mainWindow();
    (selected, key)
}

pub fn reselect((selected, key): (Vec<Retained<NSWindow>>, Option<Retained<NSWindow>>)) {
    for w in &selected {
        if let Some(group) = w.tabGroup() {
            group.setSelectedWindow(Some(w));
        }
    }
    if let Some(key) = key {
        key.makeKeyAndOrderFront(None);
    }
}

/// 남긴 세션을 지운다 (기억하기를 끌 때).
pub fn forget_session() {
    if let Some(file) = session_file() {
        let _ = std::fs::remove_file(file);
    }
}

/// 지난번 끝날 때의 창과 탭을 다시 연다. 없어진 파일은 건너뛴다.
pub fn reopen_session(mtm: MainThreadMarker) {
    let Some(text) = session_file().and_then(|f| std::fs::read_to_string(f).ok()) else {
        return;
    };
    for window in session::parse_session(&text) {
        // 새 탭은 바로 앞에 연 탭 뒤에 붙인다 (첫 탭 뒤에 붙이면 순서가 뒤집힌다).
        let mut last: Option<Retained<Document>> = None;
        let mut selected = None;
        for (i, tab) in window.tabs.iter().enumerate() {
            let Some(doc) = open_tab(mtm, &tab.path, last.as_deref(), window.frame) else {
                continue;
            };
            doc.editor().set_view_state(tab.caret, tab.top);
            if i == window.selected || selected.is_none() {
                selected = Some(doc.clone());
            }
            last = Some(doc);
        }
        if let Some(doc) = selected {
            doc.window().makeKeyAndOrderFront(None);
        }
    }
}

/// 파일을 연다. `host`가 있으면 그 창의 탭으로, 없으면 `frame` 크기의 새 창으로.
/// 이미 열린 파일이거나 못 읽으면 None.
fn open_tab(
    mtm: MainThreadMarker,
    path: &Path,
    host: Option<&Document>,
    frame: [i64; 4],
) -> Option<Retained<Document>> {
    if document::with_path(path).is_some() {
        return None;
    }
    // 다시 켠 뒤라 북마크로 권한을 되찾아야 읽을 수 있다 (App Sandbox).
    let path = &super::sandbox::access(path);
    let loaded = file::load(path, None, &CfCodec, &SnapshotMapper).ok()?;
    let doc = Document::new(mtm);
    match host {
        Some(host) => {
            doc.show(Some(host.window()));
        }
        None => {
            let [x, y, w, h] = frame.map(|v| v as f64);
            let rect = NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
            let screen = NSScreen::mainScreen(mtm);
            let rect = doc
                .window()
                .constrainFrameRect_toScreen(rect, screen.as_deref());
            let window = doc.window();
            window.setFrame_display(rect, false);
            // 따로 있던 창은 따로 연다: 자동 탭 모으기가 앞 창에 붙이지 않게
            // 띄우는 동안만 끈다.
            window.setTabbingMode(NSWindowTabbingMode::Disallowed);
            doc.show(None);
            window.setTabbingMode(NSWindowTabbingMode::Preferred);
        }
    }
    // 창 크기가 정해진 뒤에 읽어 넣어야 자동 줄바꿈 폭이 맞는다.
    doc.set_loaded(loaded, path.to_path_buf());
    super::recent_menu::note(path);
    Some(doc)
}
