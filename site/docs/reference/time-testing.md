---
title: Time, sequences and testing
slug: /reference/time-testing/
sidebar_label: Time, sequences and testing
sidebar_position: 9
---

# Time, sequences and testing

Fugue separates logical time from wall-clock presentation time. Timers,
sequences, handlers and tests run on the runtime's logical-time model;
virtual-time execution advances that model without sleeping or opening
devices.

## Timer and host event sources

```fugue
signal out: Signal<F64> = 0.0;
let result = demo.clamp(out);
event beat: Event<Unit> = time::every(500ms);

on beat {
    out.emit(1.0);
}
```

- `time::every(period)` emits `Event<Unit>` at periodic logical-time ticks. It
  accepts an optional `priority` named argument (default `0`).
- `time::after(delay)` emits one `Event<Unit>` at a logical delay and accepts
  the same optional `priority`.
- `host::event(priority: ...)` declares a capability-gated host input event.
  Its priority defaults to `0`.
- Periodic and delayed events fire only when logical time reaches them. In
  `fugue run`, pass `--advance DURATION` to bound a run that should stop before
  a later tick; `--virtual` executes the same schedule instantly and
  deterministically.
- Higher priority events run first at an instant, followed by stable origin and
  sequence order.

## `time::Sequence`

`time::Sequence` is a source package module for finite relative schedules. It
is available after `import time;` (or via `use time::{Sequence, Step};`):

```fugue
import time;
use time::{Sequence, Step};

let fixture = demo.command();
event start: Event<Unit> = time::after(0s);
event stop: Event<Unit> = time::after(3s);

let cue = Sequence {
    start: start;
    stop: stop;
    steps: [
        Step {
            at: 1s;
            action: => {
                fixture.set(level: 0.25);
            };
        },
        Step {
            at: 2s;
            action: => {
                fixture.set(level: 0.75);
            };
        },
    ];
};
```

- `Sequence` takes `start: Event<Unit>`, `stop: Event<Unit>` and
  `steps: List<time::Step>`. Supply both event fields.
- `time::Step` has `at: Duration` and `action: Action`. It can be constructed
  with named fields (`time::Step { at: 1s; action: => { ... }; }`) or with the
  positional form `time::Step(1s, => { ... })`.
- Each `start` schedules the steps relative to that occurrence. Starting again
  cancels pending steps from the previous invocation (last start wins).
- `stop` cancels pending uncommitted actions for the instance. It cannot undo
  state or effects that already committed or an action already due at the same
  tag.
- Steps may contain deterministic host-input writes (`input.emit(value);`) or
  typed effect actions such as `fixture.set(level: ...)`.
- `fugue run` advances through compiler-known scheduled timers when no explicit
  `--advance` is given; an explicit shorter `--advance` stops earlier.
- The lower-level actions `time::schedule_after(delay, action)` and
  `time::cancel_scope()` are available in handlers and module bodies. The
  `time` package's `Sequence` module is implemented with them.

## Pure tests

A pure test is a named block with optional `let` bindings followed by one
boolean expression:

```fugue
fn double(value: I64) -> I64 { value * 2 }

test "double multiplies integers" {
    double(3) == 6
}
```

Pure tests run on the bounded pure evaluator. They do not compile a graph,
create operators or enqueue effects. They take no virtual context.

## Timed virtual tests

A timed test uses `using virtual` and compiles the file's graph:

```fugue
import time;

let fixture = demo.command();
event cue: Event<Unit> = time::after(1s);

on cue {
    fixture.set(level: 1.0);
}

test "cue fires at one second" using virtual {
    assert no effects during 999ms;
    advance 1ms;
    assert effects count == 1;
    assert effects order == ["demo.command"];
}
```

Each selected test runs against a fresh `SimulationSession` with a fresh graph,
virtual time, mock inputs and in-memory effects. It never sleeps, opens audio or
other devices, or touches the network. Declared input capabilities are granted
to the test's mock inputs.

A virtual test block contains statements ending in `;`:

| Statement | Meaning |
| --- | --- |
| `emit NAME;` or `emit NAME = EXPR;` | Inject `Unit` or a scalar value into a declared input at the current instant |
| `advance DURATION;` | Advance virtual time, processing due timers, actions and handlers and settling all microsteps |
| `assert EXPR;` | Assert a boolean expression over committed values at the current instant |
| `assert effects count <op> N;` | Check the cumulative effect count; `<op>` is `==`, `!=`, `<`, `<=`, `>`, or `>=` |
| `assert effects order == ["label", ...];` | Check the exact cumulative effect labels in commit order |
| `assert no effects during DURATION;` | Advance the interval and fail if any effect commits in it, including the endpoint |
| `assert eventually within DURATION EXPR;` | Advance the full interval and succeed if `EXPR` held at the start or any committed observation |
| `assert always for DURATION EXPR;` | Require `EXPR` at every committed observation over the interval, including endpoints |

Examples of value expressions:

- `NAME` in `emit` is a full input endpoint such as `cue.out` or a unique input
  operator name such as `sensor`.
- `EXPR` in a value assertion reads committed output ports as
  `<instance>.<port>` or as a unique single-output instance. Scalar literals,
  arithmetic, comparisons, logical operators and pure functions are supported.
  A missing port or absent committed value fails the assertion rather than
  passing.
- `assert eventually` and `assert always` sample committed observations only,
  once per committed tag. A missing committed value never satisfies either
  temporal predicate. `eventually` advances the full duration even after it is
  satisfied.
- Module outputs can lower to the underlying operator endpoint in the current
  implementation. Use the endpoint name reported by `fugue run --json` when a
  flattened module output is not addressable as `instance.port`.

A temporal assertion example:

```fugue
import time;

signal level: Signal<F64> = 0.0;
let clamped = demo.clamp(level);
event boost: Event<Unit> = time::after(1s);

on boost {
    level.emit(1.0);
}

test "eventually sees the new value" using virtual {
    assert always for 999ms clamped <= 0.5;
    assert eventually within 2s clamped == 1.0;
}
```

## Running tests

```sh
fugue test FILE...
fugue test FILE... --filter NAME
fugue test FILE... --json
```

- Multiple files may be passed; `-` reads a single source from stdin.
- `--filter NAME` selects tests whose name contains `NAME`.
- `--package`, `--package-root`, `--lockfile` and `--locked` follow the shared
  package options.
- Text output reports each test as passing or failing; failures include the
  source location and a trace excerpt.
- `--json` returns `{passed, failed, tests: [...]}` where each test entry has
  its name, kind (`pure` or `virtual`), status, source span and, on failure, a
  message and trace excerpt.
- Exit code is `0` when all selected tests pass and `1` when any test fails or
  produces a compile/setup error.

Virtual timing proves logical-time behaviour, not physical device timing.
Use virtual tests for event ordering, state changes, effect counts and
scheduling; hardware-in-the-loop and device timing are separate concerns.
