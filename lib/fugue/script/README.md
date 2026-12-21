# Fugue script package

`script::Element`, `script::Script`, `script::Anchor`, `script::Annotation` and
`script::Score` describe normalized script and score data. An anchor points at
a stable element ID and a typed cue ID; annotations stay separate from the
imported text. Fountain import and revision reconciliation live in the native
`fugue-script` crate.
