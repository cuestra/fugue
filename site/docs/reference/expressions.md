---
title: Expressions and calls
slug: /reference/expressions/
sidebar_label: Expressions and calls
sidebar_position: 5
---

# Expressions and calls

Expressions appear in signal initializers, module parameters, constructor
fields, handler bindings and conditions, pure functions, and tests. This page
documents operator precedence, graph arithmetic, calls, pipelines, member calls
and pure function expressions.

## Operator precedence

From highest to lowest:

1. Postfix calls and dotted member calls, such as `f(x)` and `object.action()`
2. Unary `-` and `!`
3. `*` and `/`
4. `+` and `-`
5. Comparisons: `<`, `<=`, `>`, `>=`
6. Equality: `==`, `!=`
7. Logical AND: `&&`
8. Logical OR: `||`
9. Pipeline: `|>`
10. Connection: `<-` (a statement, not an expression operator)

Binary arithmetic, logical and pipeline operators are left-associative.
Comparisons and equality do not chain: `a < b < c` and `a == b == c` are syntax
errors. Equality binds looser than comparison, so `a == b < c` parses as
`a == (b < c)`.

## Arithmetic in signal initializers

Scalar arithmetic on `F64` signals lowers to pure `math.*` operators with
stable generated ids. Constant subexpressions fold before lowering.

```fugue
signal base: Signal<F64> = 2.0;
signal result: Signal<F64> = (base * 3.0) + 1.0;
signal angle: Signal<F64> = math.atan2(1.0, 0.0);
```

- `+`, `-`, `*`, `/` and unary `-` are supported for `F64` signal arithmetic.
  Constant `I64` arithmetic folds during elaboration.
- Unsupported types, unit algebra and non-scalar arithmetic are diagnosed
  rather than coerced.
- Comparison and boolean expressions are **not** lowered as signal operators in
  v1; they build expressions in pure functions, handlers and test assertions.
  For example, `signal high: Signal<Bool> = level > 0.5;` reports
  `E_UNSUPPORTED_EXPRESSION`.
- `math.clamp` and `demo.clamp` are operator calls, not syntax; the arithmetic
  operators generate `math.add`, `math.sub`, `math.mul`, `math.div` and
  `math.neg` instances internally.

## Calls and named arguments

An operator call maps positional and named arguments to the operator's input
ports:

```fugue
node foh;

@foh signal level: Signal<F64> = 0.0;
@foh let angle = math.atan2(a: level, b: 0.0);
```

- Positional arguments come first; a named argument after a positional one
  starts the named section. A positional argument after a named one reports
  `E_ARGUMENT_ORDER`.
- Duplicate, unknown and missing arguments are diagnosed against the operator
  descriptor.
- `let name = call(...)` lowers the operator instance under `name`. An effect
  operator with no outputs is allowed but exposes no signal handle; use its
  named actions in a handler instead.
- `demo.*`, `math.*` and `audio.player` are host-registry operators. Use
  `fugue registry` to inspect the current registry's input ports, outputs,
  actions and fixed payloads.

## Pipelines

`|>` is left-associative and feeds the value on its left as the first
positional argument of the call on its right. Named arguments on the right are
placed around the piped value.

```fugue
node foh;

@foh signal level: Signal<F64> = 0.0;
@foh let clamped = level |> demo.clamp;
@foh let angle = level |> math.atan2(b: 1.0);
```

`a |> f |> g` means `g(f(a))`. `p |> math.atan2(b: 1.0)` calls
`math.atan2(p, b: 1.0)`, so the piped value becomes `a`.

## Member calls

A dotted call `receiver.action(args...)` inserts the receiver as the first
positional argument (or resolves the receiver's named action in an action
context). It is used for effect actions and module/operator APIs:

```fugue
let fixture = demo.command();
event go: Event<Unit> = time::after(1s);

on go {
    fixture.set(level: 255.0);
}
```

