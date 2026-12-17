//! 저장하지 않은 내용 복구와 창 복원에 쓰는 파일들.
//!
//! - 복구 파일: 고친 문서마다 `recovery/<pid>-<번호>` 하나. 머리(원래 경로, 인코딩)
//!   뒤에 글이 UTF-8로 들어 있다. 정상으로 끝나면 지우므로, 다음에 켤 때 남아 있는
//!   것(그 프로세스가 이미 없는 것)은 갑자기 꺼진 흔적이다.
//! - 세션 파일: 끝날 때 열려 있던 창과 탭, 커서 위치.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::text::file::Stamp;

const RECOVERY_MAGIC: &str = "barim-recovery 1";
const SESSION_MAGIC: &str = "barim-session 1";

/// ~/Library/Application Support/barim
pub fn data_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(Path::new(&home).join("Library/Application Support/barim"))
}

/// 나만 들어갈 수 있는 폴더(700)를 만든다. 이미 있으면 권한을 좁힌다.
/// 복구 파일에는 저장하지 않은 글이, 세션과 최근 목록에는 연 파일 경로가 들어 있다.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        builder.mode(0o700);
        builder.create(dir)?;
        let meta = fs::metadata(dir)?;
        if meta.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    builder.create(dir)
}

/// `file`을 나만 읽고 쓰는 파일(600)로 통째로 쓴다. 쓰는 중에 꺼져도 옛 파일이
/// 남도록 `<이름>.tmp`에 다 쓰고 디스크에 내린 뒤 바꿔 단다. 폴더도 [`private_dir`]로.
pub fn write_private(
    file: &Path,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        private_dir(dir)?;
    }
    let mut temp = file.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let handle = options.open(&temp)?;
        // 전에 남은 임시 파일이 넓은 권한이었을 수도 있다.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            handle.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        let mut out = io::BufWriter::new(handle);
        write(&mut out)?;
        out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        fs::rename(&temp, file)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// 복구 파일 하나의 내용.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    /// 원래 파일 경로 (새 문서면 없음).
    pub path: Option<PathBuf>,
    /// 저장할 인코딩 ([`crate::text::encoding::Encoding::ALL`] 번호).
    pub encoding: usize,
    /// 글을 마지막으로 읽거나 저장했을 때의 원래 파일 상태. 되살린 뒤 그 사이에
    /// 파일이 바뀌었는지 알아보는 데 쓴다.
    pub stamp: Option<Stamp>,
    /// 글 (UTF-8).
    pub text: Vec<u8>,
}

/// 실행 `owner`([`Owner::name`])의 `n`번 문서 복구 파일 이름.
pub fn recovery_name(owner: &str, n: u64) -> String {
    format!("{owner}-{n}")
}

/// 복구 파일을 쓴다. 쓰는 중에 꺼져도 옛 파일이 남도록 임시 파일에 쓰고 바꿔 단다.
/// `chunks`는 글 조각들 (버퍼를 한 번 더 이어 붙이지 않게).
pub fn write_recovery<'a>(
    file: &Path,
    path: Option<&Path>,
    encoding: usize,
    stamp: Option<&Stamp>,
    chunks: impl IntoIterator<Item = &'a [u8]>,
) -> io::Result<()> {
    // 줄바꿈이 든 경로는 머리를 깨뜨리므로 경로 없이 (새 문서처럼) 남긴다.
    let path = path
        .and_then(Path::to_str)
        .filter(|p| !p.contains('\n'))
        .unwrap_or("");
    write_private(file, |out| {
        write!(
            out,
            "{RECOVERY_MAGIC}\npath\t{path}\nencoding\t{encoding}\n"
        )?;
        if let Some(stamp) = stamp {
            writeln!(out, "stamp\t{}", stamp.encode())?;
        }
        out.write_all(b"\n")?;
        for chunk in chunks {
            out.write_all(chunk)?;
        }
        Ok(())
    })
}

/// 복구 파일을 읽는다.
pub fn read_recovery(file: &Path) -> io::Result<Recovery> {
    let bytes = fs::read(file)?;
    parse_recovery(bytes).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            crate::tr!("복구 파일 형식이 아닙니다", "Not a recovery file"),
        )
    })
}

