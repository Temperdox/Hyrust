//! A minimal, read-only SQLite file reader.
//!
//! The Hydrus migrator needs exactly one thing from SQLite: scan every row of
//! a handful of tables. That does not justify a C toolchain or a pre-release
//! database engine, so this crate walks the file format directly: the header,
//! `sqlite_master`, table and index b-trees, overflow chains and the record
//! encoding. It memory-maps the file and never writes.
//!
//! Supported: rowid tables (including `INTEGER PRIMARY KEY` aliases),
//! `WITHOUT ROWID` tables, overflow payloads, all serial types, UTF-8 text.
//! Not supported: databases with a pending WAL, UTF-16 databases, indexes as
//! lookup structures (we only ever scan), virtual tables.

mod btree;
mod record;
mod schema;

use std::path::Path;

use memmap2::Mmap;
use thiserror::Error;

pub use btree::{Row, Rows};
pub use record::Value;
pub use schema::TableInfo;

#[derive(Debug, Error)]
pub enum SqliteError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("not a SQLite 3 database")]
    NotSqlite,
    #[error("database has a write-ahead log with pending frames; checkpoint it first")]
    WalPresent,
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("corrupt database: {0}")]
    Corrupt(String),
    #[error("no table named {0:?}")]
    NoSuchTable(String),
    #[error("table {table:?} has no column {column:?}")]
    NoSuchColumn { table: String, column: String },
    #[error("text is not valid UTF-8")]
    Utf8,
}

pub type Result<T> = std::result::Result<T, SqliteError>;

pub struct Database {
    map: Mmap,
    page_size: usize,
    usable: usize,
    tables: Vec<TableInfo>,
}

impl Database {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let file = std::fs::File::open(path)?;
        // Safety: the file is opened read-only and we treat the mapping as
        // immutable bytes. A concurrent writer could still change it; the
        // migrator reads a static copy, which is documented.
        let map = unsafe { Mmap::map(&file)? };
        if map.len() < 100 || &map[..16] != b"SQLite format 3\0" {
            return Err(SqliteError::NotSqlite);
        }
        let raw_page_size = u16::from_be_bytes([map[16], map[17]]) as usize;
        let page_size = if raw_page_size == 1 {
            65536
        } else {
            raw_page_size
        };
        if !(512..=65536).contains(&page_size) || !page_size.is_power_of_two() {
            return Err(SqliteError::Corrupt(format!("page size {page_size}")));
        }
        let reserved = map[20] as usize;
        let usable = page_size - reserved;
        if usable < 480 {
            return Err(SqliteError::Corrupt("usable page size too small".into()));
        }
        let encoding = u32::from_be_bytes([map[56], map[57], map[58], map[59]]);
        if encoding != 1 && encoding != 0 {
            return Err(SqliteError::Unsupported(format!(
                "text encoding {encoding}"
            )));
        }
        let read_version = map[19];
        if read_version == 2 {
            let mut wal = path.as_os_str().to_owned();
            wal.push("-wal");
            if let Ok(meta) = std::fs::metadata(&wal)
                && meta.len() > 32
            {
                return Err(SqliteError::WalPresent);
            }
        }
        let mut db = Database {
            map,
            page_size,
            usable,
            tables: Vec::new(),
        };
        db.tables = schema::load(&db)?;
        Ok(db)
    }

    pub fn page_size(&self) -> usize {
        self.page_size
    }

    pub(crate) fn usable(&self) -> usize {
        self.usable
    }

    pub fn page_count(&self) -> usize {
        self.map.len() / self.page_size
    }

    /// Raw bytes of a 1-based page.
    pub(crate) fn page(&self, number: u32) -> Result<&[u8]> {
        if number == 0 {
            return Err(SqliteError::Corrupt("page number 0".into()));
        }
        let start = (number as usize - 1) * self.page_size;
        let end = start + self.page_size;
        self.map
            .get(start..end)
            .ok_or_else(|| SqliteError::Corrupt(format!("page {number} beyond end of file")))
    }

    pub fn tables(&self) -> &[TableInfo] {
        &self.tables
    }

    pub fn table(&self, name: &str) -> Result<&TableInfo> {
        self.tables
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| SqliteError::NoSuchTable(name.to_string()))
    }

    pub fn has_table(&self, name: &str) -> bool {
        self.table(name).is_ok()
    }

    /// Iterate every row of a table.
    pub fn scan<'a>(&'a self, table: &'a TableInfo) -> Rows<'a> {
        Rows::new(self, table)
    }

    pub fn count_rows(&self, table: &TableInfo) -> Result<u64> {
        let mut n = 0u64;
        for row in self.scan(table) {
            row?;
            n += 1;
        }
        Ok(n)
    }
}
