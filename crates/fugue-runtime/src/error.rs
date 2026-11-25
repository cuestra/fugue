//! Runtime errors (LANGUAGE_SPEC.md §11: structured diagnostics with operator
//! id, epoch, tag and severity).
//!
//! Everything that can go wrong while preparing or running a local graph is a
//! variant here. Operator faults keep the operator, the tag and the underlying
//! operator error instead of flattening them into a string, because the
//! operator id and tag are what make a fault actionable in a live show.

use std::fmt;

use fugue_ir::{Endpoint, OperatorId, Severity, Tag, TypeSchema, ValidationReport};
use fugue_sdk::OperatorError;

#[derive(Clone, Debug)]
pub enum ExecError {
    /// The graph did not pass static validation. A runtime never "tries
    /// anyway": §11 puts these in the compile-time bucket.
    Invalid(ValidationReport),
    /// No operator implementation for this instance's kind/version.
    UnknownOperator {
        operator: OperatorId,
        kind: String,
        version: String,
    },
    /// The operator factory rejected its parameters.
    FactoryFailed {
        operator: OperatorId,
        source: OperatorError,
    },
    /// The instance's recorded ports or execution class disagree with the
    /// registered descriptor: the artifact and the code have drifted apart.
    ContractMismatch {
        operator: OperatorId,
        detail: String,
    },
    /// A port schema this build cannot store (only scalar signal ports are
    /// carried in slice 1).
    UnsupportedPort {
        operator: OperatorId,
        port: String,
        schema: Box<TypeSchema>,
    },
    /// A declared graph input whose instance is not host-driven.
    InputNotDriven {
        endpoint: Endpoint,
    },
    /// The endpoint is not a writable graph input.
    NotAnInput {
        endpoint: Endpoint,
    },
    /// The endpoint does not resolve to a port.
    UnknownEndpoint {
        endpoint: Endpoint,
    },
    /// A value of the wrong shape was injected into an input.
    ///
    /// Schemas are boxed so that the error type stays small: it is returned by
    /// hot-path functions, and an oversized `Err` variant costs every call.
    SchemaMismatch {
        endpoint: Endpoint,
        expected: Box<TypeSchema>,
        found: Box<TypeSchema>,
    },
    /// An operator faulted during evaluation. The tag and transaction are
    /// discarded: no partial commit, no queued effects (§7).
    OperatorFault {
        operator: OperatorId,
        tag: Tag,
        source: OperatorError,
    },
    /// An operator declared an initial output for a port that does not exist,
    /// or that a value does not fit.
    InitialOutput {
        operator: OperatorId,
        port: String,
        detail: String,
    },
    /// §6: a clock correction must never silently move committed logical time
    /// backwards.
    ClockRegression {
        from: i64,
        to: i64,
    },
    /// §7: guard against unbounded microsteps.
    MicrostepLimit {
        instant_ns: i64,
        limit: u32,
    },
    /// §7: guard against an operator that never stops asking to run.
    TagBudgetExceeded {
        tag: Tag,
        limit: u32,
    },
    /// A scheduled input was declared for an instant that has already passed.
    /// §6 requires an explicit late policy; the default is to reject.
    LateInput {
        endpoint: Endpoint,
        at_ns: i64,
        now_ns: i64,
    },
    /// A trace is being replayed against a graph or cause sequence it was not
    /// recorded from. Replay is only deterministic for the same artifact and
    /// operator versions (LANGUAGE_SPEC.md §5, DESIGN.md §14).
    TraceMismatch {
        detail: String,
    },
    /// Lifecycle misuse.
    AlreadyStarted,
    NotStarted,
}

impl fmt::Display for ExecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExecError::Invalid(report) => write!(f, "graph is invalid:\n{report}"),
            ExecError::UnknownOperator {
                operator,
                kind,
                version,
            } => write!(
                f,
                "operator `{operator}` needs `{kind}` version `{version}`, which no registry provides"
            ),
            ExecError::FactoryFailed { operator, source } => {
                write!(f, "operator `{operator}` rejected its parameters: {source}")
            }
            ExecError::ContractMismatch { operator, detail } => write!(
                f,
                "operator `{operator}` disagrees with its registered descriptor: {detail}"
            ),
            ExecError::UnsupportedPort {
                operator,
                port,
                schema,
            } => write!(
                f,
                "port `{operator}.{port}` is `{schema}`, which this build cannot carry"
            ),
            ExecError::InputNotDriven { endpoint } => write!(
                f,
                "`{endpoint}` is declared as a host-driven input but its instance is not \
                 host-driven"
            ),
            ExecError::NotAnInput { endpoint } => {
                write!(f, "`{endpoint}` is not a declared graph input")
            }
            ExecError::UnknownEndpoint { endpoint } => {
                write!(f, "`{endpoint}` does not resolve to a declared port")
            }
            ExecError::SchemaMismatch {
                endpoint,
                expected,
                found,
            } => write!(
                f,
                "input `{endpoint}` is {expected} but was driven with {found}"
            ),
            ExecError::OperatorFault {
                operator,
                tag,
                source,
            } => write!(f, "operator `{operator}` faulted at {tag}: {source}"),
            ExecError::InitialOutput {
                operator,
                port,
                detail,
            } => write!(
                f,
                "operator `{operator}` declared an invalid initial output for `{port}`: {detail}"
            ),
            ExecError::ClockRegression { from, to } => write!(
                f,
                "logical time would move backwards, from {from}ns to {to}ns; a clock correction \
                 must rearm rather than rewrite committed time"
            ),
            ExecError::MicrostepLimit { instant_ns, limit } => write!(
                f,
                "more than {limit} microsteps at {instant_ns}ns; simultaneous causes are bounded"
            ),
            ExecError::TagBudgetExceeded { tag, limit } => write!(
                f,
                "tag {tag} exceeded its budget of {limit} operator evaluations"
            ),
            ExecError::LateInput {
                endpoint,
                at_ns,
                now_ns,
            } => write!(
                f,
                "input `{endpoint}` was scheduled for {at_ns}ns, which is before the current \
                 instant {now_ns}ns; late policies are declared, and the default is to reject"
            ),
            ExecError::TraceMismatch { detail } => {
                write!(f, "trace cannot be replayed against this graph: {detail}")
            }
            ExecError::AlreadyStarted => f.write_str("the executor has already started"),
            ExecError::NotStarted => f.write_str("the executor has not started yet"),
        }
    }
}

impl std::error::Error for ExecError {}

/// A runtime diagnostic, recorded rather than only returned, so a host can
/// report what happened without reproducing it.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeDiagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    pub operator: Option<OperatorId>,
    pub tag: Option<Tag>,
}

impl fmt::Display for RuntimeDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}[{}]: {}", self.severity, self.code, self.message)?;
        if let Some(operator) = &self.operator {
            write!(f, " (operator `{operator}`)")?;
        }
        if let Some(tag) = self.tag {
            write!(f, " (tag {tag})")?;
        }
        Ok(())
    }
}
