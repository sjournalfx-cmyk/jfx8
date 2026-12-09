//! Request validation reproducing FastAPI/pydantic v2 behaviour (probed):
//! absent/null body → 422 `missing` for required models but plain-text 500
//! for the `= None`-default endpoints (preserved latent bug); non-JSON
//! content type → `model_attributes_type`; malformed JSON → `json_invalid`;
//! non-object JSON → `model_attributes_type`. Field coercions mirror
//! pydantic lax mode (numeric strings parse, `true` → `1.0`/`1`, integral
//! floats → ints, extra fields ignored); errors collect in
//! field-declaration order as `{"type","loc","msg","input"}` entries.
//! URL-facing whitelists/encoding live in [`crate::validate_url`]
//! (documented security hardening over Python's raw interpolation).

use axum::body::Bytes;
use axum::http::{header, HeaderMap};
use serde_json::{Map, Number, Value};

use crate::error::ApiError;
use crate::validate_url::is_integer_str;

pub use crate::validate_url::{
    decode_component, encode_component, parse_count, parse_query, path_param, query_value,
    validate_symbol, validate_timeframe, TIMEFRAMES,
};

/// How a missing body is treated for an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyMode {
    /// Pydantic model is required (order/close): 422 `missing`.
    Required,
    /// Python signature has `= None` (credentials/sync): plain 500.
    Optional,
}

/// Parsed request body object.
#[derive(Debug, Clone)]
pub struct ParsedBody(pub Map<String, Value>);

pub(crate) fn entry(err_type: &str, loc: Value, msg: &str, input: Value) -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), Value::String(err_type.to_string()));
    map.insert("loc".to_string(), loc);
    map.insert("msg".to_string(), Value::String(msg.to_string()));
    map.insert("input".to_string(), input);
    Value::Object(map)
}

/// `["body", field, ...]` location array.
fn body_loc(field: &str) -> Value {
    Value::Array(vec![
        Value::String("body".to_string()),
        Value::String(field.to_string()),
    ])
}

/// `["query", field]` location array.
pub(crate) fn query_loc(field: &str) -> Value {
    Value::Array(vec![
        Value::String("query".to_string()),
        Value::String(field.to_string()),
    ])
}

/// pydantic `missing` entry.
#[must_use]
pub fn missing_entry(loc: Value, input: Value) -> Value {
    entry("missing", loc, "Field required", input)
}

/// Missing whole-body entry (`loc ["body"]`, `input: null`).
#[must_use]
pub fn missing_body_entry() -> Value {
    missing_entry(
        Value::Array(vec![Value::String("body".to_string())]),
        Value::Null,
    )
}

/// Parse a request body object with FastAPI semantics.
pub fn parse_body(
    bytes: &Bytes,
    headers: &HeaderMap,
    mode: BodyMode,
) -> Result<ParsedBody, ApiError> {
    if bytes.is_empty() {
        return missing_body(mode);
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let is_json = content_type.contains("application/json") || content_type.contains("+json");
    if !is_json {
        let input = Value::String(String::from_utf8_lossy(bytes).to_string());
        let e = entry(
            "model_attributes_type",
            Value::Array(vec![Value::String("body".to_string())]),
            "Input should be a valid dictionary or object to extract fields from",
            input,
        );
        return Err(ApiError::validation(vec![e]));
    }
    let value: Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(err) => {
            let mut e = entry(
                "json_invalid",
                Value::Array(vec![
                    Value::String("body".to_string()),
                    Value::from(err.line()),
                ]),
                "JSON decode error",
                Value::Object(Map::new()),
            );
            if let Value::Object(map) = &mut e {
                map.insert(
                    "ctx".to_string(),
                    serde_json::json!({ "error": err.to_string() }),
                );
            }
            return Err(ApiError::validation(vec![e]));
        }
    };
    match value {
        Value::Null => missing_body(mode),
        Value::Object(map) => Ok(ParsedBody(map)),
        other => {
            let e = entry(
                "model_attributes_type",
                Value::Array(vec![Value::String("body".to_string())]),
                "Input should be a valid dictionary or object to extract fields from",
                other,
            );
            Err(ApiError::validation(vec![e]))
        }
    }
}

