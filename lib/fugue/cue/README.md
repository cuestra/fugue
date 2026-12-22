# Fugue cue package

`cue::Cue` and `cue::CueList` describe finite cue documents. `cue::Player`
supports interactive transport: `go` fires the selected cue and advances,
`next` and `back` move selection, `jump` selects by stable ID, and `cancel`
clears pending auto-follow actions without undoing committed effects or
changing selection. Selection clamps at both ends; a `go` with no selected cue
does nothing.

Set `auto_follow: true` to schedule the following cue at that following cue's
`at` delay after a GO. Manual navigation cancels pending auto-follow first, so
the last command wins. Completed effects cannot be undone.

Use `import cue;` and then `cue::Player { go: go; next: next; back: back;
jump: jump; cancel: cancel; auto_follow: false; cues: [...] };`.
