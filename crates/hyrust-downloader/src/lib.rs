//! Hydrus-compatible downloader definitions.
//!
//! A [`DownloaderSet`] holds URL classes (recognise and normalise URLs),
//! page parsers (turn a fetched page into posts with file URLs, tags, hashes,
//! timestamps and notes) and gallery URL generators (turn a search query into
//! the first gallery page). Objects load from Hydrus's JSON export format or
//! from the built-in definitions, and the interpreter follows Hydrus's
//! semantics so community downloaders keep working.

pub mod bluesky;
pub mod builtin;
pub mod engine;
pub mod fanbox;
pub mod furaffinity;
pub mod gug;
pub mod html;
pub mod inkbunny;
pub mod hydrus;
pub mod parser;
pub mod pixiv;
pub mod rule34;
pub mod strings;
pub mod url_class;
pub mod urls;
pub mod x;

use thiserror::Error;

pub use builtin::builtin;
pub use engine::{DownloaderSet, GugSummary, Plan, SetSummary};
pub use gug::Gug;
pub use parser::{
    Context, PageParser, ParsedPost, PostData, URL_DESIRED, URL_NEXT, URL_SOURCE, URL_SUB_GALLERY,
};
pub use url_class::UrlClass;

#[derive(Debug, Error)]
pub enum DownloaderError {
    #[error("hydrus object format: {0}")]
    Format(String),
    #[error("url: {0}")]
    Url(String),
    #[error("url class: {0}")]
    UrlClass(String),
    #[error("gallery url generator: {0}")]
    Gug(String),
    #[error("string conversion: {0}")]
    Convert(String),
    #[error("parse: {0}")]
    Parse(String),
    #[error("veto: {0}")]
    Veto(String),
    #[error("{0}")]
    NoParser(String),
}

pub type Result<T> = std::result::Result<T, DownloaderError>;