fn missing_body(mode: BodyMode) -> Result<ParsedBody, ApiError> {
    match mode {
        BodyMode::Required => Err(ApiError::validation(vec![missing_body_entry()])),
        BodyMode::Optional => Err(ApiError::plain_server_error()),
    }
}

/// Required string field (pydantic `string_type` otherwise).
#[must_use]
pub fn req_string(obj: &Map<String, Value>, field: &str, errs: &mut Vec<Value>) -> Option<String> {
    match obj.get(field) {
        None => {
            errs.push(missing_entry(body_loc(field), Value::Object(obj.clone())));
            None
        }
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => {
            errs.push(entry(
                "string_type",
                body_loc(field),
                "Input should be a valid string",
                other.clone(),
            ));
            None
        }
    }
}

/// Optional string field: absent/null → `None` (no error); wrong type → error.
#[must_use]
pub fn opt_string(obj: &Map<String, Value>, field: &str, errs: &mut Vec<Value>) -> Option<String> {
    match obj.get(field) {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => {
            errs.push(entry(
                "string_type",
                body_loc(field),
                "Input should be a valid string",
                other.clone(),
            ));
            None
        }
    }
}

/// Coerce a JSON value to f64 the pydantic-lax way.
#[must_use]
pub fn coerce_float(value: &Value, field: &str, errs: &mut Vec<Value>) -> Option<f64> {
    match value {
        Value::Bool(true) => Some(1.0),
        Value::Bool(false) => Some(0.0),
        Value::Number(num) => num.as_f64(),
        Value::String(text) => match text.trim().parse::<f64>() {
            Ok(parsed) => Some(parsed),
            Err(_) => {
                errs.push(entry(
                    "float_parsing",
                    body_loc(field),
                    "Input should be a valid number, unable to parse string as a number",
                    value.clone(),
                ));
                None
            }
        },
        _ => {
            errs.push(entry(
                "float_type",
                body_loc(field),
                "Input should be a valid number",
                value.clone(),
            ));
            None
        }
    }
}

/// Required-or-default float field.
#[must_use]
pub fn float_field(
    obj: &Map<String, Value>,
    field: &str,
    default: Option<f64>,
    errs: &mut Vec<Value>,
) -> Option<f64> {
    match obj.get(field) {
        None => match default {
            Some(value) => Some(value),
            None => {
                errs.push(missing_entry(body_loc(field), Value::Object(obj.clone())));
                None
            }
        },
        Some(value) => coerce_float(value, field, errs),
    }
}

/// Tri-state for `sl`/`tp` (`Optional[float] = 0` in Python).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TriFloat {
    /// Absent → serialises as integer `0` (Python `model_dump()` default).
    Default,
    /// Explicit `null` → serialises as `null`.
    Null,
    /// A coerced number.
    Val(f64),
}

impl TriFloat {
    /// Render for the bridge body.
    #[must_use]
    pub fn to_value(self) -> Value {
        match self {
            Self::Default => Value::from(0),
            Self::Null => Value::Null,
            Self::Val(f) => Number::from_f64(f).map_or(Value::Null, Value::Number),
        }
    }

    /// True when a present value is non-finite (Python 500s downstream).
    #[must_use]
    pub fn is_non_finite(self) -> bool {
        matches!(self, Self::Val(f) if !f.is_finite())
    }
}

/// `sl`/`tp` field: absent → Default, null → Null, else coerced float.
#[must_use]
pub fn tri_float_field(obj: &Map<String, Value>, field: &str, errs: &mut Vec<Value>) -> TriFloat {
    match obj.get(field) {
        None => TriFloat::Default,
        Some(Value::Null) => TriFloat::Null,
        Some(value) => coerce_float(value, field, errs).map_or(TriFloat::Default, TriFloat::Val),
    }
}

