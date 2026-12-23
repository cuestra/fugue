# Fugue script package

`script::Element`, `script::Script`, `script::Anchor`, `script::Annotation` and
`script::Score` describe normalized script and score data. An anchor points at
a stable element ID and a typed cue ID; annotations stay separate from the
imported text. `validate_score` and `reconcile` remain package functions, with
revision matching using stable IDs first and contextual matching afterward;
ambiguous or orphaned changes are reported for review. Downstage is the
supported script document format and replaces Fountain.

The frozen contract for milestone 20 is in
[`docs/LANGUAGE_SPEC.md`](../../../docs/LANGUAGE_SPEC.md) §17.1, with fixtures
under [`fixtures/scripts/`](../../../fixtures/scripts/README.md). Milestone 20.1
specifies the contract; the native adapter and record field changes land in
20.2–20.4.

## Downstage boundary

Downstage 1.0 (`.ds`) is canonical. `downstage-rs` owns parsing, validation,
formatting, import and rendering; `crates/fugue-script` is the native adapter
and host module. Fugue stores a flat anchorable projection rather than a lossy
rich-text round trip: comments, page breaks, metadata, cast entries,
annotations, parentheticals and inline styling remain in `.ds`.

Parsed elements map Downstage blocks to these kinds, in document order:

* `act`, `scene`, `heading`, `dialogue`, `action` (standalone stage directions),
  `callout`, `song` (container before its body) and `prose`;
* comments, cast entries, metadata and page breaks are skipped;
* `speaker` is the cue name for dialogue and empty otherwise; `text` is
  normalized plain text (`ACT <number>[: <title>]`, `SCENE <number>[: <title>]`,
  dialogue lines joined with newlines, song header text, or joined line text);
* `parent` is the enclosing act/scene/song element ID, or empty;
* `play` is the top-level `#` section title (empty for untitled/body-only
  sources), and all plays in a document are projected in order;
* locations are 1-based `line`/`column` to exclusive `end_line`/`end_column`,
  converted from Downstage AST spans with Downstage's `line_col` (Unicode
  scalar columns).

Stable IDs keep the existing FNV-1a 64-bit scheme over
`kind + "\u{1f}" + speaker + "\u{1f}" + text`: `el-<16 hex digits>` for the
first occurrence and `-1`, `-2`, ... for repeated keys in document order across
all plays. Play and locations are not hashed.

## Record defaults

The milestone 20 contract adds optional defaulted fields so existing literals
written as `Diagnostic { code; message; }` and older `Element` constructors
remain valid:

```fugue
record Element {
    id: String;
    kind: String;
    speaker: String;
    text: String;
    parent: String;
    line: I64;
    column: I64 = 1;
    end_line: I64 = 0;
    end_column: I64 = 0;
    play: String = "";
}

record Diagnostic {
    code: String;
    message: String;
    severity: String = "error";
    element: String = "";
    line: I64 = 0;
    column: I64 = 0;
    end_line: I64 = 0;
    end_column: I64 = 0;
}
```

Parsed elements always fill positive locations. Zero lines/columns mean a
diagnostic location is unavailable; `severity` is `info`, `warning` or `error`;
`element` may name the related anchor or element for score diagnostics.

Downstage `DS*` parse/validation diagnostics preserve Downstage order, codes,
severity, messages and notes in the milestone-19 diagnostic envelope. Import
`IMPORT_*` findings preserve their order and keep `locator` as provenance in the
import report rather than converting it to a line/column; post-import locations
refer to the rendered canonical `.ds`. Score diagnostics keep the existing codes
`E_SCRIPT_DUPLICATE_ANCHOR`, `E_SCRIPT_ANCHOR_CUE` and
`E_SCRIPT_ORPHAN_ANCHOR` and their order.

The package declares a `[native]` requirement on the `downstage` module, whose
pure parse/validate/projection functions run without host I/O; file and network
I/O remain in the CLI/import layer. Missing or mismatched native modules fail
closed. `.ds` script assets in show graphs and score binding against prepared
script assets are deferred to a later milestone.
