//! Stable string identities.
//!
//! Ids are author- or tool-assigned strings, never derived from topological
//! order (DESIGN.md §4): an unrelated edit elsewhere in the graph must not
//! renumber anything.

use std::fmt;

macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self::new(value)
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self::new(value)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_id!(
    /// Identity of an operator instance.
    OperatorId
);
string_id!(
    /// Identity of an edge, preserved when the edge is lowered to a paired
    /// send/receive on a remote hop (DESIGN.md §5).
    EdgeId
);
string_id!(
    /// Identity of a clock declaration.
    ClockId
);
string_id!(
    /// Identity of a deployment node.
    NodeName
);
string_id!(
    /// Identity of a module that the graph requires at deployment time.
    ModuleName
);
string_id!(
    /// Origin of a cause: the stable "who" of a simultaneous occurrence, used
    /// after priority and before sequence when ordering one logical instant
    /// (LANGUAGE_SPEC.md §5).
    OriginId
);
string_id!(
    /// Identity of a source-level `on` handler.
    HandlerId
);
