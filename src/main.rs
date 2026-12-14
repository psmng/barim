//! barim: 초경량 macOS 텍스트 에디터.

#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
fn main() {
    mac::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("barim은 macOS 전용입니다.");
    std::process::exit(1);
}
