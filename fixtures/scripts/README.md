# Frozen Downstage script fixtures

These fixtures are the frozen compatibility baseline for milestone 20
(Downstage script integration). They are small, redistributable Downstage 1.0
documents used by the parser, validator, importer and CLI tests. Only
hand-written text, original sample text or verified public-domain text belongs
here.

## Inventory

* `downstage/full_play.ds` — hand-written Downstage 1.0 showcase: multi-line
  metadata, cast groups and aliases, acts, scenes, dialogue with parenthetical
  and verse, inline formatting, dual dialogue, forced cue/heading, callout,
  song, comment, page break and prose notes.
* `downstage/body_only.ds` — body-only fragment with an implicit untitled play
  section.
* `downstage/prose.ds` — title, cast and prose sections with a stage direction.
* `downstage/multi_play.ds` — two top-level `#` play sections with independent
  metadata and casts; used to verify `play` context and document-order IDs.
* `downstage/diagnostics.ds` — deliberately mixed script used to freeze
  diagnostic ordering and mappings: parser error `DS002`, validator warnings
  `DS005` (unknown speaker), `DS006` (duplicate cast entry) and `DS010`
  (duplicate metadata key), and info `DS011` (empty song).
* `epub/sample.epub` — hand-written EPUB 3 fixture with OPF metadata, a nav
  document and one XHTML chapter. See `epub/README.md`.
* `gutenberg/sample.html` — original PG-style HTML sample used by the Gutenberg
  HTML importer.
* `gutenberg/sample.txt` — the same original sample as PG-style plain text; it
  reports `IMPORT_BOILERPLATE_REMOVED` with locator `gutenberg.txt`.
* `gutenberg/romeo-style.html` — original HTML shape fixture for Gutenberg
  markup patterns (contents table, cast block, self-closing anchors and
  speaker-prefixed paragraphs).
* `plays/romeo-and-juliet-excerpt.ds` — public-domain excerpt of *Romeo and
  Juliet* (lines 1–76 of the Downstage corpus file) covering title, metadata,
  cast, prologue and the opening of Act I, Scene I.

The upstream fixture sources (`downstage/`, `epub/`, `gutenberg/` and the
corpus excerpt) come from `cuestra/downstage-rs` and retain its `MIT OR
Apache-2.0` code/fixture licensing. The hand-written `multi_play.ds` and
`diagnostics.ds` fixtures are original to this repository. The Gutenberg sample
HTML, text and EPUB files are original test text, not downloaded Project
Gutenberg works.

## Public-domain excerpt provenance

`plays/romeo-and-juliet-excerpt.ds` is lines 1–76 of
`plays/shakespeare/romeo-and-juliet.ds` from `cuestra/downstage-rs`, itself
imported from Project Gutenberg ebook 1513
(<https://www.gutenberg.org/ebooks/1513>, retrieved 2026-12-02). William
Shakespeare died in 1616 and the play was first published in 1597; the text is
in the public domain in the United States. The upstream source record gives the
source EPUB SHA-256 as
`23e2cc4df17650e455b64988dd3437a33fe3622a7b675f7fa8edd3fa8b958296` and the
Downstage file SHA-256 as
`0291309e147262d1be0b56afc4cbb956b168791cb7378bbcac32df453bd93d84`.
Project Gutenberg header/footer and contents pages were removed upstream, and
cast aliases were added for unnamed roles. This repository is not affiliated
with or endorsed by Project Gutenberg; “Project Gutenberg” is a trademark of
the Project Gutenberg Literary Archive Foundation. Check
<https://www.gutenberg.org/policy/license> when refreshing the source.

## Contract use

The fixtures cover every failure shape required by milestone 20.1–20.5:
valid and minimal sources, multi-play context, prose-only documents, parse
errors, validator warnings/info, import reports with and without findings, and
a redistributable public-domain play. Locations are always computed from the
canonical `.ds` text (1-based line and Unicode-scalar column, exclusive end);
import locators remain provenance in the import report.