fn parse_recovery(mut bytes: Vec<u8>) -> Option<Recovery> {
    let end = bytes.windows(2).position(|w| w == b"\n\n")?;
    let head = std::str::from_utf8(&bytes[..end]).ok()?;
    let mut lines = head.lines();
    if lines.next()? != RECOVERY_MAGIC {
        return None;
    }
    let mut path = None;
    let mut encoding = 0;
    let mut stamp = None;
    for line in lines {
        let (key, value) = line.split_once('\t')?;
        match key {
            "path" if !value.is_empty() => path = Some(PathBuf::from(value)),
            "encoding" => encoding = value.parse().ok()?,
            "stamp" => stamp = Stamp::decode(value),
            _ => {}
        }
    }
    let text = bytes.split_off(end + 2);
    std::str::from_utf8(&text).ok()?;
    Some(Recovery {
        path,
        encoding,
        stamp,
        text,
    })
}

/// 복구 파일 `<주인>-<번호>`의 주인 이름이 될 수 있는지 (영문자·숫자만, 예전 형식의 pid 포함).
fn is_owner_name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// 복구 폴더에서 이미 끝난 실행이 남긴 파일들 (이름 순). `alive(주인)`이 true면
/// 그 실행이 아직 돌고 있으니 건드리지 않는다.
pub fn orphans(dir: &Path, alive: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            let Some((owner, n)) = name.split_once('-') else {
                return false;
            };
            is_owner_name(owner) && n.parse::<u64>().is_ok() && !alive(owner)
        })
        .collect();
    found.sort();
    found
}

/// 이미 끝난 실행이 쓰다 만 임시 파일들 (`<주인>-<번호>.tmp`).
pub fn stale_temps(dir: &Path, alive: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let Some(stem) = p
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".tmp"))
            else {
                return false;
            };
            stem.split_once('-')
                .is_some_and(|(owner, _)| is_owner_name(owner) && !alive(owner))
        })
        .collect()
}

/// 이미 끝난 실행의 잠금 파일들 (`<주인>.lock`). 그 실행의 복구 파일을 다 되살린 뒤 지운다.
pub fn stale_locks(dir: &Path, alive: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".lock"))
                .is_some_and(|owner| is_owner_name(owner) && !alive(owner))
        })
        .collect()
}

#[cfg(unix)]
mod lock {
    use std::os::raw::c_int;
    unsafe extern "C" {
        fn flock(fd: c_int, operation: c_int) -> c_int;
    }
    const LOCK_EX: c_int = 2;
    const LOCK_NB: c_int = 4;

    /// 잠그지 못하고 기다리지도 않는다. 잠갔으면 true.
    pub fn try_lock(file: &std::fs::File) -> bool {
        use std::os::fd::AsRawFd;
        // SAFETY: 열린 파일 기술자에 잠금만 건다.
        unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) == 0 }
    }
}

/// 이 실행의 이름표. 복구 파일은 `<이름>-<번호>`로 남기고, 실행하는 동안
/// `<이름>.lock`을 잠가 둔다. 프로세스가 끝나면 (갑자기 꺼져도) 운영체제가 잠금을
/// 풀어 주므로, 잠금이 풀린 이름의 복구 파일은 주인 없는 것이다.
///
/// 예전에는 pid와 `kill(pid, 0)`로 알아봤지만, 샌드박스 안에서는 다른 프로세스에
/// 신호를 보낼 수 없고, 다시 켰을 때 같은 pid가 다른 프로세스에 쓰이면 틀렸다.
#[derive(Debug)]
pub struct Owner {
    name: String,
    _lock: fs::File,
}

impl Owner {
    /// `dir`에 새 이름으로 잠금 파일을 만들어 잠근다.
    pub fn claim(dir: &Path) -> io::Result<Owner> {
        private_dir(dir)?;
        for _ in 0..8 {
            let name = format!("{:016x}", crate::text::file::random_u64());
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let file = match options.open(dir.join(format!("{name}.lock"))) {
                Ok(file) => file,
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            };
            #[cfg(unix)]
            if !lock::try_lock(&file) {
                return Err(io::Error::other("잠금 파일을 잠글 수 없음"));
            }
            return Ok(Owner { name, _lock: file });
        }
        Err(io::Error::other("잠금 파일을 만들 수 없음"))
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

/// 이름이 `owner`인 실행이 아직 돌고 있는지: 그 잠금 파일이 잠겨 있으면 돌고 있다.
/// 잠금 파일이 없으면 (예전 형식이나 이미 정리된 것) 끝난 것이다.
#[cfg(unix)]
pub fn owner_alive(dir: &Path, owner: &str) -> bool {
    let Ok(file) = fs::File::open(dir.join(format!("{owner}.lock"))) else {
        return false;
    };
    // 잠기면 아무도 쥐고 있지 않은 것. 이 파일을 닫으면 바로 풀린다.
    !lock::try_lock(&file)
}

#[cfg(not(unix))]
pub fn owner_alive(_dir: &Path, _owner: &str) -> bool {
    false
}

/// 실행 인자 중 열 파일들. `-이름 값` 꼴 시스템 인자(`-AppleLanguages '(en)'`,
/// `-NSDocumentRevisionsDebugMode YES`)는 값까지, Finder가 붙이던 `-psn_…`와
/// `--version` 같은 것은 그 하나만 뺀다.
pub fn file_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        if text.starts_with("--") || text.starts_with("-psn_") {
            continue;
        }
        if text.starts_with('-') && text.len() > 1 {
            args.next();
            continue;
        }
        files.push(PathBuf::from(arg));
    }
    files
}

