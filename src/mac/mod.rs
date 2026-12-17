//! macOS 플랫폼 계층: objc2로 AppKit을 직접 호출한다.

mod app;
mod codec;
mod document;
mod drop;
mod editor_view;
mod find_panel;
mod fonts;
mod line_numbers;
mod mapper;
mod menu;
mod prefs;
mod print;
mod recent_menu;
mod restore;
mod sandbox;
mod status_bar;
mod vi_mode;
mod widths;

pub use app::run;
