import fs from 'node:fs';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import {loadExampleCode, parseExampleCodeMeta} from '../plugins/remark-example-code.mjs';

const siteDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const repoRoot = path.dirname(siteDir);
const docsDir = path.join(siteDir, 'docs');

function* walkDocs(directory) {
  for (const entry of fs.readdirSync(directory, {withFileTypes: true})) {
    const absolute = path.join(directory, entry.name);
    if (entry.isDirectory()) {
      yield* walkDocs(absolute);
    } else if (entry.isFile() && /\.(md|mdx)$/.test(entry.name)) {
      yield absolute;
    }
  }
}

function* fencedCodeInfo(source) {
  const lines = source.replace(/\r\n?/g, '\n').split('\n');
  let open = null;

  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    if (!open) {
      const opening = line.match(/^\s*(`{3,}|~{3,})(.*)$/);
      if (opening) {
        open = {marker: opening[1][0], length: opening[1].length};
        yield {info: opening[2].trim(), line: index + 1};
      }
      continue;
    }

    const closing = line.match(/^\s*(`{3,}|~{3,})\s*$/);
    if (
      closing &&
      closing[1][0] === open.marker &&
      closing[1].length >= open.length
    ) {
      open = null;
    }
  }
}

const docs = [...walkDocs(docsDir)].sort();
const referencedFiles = new Set();
let snippetCount = 0;
const errors = [];

for (const doc of docs) {
  const source = fs.readFileSync(doc, 'utf8');
  const relativeDoc = path.relative(siteDir, doc).split(path.sep).join('/');

  for (const {info, line} of fencedCodeInfo(source)) {
    try {
      const options = parseExampleCodeMeta(info);
      if (!options) {
        continue;
      }
      const loaded = loadExampleCode(repoRoot, options);
      referencedFiles.add(loaded.relativePath);
      snippetCount += 1;
    } catch (error) {
      errors.push(`${relativeDoc}:${line}: ${error.message}`);
    }
  }
}

if (errors.length > 0) {
  console.error('Example code blocks invalid:');
  for (const error of errors) {
    console.error(`  - ${error}`);
  }
  process.exit(1);
}

console.log(
  `Verified ${snippetCount} example code block${snippetCount === 1 ? '' : 's'} across ${docs.length} docs (${referencedFiles.size} source file${referencedFiles.size === 1 ? '' : 's'}).`,
);
