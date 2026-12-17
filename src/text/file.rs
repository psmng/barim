//! 파일 읽기와 안전한 저장.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::Buffer;
use super::encoding::{self, Codec, Encoding};

/// 디스크의 파일 상태. 바깥에서 파일을 바꿨는지 알아볼 때 비교한다
/// (내용을 다시 읽지 않고 크기·수정 시각·파일 번호만 본다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    inode: (u64, u64),
}

impl Stamp {
    /// `path`의 지금 상태. 파일이 없으면 NotFound 오류.
    pub fn of(path: &Path) -> io::Result<Stamp> {
        let meta = fs::metadata(path)?;
        #[cfg(unix)]
        let inode = {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino())
        };
        Ok(Stamp {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            inode,
        })
    }

    /// 한 줄 글로 (복구 파일에 남긴다).
    pub fn encode(&self) -> String {
        let modified = self
            .modified
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or_else(|| "-".to_string(), |d| d.as_nanos().to_string());
        #[cfg(unix)]
        let inode = format!(" {} {}", self.inode.0, self.inode.1);
        #[cfg(not(unix))]
        let inode = String::new();
        format!("{} {modified}{inode}", self.len)
    }

    /// [`Stamp::encode`]의 거꾸로.
    pub fn decode(text: &str) -> Option<Stamp> {
        let mut parts = text.split(' ');
        let len = parts.next()?.parse().ok()?;
        let modified = match parts.next()? {
            "-" => None,
            nanos => {
                let nanos: u128 = nanos.parse().ok()?;
                let d = std::time::Duration::new(
                    u64::try_from(nanos / 1_000_000_000).ok()?,
                    (nanos % 1_000_000_000) as u32,
                );
                Some(std::time::UNIX_EPOCH + d)
            }
        };
        #[cfg(unix)]
        let inode = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        Some(Stamp {
            len,
            modified,
            #[cfg(unix)]
            inode,
        })
    }
}

/// 큰 파일을 복사 없이 여는 방법. 플랫폼이 준다 (맥: APFS 복제본을 메모리에 연결).
pub trait Mapper {
    /// `path`의 지금 내용을 연결해 돌려준다. 할 수 없으면 None (그때는 보통처럼 읽는다).
    #[cfg(unix)]
    fn snapshot(&self, path: &Path) -> Option<super::mapped::Mapping>;
}

/// 늘 보통처럼 읽는다.
pub struct NoMapper;

impl Mapper for NoMapper {
    #[cfg(unix)]
    fn snapshot(&self, _path: &Path) -> Option<super::mapped::Mapping> {
        None
    }
}

/// 이보다 작은 파일은 그냥 읽는다 (복제·연결하는 수고가 더 크다).
pub const MAP_MIN_BYTES: u64 = 1 << 20;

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
///
/// [`MAP_MIN_BYTES`] 이상인 UTF-8 파일은 `mapper`로 메모리에 연결해 복사 없이 연다.
pub fn load(
    path: &Path,
    forced: Option<Encoding>,
    codec: &dyn Codec,
    mapper: &dyn Mapper,
) -> io::Result<Loaded> {
    let meta = fs::metadata(path)?;
    // FIFO나 장치 파일(/dev/zero 등)은 읽다가 멈추거나 끝없이 읽으므로 열지 않는다.
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::tr!("보통 파일이 아닙니다.", "Not a regular file."),
        ));
    }
    #[cfg(unix)]
    if meta.len() >= MAP_MIN_BYTES
        && let Some(map) = mapper.snapshot(path)
    {
        return load_mapped(map, forced, codec);
    }
    #[cfg(not(unix))]
    let _ = mapper;
    load_bytes(fs::read(path)?, forced, codec)
}

