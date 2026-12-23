//! Runtime values: what actually crosses an edge.
//!
//! Slice 1 supports the scalar part of LANGUAGE_SPEC.md §4 (`Bool`, `I64`,
//! `F64`, `String`, `Unit`, plus `Duration` so that time can be a signal
//! payload). Records, streams, assets and handles need a richer container and
//! are deliberately absent: `Value` is the *wire* type, and designing it
//! around what the wire must carry is cheaper than unpicking a speculative
//! one later.
//!
//! Equality is explicit ([`Value::equals`]) because §5 defines `changes()`
//! in terms of "the type's equality contract", not in terms of Rust's
//! `PartialEq` for whichever concrete Rust type happens to be behind a port:
//! `F64` follows IEEE equality (so `NaN` never compares equal, including to
//! itself) and mismatched variants are unequal.

use std::fmt;

use crate::ir::schema::TypeSchema;
use crate::ir::tag::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Unit,
    Bool(bool),
    I64(i64),
    F64(f64),
    String(String),
    Duration(Duration),
}

impl Value {
    /// The equality contract used by `changes()` (LANGUAGE_SPEC.md §5).
    pub fn equals(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Unit, Value::Unit) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::I64(a), Value::I64(b)) => a == b,
            (Value::F64(a), Value::F64(b)) => a == b,
            (Value::String(a), Value::String(b)) => a == b,
            (Value::Duration(a), Value::Duration(b)) => a == b,
            _ => false,
        }
    }

    /// Wire schema of this value's variant.
    pub fn schema(&self) -> TypeSchema {
        match self {
            Value::Unit => TypeSchema::Unit,
            Value::Bool(_) => TypeSchema::Bool,
            Value::I64(_) => TypeSchema::I64,
            Value::F64(_) => TypeSchema::F64,
            Value::String(_) => TypeSchema::String,
            Value::Duration(_) => TypeSchema::Duration,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Unit => "Unit",
            Value::Bool(_) => "Bool",
            Value::I64(_) => "I64",
            Value::F64(_) => "F64",
            Value::String(_) => "String",
            Value::Duration(_) => "Duration",
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::I64(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::F64(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_duration(&self) -> Option<Duration> {
        match self {
            Value::Duration(v) => Some(*v),
            _ => None,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Unit => f.write_str("()"),
            Value::Bool(v) => write!(f, "{v}"),
            Value::I64(v) => write!(f, "{v}"),
            Value::F64(v) => write!(f, "{v}"),
            Value::String(v) => write!(f, "{v:?}"),
            Value::Duration(v) => write!(f, "{v}"),
        }
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Value::Bool(value)
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Value::I64(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Value::F64(value)
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Value::String(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Value::String(value.to_owned())
    }
}

impl From<Duration> for Value {
    fn from(value: Duration) -> Self {
        Value::Duration(value)
    }
}

impl From<()> for Value {
    fn from(_: ()) -> Self {
        Value::Unit
    }
}
