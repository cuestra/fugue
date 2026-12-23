# EPUB fixture

`sample.epub` is a hand-written EPUB 3 file used by the import tests. It
contains:

* `mimetype`
* `META-INF/container.xml`
* `OEBPS/content.opf` with title, author, language, a nav item and one chapter
* `OEBPS/nav.xhtml`
* `OEBPS/chapter1.xhtml` with cast, act, scene, dialogue, verse, a direction and
  a song

The text is the same original sample as `../gutenberg/sample.html` and
`../gutenberg/sample.txt`. It is not a downloaded Project Gutenberg ebook.
