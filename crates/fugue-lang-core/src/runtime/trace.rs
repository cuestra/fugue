//! Recorded causes and deterministic replay (DESIGN.md §14, §17, §18.2).
//!
//! A trace is the ordered list of causes a run applied, each stamped with the
//! tag it ran at. It is deliberately not a recording of inputs at the API
//! boundary: a host write scheduled for the future and a host write applied
//! immediately can end up as the same cause, and a cause that arrives while an
//! instant is already in progress cannot be reordered ahead of one that already
//! committed. Replaying the exact tags reproduces both cases.
//!
//! What a trace does **not** capture is the world outside the executor: clock
//! reads, randomness, media and physical device state. LANGUAGE_SPEC.md §5 and
//! §12.5 make replay conditional on captured inputs and deterministic operator
//! versions, which is the same boundary.
//!
//! ```no_run
//! # use fugue_lang_core::runtime::Executor;
//! # use fugue_lang_core::sdk::Registry;
//! # fn run(exec: &mut Executor) -> Result<(), Box<dyn std::error::Error>> {
//! exec.start_recording();
//! exec.start()?;
//! // ... drive the show ...
//! let trace = exec.trace().expect("recording was started");
//! // Later, on the same graph and registry:
//! # let registry = Registry::new();
//! let replayed = trace.replay(&registry)?;
//! # Ok(())
//! # }
//! ```

use crate::ir::{ClockId, Duration, Endpoint, Graph, HandlerAction, OperatorId, Tag, Value};
use crate::sdk::Registry;

use crate::runtime::error::ExecError;
use crate::runtime::executor::Executor;

/// What caused a tag to run.
#[derive(Clone, Debug, PartialEq)]
pub enum TraceCause {
    /// A value written by the host into a declared input.
    External { endpoint: Endpoint, value: Value },
    /// A tick of a periodic control clock.
    Tick { clock: ClockId },
    /// Sequence actions applied at their scheduled tag.
    Action {
        scope: Option<String>,
        actions: Vec<HandlerAction>,
    },
    /// A stateful operator's deterministic logical-time wakeup.
    Wakeup { operator: OperatorId },
}

/// One applied cause and the tag it ran at.
#[derive(Clone, Debug, PartialEq)]
pub struct TraceEvent {
    pub tag: Tag,
    pub cause: TraceCause,
}

/// A recorded run, replayable into a fresh executor.
#[derive(Clone, Debug, PartialEq)]
pub struct Trace {
    /// The graph the run used. Replay refuses a different graph artifact,
    /// because a trace is only deterministic for the graph it was recorded
    /// against (DESIGN.md §14 records the graph digest and operator versions for
    /// the same reason).
    pub graph: Graph,
    /// Causes after the initial commit, in the order they were applied.
    pub events: Vec<TraceEvent>,
    /// The logical instant the recorded run had reached, including time that
    /// passed without a cause.
    pub ended_at: Duration,
}

impl Trace {
    /// Replay against the graph stored in the trace.
    pub fn replay(&self, registry: &Registry) -> Result<Executor, ExecError> {
        self.replay_with_graph(&self.graph, registry)
    }

    /// Replay against an explicit graph artifact, which must be identical to
    /// the one recorded. Operator implementations still come from `registry`,
    /// so the same version strings must resolve to the same behaviour.
    pub fn replay_with_graph(
        &self,
        graph: &Graph,
        registry: &Registry,
    ) -> Result<Executor, ExecError> {
        if graph != &self.graph {
            return Err(ExecError::TraceMismatch {
                detail: format!(
                    "the trace was recorded against graph `{}`, which differs from the supplied \
                     graph `{}`",
                    self.graph.name, graph.name
                ),
            });
        }

        let mut executor = Executor::new(graph.clone(), registry)?;
        executor.start()?;
        executor.replay_events(&self.events)?;
        executor.seek_to(self.ended_at)?;
        Ok(executor)
    }
}
