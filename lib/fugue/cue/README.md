# Fugue cue package

`cue::Cue` and `cue::CueList` describe finite cue documents. `cue::Player`
supports a manual `go` event, auto-follow offsets, repeated GO as a
last-start-wins retrigger and an explicit `cancel` event. Completed effects
cannot be undone.

Use `import cue;` and then `cue::Player { go: go; cancel: cancel; cues: [...] };`.
