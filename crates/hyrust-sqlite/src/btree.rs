//! B-tree traversal and row access.

use std::borrow::Cow;

use crate::record::{self, RecordLayout, Value};
use crate::schema::TableInfo;
use crate::{Database, Result, SqliteError};

const LEAF_TABLE: u8 = 0x0D;
const INTERIOR_TABLE: u8 = 0x05;
const LEAF_INDEX: u8 = 0x0A;
const INTERIOR_INDEX: u8 = 0x02;

/// One row of a table scan. Field bytes borrow from the mapped file unless the
/// record spilled to overflow pages, in which case they are reassembled.
pub struct Row<'a> {
    table: &'a TableInfo,
    rowid: Option<i64>,
    payload: Cow<'a, [u8]>,
    layout: RecordLayout,
}

impl<'a> Row<'a> {
    pub fn rowid(&self) -> Option<i64> {
        self.rowid
    }

    pub fn len(&self) -> usize {
        self.table.columns.len()
    }

    pub fn is_empty(&self) -> bool {
        self.table.columns.is_empty()
    }

    /// Value of a column by declaration index.
    pub fn get(&self, column: usize) -> Result<Value<'_>> {
        if column >= self.table.columns.len() {
            return Err(SqliteError::NoSuchColumn {
                table: self.table.name.clone(),
                column: format!("#{column}"),
            });
        }
        if !self.table.without_rowid && self.table.rowid_alias == Some(column) {
            return Ok(match self.rowid {
                Some(r) => Value::Int(r),
                None => Value::Null,
            });
        }
        let record_index = self.table.col_to_record[column];
        match self.layout.fields.get(record_index) {
            // Columns added later by ALTER TABLE may be absent: NULL.
            None => Ok(Value::Null),
            Some(&(serial, offset)) => record::field(&self.payload, serial, offset),
        }
    }

    pub fn get_named(&self, column: &str) -> Result<Value<'_>> {
        self.get(self.table.column(column)?)
    }

    pub fn i64(&self, column: usize) -> Result<Option<i64>> {
        Ok(self.get(column)?.as_i64())
    }

    pub fn f64(&self, column: usize) -> Result<Option<f64>> {
        Ok(self.get(column)?.as_f64())
    }

    pub fn bytes(&self, column: usize) -> Result<Option<&[u8]>> {
        Ok(self.get(column)?.as_bytes())
    }

    pub fn text(&self, column: usize) -> Result<Option<String>> {
        Ok(self.get(column)?.as_str()?.map(str::to_owned))
    }
}

struct Frame {
    page: u32,
    next: usize,
    /// For interior index pages: the left child of cell `next` has been
    /// visited and the cell's own key is due.
    key_pending: bool,
}

pub struct Rows<'a> {
    db: &'a Database,
    table: &'a TableInfo,
    stack: Vec<Frame>,
    done: bool,
}

impl<'a> Rows<'a> {
    pub(crate) fn new(db: &'a Database, table: &'a TableInfo) -> Self {
        Self {
            db,
            table,
            stack: vec![Frame {
                page: table.rootpage,
                next: 0,
                key_pending: false,
            }],
            done: table.rootpage == 0,
        }
    }

