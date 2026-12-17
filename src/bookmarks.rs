//! 파일마다 남겨 두는 북마크(macOS 보안 범위 북마크 같은 불투명 바이트) 목록.
//!
//! App Sandbox 안에서는 사용자가 고른 파일에만 손댈 수 있고, 앱을 다시 켜면 그 권한이
//! 사라진다. 최근 파일, 세션 복원, 복구한 글의 원래 파일을 다시 열려면 파일을 열 때
//! 받은 북마크가 있어야 한다. 이 모듈은 경로와 북마크를 짝지어 파일에 남기기만 한다
//! (북마크를 만들고 푸는 것은 플랫폼 계층).
//!
//! 파일 형식: 한 줄에 `<북마크 16진수>\t<경로>`, 최근 것이 앞.

use std::io;
use std::path::{Path, PathBuf};

/// 기억할 최대 개수 (최근 목록 10개, 열린 탭들보다 넉넉히).
pub const MAX: usize = 64;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Bookmarks {
    /// 최근 것이 앞.
    entries: Vec<(PathBuf, Vec<u8>)>,
}

impl Bookmarks {
    pub fn get(&self, path: &Path) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, data)| data.as_slice())
    }

    /// 맨 앞에 넣는다 (이미 있으면 바꾸고 앞으로). 바뀐 것이 있으면 true.
    pub fn put(&mut self, path: &Path, data: Vec<u8>) -> bool {
        if self
            .entries
            .first()
            .is_some_and(|(p, d)| p == path && *d == data)
        {
            return false;
        }
        self.entries.retain(|(p, _)| p != path);
        self.entries.insert(0, (path.to_path_buf(), data));
        self.entries.truncate(MAX);
        true
    }

    /// `keep`이 false인 것을 뺀다. 뺀 것이 있으면 true.
    pub fn retain(&mut self, keep: impl Fn(&Path) -> bool) -> bool {
        let before = self.entries.len();
        self.entries.retain(|(p, _)| keep(p));
        self.entries.len() != before
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn parse(text: &str) -> Self {
        let mut entries = Vec::new();
        for line in text.lines() {
            let Some((hex, path)) = line.split_once('\t') else {
                continue;
            };
            let path = Path::new(path);
            if let Some(data) = from_hex(hex)
                && path.is_absolute()
                && !entries.iter().any(|(p, _)| p == path)
            {
                entries.push((path.to_path_buf(), data));
            }
        }
        entries.truncate(MAX);
        Bookmarks { entries }
    }

    /// 줄바꿈이 든 경로나 UTF-8이 아닌 경로는 남기지 않는다.
    pub fn serialize(&self) -> String {
        let mut out = String::new();
        for (path, data) in &self.entries {
            let Some(path) = path.to_str().filter(|p| !p.contains('\n')) else {
                continue;
            };
            for b in data {
                out.push_str(&format!("{b:02x}"));
            }
            out.push('\t');
            out.push_str(path);
            out.push('\n');
        }
        out
    }

    /// 파일에서 읽는다. 없거나 못 읽으면 빈 목록.
    pub fn load(file: &Path) -> Self {
        std::fs::read_to_string(file)
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    /// 나만 읽는 파일로 남긴다.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        let text = self.serialize();
        crate::session::write_private(file, |out| out.write_all(text.as_bytes()))
    }
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    if hex.is_empty() || !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

/// 목록 파일 위치: <데이터 폴더>/bookmarks
pub fn default_file() -> Option<PathBuf> {
    Some(crate::session::data_dir()?.join("bookmarks"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_get_round_trip_and_cap() {
        let mut b = Bookmarks::default();
        assert!(b.put(Path::new("/a/옛 파일.txt"), vec![0, 1, 0xff]));
        assert!(!b.put(Path::new("/a/옛 파일.txt"), vec![0, 1, 0xff]));
        assert!(b.put(Path::new("/b\tc"), vec![7]));
        assert!(b.put(Path::new("/bad\nline"), vec![9]));
        let back = Bookmarks::parse(&b.serialize());
        assert_eq!(
            back.get(Path::new("/a/옛 파일.txt")),
            Some(&[0, 1, 0xff][..])
        );
        assert_eq!(back.get(Path::new("/b\tc")), Some(&[7][..]));
        assert_eq!(back.get(Path::new("/bad\nline")), None);
        assert_eq!(back.len(), 2);
        for i in 0..MAX + 5 {
            b.put(Path::new(&format!("/f{i}")), vec![1]);
        }
        assert_eq!(b.len(), MAX);
        assert!(b.get(Path::new(&format!("/f{}", MAX + 4))).is_some());
        assert!(b.retain(|p| p == Path::new("/f3")) || b.is_empty());
    }

    #[test]
    fn parse_skips_junk() {
        let b = Bookmarks::parse("zz\t/x\n0\t/y\n01\trelative\n\n02\t/ok\n03\t/ok\n");
        assert_eq!(b.len(), 1);
        assert_eq!(b.get(Path::new("/ok")), Some(&[2][..]));
    }
}
