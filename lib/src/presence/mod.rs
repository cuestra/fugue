//! Presence detection over a normalized sensor level.
//!
//! `presence.detector` is a stateful control operator. It compares the sensor
//! signal with a threshold, emits `enter` and `leave` events on transitions and
//! exposes the committed `present` signal. Leaving is delayed by the configured
//! hold duration, using a deterministic logical-time wakeup rather than any
//! wall-clock state.
//!
//! The operator never depends on repeated sensor readings to make progress:
//! while the sensor stays above the threshold it remains present and emits
//! nothing; while it stays below the threshold the leave deadline is fixed when
//! the low reading first arrives and is not extended by later low readings.

use std::sync::Arc;

use fugue_lang_core::ir::{
    Duration, ExecutionClass, ParamMap, PortSchema, Trigger, TypeSchema, schema::signal_of,
};
use fugue_lang_core::sdk::{
    ControlOperator, EffectBatch, EvalContext, InputSnapshot, OperatorError, OutputBatch, Registry,
    registry::OperatorDescriptor,
};

pub const PRESENCE_VERSION: &str = "0.1.0";
pub const PRESENCE_KIND: &str = "presence.detector";
/// Register the presence detector operator.
pub fn register_presence_operators(
    registry: &mut Registry,
) -> Result<(), fugue_lang_core::sdk::RegistryError> {
    registry.register(
        OperatorDescriptor::new(
            PRESENCE_KIND,
            PRESENCE_VERSION,
            vec![
                PortSchema::input("sensor", signal_of::<f64>()),
                PortSchema::input("threshold", signal_of::<f64>()),
                PortSchema::input("hold", signal_of::<Duration>()),
                PortSchema::input("initially_present", signal_of::<bool>()),
                PortSchema::output("enter", TypeSchema::event(TypeSchema::Unit)),
                PortSchema::output("leave", TypeSchema::event(TypeSchema::Unit)),
                PortSchema::output("present", signal_of::<bool>()),
            ],
            ExecutionClass::Stateful {
                trigger: Trigger::OnDirty,
            },
            Arc::new(|_params: &ParamMap| {
                Ok(Box::new(Detector::default()) as Box<dyn ControlOperator>)
            }),
        )
        .summary("turn a sensor level into enter/leave events with initial state and hold time"),
    )?;
    Ok(())
}

#[derive(Default)]
struct Detector {
    present: Option<bool>,
    leave_at_ns: Option<i64>,
}

impl ControlOperator for Detector {
    fn evaluate(
        &mut self,
        ctx: &EvalContext,
        inputs: &InputSnapshot<'_>,
        outputs: &mut OutputBatch<'_>,
        _effects: &mut EffectBatch<'_>,
    ) -> Result<(), OperatorError> {
        let now = ctx.logical_now_ns();
        let sensor = inputs
            .value::<f64>("sensor")
            .map_err(|error| OperatorError::new(error.to_string()))?
            .unwrap_or(0.0);
        let threshold = inputs
            .value::<f64>("threshold")
            .map_err(|error| OperatorError::new(error.to_string()))?
            .unwrap_or(0.5);
        let hold = inputs
            .value::<Duration>("hold")
            .map_err(|error| OperatorError::new(error.to_string()))?
            .unwrap_or(Duration::from_nanos(0))
            .as_nanos()
            .max(0);
        let initially_present = inputs
            .value::<bool>("initially_present")
            .map_err(|error| OperatorError::new(error.to_string()))?
            .unwrap_or(false);
        let threshold = if threshold.is_finite() {
            threshold
        } else {
            0.5
        };
        let detected = sensor.is_finite() && sensor >= threshold;

        let first = self.present.is_none();
        let mut present = self.present.unwrap_or(initially_present);
        let mut enter = false;
        let mut leave = false;

        // A high reading cancels a pending leave even if it arrives exactly on
        // the deadline: the sensor is present at this tag.
        if detected {
            self.leave_at_ns = None;
            if !present {
                present = true;
                enter = true;
            }
        } else if present {
            match self.leave_at_ns {
                None if hold == 0 => {
                    present = false;
                    leave = true;
                }
                None => {
                    self.leave_at_ns = Some(now.saturating_add(hold));
                }
                Some(deadline) if now >= deadline => {
                    self.leave_at_ns = None;
                    present = false;
                    leave = true;
                }
                Some(_) => {}
            }
        } else {
            self.leave_at_ns = None;
        }

        let state_changed = first || self.present != Some(present);
        self.present = Some(present);

        if state_changed {
            outputs
                .set("present", present)
                .map_err(|error| OperatorError::new(error.to_string()))?;
        }
        if enter {
            outputs
                .set("enter", ())
                .map_err(|error| OperatorError::new(error.to_string()))?;
        }
        if leave {
            outputs
                .set("leave", ())
                .map_err(|error| OperatorError::new(error.to_string()))?;
        }
        Ok(())
    }