    fn step(&mut self) -> Result<Option<Row<'a>>> {
        loop {
            let Some(top) = self.stack.last_mut() else {
                return Ok(None);
            };
            let page_no = top.page;
            let page = self.db.page(page_no)?;
            let hdr = if page_no == 1 { 100 } else { 0 };
            let kind = *page.get(hdr).ok_or_else(|| SqliteError::Corrupt(format!("truncated page {page_no}")))?;
            let is_interior = matches!(kind, INTERIOR_TABLE | INTERIOR_INDEX);
            let hdr_len = if is_interior { 12 } else { 8 };
            if hdr + hdr_len > page.len() {
                return Err(SqliteError::Corrupt(format!("truncated page header {page_no}")));
            }
            let ncells = u16::from_be_bytes([page[hdr + 3], page[hdr + 4]]) as usize;
            let base = hdr + hdr_len;
            if base + ncells * 2 > page.len() {
                return Err(SqliteError::Corrupt(format!("cell pointer array overruns page {page_no}")));
            }
            let cell_ptr = |i: usize| -> Result<usize> {
                let at = base + i * 2;
                let p = u16::from_be_bytes([page[at], page[at + 1]]) as usize;
                if p >= page.len() {
                    return Err(SqliteError::Corrupt(format!(
                        "cell pointer on page {page_no}"
                    )));
                }
                Ok(p)
            };
            let push_child = |stack: &mut Vec<Frame>, child: u32, max_depth: usize| -> Result<()> {
                if child == page_no || stack.iter().any(|f| f.page == child) || stack.len() >= max_depth {
                    return Err(SqliteError::Corrupt(format!("b-tree cycle or excessive depth at page {child}")));
                }
                stack.push(Frame {
                    page: child,
                    next: 0,
                    key_pending: false,
                });
                Ok(())
            };
            let max_depth = self.db.page_count().max(1);
            match kind {
                LEAF_TABLE | LEAF_INDEX => {
                    if top.next >= ncells {
                        self.stack.pop();
                        continue;
                    }
                    let idx = top.next;
                    top.next += 1;
                    let cell = &page[cell_ptr(idx)?..];
                    let row = if kind == LEAF_TABLE {
                        let (payload_len, a) = record::varint(cell)?;
                        let rest = cell.get(a..).ok_or_else(|| SqliteError::Corrupt("truncated table leaf cell".into()))?;
                        let (rowid, b) = record::varint(rest)?;
                        let body = rest.get(b..).ok_or_else(|| SqliteError::Corrupt("truncated table leaf payload".into()))?;
                        let total = usize::try_from(payload_len).map_err(|_| SqliteError::Corrupt("payload length overflow".into()))?;
                        let payload = self.payload(body, total, true)?;
                        self.row(Some(rowid as i64), payload)?
                    } else {
                        let (payload_len, a) = record::varint(cell)?;
                        let body = cell.get(a..).ok_or_else(|| SqliteError::Corrupt("truncated index leaf payload".into()))?;
                        let total = usize::try_from(payload_len).map_err(|_| SqliteError::Corrupt("payload length overflow".into()))?;
                        let payload = self.payload(body, total, false)?;
                        self.row(None, payload)?
                    };
                    return Ok(Some(row));
                }
                INTERIOR_TABLE => {
                    if top.next < ncells {
                        let cell = &page[cell_ptr(top.next)?..];
                        let head = cell.get(..4).ok_or_else(|| SqliteError::Corrupt(format!("truncated interior cell on page {page_no}")))?;
                        let child = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
                        top.next += 1;
                        push_child(&mut self.stack, child, max_depth)?;
                    } else if top.next == ncells {
                        let right = u32::from_be_bytes([
                            page[hdr + 8],
                            page[hdr + 9],
                            page[hdr + 10],
                            page[hdr + 11],
                        ]);
                        top.next += 1;
                        push_child(&mut self.stack, right, max_depth)?;
                    } else {
                        self.stack.pop();
                    }
                }
                INTERIOR_INDEX => {
                    if top.next < ncells {
                        let cell = &page[cell_ptr(top.next)?..];
                        if !top.key_pending {
                            let head = cell.get(..4).ok_or_else(|| SqliteError::Corrupt(format!("truncated interior index cell on page {page_no}")))?;
                            let child = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
                            top.key_pending = true;
                            push_child(&mut self.stack, child, max_depth)?;
                            continue;
                        }
                        top.key_pending = false;
                        top.next += 1;
                        let tail = cell.get(4..).ok_or_else(|| SqliteError::Corrupt(format!("truncated interior index payload on page {page_no}")))?;
                        let (payload_len, a) = record::varint(tail)?;
                        let body = tail.get(a..).ok_or_else(|| SqliteError::Corrupt("truncated interior index body".into()))?;
                        let total = usize::try_from(payload_len).map_err(|_| SqliteError::Corrupt("payload length overflow".into()))?;
                        let payload = self.payload(body, total, false)?;
                        return Ok(Some(self.row(None, payload)?));
                    } else if top.next == ncells {
                        let right = u32::from_be_bytes([
                            page[hdr + 8],
                            page[hdr + 9],
                            page[hdr + 10],
                            page[hdr + 11],
                        ]);
                        top.next += 1;
                        push_child(&mut self.stack, right, max_depth)?;
                    } else {
                        self.stack.pop();
                    }
                }
                other => {
                    return Err(SqliteError::Corrupt(format!(
                        "page {page_no} has type {other:#x}"
                    )));
                }
            }
        }
    }

    /// Assemble a cell payload, following overflow pages if needed.
    fn payload(&self, local: &'a [u8], total: usize, table_leaf: bool) -> Result<Cow<'a, [u8]>> {
        let u = self.db.usable();
        let max_local = if table_leaf {
            u - 35
        } else {
            ((u - 12) * 64 / 255) - 23
        };
        let min_local = ((u - 12) * 32 / 255) - 23;
        if total <= max_local {
            return local
                .get(..total)
                .map(Cow::Borrowed)
                .ok_or_else(|| SqliteError::Corrupt("payload overruns cell".into()));
        }
        let mut local_len = min_local + (total - min_local) % (u - 4);
        if local_len > max_local {
            local_len = min_local;
        }
        if local.len() < local_len + 4 {
            return Err(SqliteError::Corrupt("overflow cell too short".into()));
        }
        let max_pages = self.db.page_count().max(1);
        let max_bytes = max_pages.saturating_mul(u.saturating_sub(4)).saturating_add(local_len);
        if total > max_bytes {
            return Err(SqliteError::Corrupt("overflow payload exceeds database size".into()));
        }
        let mut out = Vec::with_capacity(total.min(local_len + (u - 4) * 4));
        out.extend_from_slice(&local[..local_len]);
        let mut next = u32::from_be_bytes([
            local[local_len],
            local[local_len + 1],
            local[local_len + 2],
            local[local_len + 3],
        ]);
        let mut steps = 0usize;
        while out.len() < total {
            if next == 0 {
                return Err(SqliteError::Corrupt("overflow chain ended early".into()));
            }
            steps += 1;
            if steps > max_pages {
                return Err(SqliteError::Corrupt("overflow chain cycle".into()));
            }
            let page = self.db.page(next)?;
            next = u32::from_be_bytes([page[0], page[1], page[2], page[3]]);
            let take = (total - out.len()).min(u - 4);
            out.extend_from_slice(&page[4..4 + take]);
        }
        Ok(Cow::Owned(out))
    }

    fn row(&self, rowid: Option<i64>, payload: Cow<'a, [u8]>) -> Result<Row<'a>> {
        let layout = record::layout(&payload)?;
        Ok(Row {
            table: self.table,
            rowid,
            payload,
            layout,
        })
    }
}

impl<'a> Iterator for Rows<'a> {
    type Item = Result<Row<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.step() {
            Ok(Some(row)) => Some(Ok(row)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }
}
