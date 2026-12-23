//! Mapping between Rust types and wire values.
//!
//! `Wire` is the SDK half of LANGUAGE_SPEC.md §10's "native Rust types require
//! explicit schema mapping for distributed use". Implementations are limited
//! to types that have a documented wire shape; anything else simply cannot be
//! put on a control port, which is what keeps handles and GPU textures out of
//! the wire (DESIGN.md §4).
//!
//! `Schema` is a supertrait rather than a parallel mechanism: a `Wire` type
//! always has a wire shape, and `schema()` is the single place that answers
//! what it is. There is deliberately no blanket conversion between wire types
//! — §4 forbids implicit narrowing, so every conversion is an explicit
//! operator in the graph.

use std::fmt;

use crate::ir::{Duration, Schema, TypeSchema, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireError {
    pub expected: TypeSchema,
    pub found: TypeSchema,
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expected {}, found {}", self.expected, self.found)
    }
}

impl std::error::Error for WireError {}

/// A type that may cross an edge.
pub trait Wire: Clone + Send + 'static + Schema {
    /// Convert to the wire representation.
    fn to_value(&self) -> Value;

    /// Convert back, refusing any shape that does not match exactly (no
    /// implicit narrowing, §4).
    fn from_value(value: &Value) -> Result<Self, WireError>
    where
        Self: Sized;
}

/// Schema of a value that is already on the wire, for error messages.
pub fn value_schema(value: &Value) -> TypeSchema {
    value.schema()
}

/// Implements `Wire` for a scalar whose wire variant is one-to-one with the
/// Rust type. Written as a macro so the shape check, the conversion and the
/// error message cannot drift apart.
macro_rules! scalar_wire {
    ($rust:ty, $variant:ident, $schema:expr) => {
        impl Wire for $rust {
            fn to_value(&self) -> Value {
                Value::$variant(self.clone())
            }

            fn from_value(value: &Value) -> Result<Self, WireError> {
                match value {
                    Value::$variant(v) => Ok(v.clone()),
                    other => Err(WireError {
                        expected: $schema,
                        found: value_schema(other),
                    }),
                }
            }
        }
    };
}

scalar_wire!(bool, Bool, TypeSchema::Bool);
scalar_wire!(i64, I64, TypeSchema::I64);
scalar_wire!(f64, F64, TypeSchema::F64);
scalar_wire!(String, String, TypeSchema::String);
scalar_wire!(Duration, Duration, TypeSchema::Duration);

impl Wire for () {
    fn to_value(&self) -> Value {
        Value::Unit
    }

    fn from_value(value: &Value) -> Result<Self, WireError> {
        match value {
            Value::Unit => Ok(()),
            other => Err(WireError {
                expected: TypeSchema::Unit,
                found: value_schema(other),
            }),
        }
    }
}
