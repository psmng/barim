//! 텍스트 저장과 편집.

pub mod access;
mod buffer;
mod editor;
pub mod encoding;
pub mod file;
pub mod highlight;
mod history;
pub mod layout;
mod line_index;
#[cfg(unix)]
pub mod mapped;
pub mod search;
pub mod vi;
pub mod wrap;

pub use buffer::Buffer;
pub use editor::{Editor, Motion, Selection, detect_indent};
