// SPDX-License-Identifier: GPL-3.0-only
//! Small null-safe helpers over JSON, so screens read like `camera.s("name")`.

use serde_json::Value;

static NULL: Value = Value::Null;
static EMPTY: Vec<Value> = Vec::new();

pub trait J {
    /// A non-empty string (numbers and booleans as text), or None.
    fn s(&self, k: &str) -> Option<String>;
    /// A whole number, 0 when missing.
    fn i(&self, k: &str) -> i64 {
        self.io(k).unwrap_or(0)
    }
    fn io(&self, k: &str) -> Option<i64>;
    fn d(&self, k: &str) -> Option<f64>;
    fn b(&self, k: &str) -> bool {
        self.bo(k, false)
    }
    fn bo(&self, k: &str, def: bool) -> bool;
    /// The object at `k`, or null.
    fn o(&self, k: &str) -> &Value;
    /// The array at `k`, or empty.
    fn a(&self, k: &str) -> &[Value];
    #[allow(dead_code)]
    fn has(&self, k: &str) -> bool;
}

impl J for Value {
    fn s(&self, k: &str) -> Option<String> {
        match self.get(k)? {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    }
    fn io(&self, k: &str) -> Option<i64> {
        match self.get(k)? {
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
    fn d(&self, k: &str) -> Option<f64> {
        match self.get(k)? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
    fn bo(&self, k: &str, def: bool) -> bool {
        match self.get(k) {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s == "true",
            _ => def,
        }
    }
    fn o(&self, k: &str) -> &Value {
        match self.get(k) {
            Some(v @ Value::Object(_)) => v,
            _ => &NULL,
        }
    }
    fn a(&self, k: &str) -> &[Value] {
        match self.get(k) {
            Some(Value::Array(a)) => a,
            _ => &EMPTY,
        }
    }
    fn has(&self, k: &str) -> bool {
        self.get(k).map(|v| !v.is_null()).unwrap_or(false)
    }
}

/// The list in a JSON array value (or an empty one).
pub fn arr(v: &Value) -> &[Value] {
    match v {
        Value::Array(a) => a,
        _ => &EMPTY,
    }
}


