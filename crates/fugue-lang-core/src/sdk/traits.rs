//! Operator contracts.
//!
//! LANGUAGE_SPEC.md §6 sketches a three-argument `evaluate`. Slice 1 makes one
//! deliberate change: effects get their own explicit parameter
//! ([`EffectBatch`]). §7 requires that effects are queued and executed *after*
//! the tag commits; hiding that queue inside `EvalContext` would make an
//! effectful operator look pure at the call site. The trait keeps the three
//! read/write arguments and adds the fourth so the side channel is visible in
//! the signature. See docs/SEMANTICS.md for the reasoning.
//!
//! Inputs are read through a per-tag snapshot ([`InputSnapshot`]) that answers
//! two different questions:
//!
//! * [`InputSnapshot::value`] — the current effective value (this tag's staged
//!   write, else the last committed value). §5: "an unchanged dependency
//!   retains its prior value".
//! * [`InputSnapshot::update`] — whether this tag actually wrote the port.
//!   §5: absence of an update is established explicitly, never inferred from a
//!   value looking stale.

use std::collections::BTreeMap;
use std::fmt;

use crate::ir::{OperatorId, Tag, TypeSchema, Value};

use crate::sdk::wire::Wire;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperatorError {
    pub message: String,
}

impl OperatorError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for OperatorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for OperatorError {}

/// What an operator knows about the occurrence it is evaluating.
///
/// Logical time only: there is deliberately no wall-clock or random access
/// here, because a pure operator MUST NOT reach for either (§5). A clock read
/// is an explicit effect and lands with the clock service in a later
/// milestone; until then `logical_now_ns` is the transaction's logical instant.
#[derive(Clone, Debug, PartialEq)]
pub struct EvalContext {
    pub tag: Tag,
    pub operator: OperatorId,
}

impl EvalContext {
    pub fn new(tag: Tag, operator: OperatorId) -> Self {
        Self { tag, operator }
    }

    pub fn logical_now_ns(&self) -> i64 {
        self.tag.logical_ns
    }
}

/// One input port of an operator, as laid out in the snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputPortRef {
    pub name: String,
    /// True when the producer reaches this input over an explicitly delayed
    /// edge; the snapshot then reports the previous commit's update marker.
    pub delayed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputIndex {
    ports: Vec<InputPortRef>,
}

impl InputIndex {
    pub fn new(ports: Vec<InputPortRef>) -> Self {
        Self { ports }
    }

    pub fn position(&self, name: &str) -> Option<usize> {
        self.ports.iter().position(|port| port.name == name)
    }

    pub fn port(&self, name: &str) -> Option<&InputPortRef> {
        self.ports.iter().find(|port| port.name == name)
    }

    pub fn len(&self) -> usize {
        self.ports.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ports.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &InputPortRef> {
        self.ports.iter()
    }

    /// Mark a port as fed by an explicitly delayed edge. The executor calls
    /// this while lowering edges; an operator never sees it as a choice.
    pub fn mark_delayed(&mut self, position: usize) {
        if let Some(port) = self.ports.get_mut(position) {
            port.delayed = true;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputError {
    UnknownPort {
        port: String,
        operator: OperatorId,
    },
    /// The port exists but no value has ever been committed to it.
    Absent {
        port: String,
        operator: OperatorId,
    },
    TypeError {
        port: String,
        expected: TypeSchema,
        found: TypeSchema,
    },
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InputError::UnknownPort { port, operator } => {
                write!(f, "operator `{operator}` has no input port `{port}`")
            }
            InputError::Absent { port, operator } => {
                write!(f, "input `{port}` of operator `{operator}` holds no value")
            }
            InputError::TypeError {
                port,
                expected,
                found,
            } => write!(
                f,
                "input `{port}` is {expected} but the operator read it as {found}"
            ),
        }
    }
}

impl std::error::Error for InputError {}

/// The inputs of one operator for one tag.
pub struct InputSnapshot<'a> {
    operator: &'a OperatorId,
    index: &'a InputIndex,
    values: &'a [Option<Value>],
    changed: &'a [bool],
}

impl<'a> InputSnapshot<'a> {
    pub fn new(
        operator: &'a OperatorId,
        index: &'a InputIndex,
        values: &'a [Option<Value>],
        changed: &'a [bool],
    ) -> Self {
        debug_assert_eq!(index.len(), values.len());
        debug_assert_eq!(index.len(), changed.len());
        Self {
            operator,
            index,
            values,
            changed,
        }
    }