Here `fixture.set(level: 255.0)` is a typed effect action, not a signal call.
`audio.player` exposes `play()`, `trigger()` and `pause()` the same way:
`play()` and `trigger()` are one-shot triggers (`play: true`, `restart: true`),
and `pause()` sets `play: false` without restarting. Member calls do not create
new graph inputs at runtime; action targets are checked during compilation.

## Pure functions

Pure functions are declared with `fn`:

```fugue
fn label(value: F64) -> String {
    if value >= 0.5 {
        "high"
    } else {
        "low"
    }
}

test "if selects one branch" {
    label(0.8) == "high"
}
```

- Function bodies are a sequence of immutable `let` bindings followed by one
  result expression. `if` is an expression and requires an `else` branch; only
  the selected branch evaluates.
- Parameters are typed and positional. Runtime records, enums, lists, maps,
  options, results, assets and scalars can be passed in pure contexts, including
  record-returning pure functions bound in handlers for their field values.
- A pure function called with scalar signals as `let y = f(signal)` lifts to a
  pointwise pure operator. The graph records the checked function and source
  digest so replay and deployment fail closed if the function changes.
- Pure functions cannot access graph signals, clocks, effects or I/O; recursion
  is rejected with `E_PURE_RECURSION`. Evaluation is bounded by step, depth,
  collection and byte limits (`E_PURE_BUDGET`).
- Scalar elaboration expressions may call program or imported pure functions by
  qualified name or `use` alias with positional constant arguments; the call
  folds before graph construction.

```fugue
fn scale(value: F64) -> F64 { value * 2.0 }

signal level: Signal<F64> = 0.0;
let doubled = scale(level);
```

### Pure built-ins

The pure prelude provides deterministic namespace functions. The main groups
are:

- **Numbers:** `number.from_f64`, `number.to_f64`, `number.is_finite`,
  `number.is_integer`
- **Strings:** `string.trim`, `string.length`, `string.is_empty`,
  `string.join`, `string.starts_with`, `string.ends_with`, `string.contains`,
  `string.from_i64`, `string.from_f64`
- **Lists:** `list.map`, `list.flat_map`, `list.map_with`,
  `list.flat_map_with`, `list.flat_map_by`, `list.any`, `list.all`,
  `list.contains`, `list.distinct`, `list.group_by`, `list.first`,
  `list.last`, `list.length`, `list.is_empty`, `list.append`,
  `list.get`, `list.get_or`, `list.filter_with`, `list.find_with`,
  `list.fold_with`, `list.index_by`, `list.filter_map_with`
- **Maps:** `map.keys`, `map.values`, `map.get`, `map.insert`, `map.contains`
- **Options and results:** `option.is_some`, `option.is_none`,
  `option.value`, `option.value_or`, `result.is_ok`, `result.is_err`,
  `result.value`, `result.error`

Collection callbacks are passed as function paths and are checked before
evaluation. `list.get` returns `None` for negative or out-of-range indexes;
`list.get_or` returns its default for the same cases and `option.value_or`
returns its fallback on `None`. `String` comparisons use UTF-8 byte order;
`string.length` counts UTF-8 bytes. `Option.value` on `None` and `result.value`
on `Err` are evaluation errors (`E_PURE_OPTION`, `E_PURE_RESULT`).

Hosts can also register **native pure functions** with a qualified name, exact
signature and resource bounds; a linked host may expose calls such as
`semver::parse(text)`. Native functions are host-only unless opted into the
reactive profile, and missing or mismatched implementations fail closed. See
[Packages, validators and native modules](/reference/packages/).

## Constructors and action expressions

`Path { field: value; ...; }` constructs a record, enum variant, module
instance, structural value or operator-specific constructor. Field names are
followed by `:` and fields end with `;`. `=> { ... }` creates an
elaboration-time `Action` value containing a finite action list; `do name;`
executes it in a handler. Action blocks only accept deterministic host-input
writes and typed effect actions. See
[Events, handlers, actions and state](/reference/events-handlers/) and
[Modules, records, lists and enums](/reference/modules-records/).