/// 연결한 파일이 UTF-8이면 그대로 버퍼로, 아니면 복사해서 보통처럼 읽는다.
#[cfg(unix)]
fn load_mapped(
    map: super::mapped::Mapping,
    forced: Option<Encoding>,
    codec: &dyn Codec,
) -> io::Result<Loaded> {
    let encoding = forced.or_else(|| Encoding::detect_marked(&map));
    let skip = match encoding {
        None | Some(Encoding::Utf8) => Some(0),
        Some(Encoding::Utf8Bom) => Some(if map.starts_with(encoding::UTF8_BOM) {
            encoding::UTF8_BOM.len()
        } else {
            0
        }),
        _ => None,
    };
    if let Some(skip) = skip
        && std::str::from_utf8(&map[skip..]).is_ok()
    {
        return Ok(Loaded {
            buffer: Buffer::from_mapping(map.skip(skip)),
            encoding: encoding.unwrap_or(Encoding::Utf8),
        });
    }
    load_bytes(map.to_vec(), forced, codec)
}

fn load_bytes(bytes: Vec<u8>, forced: Option<Encoding>, codec: &dyn Codec) -> io::Result<Loaded> {
    // 대부분인 UTF-8은 한 번만 훑고 복사 없이 넘긴다.
    let (bytes, guess) = match forced.or_else(|| Encoding::detect_marked(&bytes)) {
        Some(encoding) => (bytes, encoding),
        None => match String::from_utf8(bytes) {
            Ok(text) => return Ok(loaded(text, Encoding::Utf8)),
            Err(err) => {
                let bytes = err.into_bytes();
                let guess = Encoding::detect_legacy(&bytes);
                (bytes, guess)
            }
        },
    };
    let bytes = match encoding::decode(bytes, guess, codec) {
        Ok(text) => return Ok(loaded(text, guess)),
        Err(_) if forced.is_some() => {
            let name = guess.name();
            let message = crate::trf!(
                "{name}(으)로 읽을 수 없는 바이트가 있습니다.",
                "The file has bytes that can’t be read as {name}."
            );
            return Err(io::Error::new(io::ErrorKind::InvalidData, message));
        }
        Err(bytes) => bytes,
    };
    // 짐작이 틀렸으면 CP949를 한 번 더, 끝으로 ISO 8859-1.
    let mut bytes = bytes;
    for other in FALLBACKS.into_iter().filter(|&e| e != guess) {
        match encoding::decode(bytes, other, codec) {
            Ok(text) => return Ok(loaded(text, other)),
            Err(back) => bytes = back,
        }
    }
    let text = encoding::decode(bytes, Encoding::Latin1, codec).expect("ISO 8859-1은 늘 읽힌다");
    Ok(loaded(text, Encoding::Latin1))
}

/// 판별한 인코딩으로 못 읽을 때 해 볼 인코딩. (macOS의 EUC-JP 변환기는 잘못된
/// 바이트도 받아들여서, 여기 넣으면 서유럽 글이 EUC-JP로 열려 저장할 때 바뀐다.)
const FALLBACKS: [Encoding; 1] = [Encoding::Cp949];

fn loaded(text: String, encoding: Encoding) -> Loaded {
    Loaded {
        buffer: Buffer::from_bytes(text.into_bytes()),
        encoding,
    }
}

pub use super::encoding::is_unrepresentable;

/// 버퍼를 파일에 저장한다.
///
/// 같은 폴더의 임시 파일에 다 쓰고 디스크에 확실히 내린 뒤 이름을 바꿔치기한다.
/// 저장 도중 앱이 죽거나 디스크가 꽉 차도 원래 파일은 멀쩡하다.
/// 원래 파일의 권한은 유지하고, 심볼릭 링크면 링크가 가리키는 파일을 바꾼다.
/// UTF-8은 버퍼 조각을 그대로 쓰고, 다른 인코딩은 조금씩 바꿔 쓴다. 인코딩에 없는
/// 글자가 있으면 원래 파일은 그대로 두고 오류 ([`is_unrepresentable`]).
pub fn save(path: &Path, buffer: &Buffer, encoding: Encoding, codec: &dyn Codec) -> io::Result<()> {
    save_with(path, buffer, encoding, codec, &NoAside)
}

