//! 파일을 창에 끌어다 놓으면 연다.

use std::cell::RefCell;
use std::path::PathBuf;

use objc2::MainThreadMarker;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSDragOperation, NSDraggingInfo, NSPasteboard, NSPasteboardTypeFileURL};
use objc2_foundation::{NSString, NSURL};

use super::app;

thread_local! {
    /// 놓은 파일들. 끌어다 놓기가 끝난 뒤에 연다 (여는 중 경고창이 끌기를 붙잡지 않게).
    static PENDING: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

/// 끌고 온 것에 파일이 있으면 "복사"로 받는다 (아니면 받지 않음).
pub fn operation(info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
    if file_paths(&info.draggingPasteboard()).is_empty() {
        NSDragOperation::None
    } else {
        NSDragOperation::Copy
    }
}

/// 놓은 파일들을 나중에 열 목록에 넣는다. 받았으면 true.
pub fn accept(info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
    let paths = file_paths(&info.draggingPasteboard());
    let any = !paths.is_empty();
    PENDING.with_borrow_mut(|p| p.extend(paths));
    any
}

/// 넣어 둔 파일들을 연다.
pub fn open_pending(mtm: MainThreadMarker) {
    let paths = PENDING.with_borrow_mut(std::mem::take);
    for path in paths {
        app::open_path(mtm, &path);
    }
}

/// 붙임판의 파일 경로들 (폴더는 뺀다).
fn file_paths(pasteboard: &NSPasteboard) -> Vec<PathBuf> {
    // SAFETY: AppKit이 정의한 상수를 읽기만 한다.
    let kind = unsafe { NSPasteboardTypeFileURL };
    let Some(items) = pasteboard.pasteboardItems() else {
        return Vec::new();
    };
    (0..items.count())
        .map(|i| items.objectAtIndex(i))
        .filter_map(|item| item.stringForType(kind))
        .filter_map(|url| NSURL::URLWithString(&url))
        // file:// 만. 다른 주소의 경로 부분을 이 Mac의 파일로 잘못 열지 않는다.
        .filter(|url| url.isFileURL())
        .filter_map(|url| url.path())
        .map(|path: objc2::rc::Retained<NSString>| PathBuf::from(path.to_string()))
        .filter(|path| !path.is_dir())
        .collect()
}
