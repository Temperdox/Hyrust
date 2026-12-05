//! Decoding Hydrus's serialised object format.
//!
//! Hydrus stores every object as a JSON tuple: `[type, version, info]` or,
//! for named objects, `[type, name, version, info]`. Lists are type 26 with
//! `[[metatype, payload], ...]` entries where metatype 2 wraps another object,
//! 1 a hex byte string and 0 plain JSON. This module turns that into
//! [`HObj`] values that the typed constructors in the other modules consume.

use serde_json::Value;

use crate::{DownloaderError, Result};

pub const T_LIST: u64 = 26;
pub const T_PARSE_FORMULA_HTML: u64 = 27;
pub const T_CONTENT_PARSER: u64 = 30;
pub const T_PARSE_FORMULA_JSON: u64 = 31;
pub const T_BYTES_DICT: u64 = 33;
pub const T_URL_CLASS: u64 = 50;
pub const T_STRING_MATCH: u64 = 51;
pub const T_NETWORK_DOMAIN_MANAGER: u64 = 53;
pub const T_STRING_CONVERTER: u64 = 55;
pub const T_PAGE_PARSER: u64 = 58;
pub const T_PARSE_FORMULA_ZIPPER: u64 = 59;
pub const T_PARSE_FORMULA_CONTEXT_VARIABLE: u64 = 60;
pub const T_PARSE_RULE_HTML: u64 = 62;
pub const T_GUG: u64 = 69;
pub const T_NESTED_GUG: u64 = 70;
pub const T_STRING_SPLITTER: u64 = 83;
pub const T_STRING_PROCESSOR: u64 = 84;
pub const T_STRING_SORTER: u64 = 99;
pub const T_STRING_SLICER: u64 = 100;
pub const T_STRING_TAG_FILTER: u64 = 112;
pub const T_STRING_JOINER: u64 = 125;
pub const T_URL_CLASS_PARAMETER_FIXED_NAME: u64 = 127;
pub const T_PARSE_FORMULA_NESTED: u64 = 133;
pub const T_SUBSIDIARY_PAGE_PARSER: u64 = 135;
pub const T_PARSE_FORMULA_STATIC: u64 = 136;
pub const T_URL_DOMAIN_MASK: u64 = 139;

/// One decoded Hydrus object tuple.
#[derive(Clone, Debug)]
pub struct HObj {
    pub type_id: u64,
    pub name: Option<String>,
    pub version: u64,
    pub info: Value,
}

impl HObj {
    /// Decode `[type, version, info]` or `[type, name, version, info]`.
    pub fn from_value(v: &Value) -> Result<HObj> {
        let arr = v
            .as_array()
            .ok_or_else(|| bad("object tuple is not an array"))?;
        match arr.len() {
            3 => Ok(HObj {
                type_id: num(&arr[0], "type id")?,
                name: None,
                version: num(&arr[1], "version")?,
                info: arr[2].clone(),
            }),
            4 => Ok(HObj {
                type_id: num(&arr[0], "type id")?,
                name: Some(
                    arr[1]
                        .as_str()
                        .ok_or_else(|| bad("object name is not a string"))?
                        .to_string(),
                ),
                version: num(&arr[2], "version")?,
                info: arr[3].clone(),
            }),
            n => Err(bad(format!("object tuple has {n} elements"))),
        }
    }

    pub fn expect(&self, type_id: u64, what: &str) -> Result<()> {
        if self.type_id == type_id {
            Ok(())
        } else {
            Err(bad(format!(
                "expected {what} (type {type_id}) but found type {}",
                self.type_id
            )))
        }
    }

    pub fn name_or(&self, fallback: &str) -> String {
        self.name.clone().unwrap_or_else(|| fallback.to_string())
    }

    /// The `[metatype, payload]` entries of a serialisable list, decoded as
    /// objects. Non-object entries are returned as raw JSON.
    pub fn list_entries(&self) -> Result<Vec<ListEntry>> {
        self.expect(T_LIST, "serialisable list")?;
        decode_list_info(&self.info)
    }
}

