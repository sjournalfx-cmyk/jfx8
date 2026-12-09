//! URL-facing validation: `count`/symbol/timeframe whitelists,
//! percent encoding/decoding, and query parsing.
//!
//! Split out of [`crate::validate`] to keep files <= 400 LOC. The
//! security-hardening rationale lives in the parent module docs.

use serde_json::Value;

use crate::error::ApiError;
use crate::validate::{entry, query_loc};

pub(crate) fn is_integer_str(text: &str) -> bool {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Validate + normalise the `count` query value (arbitrary-precision safe):
/// optional sign, digits only; normalised like Python `int` → `str`.
pub fn parse_count(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if !is_integer_str(trimmed) {
        let e = entry(
            "int_parsing",
            query_loc("count"),
            "Input should be a valid integer, unable to parse string as an integer",
            Value::String(raw.to_string()),
        );
        return Err(ApiError::validation(vec![e]));
    }
    let (negative, digits) = if let Some(rest) = trimmed.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (false, rest)
    } else {
        (false, trimmed)
    };
    let digits = digits.trim_start_matches('0');
    let normalized = if digits.is_empty() {
        "0".to_string()
    } else if negative {
        format!("-{digits}")
    } else {
        digits.to_string()
    };
    Ok(normalized)
}

/// Allowed MT5 timeframes for the `timeframe` query parameter.
pub const TIMEFRAMES: [&str; 21] = [
    "M1", "M2", "M3", "M4", "M5", "M6", "M10", "M12", "M15", "M20", "M30", "H1", "H2", "H3", "H4",
    "H6", "H8", "H12", "D1", "W1", "MN1",
];

/// Whitelist-check the `timeframe` query value (Python passed it raw).
pub fn validate_timeframe(value: &str) -> Result<(), ApiError> {
    if TIMEFRAMES.contains(&value) {
        Ok(())
    } else {
        let e = entry(
            "string_pattern_mismatch",
            query_loc("timeframe"),
            &format!(
                "String should match one of the allowed timeframes: {}",
                TIMEFRAMES.join(", ")
            ),
            Value::String(value.to_string()),
        );
        Err(ApiError::validation(vec![e]))
    }
}

/// Whitelist-check a path `symbol` before it enters a bridge URL:
/// 1-32 chars, alphanumeric first, then `[A-Za-z0-9._+#-]`.
pub fn validate_symbol(symbol: &str) -> Result<(), ApiError> {
    let valid = (1..=32).contains(&symbol.chars().count())
        && symbol
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && symbol
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '#' | '-'));
    if valid {
        Ok(())
    } else {
        let e = entry(
            "string_pattern_mismatch",
            Value::Array(vec![
                Value::String("path".to_string()),
                Value::String("symbol".to_string()),
            ]),
            "String should match pattern '^[A-Za-z0-9][A-Za-z0-9._+#-]{0,31}$'",
            Value::String(symbol.to_string()),
        );
        Err(ApiError::validation(vec![e]))
    }
}

/// Percent-encode one URL path/query component (unreserved pass through).
#[must_use]
pub fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Percent-decode one component (`+` → space in query strings).
#[must_use]
pub fn decode_component(value: &str, plus_as_space: bool) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b'+' if plus_as_space => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Extract the single path segment after `prefix` (percent-decoded).
#[must_use]
pub fn path_param(path: &str, prefix: &str) -> Option<String> {
    let rest = path.strip_prefix(prefix)?;
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    Some(decode_component(rest, false))
}

/// Parse a query string into first-value-wins pairs (Starlette semantics).
#[must_use]
pub fn parse_query(query: Option<&str>) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let Some(query) = query else {
        return pairs;
    };
    for part in query.split('&') {
        if part.is_empty() {
            continue;
        }
        let (key, value) = match part.split_once('=') {
            Some((k, v)) => (k, v),
            None => (part, ""),
        };
        let key = decode_component(key, true);
        if !pairs.iter().any(|(existing, _)| *existing == key) {
            pairs.push((key, decode_component(value, true)));
        }
    }
    pairs
}

/// First query value for a key.
#[must_use]
pub fn query_value<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_normalisation() {
        assert_eq!(parse_count("100").unwrap(), "100");
        assert_eq!(parse_count("-5").unwrap(), "-5");
        assert_eq!(parse_count("+007").unwrap(), "7");
        assert_eq!(parse_count("-0").unwrap(), "0");
        assert_eq!(parse_count(" 42 ").unwrap(), "42");
        assert_eq!(
            parse_count("99999999999999999999999").unwrap(),
            "99999999999999999999999"
        );
        assert!(parse_count("abc").is_err());
        assert!(parse_count("1.5").is_err());
        assert!(parse_count("").is_err());
        assert!(parse_count("1_000").is_err());
    }

    #[test]
    fn symbol_and_timeframe_whitelists() {
        assert!(validate_symbol("EURUSD").is_ok());
        assert!(validate_symbol("XAUUSD").is_ok());
        assert!(validate_symbol("US30#").is_ok());
        assert!(validate_symbol("BTCUSD.s").is_ok());
        assert!(validate_symbol("").is_err());
        assert!(validate_symbol("../order").is_err());
        assert!(validate_symbol("EUR/USD").is_err());
        assert!(validate_symbol("EURUSD?x=1").is_err());
        assert!(validate_symbol("EUR USD").is_err());
        assert!(validate_symbol("-EUR").is_err());
        assert!(validate_symbol("ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567").is_err());
        assert!(validate_timeframe("M1").is_ok());
        assert!(validate_timeframe("H4").is_ok());
        assert!(validate_timeframe("MN1").is_ok());
        assert!(validate_timeframe("").is_err());
        assert!(validate_timeframe("M1&count=1").is_err());
        assert!(validate_timeframe("m1").is_err());
    }

    #[test]
    fn encoding_and_decoding() {
        assert_eq!(encode_component("EURUSD"), "EURUSD");
        assert_eq!(encode_component("US30#"), "US30%23");
        assert_eq!(encode_component("a b&c"), "a%20b%26c");
        assert_eq!(decode_component("a+b", true), "a b");
        assert_eq!(decode_component("a+b", false), "a+b");
        assert_eq!(decode_component("%2Fetc", false), "/etc");
        assert_eq!(
            path_param("/api/mt5/tick/EURUSD", "/api/mt5/tick/").unwrap(),
            "EURUSD"
        );
        assert_eq!(
            path_param("/api/mt5/tick/a%2Fb", "/api/mt5/tick/").unwrap(),
            "a/b"
        );
        assert!(path_param("/api/mt5/tick/a/b", "/api/mt5/tick/").is_none());
    }
}
