//! 최근 사용한 파일 목록. 한 줄에 경로 하나인 작은 글 파일에 남긴다.
//!
//! macOS의 NSDocumentController 목록은 .app 번들과 문서 형식 선언이 있어야
//! 제대로 동작하므로, 가볍게 직접 관리한다.

use std::io;
use std::path::{Path, PathBuf};

/// 기억할 최대 개수.
pub const MAX: usize = 10;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Recent {
    /// 최근 것이 앞.
    paths: Vec<PathBuf>,
}

impl Recent {
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// 맨 앞에 넣는다. 이미 있으면 앞으로 옮긴다.
    pub fn add(&mut self, path: &Path) {
        self.remove(path);
        self.paths.insert(0, path.to_path_buf());
        self.paths.truncate(MAX);
    }

    pub fn remove(&mut self, path: &Path) {
        self.paths.retain(|p| p != path);
    }

    pub fn clear(&mut self) {
        self.paths.clear();
    }

    /// 저장된 글에서 읽는다. 빈 줄과 상대 경로는 건너뛴다.
    pub fn parse(text: &str) -> Self {
        let mut recent = Self::default();
        for line in text.lines().rev() {
            let path = Path::new(line);
            if path.is_absolute() {
                recent.add(path);
            }
        }
        recent
    }

    /// 저장할 글. 줄바꿈이 든 경로나 UTF-8이 아닌 경로는 남기지 않는다.
    pub fn serialize(&self) -> String {
        let mut text = String::new();
        for path in &self.paths {
            if let Some(s) = path.to_str()
                && !s.contains('\n')
            {
                text.push_str(s);
                text.push('\n');
            }
        }
        text
    }

    /// 파일에서 읽는다. 없거나 못 읽으면 빈 목록.
    pub fn load(file: &Path) -> Self {
        std::fs::read_to_string(file)
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, self.serialize())
    }
}

/// 목록 파일 위치: ~/Library/Application Support/barim/recent
pub fn default_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(Path::new(&home).join("Library/Application Support/barim/recent"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(r: &Recent) -> Vec<&str> {
        r.paths().iter().map(|p| p.to_str().unwrap()).collect()
    }

    #[test]
    fn add_moves_to_front_and_caps() {
        let mut r = Recent::default();
        for i in 0..12 {
            r.add(Path::new(&format!("/f{i}")));
        }
        assert_eq!(r.paths().len(), MAX);
        assert_eq!(r.paths()[0], Path::new("/f11"));
        r.add(Path::new("/f5"));
        assert_eq!(list(&r)[..3], ["/f5", "/f11", "/f10"]);
        assert_eq!(r.paths().len(), MAX);
    }

    #[test]
    fn round_trip_keeps_order() {
        let mut r = Recent::default();
        r.add(Path::new("/a/옛 파일.txt"));
        r.add(Path::new("/b"));
        let back = Recent::parse(&r.serialize());
        assert_eq!(back, r);
        assert_eq!(list(&back), ["/b", "/a/옛 파일.txt"]);
    }

    #[test]
    fn parse_skips_junk() {
        let r = Recent::parse("/x\n\nrelative\n/y\n/x\n");
        assert_eq!(list(&r), ["/x", "/y"]);
    }

    #[test]
    fn newline_paths_are_not_saved() {
        let mut r = Recent::default();
        r.add(Path::new("/a\nb"));
        r.add(Path::new("/ok"));
        assert_eq!(r.serialize(), "/ok\n");
    }

    #[test]
    fn save_and_load() {
        let dir = std::env::temp_dir().join(format!("barim-recent-{}", std::process::id()));
        let file = dir.join("sub/recent");
        let mut r = Recent::default();
        r.add(Path::new("/z"));
        r.save(&file).unwrap();
        assert_eq!(Recent::load(&file), r);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(Recent::load(&file), Recent::default());
    }
}
