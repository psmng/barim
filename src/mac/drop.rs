//! 파일을 창에 끌어다 놓으면 연다.

use std::cell::RefCell;
use std::path::PathBuf;

use objc2::runtime::ProtocolObject;
use objc2::{ClassType, MainThreadMarker};
use objc2_app_kit::{NSDragOperation, NSDraggingInfo, NSPasteboard};
use objc2_foundation::{NSArray, NSString, NSURL};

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
///
/// 글(NSPasteboardTypeFileURL 문자열)로 읽지 않고 NSURL 객체로 읽는다. App Sandbox
/// 안에서는 그래야 끌어다 놓은 파일을 읽고 쓸 권한이 함께 넘어온다.
fn file_paths(pasteboard: &NSPasteboard) -> Vec<PathBuf> {
    let classes = NSArray::from_slice(&[NSURL::class()]);
    // SAFETY: NSURL 클래스만 담은 배열을 넘기고, 돌아온 것도 NSURL인지 확인해 쓴다.
    let Some(objects) = (unsafe { pasteboard.readObjectsForClasses_options(&classes, None) })
    else {
        return Vec::new();
    };
    (0..objects.count())
        .filter_map(|i| objects.objectAtIndex(i).downcast::<NSURL>().ok())
        // file:// 만. 다른 주소의 경로 부분을 이 Mac의 파일로 잘못 열지 않는다.
        .filter(|url| url.isFileURL())
        .filter_map(|url| url.path())
        .map(|path: objc2::rc::Retained<NSString>| PathBuf::from(path.to_string()))
        .filter(|path| !path.is_dir())
        .collect()
}
