# Fugue examples

These files use the built-in `demo` registry supplied by `fugue-cli`.

| File | Shows |
|---|---|
| `basic-level.fugue` | The smallest single-node control graph: a host-driven source and one pure operator. |
| `clocked-edge.fugue` | A clock declaration and a `deploy { edge ... }` refinement of consistency, deadline and clock on one node. |
| `two-node-latest.fugue` | Explicit placement on two nodes and an explicit latest edge with a deadline. |
| `audio-lighting.fugue` | The milestone-4 control graph: an audio RMS source, a control clamp, and an sACN lighting effect across audio/control/lighting nodes. |
| `sequence-look.fugue` | An 11-second sequence of scheduled input writes driving the audio/lighting graph. |

Run them from the repository root:

```sh
cargo run -q -p fugue-cli --bin fugue -- check examples/basic-level.fugue
cargo run -q -p fugue-cli --bin fugue -- inspect examples/clocked-edge.fugue
cargo run -q -p fugue-cli --bin fugue -- build examples/two-node-latest.fugue --json
cargo run -q -p fugue-cli --bin fugue -- inspect examples/audio-lighting.fugue
cargo run -q -p fugue-cli --bin fugue -- run examples/audio-lighting.fugue
cargo run -q -p fugue-cli --bin fugue -- run examples/basic-level.fugue --input level=2
cargo run -q -p fugue-cli --bin fugue -- run examples/sequence-look.fugue
```

`check` exits zero with no output for a valid file. `inspect` and `build` print a
graph summary and a deployment-plan revision. `run` executes locally in virtual
time in one executor, prints output values and recorded effects, and does not
enforce placement or transmit to hardware. `sequence-look.fugue` advances to its
final 11s cue automatically. Clocked cross-node edges are not part of the current
distributed profile, so the clock example stays on one node.