/// Coerce a JSON value to an integer Number the pydantic-lax way
/// (integral floats and digit strings accepted; fractions rejected).
#[must_use]
pub fn coerce_int(value: &Value, loc: Value, errs: &mut Vec<Value>) -> Option<Number> {
    match value {
        Value::Bool(true) => Some(Number::from(1)),
        Value::Bool(false) => Some(Number::from(0)),
        Value::Number(num) => {
            if num.is_i64() || num.is_u64() {
                Some(num.clone())
            } else if let Some(f) = num.as_f64() {
                if f.fract() == 0.0 && f.is_finite() {
                    // Preserve magnitude as a float Number (serde_json has
                    // already rounded >2^53 integers at parse time).
                    Number::from_f64(f).map_or_else(
                        || {
                            errs.push(entry(
                                "int_parsing",
                                loc,
                                "Input should be a valid integer, unable to parse string as an integer",
                                value.clone(),
                            ));
                            None
                        },
                        Some,
                    )
                } else {
                    errs.push(entry(
                        "int_from_float",
                        loc,
                        "Input should be a valid integer, got a number with a fractional part",
                        value.clone(),
                    ));
                    None
                }
            } else {
                Some(num.clone())
            }
        }
        Value::String(text) => {
            let trimmed = text.trim();
            if let Ok(i) = trimmed.parse::<i64>() {
                Some(Number::from(i))
            } else if let Ok(u) = trimmed.parse::<u64>() {
                Some(Number::from(u))
            } else if is_integer_str(trimmed) {
                // Beyond u64: approximate as f64 (documented divergence;
                // Python keeps arbitrary precision).
                trimmed.parse::<f64>().ok().and_then(Number::from_f64)
            } else {
                errs.push(entry(
                    "int_parsing",
                    loc,
                    "Input should be a valid integer, unable to parse string as an integer",
                    value.clone(),
                ));
                None
            }
        }
        _ => {
            errs.push(entry(
                "int_type",
                loc,
                "Input should be a valid integer",
                value.clone(),
            ));
            None
        }
    }
}

pub fn req_ticket(obj: &Map<String, Value>, errs: &mut Vec<Value>) -> Option<Number> {
    match obj.get("ticket") {
        None => {
            errs.push(missing_entry(
                body_loc("ticket"),
                Value::Object(obj.clone()),
            ));
            None
        }
        Some(value) => coerce_int(value, body_loc("ticket"), errs),
    }
}

/// Validate + normalise the `count` query value (arbitrary-precision safe):
/// optional sign, digits only; normalised like Python `int` → `str`.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_and_int_coercions() {
        let mut errs = Vec::new();
        assert_eq!(
            coerce_float(&serde_json::json!(true), "volume", &mut errs),
            Some(1.0)
        );
        assert_eq!(
            coerce_float(&serde_json::json!("0.5"), "volume", &mut errs),
            Some(0.5)
        );
        assert_eq!(
            coerce_float(&serde_json::json!(2), "volume", &mut errs),
            Some(2.0)
        );
        assert!(coerce_float(&serde_json::json!("lots"), "volume", &mut errs).is_none());
        assert!(coerce_float(&Value::Null, "volume", &mut errs).is_none());
        assert_eq!(errs.len(), 2);
        let mut errs = Vec::new();
        assert_eq!(
            coerce_int(&serde_json::json!("42"), body_loc("ticket"), &mut errs)
                .map(|n| n.to_string()),
            Some("42".to_string())
        );
        assert_eq!(
            coerce_int(&serde_json::json!(42.0), body_loc("ticket"), &mut errs)
                .map(|n| n.to_string()),
            Some("42.0".to_string())
        );
        assert!(coerce_int(&serde_json::json!(42.5), body_loc("ticket"), &mut errs).is_none());
        assert_eq!(
            errs[0]["type"],
            "int_from_float",
            "frac entry: {}",
            errs.first().map_or_else(String::new, Value::to_string)
        );
    }
}
