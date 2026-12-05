//! Argument parsing for the Hydrus-compatible API. Hydrus clients send
//! structured values (lists, objects, booleans) as percent-encoded JSON in
//! GET parameters and as plain JSON in POST bodies; both become one `Args`.

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::reply::HyError;

#[derive(Debug, Default, Clone)]
pub struct Args(Map<String, Value>);

impl Args {
    /// From a query string. Each value is parsed as JSON when it is one
    /// (a list, object, number or boolean) and kept as text otherwise, so
    /// `file_ids=[1,2]` is a list while `url=http://...` stays a string.
    pub fn from_query(query: Option<&str>) -> Self {
        let mut map = Map::new();
        if let Some(q) = query {
            for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
                let value = match serde_json::from_str::<Value>(&v) {
                    Ok(j) if !j.is_string() => j,
                    _ => Value::String(v.into_owned()),
                };
                map.insert(k.into_owned(), value);
            }
        }
        Args(map)
    }

    pub fn from_json(v: Value) -> Result<Self, HyError> {
        match v {
            Value::Object(m) => Ok(Args(m)),
            Value::Null => Ok(Args(Map::new())),
            _ => Err(HyError::bad_request("the request body must be a JSON object")),
        }
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name).filter(|v| !v.is_null())
    }

    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// A text argument; numbers and booleans are rendered as text.
    pub fn text(&self, name: &str) -> Option<String> {
        match self.get(name)? {
            Value::String(s) => Some(s.clone()),
            other => Some(other.to_string()),
        }
    }

    pub fn required_text(&self, name: &str) -> Result<String, HyError> {
        self.text(name)
            .ok_or_else(|| HyError::bad_request(format!("missing parameter: {name}")))
    }

    pub fn flag(&self, name: &str, default: bool) -> Result<bool, HyError> {
        match self.get(name) {
            None => Ok(default),
            Some(Value::Bool(b)) => Ok(*b),
            Some(Value::String(s)) => match s.to_ascii_lowercase().as_str() {
                "true" | "1" => Ok(true),
                "false" | "0" => Ok(false),
                _ => Err(HyError::bad_request(format!("{name} must be true or false"))),
            },
            Some(Value::Number(n)) => Ok(n.as_i64() != Some(0)),
            Some(_) => Err(HyError::bad_request(format!("{name} must be true or false"))),
        }
    }

    pub fn number(&self, name: &str) -> Result<Option<i64>, HyError> {
        match self.get(name) {
            None => Ok(None),
            Some(Value::Number(n)) => n
                .as_i64()
                .map(Some)
                .ok_or_else(|| HyError::bad_request(format!("{name} must be an integer"))),
            Some(Value::String(s)) => s
                .trim()
                .parse::<i64>()
                .map(Some)
                .map_err(|_| HyError::bad_request(format!("{name} must be an integer"))),
            Some(_) => Err(HyError::bad_request(format!("{name} must be an integer"))),
        }
    }

    /// A structured argument (list or object).
    pub fn typed<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, HyError> {
        match self.get(name) {
            None => Ok(None),
            Some(v) => serde_json::from_value(v.clone())
                .map(Some)
                .map_err(|e| HyError::bad_request(format!("{name}: {e}"))),
        }
    }

    /// Strings in a list argument; a lone string counts as a one-item list.
    pub fn strings(&self, name: &str) -> Result<Option<Vec<String>>, HyError> {
        match self.get(name) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(vec![s.clone()])),
            Some(v) => self.typed::<Vec<String>>(name).and_then(|x| {
                x.ok_or_else(|| HyError::bad_request(format!("{name}: {v} is not a list")))
                    .map(Some)
            }),
        }
    }

    pub fn object(&self, name: &str) -> Result<Option<Map<String, Value>>, HyError> {
        match self.get(name) {
            None => Ok(None),
            Some(Value::Object(m)) => Ok(Some(m.clone())),
            Some(_) => Err(HyError::bad_request(format!("{name} must be an object"))),
        }
    }
}
