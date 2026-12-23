//! Errors from the distributed slice.

use std::fmt;

use crate::runtime::ExecError;

use crate::dist::lifecycle::LifecycleError;
use crate::dist::link::LinkError;
use crate::dist::plan::PlanError;
use crate::dist::quic::QuicError;
use crate::dist::wire::WireError;

#[derive(Clone, Debug)]
pub enum DistError {
    Plan(PlanError),
    Exec(ExecError),
    Link(LinkError),
    Wire(WireError),
    Quic(QuicError),
    Protocol(String),
    UnknownNode(String),
    TagRegression { at_ns: i64, last_ns: i64 },
    NotStarted,
    Faulted(String),
}

impl fmt::Display for DistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DistError::Plan(error) => write!(f, "{error}"),
            DistError::Exec(error) => write!(f, "{error}"),
            DistError::Link(error) => write!(f, "{error}"),
            DistError::Wire(error) => write!(f, "{error}"),
            DistError::Quic(error) => write!(f, "{error}"),
            DistError::Protocol(message) => write!(f, "protocol error: {message}"),
            DistError::UnknownNode(node) => write!(f, "unknown node `{node}`"),
            DistError::TagRegression { at_ns, last_ns } => write!(
                f,
                "transaction at {at_ns}ns is before the last assigned instant {last_ns}ns"
            ),
            DistError::NotStarted => f.write_str("the initial tag has not been started"),
            DistError::Faulted(reason) => write!(f, "epoch is faulted: {reason}"),
        }
    }
}

impl std::error::Error for DistError {}

impl From<PlanError> for DistError {
    fn from(error: PlanError) -> Self {
        Self::Plan(error)
    }
}

impl From<ExecError> for DistError {
    fn from(error: ExecError) -> Self {
        Self::Exec(error)
    }
}

impl From<LinkError> for DistError {
    fn from(error: LinkError) -> Self {
        Self::Link(error)
    }
}

impl From<LifecycleError> for DistError {
    fn from(error: LifecycleError) -> Self {
        Self::Protocol(error.to_string())
    }
}

impl From<WireError> for DistError {
    fn from(error: WireError) -> Self {
        Self::Wire(error)
    }
}
