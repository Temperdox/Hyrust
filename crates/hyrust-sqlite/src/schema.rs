//! `sqlite_master` and just enough `CREATE TABLE` parsing to name columns.

use crate::{Database, Result, SqliteError};

#[derive(Clone, Debug)]
pub struct TableInfo {
    pub name: String,
    pub rootpage: u32,
    pub sql: String,
    pub columns: Vec<String>,
    pub without_rowid: bool,
    /// Declaration index of the `INTEGER PRIMARY KEY` column, if any.
    pub rowid_alias: Option<usize>,
    /// Declaration index -> position in the stored record.
    pub col_to_record: Vec<usize>,
}

impl TableInfo {
    pub fn column(&self, name: &str) -> Result<usize> {
        self.columns
            .iter()
            .position(|c| c.eq_ignore_ascii_case(name))
            .ok_or_else(|| SqliteError::NoSuchColumn {
                table: self.name.clone(),
                column: name.to_string(),
            })
    }
}

/// `sqlite_master` lives at root page 1 with these columns.
fn master_info() -> TableInfo {
    TableInfo {
        name: "sqlite_master".into(),
        rootpage: 1,
        sql: String::new(),
        columns: vec![
            "type".into(),
            "name".into(),
            "tbl_name".into(),
            "rootpage".into(),
            "sql".into(),
        ],
        without_rowid: false,
        rowid_alias: None,
        col_to_record: (0..5).collect(),
    }
}

pub fn load(db: &Database) -> Result<Vec<TableInfo>> {
    let master = master_info();
    let mut tables = Vec::new();
    for row in db.scan(&master) {
        let row = row?;
        let kind = row.text(0)?.unwrap_or_default();
        if kind != "table" {
            continue;
        }
        let name = row.text(1)?.unwrap_or_default();
        let rootpage = row.i64(3)?.unwrap_or(0) as u32;
        let sql = row.text(4)?.unwrap_or_default();
        if rootpage == 0 {
            // virtual table or similar
            continue;
        }
        tables.push(parse_create_table(name, rootpage, sql)?);
    }
    Ok(tables)
}

fn strip_quotes(s: &str) -> String {
    let s = s.trim();
    let bytes = s.as_bytes();
    if bytes.len() >= 2 {
        match (bytes[0], bytes[bytes.len() - 1]) {
            (b'"', b'"') | (b'`', b'`') | (b'\'', b'\'') | (b'[', b']') => {
                return s[1..s.len() - 1].to_string();
            }
            _ => {}
        }
    }
    s.to_string()
}

