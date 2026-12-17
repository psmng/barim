//! 갑자기 꺼졌을 때 저장하지 않은 글 되살리기, 다시 켤 때 창·탭·커서 복원.
//! 파일 형식은 코어(`barim::session`)가 다룬다.

use std::path::{Path, PathBuf};

use barim::session::{self, TabState, WindowState};
use barim::text::file;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, Message};
use objc2_app_kit::{NSScreen, NSWindow};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use super::codec::CfCodec;
use super::document::{self, Document};
use super::mapper::SnapshotMapper;

/// 복구 파일 폴더.
fn recovery_dir() -> Option<PathBuf> {
    Some(session::data_dir()?.join("recovery"))
}

/// 이 프로세스의 문서 `id`의 복구 파일.
pub fn recovery_file(id: u64) -> Option<PathBuf> {
    Some(recovery_dir()?.join(session::recovery_name(std::process::id(), id)))
}

fn session_file() -> Option<PathBuf> {
    Some(session::data_dir()?.join("session"))
}

/// 갑자기 꺼진 앱이 남긴 글을 새 탭들로 되살린다. 되살린 문서 수.
pub fn recover(mtm: MainThreadMarker) -> usize {
    let Some(dir) = recovery_dir() else {
        return 0;
    };
    for temp in session::stale_temps(&dir, session::process_alive) {
        let _ = std::fs::remove_file(temp);
    }
    let mut count = 0;
    for file in session::orphans(&dir, session::process_alive) {
        let Ok(recovered) = session::read_recovery(&file) else {
            // 못 읽는 것은 남겨 두면 켤 때마다 걸리므로 치운다.
            let _ = std::fs::remove_file(&file);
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
        let f = window.frame();
        windows.push(WindowState {
            frame: [f.origin.x, f.origin.y, f.size.width, f.size.height],
            tabs,
            selected,
        });
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, session::serialize_session(&windows));
}

/// 지난번 끝날 때의 창과 탭을 다시 연다. 없어진 파일은 건너뛴다.
pub fn reopen_session(mtm: MainThreadMarker) {
    let Some(text) = session_file().and_then(|f| std::fs::read_to_string(f).ok()) else {
        return;
    };
    for window in session::parse_session(&text) {
        let mut host: Option<Retained<Document>> = None;
        let mut selected = None;
        for (i, tab) in window.tabs.iter().enumerate() {
            let Some(doc) = open_tab(mtm, &tab.path, host.as_deref(), window.frame) else {
                continue;
            };
            doc.editor().set_view_state(tab.caret, tab.top);
            if i == window.selected || selected.is_none() {
                selected = Some(doc.clone());
            }
            host.get_or_insert(doc);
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
    frame: [f64; 4],
) -> Option<Retained<Document>> {
    if document::with_path(path).is_some() {
        return None;
    }
    let loaded = file::load(path, None, &CfCodec, &SnapshotMapper).ok()?;
    let doc = Document::new(mtm);
    match host {
        Some(host) => {
            doc.show(Some(host.window()));
        }
        None => {
            let [x, y, w, h] = frame;
            let rect = NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
            let screen = NSScreen::mainScreen(mtm);
            let rect = doc
                .window()
                .constrainFrameRect_toScreen(rect, screen.as_deref());
            doc.window().setFrame_display(rect, false);
            doc.show(None);
        }
    }
    // 창 크기가 정해진 뒤에 읽어 넣어야 자동 줄바꿈 폭이 맞는다.
    doc.set_loaded(loaded, path.to_path_buf());
    super::recent_menu::note(path);
    Some(doc)
}