    fn slot(&self, port: &str) -> Result<usize, InputError> {
        self.index
            .position(port)
            .ok_or_else(|| InputError::UnknownPort {
                port: port.to_owned(),
                operator: self.operator.clone(),
            })
    }

    /// The current effective value, irrespective of whether this tag changed
    /// it. `Ok(None)` means the signal is absent (`Option<T>` with no value,
    /// §5), not that it failed.
    pub fn value<T: Wire>(&self, port: &str) -> Result<Option<T>, InputError> {
        let slot = self.slot(port)?;
        match &self.values[slot] {
            None => Ok(None),
            Some(value) => T::from_value(value)
                .map(Some)
                .map_err(|err| InputError::TypeError {
                    port: port.to_owned(),
                    expected: err.expected,
                    found: err.found,
                }),
        }
    }

    /// The value or an explicit fault: use when the operator cannot proceed
    /// without knowing (§5 discourages inventing defaults for absent inputs).
    pub fn required<T: Wire>(&self, port: &str) -> Result<T, InputError> {
        self.value::<T>(port)?.ok_or_else(|| InputError::Absent {
            port: port.to_owned(),
            operator: self.operator.clone(),
        })
    }

    /// Whether this tag wrote the port. For a delayed input this reflects the
    /// previous commit.
    pub fn changed(&self, port: &str) -> Result<bool, InputError> {
        let slot = self.slot(port)?;
        Ok(self.changed[slot])
    }

    /// A value or an explicit no-change marker: the form a pure operator wants
    /// before deciding whether to emit.
    pub fn update<T: Wire>(&self, port: &str) -> Result<crate::ir::Update<T>, InputError> {
        let slot = self.slot(port)?;
        if !self.changed[slot] {
            return Ok(crate::ir::Update::NoChange);
        }
        match &self.values[slot] {
            None => Ok(crate::ir::Update::NoChange),
            Some(value) => T::from_value(value)
                .map(crate::ir::Update::Value)
                .map_err(|err| InputError::TypeError {
                    port: port.to_owned(),
                    expected: err.expected,
                    found: err.found,
                }),
        }
    }

    pub fn raw(&self, port: &str) -> Result<(Option<&Value>, bool), InputError> {
        let slot = self.slot(port)?;
        Ok((self.values[slot].as_ref(), self.changed[slot]))
    }
}

/// One output port of an operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputPortRef {
    pub name: String,
    /// Element schema: port schemas are `Signal<T>`, storage holds `T`.
    pub schema: TypeSchema,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutputIndex {
    ports: Vec<OutputPortRef>,
}

impl OutputIndex {
    pub fn new(ports: Vec<OutputPortRef>) -> Self {
        Self { ports }
    }

    pub fn position(&self, name: &str) -> Option<usize> {
        self.ports.iter().position(|port| port.name == name)
    }

    pub fn port(&self, name: &str) -> Option<&OutputPortRef> {
        self.ports.iter().find(|port| port.name == name)
    }

    pub fn len(&self) -> usize {
        self.ports.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ports.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &OutputPortRef> {
        self.ports.iter()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputError {
    UnknownPort {
        port: String,
        operator: OperatorId,
    },
    TypeError {
        port: String,
        expected: TypeSchema,
        found: TypeSchema,
    },
}

impl fmt::Display for OutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OutputError::UnknownPort { port, operator } => {
                write!(f, "operator `{operator}` has no output port `{port}`")
            }
            OutputError::TypeError {
                port,
                expected,
                found,
            } => write!(
                f,
                "output `{port}` is {expected} but the operator wrote {found}"
            ),
        }
    }
}

impl std::error::Error for OutputError {}

/// The writable outputs of one operator for one tag. Writes are staged: they
/// become visible to downstream operators in this tag and to external
/// observers only when the tag commits (DESIGN.md §7).
pub struct OutputBatch<'a> {
    operator: &'a OperatorId,
    index: &'a OutputIndex,
    staged: &'a mut [Option<Value>],
    dirty: &'a mut [bool],
}

