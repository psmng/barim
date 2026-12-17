//! barim: 초경량 macOS 텍스트 에디터.

#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
fn main() {
    if print_version() {
        return;
    }
    mac::run();
}

/// `barim --version`: 버전만 찍고 끝낸다 (창을 띄우지 않음).
fn print_version() -> bool {
    if std::env::args().skip(1).any(|a| a == "--version") {
        println!("barim {}", env!("CARGO_PKG_VERSION"));
        return true;
    }
    false
}

#[cfg(not(target_os = "macos"))]
fn main() {
    if print_version() {
        return;
    }
    eprintln!("barim은 macOS 전용입니다. / barim runs only on macOS.");
    std::process::exit(1);
}
