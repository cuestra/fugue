//! Type schemas.
//!
//! Schemas describe the *wire* shape of a port or payload (LANGUAGE_SPEC.md
//! §4, DESIGN.md §4). They are independent of Rust layout: a registered module
//! maps its native types onto these.
//!
//! Two rules are encoded here rather than left to callers:
//!
//! * §4 forbids implicit narrowing and implicit signal/event/clock conversion,
//!   so [`TypeSchema::is_compatible_with`] is *exact* structural equality.
//! * Control ports carry signal *elements*: a port schema is `Signal<T>` while
//!   the runtime stores a `T`. [`element_schema`] is the one helper that
//!   relates the two, and it is the only place that unwraps.

use std::fmt;

use crate::ir::ids::ClockId;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TypeSchema {
    Unit,
    Bool,
    I64,
    F64,
    String,
    Duration,
    Option(Box<TypeSchema>),
    Result(Box<TypeSchema>, Box<TypeSchema>),
    /// Latest committed value in a logical time domain.
    Signal(Box<TypeSchema>),
    /// Discrete occurrence, with payload and identity.
    Event(Box<TypeSchema>),
    /// Ordered timed media units.
    Stream(Box<TypeSchema>),
    /// Immutable typed content reference.
    Asset(Box<TypeSchema>),
    /// Clock-specific timestamp.
    Instant(ClockId),
    /// Typed endpoint capabilities.
    Source(Box<TypeSchema>),
    Sink(Box<TypeSchema>),
    /// Registered record/enum/object type, e.g. `lighting.moving_head@1`.
    Named {
        path: String,
        args: Vec<TypeSchema>,
    },
}

impl TypeSchema {
    pub fn signal(inner: TypeSchema) -> Self {
        TypeSchema::Signal(Box::new(inner))
    }

    pub fn event(inner: TypeSchema) -> Self {
        TypeSchema::Event(Box::new(inner))
    }

    pub fn named(path: impl Into<String>) -> Self {
        TypeSchema::Named {
            path: path.into(),
            args: Vec::new(),
        }
    }

    /// Exact compatibility, per §4: no implicit narrowing, no implicit
    /// signal-to-event conversion, no implicit clock conversion. Anything
    /// that needs to convert needs an explicit operator.
    pub fn is_compatible_with(&self, other: &TypeSchema) -> bool {
        self == other
    }

    pub fn is_scalar(&self) -> bool {
        matches!(
            self,
            TypeSchema::Unit
                | TypeSchema::Bool
                | TypeSchema::I64
                | TypeSchema::F64
                | TypeSchema::String
                | TypeSchema::Duration
        )
    }

    /// The transported element type, for the signal-ish containers slice 1
    /// supports.
    pub fn element(&self) -> Option<&TypeSchema> {
        match self {
            TypeSchema::Signal(inner) | TypeSchema::Event(inner) => Some(inner),
            _ => None,
        }
    }
}

/// Port schemas are declared as `Signal<T>`; runtime storage holds `T`.
/// Scalars pass through unchanged so that a future non-signal port (a
/// parameter, a scene property) needs no special case.
pub fn element_schema(schema: &TypeSchema) -> &TypeSchema {
    schema.element().unwrap_or(schema)
}

impl fmt::Display for TypeSchema {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TypeSchema::Unit => f.write_str("Unit"),
            TypeSchema::Bool => f.write_str("Bool"),
            TypeSchema::I64 => f.write_str("I64"),
            TypeSchema::F64 => f.write_str("F64"),
            TypeSchema::String => f.write_str("String"),
            TypeSchema::Duration => f.write_str("Duration"),
            TypeSchema::Option(inner) => write!(f, "Option<{inner}>"),
            TypeSchema::Result(ok, err) => write!(f, "Result<{ok},{err}>"),
            TypeSchema::Signal(inner) => write!(f, "Signal<{inner}>"),
            TypeSchema::Event(inner) => write!(f, "Event<{inner}>"),
            TypeSchema::Stream(inner) => write!(f, "Stream<{inner}>"),
            TypeSchema::Asset(inner) => write!(f, "Asset<{inner}>"),
            TypeSchema::Instant(clock) => write!(f, "Instant<{clock}>"),
            TypeSchema::Source(inner) => write!(f, "Source<{inner}>"),
            TypeSchema::Sink(inner) => write!(f, "Sink<{inner}>"),
            TypeSchema::Named { path, args } => {
                f.write_str(path)?;
                if !args.is_empty() {
                    f.write_str("<")?;
                    for (i, arg) in args.iter().enumerate() {
                        if i > 0 {
                            f.write_str(",")?;
                        }
                        write!(f, "{arg}")?;
                    }
                    f.write_str(">")?;
                }
                Ok(())
            }
        }
    }
}

/// Maps a Rust type onto its wire schema. Implemented by the SDK's `Wire`
/// trait for the types that are allowed to cross an edge.
pub trait Schema {
    fn schema() -> TypeSchema;
}

impl Schema for () {
    fn schema() -> TypeSchema {
        TypeSchema::Unit
    }
}

impl Schema for bool {
    fn schema() -> TypeSchema {
        TypeSchema::Bool
    }
}

impl Schema for i64 {
    fn schema() -> TypeSchema {
        TypeSchema::I64
    }
}

impl Schema for f64 {
    fn schema() -> TypeSchema {
        TypeSchema::F64
    }
}

impl Schema for String {
    fn schema() -> TypeSchema {
        TypeSchema::String
    }
}

impl Schema for crate::ir::tag::Duration {
    fn schema() -> TypeSchema {
        TypeSchema::Duration
    }
}

impl<T: Schema> Schema for Option<T> {
    fn schema() -> TypeSchema {
        TypeSchema::Option(Box::new(T::schema()))
    }
}

/// Shorthand: the schema of a control port carrying `T`.
pub fn signal_of<T: Schema>() -> TypeSchema {
    TypeSchema::signal(T::schema())
}
