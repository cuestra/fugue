---
title: Test it with virtual time
slug: /tutorial/virtual-time-tests/
sidebar_label: Test it with virtual time
sidebar_position: 6
---

# Test it with virtual time

The show behaves correctly in one virtual run. Tests make that behaviour
repeatable: each test gets a fresh graph, fresh state, virtual time and
in-memory effects, so it never sleeps, opens audio or touches a device.

## Pure tests and timed tests

Fugue has two kinds of test declaration:

- A **pure test** is `test "name" { expression }` with optional `let` bindings
  and a single boolean result expression. Pure tests run on the bounded pure
  evaluator and do not compile a graph or create operators. They are a good fit
  for pure functions and value logic.
- A **timed virtual test** adds `using virtual` and compiles the file's graph.
  It can inject inputs, advance logical time, read committed values and assert
  on the effect trace.

This project's tests are timed virtual tests because they check event timing,
the presence hold and recorded audio-player effects. The complete test
statement and assertion reference is in
[Time, sequences and testing](/reference/time-testing/#timed-virtual-tests).

## Add the tests

The finished project is the show from chapter 5 plus four virtual-time tests.
It lives at `examples/tutorial/presence-thunder/presence_thunder.fugue`:

```fugue file="examples/tutorial/presence-thunder/presence_thunder.fugue" title="presence_thunder.fugue"
```

A virtual test block uses statements ending in `;`:

- `emit sensor = 1.0;` injects a value into a declared input at the current
  instant.
- `advance 1s;` advances virtual time and settles all due timers, actions and
  handlers.
- `assert effects count == 2;` checks the cumulative number of committed
  effects.
- `assert no effects during 499ms;` advances the interval and fails if any
  effect commits in it, including its endpoint.

The four tests cover the cue's contract:

1. **Entering plays thunder and leaving waits for the hold.** Emitting a high
   sensor commits the initial silent player state plus the `play()` effect
   (`count == 2`). Going low at `1s` produces no effect for `499ms`, then the
   `500ms` hold expires on the next `1ms` and `pause()` commits (`count == 3`).
2. **Repeating a high reading does not retrigger thunder.** A second high
   reading while already present leaves the effect count at `2`; presence is
   edge-triggered, not level-triggered.
3. **Returning within the hold cancels the leave.** A low reading at `1s`
   followed by a high reading `400ms` later cancels the pending leave. No
   effects commit for the next second and the count stays `2`.
4. **Re-entering after leaving plays thunder again.** After a low reading and
   the full `500ms` hold, `pause()` commits (`count == 3`). A later high reading
   calls `play()` again (`count == 4`), restarting the cue.

The complete finished project also uses `assert effects order == [...]` in other
examples, and temporal assertions `assert eventually within DURATION EXPR;` and
`assert always for DURATION EXPR;` sample committed observations. See
[Time, sequences and testing](/reference/time-testing/) for their exact rules.

## Check, test and run

From the repository root, check the finished project (no output on success):

```bash
cargo run -q -p fugue-lang --bin fugue -- check examples/tutorial/presence-thunder/presence_thunder.fugue
```

Run the four tests:

```bash
cargo run -q -p fugue-lang --bin fugue -- test examples/tutorial/presence-thunder/presence_thunder.fugue
```

```text
test entering plays thunder and leaving waits for the hold ... ok
test repeating a high reading does not retrigger thunder ... ok
test returning within the hold cancels the leave ... ok
test re-entering after leaving plays thunder again ... ok
4 passed, 0 failed
```

Run the show in virtual time:

```bash
cargo run -q -p fugue-lang --bin fugue -- run examples/tutorial/presence-thunder/presence_thunder.fugue --virtual
```

```text
audio: players=1 source_frames=96000 callbacks=0 underruns=0 stream_errors=0
graph: fugue
commits: 15
schedules: 2
last tag: epoch0@5000000000ns.1
outputs:
  sensor.out = 1
  sound_gain.out = 0.8
  sound_enabled.out = false
  room__detector.enter = ()
  room__detector.leave = ()
  room__detector.present = true
  __const1.out = 0.5
  __const2.out = 500ms
  __const3.out = false
  start.out = ()
  stop.out = ()
effects:
  thunder_sound [audio.player] epoch0@0ns.0 asset="thunder" gain=0.8 play=false restart=false
  thunder_sound [audio.player] epoch0@0ns.7 gain=1 play=true restart=true
  thunder_sound [audio.player] epoch0@1500000000ns.1 gain=1 play=false restart=false
  thunder_sound [audio.player] epoch0@3000000000ns.1 gain=1 play=true restart=true
```

Pass `--filter NAME` to run tests whose name contains `NAME`, or `--json` for
machine-readable results; both are documented in
[Diagnostics and CLI](/reference/diagnostics-cli/).

The show is complete and tested. Continue to
[Next steps](/tutorial/next-steps/).
