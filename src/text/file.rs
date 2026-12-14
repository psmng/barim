//! 파일 읽기와 안전한 저장.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::Buffer;
use super::encoding::{self, Codec, Encoding};

pub struct Loaded {
    pub buffer: Buffer,
    /// 읽은 인코딩. 저장할 때 같은 인코딩으로 쓴다.
    pub encoding: Encoding,
}

/// 파일을 읽어 버퍼로 만든다.
///
/// `forced`가 없으면 인코딩을 알아낸다. 알아낸 인코딩으로 못 읽으면
/// ISO 8859-1로 읽는다 (어떤 바이트도 그대로 읽고 그대로 저장되므로 잃는 것이 없다).
/// `forced`로 못 읽으면 InvalidData 오류.
pub fn load(path: &Path, forced: Option<Encoding>, codec: &dyn Codec) -> io::Result<Loaded> {
    let bytes = fs::read(path)?;
    let guess = forced.unwrap_or_else(|| Encoding::detect(&bytes));
    let (text, encoding) = match encoding::decode(bytes, guess, codec) {
        Ok(text) => (text, guess),
        Err(_) if forced.is_some() => {
            let message = format!("{}(으)로 읽을 수 없는 바이트가 있습니다.", guess.name());
            return Err(io::Error::new(io::ErrorKind::InvalidData, message));
        }
        Err(bytes) => {
            let text =
                encoding::decode(bytes, Encoding::Latin1, codec).expect("ISO 8859-1은 늘 읽힌다");
            (text, Encoding::Latin1)
        }
    };
    Ok(Loaded {
        buffer: Buffer::from_bytes(text.into_bytes()),
        encoding,
    })
}

/// 저장하려는 인코딩에 없는 글자가 있을 때의 오류 (io::Error 안에 든다).
#[derive(Debug)]
pub struct Unrepresentable(pub Encoding);

impl std::fmt::Display for Unrepresentable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}에 없는 글자가 있습니다.", self.0.name())
    }
}

impl std::error::Error for Unrepresentable {}

/// `save`가 인코딩에 없는 글자 때문에 실패했는지.
pub fn is_unrepresentable(err: &io::Error) -> bool {
    err.get_ref().is_some_and(|e| e.is::<Unrepresentable>())
}

/// 버퍼를 파일에 저장한다.
///
/// 같은 폴더의 임시 파일에 다 쓰고 디스크에 확실히 내린 뒤 이름을 바꿔치기한다.
/// 저장 도중 앱이 죽거나 디스크가 꽉 차도 원래 파일은 멀쩡하다.
/// 원래 파일의 권한은 유지하고, 심볼릭 링크면 링크가 가리키는 파일을 바꾼다.
/// UTF-8은 버퍼 조각을 그대로 쓰고, 다른 인코딩은 통째로 바꿔서 쓴다.
pub fn save(path: &Path, buffer: &Buffer, encoding: Encoding, codec: &dyn Codec) -> io::Result<()> {
    let converted = match encoding {
        Encoding::Utf8 | Encoding::Utf8Bom => None,
        _ => match encoding::encode(&buffer.text(), encoding, codec) {
            Some(bytes) => Some(bytes),
            None => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    Unrepresentable(encoding),
                ));
            }
        },
    };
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
        match &converted {
            Some(bytes) => file.write_all(bytes)?,
            None => {
                if encoding == Encoding::Utf8Bom {
                    file.write_all(&[0xEF, 0xBB, 0xBF])?;
                }
                for chunk in buffer.chunks() {
                    file.write_all(chunk)?;
                }
            }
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
    use crate::text::encoding::tests::FakeCodec;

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
        let mut loaded = load(&path, None, &FakeCodec).unwrap();
        assert_eq!(loaded.encoding, Encoding::Utf8);
        loaded.buffer.insert(0, "맨 앞 ");
        let end = loaded.buffer.len();
        loaded.buffer.insert(end, "끝");
        save(&path, &loaded.buffer, loaded.encoding, &FakeCodec).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "맨 앞 첫 줄\r\n둘째 줄\r\n끝"
        );
        // 임시 파일이 남지 않아야 한다.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unknown_bytes_load_as_latin1_and_save_unchanged() {
        let dir = temp_dir("latin1");
        let path = dir.join("b.txt");
        let bytes = b"ok \x80\xff end".to_vec();
        fs::write(&path, &bytes).unwrap();
        let loaded = load(&path, None, &FakeCodec).unwrap();
        assert_eq!(loaded.encoding, Encoding::Latin1);
        assert_eq!(loaded.buffer.text(), "ok \u{80}\u{ff} end");
        save(&path, &loaded.buffer, loaded.encoding, &FakeCodec).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn legacy_encoding_round_trip_and_unrepresentable() {
        let dir = temp_dir("cp949");
        let path = dir.join("k.txt");
        fs::write(&path, b"\xC7\xD1 a").unwrap();
        let mut loaded = load(&path, None, &FakeCodec).unwrap();
        assert_eq!(loaded.encoding, Encoding::Cp949);
        assert_eq!(loaded.buffer.text(), "한 a");
        loaded.buffer.insert(0, "가");
        save(&path, &loaded.buffer, Encoding::Cp949, &FakeCodec).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"\xB0\xA1\xC7\xD1 a");

        // CP949에 없는 글자는 저장하지 않고, 파일도 그대로 둔다.
        loaded.buffer.insert(0, "😀");
        let err = save(&path, &loaded.buffer, Encoding::Cp949, &FakeCodec).unwrap_err();
        assert!(is_unrepresentable(&err));
        assert_eq!(fs::read(&path).unwrap(), b"\xB0\xA1\xC7\xD1 a");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn forced_encoding_reads_or_fails() {
        let dir = temp_dir("forced");
        let path = dir.join("f.txt");
        fs::write(&path, b"\xC7\xD1").unwrap();
        let loaded = load(&path, Some(Encoding::Latin1), &FakeCodec).unwrap();
        assert_eq!(loaded.buffer.text(), "\u{c7}\u{d1}");
        let err = load(&path, Some(Encoding::Utf8), &FakeCodec).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn utf8_bom_is_kept() {
        let dir = temp_dir("bom");
        let path = dir.join("bom.txt");
        fs::write(&path, b"\xEF\xBB\xBFhi").unwrap();
        let loaded = load(&path, None, &FakeCodec).unwrap();
        assert_eq!(loaded.encoding, Encoding::Utf8Bom);
        assert_eq!(loaded.buffer.text(), "hi");
        save(&path, &loaded.buffer, loaded.encoding, &FakeCodec).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"\xEF\xBB\xBFhi");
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

        save(
            &link,
            &Buffer::from_bytes(b"new".to_vec()),
            Encoding::Utf8,
            &FakeCodec,
        )
        .unwrap();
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
        let buffer = Buffer::from_bytes("새 파일".as_bytes().to_vec());
        save(&path, &buffer, Encoding::Utf8, &FakeCodec).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "새 파일");
        fs::remove_dir_all(&dir).unwrap();
    }
}