    fn initial_outputs(&self) -> Vec<(String, fugue_lang_core::ir::Value)> {
        Vec::new()
    }

    fn next_wakeup_ns(&self) -> Option<i64> {
        self.leave_at_ns
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fugue_lang_core::ir::{Endpoint, Value};
    use fugue_lang_core::runtime::Executor;
    use fugue_lang_core::sdk::GraphBuilder;

    fn graph(initial_present: bool, hold_ms: i64) -> (Registry, Executor) {
        let mut registry = Registry::new();
        register_presence_operators(&mut registry).unwrap();
        let mut builder = GraphBuilder::new("presence", &registry);
        let sensor = builder.declare_input("sensor", Some(0.0f64)).unwrap();
        let threshold = builder.declare_input("threshold", Some(0.5f64)).unwrap();
        let hold = builder
            .declare_input("hold", Some(Duration::from_millis(hold_ms)))
            .unwrap();
        let initial = builder
            .declare_input("initially_present", Some(initial_present))
            .unwrap();
        let instance = builder
            .instantiate("room", PRESENCE_KIND, ParamMap::new())
            .unwrap();

        let sensor_sink = builder.sink(&instance, "sensor").unwrap();
        builder.connect(&sensor, &sensor_sink).unwrap();
        let threshold_sink = builder.sink(&instance, "threshold").unwrap();
        builder.connect(&threshold, &threshold_sink).unwrap();
        let hold_sink = builder.sink(&instance, "hold").unwrap();
        builder.connect(&hold, &hold_sink).unwrap();
        let initial_sink = builder.sink(&instance, "initially_present").unwrap();
        builder.connect(&initial, &initial_sink).unwrap();
        let graph = builder.build().unwrap();
        let mut executor = Executor::new(graph, &registry).unwrap();
        for port in ["enter", "leave", "present"] {
            executor.observe(&Endpoint::new("room", port)).unwrap();
        }
        executor.start_recording();
        executor.start().unwrap();
        (registry, executor)
    }

    fn history(executor: &Executor, port: &str) -> Vec<(i64, Value)> {
        executor
            .history(&Endpoint::new("room", port))
            .into_iter()
            .map(|(tag, value)| (tag.logical_ns, value))
            .collect()
    }

    fn emit_sensor(executor: &mut Executor, value: f64) {
        executor
            .emit(&Endpoint::new("sensor", "out"), value)
            .unwrap();
    }

    #[test]
    fn repeated_high_readings_do_not_retrigger_enter_and_hold_delays_leave() {
        let (_registry, mut executor) = graph(false, 500);
        assert!(history(&executor, "enter").is_empty());
        assert!(history(&executor, "leave").is_empty());
        assert_eq!(history(&executor, "present"), vec![(0, Value::Bool(false))]);

        emit_sensor(&mut executor, 1.0);
        assert_eq!(history(&executor, "enter").len(), 1);
        assert_eq!(
            history(&executor, "present").last().unwrap().1,
            Value::Bool(true)
        );

        emit_sensor(&mut executor, 1.0);
        executor.advance_by(Duration::from_millis(100)).unwrap();
        emit_sensor(&mut executor, 0.9);
        assert_eq!(history(&executor, "enter").len(), 1);
        assert!(history(&executor, "leave").is_empty());

        emit_sensor(&mut executor, 0.0);
        let drop_ns = executor.current_instant();
        executor.advance_by(Duration::from_millis(499)).unwrap();
        assert!(history(&executor, "leave").is_empty());
        assert_eq!(
            history(&executor, "present").last().unwrap().1,
            Value::Bool(true)
        );

        // A repeated low reading does not extend the fixed leave deadline.
        emit_sensor(&mut executor, 0.0);
        executor.advance_by(Duration::from_millis(1)).unwrap();
        assert_eq!(
            history(&executor, "leave"),
            vec![(drop_ns + 500_000_000, Value::Unit)]
        );
        assert_eq!(
            history(&executor, "present").last().unwrap().1,
            Value::Bool(false)
        );

        // Re-entry emits enter once more.
        emit_sensor(&mut executor, 1.0);
        assert_eq!(history(&executor, "enter").len(), 2);
        assert_eq!(
            history(&executor, "present").last().unwrap().1,
            Value::Bool(true)
        );
    }

    #[test]
    fn a_high_reading_during_hold_cancels_the_pending_leave() {
        let (_registry, mut executor) = graph(false, 500);
        emit_sensor(&mut executor, 1.0);
        emit_sensor(&mut executor, 0.0);
        executor.advance_by(Duration::from_millis(250)).unwrap();
        emit_sensor(&mut executor, 0.8);
        executor.advance_by(Duration::from_secs(2)).unwrap();

        assert_eq!(history(&executor, "enter").len(), 1);
        assert!(history(&executor, "leave").is_empty());
        assert_eq!(
            history(&executor, "present").last().unwrap().1,
            Value::Bool(true)
        );
    }

    #[test]
    fn initial_presence_is_respected() {
        let (_registry, mut executor) = graph(true, 200);
        assert_eq!(history(&executor, "present"), vec![(0, Value::Bool(true))]);
        assert!(history(&executor, "enter").is_empty());
        assert!(history(&executor, "leave").is_empty());

        emit_sensor(&mut executor, 0.0);
        executor.advance_by(Duration::from_millis(200)).unwrap();
        assert_eq!(history(&executor, "leave").len(), 1);
        assert_eq!(
            history(&executor, "present").last().unwrap().1,
            Value::Bool(false)
        );
    }

    #[test]
    fn wakeup_deadlines_and_events_replay_deterministically() {
        let (registry, mut executor) = graph(false, 500);
        emit_sensor(&mut executor, 1.0);
        emit_sensor(&mut executor, 0.0);
        executor.advance_by(Duration::from_millis(500)).unwrap();
        let trace = executor.trace().expect("recording");
        assert!(
            trace.events.iter().any(|event| matches!(
                event.cause,
                fugue_lang_core::runtime::TraceCause::Wakeup { .. }
            )),
            "{trace:?}"
        );
        let replayed = trace.replay(&registry).unwrap();
        assert_eq!(replayed.commits(), executor.commits());
        assert_eq!(
            replayed.latest(&Endpoint::new("room", "present")),
            executor.latest(&Endpoint::new("room", "present"))
        );
        assert_eq!(
            replayed.latest(&Endpoint::new("room", "leave")),
            executor.latest(&Endpoint::new("room", "leave"))
        );
    }

    #[test]
    fn zero_hold_leaves_immediately_and_reentry_is_deterministic() {
        let (_registry, mut executor) = graph(false, 0);
        emit_sensor(&mut executor, 1.0);
        emit_sensor(&mut executor, 0.0);
        assert_eq!(history(&executor, "enter").len(), 1);
        assert_eq!(history(&executor, "leave").len(), 1);
        emit_sensor(&mut executor, 1.0);
        emit_sensor(&mut executor, 1.0);
        emit_sensor(&mut executor, 0.0);
        assert_eq!(history(&executor, "enter").len(), 2);
        assert_eq!(history(&executor, "leave").len(), 2);
        assert_eq!(
            history(&executor, "present").last().unwrap().1,
            Value::Bool(false)
        );
    }
}