/// 같은 폴더에 임시 파일을 만들 수 없을 때(App Sandbox: 사용자가 고른 파일 하나만
/// 쓸 수 있다) 임시 파일을 둘 곳과 바꿔 다는 방법. 플랫폼이 준다.
pub trait SaveAside {
    /// `target`과 같은 볼륨에 있고 앱이 쓸 수 있는 빈 폴더. 없으면 None.
    fn temp_dir(&self, target: &Path) -> Option<PathBuf>;
    /// 다 쓴 `tmp`로 `target`을 바꿔 단다 (`target`이 아직 없을 수도 있다).
    fn replace(&self, tmp: &Path, target: &Path) -> io::Result<()>;
}

/// 다른 곳을 쓰지 않는다 (같은 폴더에 못 만들면 오류).
pub struct NoAside;

impl SaveAside for NoAside {
    fn temp_dir(&self, _target: &Path) -> Option<PathBuf> {
        None
    }

    fn replace(&self, tmp: &Path, target: &Path) -> io::Result<()> {
        fs::rename(tmp, target)
    }
}

/// [`save`]와 같되, 같은 폴더에 임시 파일을 만들 권한이 없으면 `aside`가 주는 폴더에
/// 쓰고 `aside`로 바꿔 단다.
pub fn save_with(
    path: &Path,
    buffer: &Buffer,
    encoding: Encoding,
    codec: &dyn Codec,
    aside: &dyn SaveAside,
) -> io::Result<()> {
    let target = resolve_symlink(path);
    let dir = target
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::other("파일 이름이 없음"))?;
    let original = fs::metadata(&target).ok();
    let name = name.to_string_lossy();
    let (mut file, tmp, aside_dir) = match create_temp(dir, &name, original.is_some()) {
        Ok((file, tmp)) => (file, tmp, None),
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            let Some(other) = aside.temp_dir(&target) else {
                return Err(err);
            };
            match create_temp(&other, &name, original.is_some()) {
                Ok((file, tmp)) => (file, tmp, Some(other)),
                Err(err) => {
                    let _ = fs::remove_dir(&other);
                    return Err(err);
                }
            }
        }
        Err(err) => return Err(err),
    };

    let result = (|| {
        match encoding {
            Encoding::Utf8 | Encoding::Utf8Bom => {
                if encoding == Encoding::Utf8Bom {
                    file.write_all(&[0xEF, 0xBB, 0xBF])?;
                }
                for chunk in buffer.chunks() {
                    file.write_all(chunk)?;
                }
            }
            _ => {
                let text = buffer.text();
                encoding::encode_into(&text, encoding, codec, &mut |bytes| file.write_all(bytes))?;
            }
        }
        file.sync_all()?;
        if let Some(meta) = &original {
            file.set_permissions(meta.permissions())?;
        }
        drop(file);
        match aside_dir {
            Some(_) => aside.replace(&tmp, &target)?,
            None => fs::rename(&tmp, &target)?,
        }
        #[cfg(unix)]
        if let Some(meta) = &original {
            restore_group_and_mode(&target, meta);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    if let Some(other) = aside_dir {
        let _ = fs::remove_dir(&other);
    }
    result
}

/// 저장할 임시 파일을 `dir`에 새로 만든다. 이름은 매번 다르고, 같은 이름이 이미
/// 있으면 (남이 미리 놓아 둔 파일이나 심볼릭 링크라도) 열지 않고 다른 이름으로 다시
/// 만든다. 그래서 여럿이 쓰는 폴더(/tmp 등)에서도 남의 링크를 따라가 엉뚱한 파일을
/// 덮어쓰지 않는다.
///
/// `private`이면 (기존 파일을 덮어쓸 때) 다 쓰기 전까지는 나만 읽을 수 있게 만든다.
/// 원래 권한은 다 쓴 뒤에 붙인다. 새 파일은 보통 권한(umask)으로 만든다.
fn create_temp(dir: &Path, name: &str, private: bool) -> io::Result<(File, PathBuf)> {
    let mut last = None;
    for attempt in 0..16u32 {
        let tmp = dir.join(format!(".{name}.barim-{:016x}.tmp", temp_token(attempt)));
        let mut options = fs::OpenOptions::new();
        // create_new = O_CREAT | O_EXCL: 이미 있으면 (링크여도) 실패하고 따라가지 않는다.
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        match options.open(&tmp) {
            Ok(file) => return Ok((file, tmp)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => last = Some(err),
            Err(err) => return Err(err),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("임시 파일을 만들 수 없음")))
}

/// 임시 파일 이름 등에 붙일, 미리 짐작하기 어려운 값. 시각, 프로세스 번호, 횟수와
/// 표준 라이브러리의 무작위 해시 키를 섞는다 (난수 crate를 넣지 않으려고).
pub(crate) fn random_u64() -> u64 {
    temp_token(0)
}

fn temp_token(attempt: u32) -> u64 {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    h.write_u128(now);
    h.write_u32(std::process::id());
    h.write_u32(attempt);
    h.write_u64(COUNT.fetch_add(1, Ordering::Relaxed));
    h.finish()
}

/// 바꿔 단 파일의 그룹과 권한을 원래대로. 새 파일은 내 기본 그룹(또는 폴더의 그룹)으로
/// 만들어지므로, 공유 폴더의 파일이면 그룹이 바뀐다 (macOS의 교체 API는 그때 그룹 권한도
/// 줄인다). 그룹을 되돌릴 수 없으면 (내가 그 그룹이 아니면) 권한도 넓히지 않고 둔다:
/// 다른 그룹에 원래 그룹의 권한을 주게 되므로.
#[cfg(unix)]
fn restore_group_and_mode(target: &Path, original: &fs::Metadata) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let Ok(now) = fs::metadata(target) else {
        return;
    };
    if now.gid() != original.gid()
        && std::os::unix::fs::chown(target, None, Some(original.gid())).is_err()
    {
        return;
    }
    if now.permissions().mode() != original.permissions().mode() {
        let _ = fs::set_permissions(target, original.permissions());
    }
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
    fn stamp_changes_when_file_is_written_or_replaced() {
        let dir = temp_dir("stamp");
        let path = dir.join("a.txt");
        fs::write(&path, "one").unwrap();
        let first = Stamp::of(&path).unwrap();
        assert_eq!(first, Stamp::of(&path).unwrap());
        fs::write(&path, "two!").unwrap();
        let second = Stamp::of(&path).unwrap();
        assert_ne!(first, second);
        // 같은 크기로 다른 파일을 옮겨 놓아도 (다른 편집기의 안전한 저장) 알아챈다.
        let other = dir.join("b.txt");
        fs::write(&other, "TWO!").unwrap();
        fs::rename(&other, &path).unwrap();
        assert_ne!(second, Stamp::of(&path).unwrap());
        // 우리 저장 뒤의 상태도 다시 읽으면 같다.
        let buf = Buffer::from_bytes(b"three".to_vec());
        save(&path, &buf, Encoding::Utf8, &FakeCodec).unwrap();
        let saved = Stamp::of(&path).unwrap();
        assert_eq!(saved, Stamp::of(&path).unwrap());
        assert_eq!(Stamp::decode(&saved.encode()), Some(saved));
        assert_eq!(Stamp::decode("12 x 1 2"), None);
        fs::remove_file(&path).unwrap();
        assert_eq!(
            Stamp::of(&path).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_and_load_round_trip_after_edits() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("a.txt");
        fs::write(&path, "첫 줄\r\n둘째 줄\r\n").unwrap();
        let mut loaded = load(&path, None, &FakeCodec, &NoMapper).unwrap();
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
        let loaded = load(&path, None, &FakeCodec, &NoMapper).unwrap();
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
        let mut loaded = load(&path, None, &FakeCodec, &NoMapper).unwrap();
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
    fn wrong_guess_falls_back_to_other_legacy_encoding() {
        // 81 41("뷁", 확장 한글 영역)만 있으면 EUC-KR 영역이 아니라 Shift_JIS로 짐작한다.
        // Shift_JIS로 못 읽으면 CP949로 다시 읽어야 한다.
        let dir = temp_dir("fallback");
        let path = dir.join("g.txt");
        fs::write(&path, b"\x81\x41 \x81\x41").unwrap();
        assert_eq!(
            Encoding::detect(&fs::read(&path).unwrap()),
            Encoding::ShiftJis
        );
        let loaded = load(&path, None, &FakeCodec, &NoMapper).unwrap();
        assert_eq!(loaded.encoding, Encoding::Cp949);
        assert_eq!(loaded.buffer.text(), "뷁 뷁");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn forced_encoding_reads_or_fails() {
        let dir = temp_dir("forced");
        let path = dir.join("f.txt");
        fs::write(&path, b"\xC7\xD1").unwrap();
        let loaded = load(&path, Some(Encoding::Latin1), &FakeCodec, &NoMapper).unwrap();
        assert_eq!(loaded.buffer.text(), "\u{c7}\u{d1}");
        let err = load(&path, Some(Encoding::Utf8), &FakeCodec, &NoMapper)
            .err()
            .unwrap();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn utf8_bom_is_kept() {
        let dir = temp_dir("bom");
        let path = dir.join("bom.txt");
        fs::write(&path, b"\xEF\xBB\xBFhi").unwrap();
        let loaded = load(&path, None, &FakeCodec, &NoMapper).unwrap();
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

    #[cfg(unix)]
    #[test]
    fn save_writes_through_private_unique_temp_and_leaves_nothing() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = temp_dir("private");
        let path = dir.join("secret.txt");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        // 예전 이름 규칙(pid)으로 미리 놓인 링크는 이제 쓰이지 않는다.
        let victim = dir.join("victim");
        fs::write(&victim, "keep").unwrap();
        let old_name = dir.join(format!(".secret.txt.barim-{}.tmp", std::process::id()));
        symlink(&victim, &old_name).unwrap();

        let (file, tmp) = create_temp(&dir, "secret.txt", true).unwrap();
        let mode = file.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        drop(file);
        fs::remove_file(&tmp).unwrap();
        assert_ne!(temp_token(0), temp_token(0));

        save(
            &path,
            &Buffer::from_bytes(b"new".to_vec()),
            Encoding::Utf8,
            &FakeCodec,
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let mut names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        let expected = [
            old_name.file_name().unwrap().to_str().unwrap(),
            "secret.txt",
            "victim",
        ];
        assert_eq!(names, expected);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn load_refuses_special_files() {
        let dir = temp_dir("special");
        let fifo = dir.join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if made.is_ok_and(|s| s.success()) {
            let err = load(&fifo, None, &FakeCodec, &NoMapper).err().unwrap();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }
        let err = load(Path::new("/dev/zero"), None, &FakeCodec, &NoMapper)
            .err()
            .unwrap();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(load(&dir, None, &FakeCodec, &NoMapper).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// 같은 폴더에 쓸 수 없으면 (샌드박스) 다른 폴더에 쓰고 바꿔 단다.
    #[cfg(unix)]
    #[test]
    fn save_uses_aside_dir_when_folder_is_not_writable() {
        use std::os::unix::fs::PermissionsExt;
        struct Aside(PathBuf);
        impl SaveAside for Aside {
            fn temp_dir(&self, _target: &Path) -> Option<PathBuf> {
                let dir = self.0.join("r");
                fs::create_dir(&dir).ok()?;
                Some(dir)
            }
            fn replace(&self, tmp: &Path, target: &Path) -> io::Result<()> {
                // 잠긴 폴더 안의 파일 자체에는 쓸 수 있으니 내용만 옮겨 쓴다 (시험용).
                fs::write(target, fs::read(tmp)?)?;
                fs::remove_file(tmp)
            }
        }
        let dir = temp_dir("aside");
        let locked = dir.join("locked");
        fs::create_dir(&locked).unwrap();
        let path = locked.join("a.txt");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        let buffer = Buffer::from_bytes(b"new".to_vec());
        let denied = save(&path, &buffer, Encoding::Utf8, &FakeCodec);
        // root로 돌면 권한이 무시되므로 그때는 건너뛴다.
        if denied.is_err() {
            save_with(
                &path,
                &buffer,
                Encoding::Utf8,
                &FakeCodec,
                &Aside(dir.clone()),
            )
            .unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), "new");
            assert!(!dir.join("r").exists());
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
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

    /// 아무 바이트를 읽어도 멈추지 않고, 고치지 않고 저장하면 같은 바이트가 나온다
    /// (판별·대체 인코딩 경로 전체). 악성 파일을 열어도 앱이 꺼지거나 파일이 바뀌지 않게.
    #[test]
    fn random_bytes_load_without_panic_and_save_unchanged() {
        let pieces: [&[u8]; 14] = [
            b"a",
            b"\n",
            b"\r\n",
            b"\x00",
            b"\xEF\xBB\xBF",
            b"\xFF\xFE",
            b"\xFE\xFF",
            b"\xB0\xA1",
            b"\xC7\xD1",
            b"\x81\x41",
            b"\x80",
            b"\xC3",
            b"\xE2\x82",
            "한".as_bytes(),
        ];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let dir = temp_dir("random");
        let path = dir.join("x");
        for _ in 0..400 {
            let mut bytes = Vec::new();
            for _ in 0..(next() % 40) {
                bytes.extend_from_slice(pieces[(next() % pieces.len() as u64) as usize]);
            }
            let loaded = load_bytes(bytes.clone(), None, &FakeCodec).unwrap();
            // FakeCodec은 UTF-16을 모르므로 그 BOM이면 저장이 안 될 수 있다 (맥에서는 CF가 한다).
            if save(&path, &loaded.buffer, loaded.encoding, &FakeCodec).is_ok() {
                assert_eq!(fs::read(&path).unwrap(), bytes, "{:?}", loaded.encoding);
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// 시험용: 복제 없이 원본 파일을 바로 연결한다.
    struct DirectMapper;

    impl Mapper for DirectMapper {
        fn snapshot(&self, path: &Path) -> Option<crate::text::mapped::Mapping> {
            crate::text::mapped::Mapping::map(&File::open(path).ok()?).ok()
        }
    }

    #[test]
    fn large_utf8_files_are_mapped_and_others_read_normally() {
        let dir = temp_dir("mapped");
        let body = "한글 줄 abc\n".repeat((MAP_MIN_BYTES as usize) / 14 + 1);
        // (이름, 내용, 지정한 인코딩, 읽힌 인코딩, 연결했는지)
        type Case = (&'static str, Vec<u8>, Option<Encoding>, Encoding, bool);
        let cases: [Case; 5] = [
            (
                "utf8",
                body.clone().into_bytes(),
                None,
                Encoding::Utf8,
                true,
            ),
            (
                "bom",
                [&[0xEF, 0xBB, 0xBF][..], body.as_bytes()].concat(),
                None,
                Encoding::Utf8Bom,
                true,
            ),
            // 맨 끝에 잘못된 바이트 → 연결은 버리고 보통처럼 (CP949 판별 실패 → Latin-1)
            (
                "broken",
                [body.as_bytes(), &[0xFF]].concat(),
                None,
                Encoding::Latin1,
                false,
            ),
            (
                "forced",
                body.clone().into_bytes(),
                Some(Encoding::Latin1),
                Encoding::Latin1,
                false,
            ),
            ("small", b"tiny".to_vec(), None, Encoding::Utf8, false),
        ];
        for (name, bytes, forced, expected, mapped) in cases {
            let path = dir.join(name);
            fs::write(&path, &bytes).unwrap();
            let loaded = load(&path, forced, &FakeCodec, &DirectMapper).unwrap();
            assert_eq!(loaded.encoding, expected, "{name}");
            assert_eq!(loaded.buffer.is_mapped(), mapped, "{name}");
            if mapped {
                assert_eq!(loaded.buffer.text(), body, "{name}");
                // 연결한 채로 편집하고 같은 인코딩으로 저장하면 원래 바이트 + 편집.
                let mut buffer = loaded.buffer;
                buffer.insert(0, "x");
                save(&path, &buffer, expected, &FakeCodec).unwrap();
                let mut want = bytes.clone();
                let at = if expected == Encoding::Utf8Bom { 3 } else { 0 };
                want.insert(at, b'x');
                assert_eq!(fs::read(&path).unwrap(), want, "{name}");
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
