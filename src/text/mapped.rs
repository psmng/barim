//! 파일을 메모리에 바로 연결(mmap)한 읽기 전용 바이트.
//!
//! 큰 파일을 열 때 내용을 앱 메모리로 복사하지 않는다. 연결된 쪽은 운영체제가
//! 필요할 때 디스크에서 읽고 언제든 비울 수 있는 메모리라, 앱의 메모리 사용량
//! (Activity Monitor의 "메모리")에 들어가지 않는다.
//!
//! 주의: 연결한 파일을 다른 프로그램이 그 자리에서 줄이면, 없어진 부분을 읽는 순간
//! 앱이 죽는다(SIGBUS). 그래서 macOS에서는 원본이 아니라 APFS 복제본
//! ([`Mapping::snapshot`], 디스크를 더 쓰지 않는 즉시 복사)을 연결하고, 복제본의
//! 이름은 곧바로 지운다. 원본이 바뀌거나 지워져도 연결한 내용은 그대로다.

use std::fs::File;
use std::io;
use std::ops::Deref;
use std::os::fd::AsRawFd;
use std::os::raw::{c_int, c_void};

unsafe extern "C" {
    fn mmap(
        addr: *mut c_void,
        len: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn madvise(addr: *mut c_void, len: usize, advice: c_int) -> c_int;
}

const PROT_READ: c_int = 1;
const MAP_PRIVATE: c_int = 2;
/// 곧 읽을 테니 미리 읽어 두라는 힌트 (macOS·Linux 모두 3).
const MADV_WILLNEED: c_int = 3;

/// 읽기 전용으로 연결한 파일 내용. 앞부분을 건너뛸 수 있다 (BOM 등).
pub struct Mapping {
    ptr: *mut c_void,
    len: usize,
    start: usize,
}

impl Mapping {
    /// 열린 파일 전체를 연결한다. 빈 파일은 연결할 수 없어 오류.
    /// 다른 프로그램이 이 파일을 줄일 수 있다면 [`Mapping::snapshot`]을 쓴다.
    pub fn map(file: &File) -> io::Result<Self> {
        let len = usize::try_from(file.metadata()?.len()).map_err(io::Error::other)?;
        if len == 0 {
            return Err(io::Error::other("빈 파일은 연결하지 않음"));
        }
        // SAFETY: 열린 파일 기술자, 0부터 파일 길이만큼 읽기 전용으로 연결한다.
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                PROT_READ,
                MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr as isize == -1 {
            return Err(io::Error::last_os_error());
        }
        // 열자마자 줄 수를 세느라 처음부터 끝까지 읽는다. 한 쪽씩 읽어 들이면 느리므로
        // 미리 읽기를 부탁한다 (119 MB: 189 → 111 ms). 실패해도 상관없다.
        // SAFETY: 방금 연결한 주소와 길이.
        unsafe { madvise(ptr, len, MADV_WILLNEED) };
        Ok(Self { ptr, len, start: 0 })
    }

    /// 앞 `n` 바이트를 건너뛴다.
    pub fn skip(mut self, n: usize) -> Self {
        self.start = (self.start + n).min(self.len);
        self
    }

    /// `src`의 APFS 복제본을 `dir`에 만들어 연결하고 복제본 이름은 지운다.
    /// `dir`이 `src`와 같은 APFS 볼륨이어야 한다 (아니면 오류, 그때는 보통처럼 읽는다).
    #[cfg(target_os = "macos")]
    pub fn snapshot(src: &std::path::Path, dir: &std::path::Path) -> io::Result<Self> {
        use std::ffi::CString;
        use std::os::raw::c_char;
        use std::os::unix::ffi::OsStrExt;
        use std::sync::atomic::{AtomicUsize, Ordering};

        unsafe extern "C" {
            fn clonefile(src: *const c_char, dst: *const c_char, flags: u32) -> c_int;
            fn chflags(path: *const c_char, flags: u32) -> c_int;
        }
        static COUNT: AtomicUsize = AtomicUsize::new(0);

        let dst = dir.join(format!(
            ".barim-{}-{}.snapshot",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let c_src = CString::new(src.as_os_str().as_bytes())?;
        let c_dst = CString::new(dst.as_os_str().as_bytes())?;
        // SAFETY: 두 경로 모두 NUL로 끝나는 유효한 C 문자열.
        if unsafe { clonefile(c_src.as_ptr(), c_dst.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // 복제본은 원본의 잠금(Finder "잠금", chflags uchg)까지 물려받아 지울 수 없으니 먼저 푼다.
        // SAFETY: NUL로 끝나는 유효한 C 문자열.
        unsafe { chflags(c_dst.as_ptr(), 0) };
        let file = File::open(&dst);
        // 이름을 못 지우면 연결하지 않고 보통처럼 읽게 한다.
        std::fs::remove_file(&dst)?;
        Self::map(&file?)
    }
}

impl Deref for Mapping {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // SAFETY: 연결한 동안 ptr..ptr+len은 읽을 수 있고, 복제본이라 아무도 줄이지 않는다.
        let all = unsafe { std::slice::from_raw_parts(self.ptr as *const u8, self.len) };
        &all[self.start..]
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: map에서 받은 주소와 길이 그대로 푼다.
        unsafe { munmap(self.ptr, self.len) };
    }
}

impl std::fmt::Debug for Mapping {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mapping({} bytes)", self.len - self.start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn maps_file_contents_and_skips() {
        let path = std::env::temp_dir().join(format!("barim-map-{}", std::process::id()));
        File::create(&path)
            .unwrap()
            .write_all("\u{FEFF}한글\nabc".as_bytes())
            .unwrap();
        let file = File::open(&path).unwrap();
        let map = Mapping::map(&file).unwrap();
        drop(file); // 연결은 파일을 닫아도 남는다
        std::fs::remove_file(&path).unwrap(); // 이름을 지워도 남는다
        assert_eq!(&map[..3], "\u{FEFF}".as_bytes());
        let map = map.skip(3);
        assert_eq!(&*map, "한글\nabc".as_bytes());
    }

    #[test]
    fn empty_file_is_not_mapped() {
        let path = std::env::temp_dir().join(format!("barim-map-empty-{}", std::process::id()));
        File::create(&path).unwrap();
        assert!(Mapping::map(&File::open(&path).unwrap()).is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
