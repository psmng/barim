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

/// 이 프로세스의 `n`번 문서 복구 파일 이름.
pub fn recovery_name(pid: u32, n: u64) -> String {
    format!("{pid}-{n}")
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

/// 복구 폴더에서 이미 끝난 프로세스가 남긴 파일들 (이름 순). `alive(pid)`가 true면
/// 그 프로세스가 아직 돌고 있으니 건드리지 않는다.
pub fn orphans(dir: &Path, alive: impl Fn(u32) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            let Some((pid, n)) = name.split_once('-') else {
                return false;
            };
            match (pid.parse::<u32>(), n.parse::<u64>()) {
                (Ok(pid), Ok(_)) => !alive(pid),
                _ => false,
            }
        })
        .collect();
    found.sort();
    found
}

/// 이미 끝난 프로세스가 쓰다 만 임시 파일들 (`<pid>-<번호>.tmp`).
pub fn stale_temps(dir: &Path, alive: impl Fn(u32) -> bool) -> Vec<PathBuf> {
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
                .and_then(|(pid, _)| pid.parse::<u32>().ok())
                .is_some_and(|pid| !alive(pid))
        })
        .collect()
}

/// 프로세스 `pid`가 아직 있는지.
#[cfg(unix)]
pub fn process_alive(pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    // SAFETY: 신호 0은 보내지 않고 있는지만 본다.
    if unsafe { kill(pid, 0) } == 0 {
        return true;
    }
    // 권한이 없을 뿐이면 (다른 사용자의 프로세스) 있는 것이다.
    io::Error::last_os_error().raw_os_error() == Some(1)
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
        let file = dir.join(recovery_name(42, 3));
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
    fn orphans_skip_living_processes_and_other_files() {
        let dir = temp_dir("orphans");
        for name in ["10-1", "10-2", "20-1", "recent", "30-x", "40-1.tmp"] {
            fs::write(dir.join(name), "").unwrap();
        }
        let got: Vec<String> = orphans(&dir, |pid| pid == 20)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(got, ["10-1", "10-2"]);
        assert!(orphans(&dir.join("없음"), |_| false).is_empty());
        let temps: Vec<String> = stale_temps(&dir, |pid| pid == 20)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(temps, ["40-1.tmp"]);
        assert!(process_alive(std::process::id()));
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
