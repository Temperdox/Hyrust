//! Varints and the record format.

use crate::{Result, SqliteError};

/// Decode a SQLite varint (1 to 9 bytes, big-endian 7-bit groups).
pub fn varint(bytes: &[u8]) -> Result<(u64, usize)> {
    let mut value: u64 = 0;
    for i in 0..9 {
        let b = *bytes
            .get(i)
            .ok_or_else(|| SqliteError::Corrupt("truncated varint".into()))?;
        if i == 8 {
            value = (value << 8) | b as u64;
            return Ok((value, 9));
        }
        value = (value << 7) | (b & 0x7f) as u64;
        if b & 0x80 == 0 {
            return Ok((value, i + 1));
        }
    }
    unreachable!()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value<'a> {
    Null,
    Int(i64),
    Float(f64),
    Text(&'a [u8]),
    Blob(&'a [u8]),
}

impl<'a> Value<'a> {
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(v) => Some(*v),
            Value::Float(f) => Some(*f as i64),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(v) => Some(*v as f64),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&'a [u8]> {
        match self {
            Value::Text(b) | Value::Blob(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Result<Option<&'a str>> {
        match self {
            Value::Text(b) => std::str::from_utf8(b)
                .map(Some)
                .map_err(|_| SqliteError::Utf8),
            Value::Null => Ok(None),
            Value::Blob(b) => std::str::from_utf8(b)
                .map(Some)
                .map_err(|_| SqliteError::Utf8),
            _ => Ok(None),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }
}

/// Byte length of a serial type's body.
fn serial_len(serial: u64) -> Result<usize> {
    Ok(match serial {
        0 | 8 | 9 => 0,
        1 => 1,
        2 => 2,
        3 => 3,
        4 => 4,
        5 => 6,
        6 | 7 => 8,
        10 | 11 => return Err(SqliteError::Corrupt("reserved serial type".into())),
        n if n % 2 == 0 => ((n - 12) / 2) as usize,
        n => ((n - 13) / 2) as usize,
    })
}

/// A decoded record header: each field's serial type and body offset.
#[derive(Clone, Debug, Default)]
pub struct RecordLayout {
    pub fields: Vec<(u64, usize)>,
}

pub fn layout(payload: &[u8]) -> Result<RecordLayout> {
    let (header_len, n) = varint(payload)?;
    let header_len = header_len as usize;
    if header_len > payload.len() || header_len < n {
        return Err(SqliteError::Corrupt("record header length".into()));
    }
    let mut fields = Vec::new();
    let mut pos = n;
    let mut body = header_len;
    while pos < header_len {
        let (serial, used) = varint(&payload[pos..header_len])?;
        pos += used;
        fields.push((serial, body));
        body = body
            .checked_add(serial_len(serial)?)
            .ok_or_else(|| SqliteError::Corrupt("record body length overflow".into()))?;
    }
    if body > payload.len() {
        return Err(SqliteError::Corrupt("record body overruns payload".into()));
    }
    Ok(RecordLayout { fields })
}

pub fn field<'a>(payload: &'a [u8], serial: u64, offset: usize) -> Result<Value<'a>> {
    let len = serial_len(serial)?;
    let end = offset
        .checked_add(len)
        .ok_or_else(|| SqliteError::Corrupt("field offset overflow".into()))?;
    let bytes = payload
        .get(offset..end)
        .ok_or_else(|| SqliteError::Corrupt("field overruns payload".into()))?;
    Ok(match serial {
        0 => Value::Null,
        1 => Value::Int(bytes[0] as i8 as i64),
        2 => Value::Int(i16::from_be_bytes([bytes[0], bytes[1]]) as i64),
        3 => {
            let v = ((bytes[0] as u32) << 16) | ((bytes[1] as u32) << 8) | bytes[2] as u32;
            // sign-extend 24 bits
            Value::Int(((v << 8) as i32 >> 8) as i64)
        }
        4 => Value::Int(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as i64),
        5 => {
            let mut buf = [0u8; 8];
            buf[2..].copy_from_slice(bytes);
            let v = u64::from_be_bytes(buf);
            // sign-extend 48 bits
            Value::Int(((v << 16) as i64) >> 16)
        }
        6 => Value::Int(i64::from_be_bytes(bytes.try_into().unwrap())),
        7 => Value::Float(f64::from_be_bytes(bytes.try_into().unwrap())),
        8 => Value::Int(0),
        9 => Value::Int(1),
        n if n % 2 == 0 => Value::Blob(bytes),
        _ => Value::Text(bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints() {
        assert_eq!(varint(&[0x05]).unwrap(), (5, 1));
        assert_eq!(varint(&[0x81, 0x00]).unwrap(), (128, 2));
        assert_eq!(varint(&[0xff, 0x7f]).unwrap(), (16383, 2));
        let nine = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
        assert_eq!(varint(&nine).unwrap(), (u64::MAX, 9));
    }

    #[test]
    fn record_round_trip() {
        // header: len 5, serials [1 (i8), 9 (int 1), 0 (null), 15 (text len 1)]
        let payload = [5u8, 1, 9, 0, 15, 0xfe, b'x'];
        let l = layout(&payload).unwrap();
        assert_eq!(l.fields.len(), 4);
        assert_eq!(field(&payload, 1, l.fields[0].1).unwrap(), Value::Int(-2));
        assert_eq!(field(&payload, 9, l.fields[1].1).unwrap(), Value::Int(1));
        assert_eq!(field(&payload, 0, l.fields[2].1).unwrap(), Value::Null);
        assert_eq!(
            field(&payload, 15, l.fields[3].1).unwrap(),
            Value::Text(b"x")
        );
    }

    #[test]
    fn sign_extension() {
        assert_eq!(field(&[0xff, 0xff, 0xff], 3, 0).unwrap(), Value::Int(-1));
        assert_eq!(
            field(&[0x80, 0, 0, 0, 0, 0], 5, 0).unwrap(),
            Value::Int(-(1i64 << 47))
        );
    }
}
