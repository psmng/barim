//! 텍스트 저장과 편집.

mod buffer;
mod editor;
pub mod encoding;
pub mod file;
pub mod highlight;
mod history;
pub mod layout;
mod line_index;
pub mod search;

pub use buffer::Buffer;
pub use editor::{Editor, Motion, Selection};
