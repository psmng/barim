//! 큰 파일을 APFS 복제본으로 만들어 메모리에 연결한다 ([`Mapping::snapshot`]).
//!
//! 복제본은 원본과 같은 볼륨에 있어야 하는데, 시스템 임시 폴더(내장 디스크)에서만 만든다.
//! 외장 디스크의 파일을 연결해 두면 그 디스크를 꺼낼 수 없게 되고("사용 중"), 외장
//! 디스크에서는 연결이 보통 읽기보다 느리기도 했다. 그래서 다른 볼륨이나 APFS가 아닌
//! 디스크의 파일은 예전처럼 읽는다.

use std::path::Path;

use barim::text::file::Mapper;
use barim::text::mapped::Mapping;

pub struct SnapshotMapper;

impl Mapper for SnapshotMapper {
    fn snapshot(&self, path: &Path) -> Option<Mapping> {
        Mapping::snapshot(path, &std::env::temp_dir()).ok()
    }
}