/// Split on top-level commas (depth 0 of parentheses).
fn split_top_level(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for ch in body.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            ',' if depth == 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

fn first_token(def: &str) -> String {
    let def = def.trim();
    if def.starts_with('"') || def.starts_with('`') || def.starts_with('[') || def.starts_with('\'')
    {
        let close = match def.as_bytes()[0] {
            b'[' => ']',
            c => c as char,
        };
        if let Some(end) = def[1..].find(close) {
            return def[1..1 + end].to_string();
        }
    }
    def.split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string()
}

pub fn parse_create_table(name: String, rootpage: u32, sql: String) -> Result<TableInfo> {
    let open = sql.find('(').ok_or_else(|| {
        SqliteError::Corrupt(format!("no column list in CREATE TABLE for {name}"))
    })?;
    // Find the matching close paren for the outermost list.
    let mut depth = 0i32;
    let mut close = None;
    for (i, ch) in sql[open..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close =
        close.ok_or_else(|| SqliteError::Corrupt(format!("unbalanced CREATE TABLE for {name}")))?;
    let body = &sql[open + 1..close];
    let tail = sql[close + 1..].to_ascii_uppercase();
    let without_rowid = tail.contains("WITHOUT") && tail.contains("ROWID");

    let mut columns: Vec<String> = Vec::new();
    let mut pk_columns: Vec<String> = Vec::new();
    let mut rowid_alias = None;
    for def in split_top_level(body) {
        let upper = def.to_ascii_uppercase();
        let head = first_token(&def).to_ascii_uppercase();
        if matches!(
            head.as_str(),
            "PRIMARY" | "UNIQUE" | "CHECK" | "FOREIGN" | "CONSTRAINT"
        ) {
            if (upper.starts_with("PRIMARY")
                || (upper.starts_with("CONSTRAINT") && upper.contains("PRIMARY KEY")))
                && let Some(s) = def.find('(')
                && let Some(e) = def[s..].find(')')
            {
                for c in def[s + 1..s + e].split(',') {
                    // strip ASC/DESC/COLLATE
                    let c = c.split_whitespace().next().unwrap_or_default();
                    pk_columns.push(strip_quotes(c));
                }
            }
            continue;
        }
        let col_name = strip_quotes(&first_token(&def));
        let rest: Vec<&str> = def.split_whitespace().skip(1).collect();
        let type_name = rest
            .first()
            .map(|t| t.to_ascii_uppercase())
            .unwrap_or_default();
        if upper.contains("PRIMARY KEY") {
            pk_columns.push(col_name.clone());
            if type_name == "INTEGER" && !without_rowid {
                rowid_alias = Some(columns.len());
            }
        }
        columns.push(col_name);
    }
    // A table-level single-column INTEGER PRIMARY KEY is also a rowid alias.
    if rowid_alias.is_none()
        && !without_rowid
        && pk_columns.len() == 1
        && let Some(idx) = columns
            .iter()
            .position(|c| c.eq_ignore_ascii_case(&pk_columns[0]))
    {
        let def_type = split_top_level(body)
            .into_iter()
            .find(|d| strip_quotes(&first_token(d)).eq_ignore_ascii_case(&pk_columns[0]))
            .and_then(|d| d.split_whitespace().nth(1).map(|t| t.to_ascii_uppercase()));
        if def_type.as_deref() == Some("INTEGER") {
            rowid_alias = Some(idx);
        }
    }

    let col_to_record = if without_rowid {
        // Record = primary key columns in PK order, then the rest in order.
        let mut order: Vec<usize> = Vec::new();
        for pk in &pk_columns {
            if let Some(i) = columns.iter().position(|c| c.eq_ignore_ascii_case(pk)) {
                order.push(i);
            }
        }
        for i in 0..columns.len() {
            if !order.contains(&i) {
                order.push(i);
            }
        }
        let mut map = vec![0usize; columns.len()];
        for (record_pos, col) in order.iter().enumerate() {
            map[*col] = record_pos;
        }
        map
    } else {
        (0..columns.len()).collect()
    };

    Ok(TableInfo {
        name,
        rootpage,
        sql,
        columns,
        without_rowid,
        rowid_alias,
        col_to_record,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rowid_alias_and_constraints() {
        let t = parse_create_table(
            "files_info".into(),
            7,
            "CREATE TABLE files_info ( hash_id INTEGER PRIMARY KEY, size INTEGER, mime INTEGER, has_audio INTEGER_BOOLEAN )".into(),
        )
        .unwrap();
        assert_eq!(t.columns, vec!["hash_id", "size", "mime", "has_audio"]);
        assert_eq!(t.rowid_alias, Some(0));
        assert!(!t.without_rowid);
        assert_eq!(t.column("MIME").unwrap(), 2);
    }

    #[test]
    fn parses_without_rowid_with_reordered_pk() {
        let t = parse_create_table(
            "m".into(),
            9,
            "CREATE TABLE m ( a INTEGER, b INTEGER, c INTEGER, PRIMARY KEY ( b, a ) ) WITHOUT ROWID".into(),
        )
        .unwrap();
        assert!(t.without_rowid);
        assert_eq!(t.rowid_alias, None);
        // record order is b, a, c
        assert_eq!(t.col_to_record, vec![1, 0, 2]);
    }

    #[test]
    fn composite_pk_rowid_table_has_no_alias() {
        let t = parse_create_table(
            "url_map".into(),
            3,
            "CREATE TABLE url_map ( hash_id INTEGER, url_id INTEGER, PRIMARY KEY ( hash_id, url_id ) )".into(),
        )
        .unwrap();
        assert_eq!(t.rowid_alias, None);
        assert_eq!(t.col_to_record, vec![0, 1]);
    }

    #[test]
    fn autoincrement_alias() {
        let t = parse_create_table(
            "services".into(),
            2,
            "CREATE TABLE services ( service_id INTEGER PRIMARY KEY AUTOINCREMENT, service_key BLOB_BYTES UNIQUE, service_type INTEGER, name TEXT, dictionary_string TEXT )".into(),
        )
        .unwrap();
        assert_eq!(t.rowid_alias, Some(0));
        assert_eq!(t.columns.len(), 5);
    }
}
