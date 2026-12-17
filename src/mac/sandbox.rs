//! App Sandbox 안에서 파일을 다루는 데 필요한 것들.
//!
//! - 저장: 사용자가 고른 파일 하나에만 쓸 수 있어서 같은 폴더에 임시 파일을 못 만든다.
//!   그때는 macOS가 주는 교체용 폴더(NSItemReplacementDirectory, 같은 볼륨)에 다 쓰고
//!   NSFileManager로 바꿔 단다 ([`ReplacementAside`]).
//! - 다시 열기: 앱을 다시 켜면 전에 고른 파일에 대한 권한이 없어진다. 열거나 저장한
//!   파일마다 보안 범위 북마크를 남겨 두었다가 ([`remember`]), 최근 파일·세션 복원·
//!   복구한 글을 열 때 그 북마크로 권한을 되찾는다 ([`access`]).
//!
//! 샌드박스 밖(개발 중 `cargo run`)에서도 똑같이 동작하므로 따로 나누지 않는다.

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};

use barim::bookmarks::{self, Bookmarks};
use barim::text::file::SaveAside;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_foundation::{
    NSData, NSFileManager, NSFileManagerItemReplacementOptions, NSSearchPathDirectory,
    NSSearchPathDomainMask, NSString, NSURL, NSURLBookmarkCreationOptions,
    NSURLBookmarkResolutionOptions,
};

fn file_url(path: &Path) -> Option<Retained<NSURL>> {
    Some(NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?)))
}

fn url_path(url: &NSURL) -> Option<PathBuf> {
    Some(PathBuf::from(url.path()?.to_string()))
}

/// 교체용 폴더에 쓰고 NSFileManager로 바꿔 단다.
pub struct ReplacementAside;

impl SaveAside for ReplacementAside {
    fn temp_dir(&self, target: &Path) -> Option<PathBuf> {
        // 아직 없는 파일(다른 이름으로 저장)이면 그 폴더를 기준으로 고른다.
        let base = if target.exists() {
            target
        } else {
            target.parent()?
        };
        let url = file_url(base)?;
        let dir = NSFileManager::defaultManager()
            .URLForDirectory_inDomain_appropriateForURL_create_error(
                NSSearchPathDirectory::ItemReplacementDirectory,
                NSSearchPathDomainMask::UserDomainMask,
                Some(&url),
                true,
            )
            .ok()?;
        url_path(&dir)
    }

    fn replace(&self, tmp: &Path, target: &Path) -> io::Result<()> {
        if !target.exists() {
            return std::fs::rename(tmp, target);
        }
        let (Some(original), Some(new)) = (file_url(target), file_url(tmp)) else {
            return Err(io::Error::other("경로를 URL로 바꿀 수 없음"));
        };
        NSFileManager::defaultManager()
            .replaceItemAtURL_withItemAtURL_backupItemName_options_resultingItemURL_error(
                &original,
                &new,
                None,
                NSFileManagerItemReplacementOptions::empty(),
                None,
            )
            .map(|_| ())
            .map_err(|err| io::Error::other(err.localizedDescription().to_string()))
    }
}

thread_local! {
    /// 북마크 목록 (처음 쓸 때 읽는다).
    static BOOKMARKS: RefCell<Option<Bookmarks>> = const { RefCell::new(None) };
    /// 북마크로 권한을 되찾은 파일들. 앱이 끝날 때까지 쥐고 있는다.
    static ACCESSED: RefCell<Vec<(PathBuf, Retained<NSURL>)>> = const { RefCell::new(Vec::new()) };
}

fn with_bookmarks<R>(f: impl FnOnce(&mut Bookmarks) -> R) -> R {
    BOOKMARKS.with_borrow_mut(|b| {
        let b = b.get_or_insert_with(|| {
            bookmarks::default_file()
                .map(|file| Bookmarks::load(&file))
                .unwrap_or_default()
        });
        f(b)
    })
}

fn save_bookmarks(b: &Bookmarks) {
    if let Some(file) = bookmarks::default_file() {
        // 못 남겨도 지금 편집에는 지장이 없다.
        let _ = b.save(&file);
    }
}

/// 지금 권한이 있는 `path`의 보안 범위 북마크를 남긴다 (열거나 저장한 직후).
pub fn remember(path: &Path) {
    let Some(url) = file_url(path) else {
        return;
    };
    let Ok(data) = url.bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
        NSURLBookmarkCreationOptions::WithSecurityScope,
        None,
        None,
    ) else {
        return;
    };
    with_bookmarks(|b| {
        if b.put(path, data.to_vec()) {
            save_bookmarks(b);
        }
    });
}

/// 남겨 둔 북마크로 `path`에 대한 권한을 되찾는다. 북마크가 가리키는 파일이 옮겨졌으면
/// 새 경로를 돌려준다. 북마크가 없거나 풀 수 없으면 `path` 그대로 (권한은 없을 수 있다).
pub fn access(path: &Path) -> PathBuf {
    if ACCESSED.with_borrow(|a| a.iter().any(|(p, _)| p == path)) {
        return path.to_path_buf();
    }
    let Some(data) = with_bookmarks(|b| b.get(path).map(<[u8]>::to_vec)) else {
        return path.to_path_buf();
    };
    let data = NSData::with_bytes(&data);
    let mut stale = Bool::NO;
    // SAFETY: stale은 이 함수가 끝날 때까지 살아 있는 Bool을 가리킨다.
    let resolved = unsafe {
        NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
            &data,
            NSURLBookmarkResolutionOptions::WithSecurityScope
                | NSURLBookmarkResolutionOptions::WithoutUI,
            None,
            &mut stale,
        )
    };
    let Ok(url) = resolved else {
        return path.to_path_buf();
    };
    // SAFETY: 보안 범위 북마크에서 푼 URL. 앱이 끝날 때까지 멈추지 않는다.
    if !unsafe { url.startAccessingSecurityScopedResource() } {
        return path.to_path_buf();
    }
    let now = url_path(&url).unwrap_or_else(|| path.to_path_buf());
    ACCESSED.with_borrow_mut(|a| {
        a.push((path.to_path_buf(), url.clone()));
        if now != path {
            a.push((now.clone(), url));
        }
    });
    if stale.as_bool() || now != path {
        remember(&now);
    }
    now
}

/// `keep`이 false인 경로의 북마크를 지운다 (최근 목록 비우기).
pub fn forget_except(keep: impl Fn(&Path) -> bool) {
    with_bookmarks(|b| {
        if b.retain(keep) {
            save_bookmarks(b);
        }
    });
}
