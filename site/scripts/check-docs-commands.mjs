import fs from 'node:fs';
import path from 'node:path';
import {fileURLToPath} from 'node:url';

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

function toPosix(value) {
  return value.split(path.sep).join('/');
}

const publicGuides = [
  path.join(repoRoot, 'README.md'),
  path.join(repoRoot, 'examples', 'README.md'),
  path.join(repoRoot, 'examples', 'tutorial', 'presence-thunder', 'README.md'),
  path.join(repoRoot, 'docs', 'CLI.md'),
  path.join(repoRoot, 'editors', 'vscode', 'README.md'),
];

const docs = [...walkDocs(docsDir)].sort();
const errors = [];

// Public site pages show only the installed `fugue` CLI in runnable commands.
// Contributor source-build commands belong in README.md/site/README.md or in
// explanatory prose, never inside a runnable code block.
for (const doc of docs) {
  const relative = toPosix(path.relative(repoRoot, doc));
  const lines = fs.readFileSync(doc, 'utf8').replace(/\r\n?/g, '\n').split('\n');
  let fence = null;

  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    const opening = line.match(/^\s*(`{3,}|~{3,})/);
    if (fence === null && opening) {
      fence = {marker: opening[1][0], length: opening[1].length};
      continue;
    }
    const closing = line.match(/^\s*(`{3,}|~{3,})\s*$/);
    if (
      fence !== null &&
      closing &&
      closing[1][0] === fence.marker &&
      closing[1].length >= fence.length
    ) {
      fence = null;
      continue;
    }

    const location = `${relative}:${index + 1}`;
    if (/\bfugue-cli\b/.test(line)) {
      errors.push(`${location}: legacy fugue-cli command in public docs`);
    }
    if (fence !== null && /\bcargo\s+(?:run|build)\b/.test(line)) {
      errors.push(`${location}: cargo run/build command in a public docs code block`);
    }
    if (/No prebuilt binaries yet|Prebuilt `?fugue/i.test(line)) {
      errors.push(`${location}: obsolete prebuilt-binaries caveat`);
    }
    if (/--package-root\s+lib\b/.test(line)) {
      errors.push(`${location}: --package-root lib is unnecessary for bundled packages`);
    }
  }
}

for (const guide of publicGuides) {
  if (!fs.existsSync(guide)) {
    continue;
  }
  const relative = toPosix(path.relative(repoRoot, guide));
  const lines = fs.readFileSync(guide, 'utf8').replace(/\r\n?/g, '\n').split('\n');
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    if (/\bfugue-cli\b/.test(line)) {
      errors.push(`${relative}:${index + 1}: legacy fugue-cli command`);
    }
    if (/--package-root\s+lib\b/.test(line)) {
      errors.push(
        `${relative}:${index + 1}: --package-root lib is unnecessary for bundled packages`,
      );
    }
  }
}

if (errors.length > 0) {
  console.error('Public docs CLI commands invalid:');
  for (const error of errors) {
    console.error(`  - ${error}`);
  }
  process.exit(1);
}

console.log(
  `Verified installed-CLI commands across ${docs.length} site docs and ${publicGuides.length} public guides.`,
);
