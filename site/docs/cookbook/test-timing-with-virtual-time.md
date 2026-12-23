---
title: Test timing deterministically with virtual time
slug: /cookbook/test-timing-with-virtual-time/
sidebar_label: Test timing with virtual time
sidebar_position: 4
---

# Test timing deterministically with virtual time

## Problem

Prove that effects fire at exact logical times, that a stop event cancels a
pending effect, and that committed values settle, without sleeping or touching
audio, lighting or the network.

## Prerequisites

- The installed `fugue` CLI (`cargo install fugue-lang`, Rust 1.97.1 or
  newer). Run the commands from the root of a clone of
  [`cuestra/fugue`](https://github.com/cuestra/fugue), or a directory with the
  named example files in the same relative paths.
- The bundled `time` package for `Sequence` and `Step`, plus the example files
  from the repository clone.

## Source

Timed behavioural tests with `using virtual` are in
`examples/timed-tests.fugue`:

```fugue file="examples/timed-tests.fugue"
```

## Command

```sh
fugue test examples/timed-tests.fugue
```

## Expected output

```text
test second effect fires at exactly five seconds ... ok
test leaving at two seconds cancels the pending effect ... ok
test committed value is visible at an instant ... ok
3 passed, 0 failed
```

The command exits with status `0`. Add `--filter NAME` to run a subset, or
`--json` for machine-readable results.

## Why it works

- Each `test ... using virtual` block accepts a compiled graph and runs against
  a fresh virtual executor with deterministic logical time, mock inputs and
  in-memory effects. It never sleeps, opens devices or touches the network.
- `emit start;` injects the start event at the current instant. `advance 1s;`
  processes every timer, action and handler due up to that time and settles all
  microsteps.
- `assert no effects during 3999ms;` checks the interval including its endpoint.
  Advancing the remaining `1ms` reaches the second step at exactly five seconds.
- `emit leave;` triggers the `stop` event. The later step is cancelled and never
  appears in `effects order` or the effect count.
- Value assertions read committed outputs, so `clamped == 1.0` checks the
  settled value rather than an intermediate update.

See [Time, sequences and testing](/reference/time-testing/) for every virtual
test statement and assertion form.

## Variations

Temporal assertions sample committed observations across an interval. The
complete example is `examples/temporal-tests.fugue`:

```fugue file="examples/temporal-tests.fugue"
```

```sh
fugue test examples/temporal-tests.fugue
```

```text
test eventually sees a committed change within the interval ... ok
test always holds for the inclusive interval before a change ... ok
2 passed, 0 failed
```

Combine tests from several files in one invocation, or select one test with
`--filter eventually`.

## Limits

- Virtual timing proves logical-time ordering, state changes, effect counts and
  scheduling. It is not a measurement of physical device or audio timing.
- `eventually` advances the full interval even after it succeeds; `always`
  includes both endpoints. A missing committed value never satisfies either
  temporal predicate.
- Value assertions work on scalar literals, arithmetic, comparisons, logical
  operators and pure functions. A missing port or absent committed value fails
  the assertion rather than passing.
- Module outputs can lower to the underlying operator endpoint in the current
  implementation. Use the endpoint name reported by `fugue run --json` when a
  flattened module output is not addressable as `instance.port`.

## Related

- [Language reference: time, sequences and testing](/reference/time-testing/)
- [Language reference: events, handlers, actions and state](/reference/events-handlers/)
- [Language reference: diagnostics and CLI](/reference/diagnostics-cli/)
- [Language reference: types and values](/reference/types/)
- Source: `examples/timed-tests.fugue`, `examples/temporal-tests.fugue`
