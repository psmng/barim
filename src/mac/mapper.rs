//! 큰 파일을 APFS 복제본으로 만들어 메모리에 연결한다 ([`Mapping::snapshot`]).
//!
//! 복제본은 원본과 같은 볼륨에 있어야 해서, 먼저 시스템 임시 폴더(보통 내장 디스크)에
//! 해 보고, 안 되면 macOS가 그 볼륨에 정해 둔 임시 폴더(NSItemReplacementDirectory)에
//! 한다. 둘 다 안 되면(APFS가 아닌 디스크 등) 보통처럼 읽는다.

use std::path::{Path, PathBuf};

use barim::text::file::Mapper;
use barim::text::mapped::Mapping;
use objc2_foundation::{
    NSFileManager, NSSearchPathDirectory, NSSearchPathDomainMask, NSString, NSURL,
};

pub struct SnapshotMapper;

impl Mapper for SnapshotMapper {
    fn snapshot(&self, path: &Path) -> Option<Mapping> {
        if let Ok(map) = Mapping::snapshot(path, &std::env::temp_dir()) {
            return Some(map);
        }
        let manager = NSFileManager::defaultManager();
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let dir = manager
            .URLForDirectory_inDomain_appropriateForURL_create_error(
                NSSearchPathDirectory::ItemReplacementDirectory,
                NSSearchPathDomainMask::UserDomainMask,
                Some(&url),
                true,
            )
            .ok()?;
        let map = dir
            .path()
            .and_then(|dir| Mapping::snapshot(path, &PathBuf::from(dir.to_string())).ok());
        // 이 일만을 위해 만든 빈 폴더다.
        let _ = manager.removeItemAtURL_error(&dir);
        map
    }
}
