//! Per-tag update markers.
//!
//! §5 is emphatic that absence of an update is not the same as absence of a
//! value, and that absence must be established by progress information rather
//! than guessed from silence. [`Update`] is how that distinction travels: a
//! consumer either sees a new value for this tag, or an explicit no-change
//! marker meaning "keep what you had".
//!
//! Locally the runtime derives the marker from its staged-write table; over a
//! remote edge the same marker is what the sender puts on the wire, which is
//! why it lives in the IR crate rather than in the executor.

#[derive(Clone, Debug, PartialEq)]
pub enum Update<T> {
    /// The port was written for this tag.
    Value(T),
    /// The port was not written for this tag; the consumer's previous value
    /// still stands.
    NoChange,
}

impl<T> Update<T> {
    pub fn is_change(&self) -> bool {
        matches!(self, Update::Value(_))
    }

    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Update<U> {
        match self {
            Update::Value(v) => Update::Value(f(v)),
            Update::NoChange => Update::NoChange,
        }
    }

    pub fn as_ref(&self) -> Update<&T> {
        match self {
            Update::Value(v) => Update::Value(v),
            Update::NoChange => Update::NoChange,
        }
    }

    /// The new value, if any.
    pub fn into_option(self) -> Option<T> {
        match self {
            Update::Value(v) => Some(v),
            Update::NoChange => None,
        }
    }

    /// The new value, or a previously held one, for stateful operators that
    /// explicitly want hold semantics.
    pub fn value_or(self, held: T) -> T {
        match self {
            Update::Value(v) => v,
            Update::NoChange => held,
        }
    }

    pub fn copied(&self) -> Update<T>
    where
        T: Copy,
    {
        match self {
            Update::Value(v) => Update::Value(*v),
            Update::NoChange => Update::NoChange,
        }
    }

    pub fn cloned(&self) -> Update<T>
    where
        T: Clone,
    {
        match self {
            Update::Value(v) => Update::Value(v.clone()),
            Update::NoChange => Update::NoChange,
        }
    }
}

// Written out rather than derived: `#[derive(Default)]` on a generic enum adds
// a `T: Default` bound, and an update marker has nothing to do with whether the
// payload type has a default.
#[allow(clippy::derivable_impls)]
impl<T> Default for Update<T> {
    fn default() -> Self {
        Update::NoChange
    }
}
