//! Vellum's text work, kept apart from the library so it can be tested on
//! its own: what a chapter goes through on its way in, and story files
//! read into chapters.
//!
//! Rewritten from the owner's Vellum (`server.py`, `to_reader_html` and
//! `file_to_html`), with one thing it never had: the HTML is cut down to a
//! reader's tags ([`clean::reader_html`]), so a page's scripts, frames,
//! pictures and event attributes never reach a reader.
//!
//! Nothing here reads a story to report on it: functions take text and
//! give text back.

pub mod clean;
pub mod files;

pub use clean::{kept_html, reader_html, word_count};
pub use files::{FileError, file_to_html};