/// 끝날 때 열려 있던 창 하나 (탭 묶음).
#[derive(Debug, Clone, PartialEq)]
pub struct WindowState {
    /// 화면 좌표 (x, y, 폭, 높이), 포인트 단위 정수 (실수 글 변환 코드를 넣지 않으려고).
    pub frame: [i64; 4],
    pub tabs: Vec<TabState>,
    /// 보이던 탭 번호.
    pub selected: usize,
}

/// 탭 하나: 파일과 커서, 맨 위에 보이던 글자 위치 (바이트).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabState {
    pub path: PathBuf,
    pub caret: usize,
    pub top: usize,
}

/// 세션을 글로. 한 줄에 창 또는 탭 하나, 경로는 줄 끝에 둔다.
pub fn serialize_session(windows: &[WindowState]) -> String {
    let mut out = format!("{SESSION_MAGIC}\n");
    for w in windows {
        let tabs: Vec<&TabState> = w
            .tabs
            .iter()
            .filter(|t| t.path.to_str().is_some_and(|p| !p.contains('\n')))
            .collect();
        if tabs.is_empty() {
            continue;
        }
        let [x, y, width, height] = w.frame;
        out.push_str(&format!(
            "window\t{x}\t{y}\t{width}\t{height}\t{}\n",
            w.selected.min(tabs.len() - 1)
        ));
        for t in tabs {
            let path = t.path.to_str().unwrap_or_default();
            out.push_str(&format!("tab\t{}\t{}\t{path}\n", t.caret, t.top));
        }
    }
    out
}