/// One entry of a serialisable list.
#[derive(Clone, Debug)]
pub enum ListEntry {
    Object(HObj),
    Json(Value),
    Bytes(String),
}

pub fn decode_list_info(info: &Value) -> Result<Vec<ListEntry>> {
    let items = info
        .as_array()
        .ok_or_else(|| bad("list info is not an array"))?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let pair = item
            .as_array()
            .ok_or_else(|| bad("list entry is not [metatype, payload]"))?;
        if pair.len() != 2 {
            return Err(bad("list entry is not [metatype, payload]"));
        }
        let meta = num(&pair[0], "metatype")?;
        out.push(match meta {
            2 => ListEntry::Object(HObj::from_value(&pair[1])?),
            1 => ListEntry::Bytes(pair[1].as_str().unwrap_or_default().to_string()),
            _ => ListEntry::Json(pair[1].clone()),
        });
    }
    Ok(out)
}

/// Objects inside a serialisable list, skipping non-object entries.
pub fn list_objects(v: &Value) -> Result<Vec<HObj>> {
    let list = HObj::from_value(v)?;
    Ok(list
        .list_entries()?
        .into_iter()
        .filter_map(|e| match e {
            ListEntry::Object(o) => Some(o),
            _ => None,
        })
        .collect())
}

pub fn bad(msg: impl Into<String>) -> DownloaderError {
    DownloaderError::Format(msg.into())
}

pub fn num(v: &Value, what: &str) -> Result<u64> {
    v.as_u64()
        .or_else(|| v.as_f64().map(|f| f as u64))
        .ok_or_else(|| bad(format!("{what} is not a number")))
}

pub fn int(v: &Value, what: &str) -> Result<i64> {
    v.as_i64()
        .or_else(|| v.as_f64().map(|f| f as i64))
        .ok_or_else(|| bad(format!("{what} is not an integer")))
}

pub fn opt_int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))
}

pub fn string(v: &Value, what: &str) -> Result<String> {
    v.as_str()
        .map(str::to_string)
        .ok_or_else(|| bad(format!("{what} is not a string")))
}

pub fn opt_string(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

pub fn boolean(v: &Value, what: &str) -> Result<bool> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => Ok(n.as_i64().unwrap_or(0) != 0),
        _ => Err(bad(format!("{what} is not a boolean"))),
    }
}

pub fn array<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>> {
    v.as_array()
        .ok_or_else(|| bad(format!("{what} is not an array")))
}

/// `info[i]` or an error naming the field.
pub fn field<'a>(info: &'a Value, i: usize, what: &str) -> Result<&'a Value> {
    info.as_array()
        .and_then(|a| a.get(i))
        .ok_or_else(|| bad(format!("missing field {i} ({what})")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_named_and_unnamed_tuples() {
        let named = serde_json::json!([69, "e926 tag search", 1, ["ab", "https://x/%tags%"]]);
        let o = HObj::from_value(&named).unwrap();
        assert_eq!((o.type_id, o.version), (69, 1));
        assert_eq!(o.name.as_deref(), Some("e926 tag search"));
        let plain = serde_json::json!([51, 1, [0, "post", null, null, "post"]]);
        let o = HObj::from_value(&plain).unwrap();
        assert_eq!(o.type_id, 51);
        assert!(o.name.is_none());
        assert!(HObj::from_value(&serde_json::json!([1, 2])).is_err());
    }

    #[test]
    fn decodes_lists() {
        let v = serde_json::json!([
            26,
            3,
            [
                [2, [51, 1, [3, "", null, null, "x"]]],
                [0, "plain"],
                [1, "ff"]
            ]
        ]);
        let entries = HObj::from_value(&v).unwrap().list_entries().unwrap();
        assert_eq!(entries.len(), 3);
        assert!(matches!(entries[0], ListEntry::Object(_)));
        assert!(matches!(&entries[1], ListEntry::Json(Value::String(s)) if s == "plain"));
        assert!(matches!(&entries[2], ListEntry::Bytes(s) if s == "ff"));
        assert_eq!(list_objects(&v).unwrap().len(), 1);
    }
}