impl<'a> OutputBatch<'a> {
    pub fn new(
        operator: &'a OperatorId,
        index: &'a OutputIndex,
        staged: &'a mut [Option<Value>],
        dirty: &'a mut [bool],
    ) -> Self {
        debug_assert_eq!(index.len(), staged.len());
        debug_assert_eq!(index.len(), dirty.len());
        Self {
            operator,
            index,
            staged,
            dirty,
        }
    }

    pub fn set<T: Wire>(&mut self, port: &str, value: T) -> Result<(), OutputError> {
        self.set_raw(port, value.to_value())
    }

    pub fn set_raw(&mut self, port: &str, value: Value) -> Result<(), OutputError> {
        let slot = self
            .index
            .position(port)
            .ok_or_else(|| OutputError::UnknownPort {
                port: port.to_owned(),
                operator: self.operator.clone(),
            })?;
        let declared = &self.index.ports[slot].schema;
        let written = value.schema();
        if !declared.is_compatible_with(&written) {
            return Err(OutputError::TypeError {
                port: port.to_owned(),
                expected: declared.clone(),
                found: written,
            });
        }
        self.staged[slot] = Some(value);
        self.dirty[slot] = true;
        Ok(())
    }

    /// Writing nothing is an explicit no-change: the consumer keeps its
    /// previous value (§5).
    pub fn no_change(&mut self, _port: &str) {}

    /// Read back what this tag has staged (a stateful operator comparing its
    /// own last output, for instance).
    pub fn staged(&self, port: &str) -> Option<&Value> {
        self.index
            .position(port)
            .and_then(|slot| self.staged[slot].as_ref())
    }
}

/// An effect an operator asks for during evaluation. The runtime stamps it
/// with the tag and operator and appends it to the effect queue *after* the
/// tag commits (DESIGN.md §7).
#[derive(Clone, Debug, PartialEq)]
pub struct PendingEffect {
    pub label: String,
    pub payload: Vec<(String, Value)>,
}

pub struct EffectBatch<'a> {
    sink: &'a mut Vec<(usize, PendingEffect)>,
    operator_index: usize,
}

impl<'a> EffectBatch<'a> {
    pub fn new(sink: &'a mut Vec<(usize, PendingEffect)>, operator_index: usize) -> Self {
        Self {
            sink,
            operator_index,
        }
    }

    pub fn emit(&mut self, label: impl Into<String>, payload: Vec<(String, Value)>) {
        self.sink.push((
            self.operator_index,
            PendingEffect {
                label: label.into(),
                payload,
            },
        ));
    }

    pub fn emit_value(&mut self, label: impl Into<String>, key: impl Into<String>, value: Value) {
        self.emit(label, vec![(key.into(), value)]);
    }
}

/// What a native operator implements (LANGUAGE_SPEC.md §6, DESIGN.md §6).
///
/// `Send` is required because a deployment may move an instance to a worker
/// thread; it is *not* a promise of real-time safety or purity (DESIGN.md §6).
pub trait ControlOperator: Send {
    fn evaluate(
        &mut self,
        ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        outputs: &mut OutputBatch<'_>,
        effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError>;

    /// Values this operator commits before any tag runs — the "signal has an
    /// initial value" half of §5. Ports left out are absent, not zero.
    fn initial_outputs(&self) -> Vec<(String, Value)> {
        Vec::new()
    }

    /// Absolute logical instant at which this operator must be evaluated even
    /// if none of its inputs changed. `None` means it has no pending deadline.
    ///
    /// A deadline is a deterministic logical-time cause, not wall-clock state:
    /// the executor runs it through the same staging and commit path as a
    /// clock tick or host write, and records it for replay.
    fn next_wakeup_ns(&self) -> Option<i64> {
        None
    }

    /// Parameters echoed back for diagnostics. Optional.
    fn describe(&self) -> BTreeMap<String, String> {
        BTreeMap::new()
    }
}
