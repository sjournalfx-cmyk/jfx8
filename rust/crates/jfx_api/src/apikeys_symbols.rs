//! Broker symbol resolution (split from `apikeys` to respect the 400-LOC cap).

use serde_json::Value;

/// A broker symbol listing.
#[derive(Debug, Clone)]
pub struct BrokerSymbol {
    /// Broker symbol id (numeric string tolerated).
    pub symbol_id: i64,
    /// Symbol name (`symbolName` or `name`).
    pub symbol_name: String,
    /// Optional digits override.
    pub digits: Option<i64>,
}

impl BrokerSymbol {
    /// Parse from a broker JSON object.
    #[must_use]
    pub fn from_json(value: &Value) -> Self {
        let num = |k: &str| -> Option<i64> {
            value.get(k).and_then(|v| match v {
                Value::Number(n) => n.as_i64(),
                Value::String(s) => s.trim().parse().ok(),
                _ => None,
            })
        };
        Self {
            symbol_id: num("symbolId").unwrap_or(0),
            symbol_name: ["symbolName", "name"]
                .iter()
                .find_map(|k| value.get(*k).and_then(Value::as_str))
                .unwrap_or_default()
                .to_string(),
            digits: num("digits"),
        }
    }
}

/// Resolved broker symbol.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSymbol {
    /// Broker symbol id.
    pub symbol_id: i64,
    /// Symbol name.
    pub symbol_name: String,
    /// Price digits.
    pub digits: i64,
}

fn clean_symbol(value: &str) -> String {
    value
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn default_digits(cleaned: &str, explicit: Option<i64>) -> i64 {
    if let Some(d) = explicit {
        return d;
    }
    if cleaned.contains("JPY") {
        3
    } else {
        5
    }
}

/// Resolve a human symbol to a broker entry. Exact match wins over fuzzy.
#[must_use]
pub fn resolve_symbol_id(symbols: &[BrokerSymbol], raw: &str) -> Option<ResolvedSymbol> {
    let clean = clean_symbol(raw);
    if clean.is_empty() {
        return None;
    }
    let to_resolved = |s: &BrokerSymbol| ResolvedSymbol {
        symbol_id: s.symbol_id,
        symbol_name: if s.symbol_name.is_empty() {
            raw.to_string()
        } else {
            s.symbol_name.clone()
        },
        digits: default_digits(&clean, s.digits),
    };
    symbols
        .iter()
        .find(|s| clean_symbol(&s.symbol_name) == clean && s.symbol_id > 0)
        .map(to_resolved)
        .or_else(|| {
            symbols
                .iter()
                .find(|s| clean_symbol(&s.symbol_name).contains(&clean) && s.symbol_id > 0)
                .map(to_resolved)
        })
}

/// Up to `limit` broker names containing the query (400 hints).
#[must_use]
pub fn suggest_symbols(symbols: &[BrokerSymbol], raw: &str, limit: usize) -> Vec<String> {
    let clean = clean_symbol(raw);
    if clean.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    for s in symbols {
        if s.symbol_name.is_empty() {
            continue;
        }
        if clean_symbol(&s.symbol_name).contains(&clean) && !out.contains(&s.symbol_name) {
            out.push(s.symbol_name.clone());
        }
        if out.len() >= limit {
            break;
        }
    }
    out
}
