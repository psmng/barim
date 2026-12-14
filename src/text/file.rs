//! 파일 읽기와 안전한 저장.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::Buffer;

pub struct Loaded {
    pub buffer: Buffer,
    /// UTF-8이 아니어서 깨진 바이트를 �로 바꿨는지. 그대로 저장하면 원래 바이트가 사라진다.
    pub lossy: bool,
}

/// 파일을 읽어 버퍼로 만든다. UTF-8이 아니면 깨진 바이트를 �로 바꾼다.
/// (다른 인코딩 지원은 이후 단계)
pub fn load(path: &Path) -> io::Result<Loaded> {
    let bytes = fs::read(path)?;
    let (bytes, lossy) = match String::from_utf8(bytes) {
        Ok(text) => (text.into_bytes(), false),
        Err(err) => (
            String::from_utf8_lossy(err.as_bytes())
                .into_owned()
                .into_bytes(),
            true,
        ),
    };
    Ok(Loaded {
        buffer: Buffer::from_bytes(bytes),
        lossy,
    })
}

/// 버퍼를 파일에 저장한다.
///
/// 같은 폴더의 임시 파일에 다 쓰고 디스크에 확실히 내린 뒤 이름을 바꿔치기한다.
/// 저장 도중 앱이 죽거나 디스크가 꽉 차도 원래 파일은 멀쩡하다.
/// 원래 파일의 권한은 유지하고, 심볼릭 링크면 링크가 가리키는 파일을 바꾼다.
pub fn save(path: &Path, buffer: &Buffer) -> io::Result<()> {
    let target = resolve_symlink(path);
    let dir = target
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::other("파일 이름이 없음"))?;
    let tmp = dir.join(format!(
        ".{}.barim-{}.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));

    let result = (|| {
        let mut file = File::create(&tmp)?;
        for chunk in buffer.chunks() {
            file.write_all(chunk)?;
        }
        file.sync_all()?;
        if let Ok(meta) = fs::metadata(&target) {
            fs::set_permissions(&tmp, meta.permissions())?;
        }
        fs::rename(&tmp, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn resolve_symlink(path: &Path) -> PathBuf {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        }
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 테스트마다 따로 쓰는 임시 폴더.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("barim-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn save_and_load_round_trip_after_edits() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("a.txt");
        fs::write(&path, "첫 줄\r\n둘째 줄\r\n").unwrap();
        let mut loaded = load(&path).unwrap();
        assert!(!loaded.lossy);
        loaded.buffer.insert(0, "맨 앞 ");
        let end = loaded.buffer.len();
        loaded.buffer.insert(end, "끝");
        save(&path, &loaded.buffer).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "맨 앞 첫 줄\r\n둘째 줄\r\n끝"
        );
        // 임시 파일이 남지 않아야 한다.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn invalid_utf8_is_marked_lossy() {
        let dir = temp_dir("lossy");
        let path = dir.join("b.txt");
        fs::write(&path, b"ok \xff\xfe end").unwrap();
        let loaded = load(&path).unwrap();
        assert!(loaded.lossy);
        assert_eq!(loaded.buffer.text(), "ok �� end");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn save_keeps_permissions_and_follows_symlink() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = temp_dir("perm");
        let real = dir.join("real.sh");
        fs::write(&real, "old").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o750)).unwrap();
        let link = dir.join("link.sh");
        symlink(&real, &link).unwrap();

        save(&link, &Buffer::from_bytes(b"new".to_vec())).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&real).unwrap(), "new");
        let mode = fs::metadata(&real).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o750);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_creates_new_file() {
        let dir = temp_dir("new");
        let path = dir.join("new.txt");
        save(&path, &Buffer::from_bytes("새 파일".as_bytes().to_vec())).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "새 파일");
        fs::remove_dir_all(&dir).unwrap();
    }
}