/// 저장된 세션을 읽는다. 알 수 없는 줄은 건너뛴다.
pub fn parse_session(text: &str) -> Vec<WindowState> {
    let mut lines = text.lines();
    if lines.next() != Some(SESSION_MAGIC) {
        return Vec::new();
    }
    let mut windows: Vec<WindowState> = Vec::new();
    for line in lines {
        let mut fields = line.splitn(4, '\t');
        match fields.next() {
            Some("window") => {
                let nums: Vec<i64> = line
                    .split('\t')
                    .skip(1)
                    .filter_map(|f| f.parse().ok())
                    .collect();
                if let [x, y, w, h, selected] = nums[..] {
                    windows.push(WindowState {
                        frame: [x, y, w, h],
                        tabs: Vec::new(),
                        selected: usize::try_from(selected).unwrap_or(0),
                    });
                }
            }
            Some("tab") => {
                let (Some(caret), Some(top), Some(path)) =
                    (fields.next(), fields.next(), fields.next())
                else {
                    continue;
                };
                let (Ok(caret), Ok(top)) = (caret.parse(), top.parse()) else {
                    continue;
                };
                if let Some(w) = windows.last_mut()
                    && Path::new(path).is_absolute()
                {
                    w.tabs.push(TabState {
                        path: PathBuf::from(path),
                        caret,
                        top,
                    });
                }
            }
            _ => {}
        }
    }
    windows.retain(|w| !w.tabs.is_empty());
    for w in &mut windows {
        w.selected = w.selected.min(w.tabs.len() - 1);
    }
    windows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("barim-session-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn recovery_round_trip() {
        let dir = temp_dir("recovery");
        let file = dir.join(recovery_name("42", 3));
        let text = "첫 줄\n\n둘째 줄 (빈 줄 뒤)\n";
        let (a, b) = text.as_bytes().split_at(5);
        let stamp = Stamp::of(&dir).unwrap();
        write_recovery(
            &file,
            Some(Path::new("/tmp/가 나.txt")),
            2,
            Some(&stamp),
            [a, b],
        )
        .unwrap();
        let got = read_recovery(&file).unwrap();
        assert_eq!(got.path.as_deref(), Some(Path::new("/tmp/가 나.txt")));
        assert_eq!(got.encoding, 2);
        assert_eq!(got.stamp, Some(stamp));
        assert_eq!(got.text, text.as_bytes());
        // 새 문서, 빈 글, 줄바꿈이 든 경로
        write_recovery(&file, Some(Path::new("/a\nb")), 0, None, []).unwrap();
        let got = read_recovery(&file).unwrap();
        assert_eq!((got.path, got.stamp, got.text.len()), (None, None, 0));
        assert!(!file.with_extension("tmp").exists());
        fs::write(&file, "아무 글").unwrap();
        assert!(read_recovery(&file).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn data_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = temp_dir("private");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let sub = dir.join("recovery");
        let file = sub.join("1-1");
        write_recovery(&file, None, 0, None, [b"secret".as_slice()]).unwrap();
        assert_eq!(mode(&sub), 0o700);
        assert_eq!(mode(&file), 0o600);
        // 넓게 열려 있던 폴더와 파일도 좁힌다.
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&file, |out| out.write_all(b"x")).unwrap();
        assert_eq!((mode(&sub), mode(&file)), (0o700, 0o600));
        private_dir(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn orphans_skip_living_owners_and_other_files() {
        let dir = temp_dir("orphans");
        for name in [
            "10-1", "10-2", "20-1", "ab12-3", "recent", "30-x", "40-1.tmp", "a.b-1", "10-1.bad",
        ] {
            fs::write(dir.join(name), "").unwrap();
        }
        let names = |list: Vec<PathBuf>| -> Vec<String> {
            list.iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(
            names(orphans(&dir, |owner| owner == "20")),
            ["10-1", "10-2", "ab12-3"]
        );
        assert!(orphans(&dir.join("없음"), |_| false).is_empty());
        assert_eq!(
            names(stale_temps(&dir, |owner| owner == "20")),
            ["40-1.tmp"]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn owner_lock_marks_running_instance() {
        let dir = temp_dir("owner");
        let me = Owner::claim(&dir).unwrap();
        let other = Owner::claim(&dir).unwrap();
        assert_ne!(me.name(), other.name());
        assert!(owner_alive(&dir, me.name()));
        assert!(owner_alive(&dir, other.name()));
        // 끝난 실행: 잠금이 풀린다 (갑자기 꺼져도 운영체제가 푼다).
        let gone = other.name().to_string();
        drop(other);
        assert!(!owner_alive(&dir, &gone));
        assert!(!owner_alive(&dir, "12345"));
        fs::write(dir.join(recovery_name(&gone, 1)), "").unwrap();
        fs::write(dir.join(recovery_name(me.name(), 1)), "").unwrap();
        let alive = |owner: &str| owner_alive(&dir, owner);
        assert_eq!(orphans(&dir, alive), [dir.join(recovery_name(&gone, 1))]);
        assert_eq!(stale_locks(&dir, alive), [dir.join(format!("{gone}.lock"))]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_args_skip_system_options() {
        let args = [
            "a.txt",
            "-AppleLanguages",
            "(en)",
            "-psn_0_1234",
            "--version",
            "가 나.rs",
            "-NSDocumentRevisionsDebugMode",
            "YES",
            "-",
        ]
        .map(std::ffi::OsString::from);
        assert_eq!(
            file_args(args),
            [
                PathBuf::from("a.txt"),
                PathBuf::from("가 나.rs"),
                PathBuf::from("-")
            ]
        );
    }

    #[test]
    fn session_round_trip() {
        let windows = vec![
            WindowState {
                frame: [10, -20, 900, 640],
                tabs: vec![
                    TabState {
                        path: PathBuf::from("/a/b c.txt"),
                        caret: 5,
                        top: 0,
                    },
                    TabState {
                        path: PathBuf::from("/x\ty.rs"),
                        caret: 0,
                        top: 100,
                    },
                ],
                selected: 1,
            },
            WindowState {
                frame: [0, 0, 1, 1],
                tabs: vec![TabState {
                    path: PathBuf::from("/bad\npath"),
                    caret: 0,
                    top: 0,
                }],
                selected: 0,
            },
        ];
        let text = serialize_session(&windows);
        assert_eq!(parse_session(&text), windows[..1]);
        assert!(parse_session("").is_empty());
        assert!(parse_session("other\nwindow\t1\t2\t3\t4\t0\n").is_empty());
        // 상대 경로와 깨진 줄은 건너뛰고, 고른 탭 번호는 탭 수 안으로.
        let text = format!(
            "{SESSION_MAGIC}\nwindow\t1\t2\t3\t4\t9\ntab\t1\t2\trel.txt\ntab\tx\t2\t/a\ntab\t3\t4\t/b\n"
        );
        let got = parse_session(&text);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].tabs.len(), 1);
        assert_eq!(got[0].selected, 0);
    }
}
