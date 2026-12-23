import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import {
  loadExampleCode,
  parseExampleCodeMeta,
} from '../plugins/remark-example-code.mjs';

function fixture() {
  const repoRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'fugue-remark-example-'));
  const exampleDir = path.join(repoRoot, 'examples');
  fs.mkdirSync(exampleDir);
  fs.writeFileSync(
    path.join(exampleDir, 'show.fugue'),
    'line one\nline two\nline three\nline four\n',
  );
  return repoRoot;
}

test('parses file and line options from fence metadata', () => {
  assert.deepEqual(parseExampleCodeMeta(''), null);
  assert.deepEqual(
    parseExampleCodeMeta('file="examples/show.fugue"'),
    {file: 'examples/show.fugue'},
  );
  assert.deepEqual(
    parseExampleCodeMeta("title='Show' file='examples/show.fugue' lines='2-3'"),
    {file: 'examples/show.fugue', lines: '2-3'},
  );
});

test('rejects malformed snippet metadata', () => {
  assert.throws(
    () => parseExampleCodeMeta('file=examples/show.fugue'),
    /malformed `file`/,
  );
  assert.throws(
    () => parseExampleCodeMeta('file="examples/show.fugue" lines=1-2'),
    /malformed `lines`/,
  );
  assert.throws(
    () => parseExampleCodeMeta('lines="1-2"'),
    /only valid together with a `file`/,
  );
});

test('loads a complete example and selected line ranges', () => {
  const repoRoot = fixture();
  const all = loadExampleCode(repoRoot, {file: 'examples/show.fugue'});
  assert.equal(all.content, 'line one\nline two\nline three\nline four');
  assert.equal(all.label, 'examples/show.fugue');

  const range = loadExampleCode(repoRoot, {
    file: 'examples/show.fugue',
    lines: '2-3',
  });
  assert.equal(range.content, 'line two\nline three');
  assert.equal(range.label, 'examples/show.fugue:2-3');

  const list = loadExampleCode(repoRoot, {
    file: 'examples/show.fugue',
    lines: '4,1-2',
  });
  assert.equal(list.content, 'line one\nline two\nline four');
});

test('rejects paths outside the repository, missing files and bad ranges', () => {
  const repoRoot = fixture();
  assert.throws(
    () => loadExampleCode(repoRoot, {file: '../outside.fugue'}),
    /must stay inside the repository/,
  );
  assert.throws(
    () => loadExampleCode(repoRoot, {file: path.join(repoRoot, 'examples/show.fugue')}),
    /must be relative to the repository root/,
  );
  assert.throws(
    () => loadExampleCode(repoRoot, {file: 'examples/missing.fugue'}),
    /cannot read example/,
  );
  assert.throws(
    () => loadExampleCode(repoRoot, {file: 'examples/show.fugue', lines: '5'}),
    /outside examples\/show\.fugue \(1-4\)/,
  );
  assert.throws(
    () => loadExampleCode(repoRoot, {file: 'examples/show.fugue', lines: '2-1'}),
    /invalid lines range/,
  );
});
