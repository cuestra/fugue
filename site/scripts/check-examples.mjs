import {spawnSync} from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import {fileURLToPath} from 'node:url';

const siteDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const repoRoot = path.dirname(siteDir);
const fugueBinary = resolveFugueBinary();

function* walkFiles(directory, pattern) {
  for (const entry of fs.readdirSync(directory, {withFileTypes: true})) {
    const absolute = path.join(directory, entry.name);
    if (entry.isDirectory()) {
      yield* walkFiles(absolute, pattern);
    } else if (entry.isFile() && pattern.test(entry.name)) {
      yield absolute;
    }
  }
}

function findOnPath(command) {
  for (const directory of (process.env.PATH ?? '').split(path.delimiter)) {
    if (!directory) {
      continue;
    }
    const candidate = path.join(directory, command);
    try {
      fs.accessSync(candidate, fs.constants.X_OK);
      if (fs.statSync(candidate).isFile()) {
        return candidate;
      }
    } catch {
      // Keep looking.
    }
  }
  return null;
}

function resolveFugueBinary() {
  const explicit = process.argv[2] ?? process.env.FUGUE_BIN;
  if (explicit) {
    return path.resolve(explicit);
  }
  const sourceBuild = path.join(repoRoot, 'target', 'debug', 'fugue');
  if (fs.existsSync(sourceBuild)) {
    return sourceBuild;
  }
  return findOnPath('fugue');
}

function toPosix(value) {
  return value.split(path.sep).join('/');
}

function addCanonical(relativePath, sources) {
  if (path.isAbsolute(relativePath)) {
    throw new Error(`canonical example path must be relative: ${relativePath}`);
  }
  const absolute = path.resolve(repoRoot, relativePath);
  const relative = path.relative(repoRoot, absolute);
  if (!relative || relative.startsWith(`..${path.sep}`) || relative === '..') {
    throw new Error(`canonical example path escapes the repository: ${relativePath}`);
  }
  const key = toPosix(relative);
  if (!sources.has(key)) {
    sources.set(key, new Set());
  }
  return key;
}

if (!fugueBinary || !fs.existsSync(fugueBinary)) {
  console.error(
    'fugue CLI not found; install it with `cargo install fugue-lang`, build it with `cargo build -p fugue-lang --bin fugue --locked`, or set FUGUE_BIN',
  );
  process.exit(1);
}

const canonical = new Map();

for (const section of ['tutorial', 'cookbook']) {
  const sectionDir = path.join(siteDir, 'docs', section);
  for (const doc of walkFiles(sectionDir, /\.(md|mdx)$/)) {
    const source = fs.readFileSync(doc, 'utf8');
    const relativeDoc = toPosix(path.relative(repoRoot, doc));

    for (const match of source.matchAll(/\bfile="([^"]+)"/g)) {
      if (match[1].endsWith('.fugue')) {
        const key = addCanonical(match[1], canonical);
        canonical.get(key).add(relativeDoc);
      }
    }

    for (const match of source.matchAll(/examples\/[A-Za-z0-9_./-]+\.fugue/g)) {
      const key = addCanonical(match[0], canonical);
      canonical.get(key).add(relativeDoc);
    }
  }
}

// Every canonical checkpoint in the tutorial project is part of the tutorial
// surface, even if a future chapter stops linking it directly.
const tutorialProject = path.join(repoRoot, 'examples', 'tutorial', 'presence-thunder');
if (fs.existsSync(tutorialProject)) {
  for (const file of walkFiles(tutorialProject, /\.fugue$/)) {
    const key = addCanonical(toPosix(path.relative(repoRoot, file)), canonical);
    canonical.get(key).add('examples/tutorial/presence-thunder');
  }
}

if (canonical.size === 0) {
  console.error('No canonical .fugue examples were found in the tutorial or cookbook docs.');
  process.exit(1);
}

function runFugue(command, relativePath) {
  const result = spawnSync(fugueBinary, [command, relativePath], {
    cwd: repoRoot,
    encoding: 'utf8',
  });
  if (result.error) {
    throw new Error(`failed to run ${fugueBinary}: ${result.error.message}`);
  }
  return result;
}

const failures = [];
let filesWithTests = 0;

for (const relativePath of [...canonical.keys()].sort()) {
  const absolutePath = path.join(repoRoot, relativePath);
  if (!fs.existsSync(absolutePath)) {
    failures.push(`${relativePath}: file does not exist`);
    continue;
  }

  const source = fs.readFileSync(absolutePath, 'utf8');
  if (/^\s*test\s+"/m.test(source)) {
    filesWithTests += 1;
  }

  for (const command of ['check', 'test']) {
    const result = runFugue(command, relativePath);
    if (result.status !== 0) {
      const output = `${result.stdout ?? ''}${result.stderr ?? ''}`.trim();
      failures.push(
        `${relativePath}: \`fugue ${command}\` failed with exit code ${result.status}\n${output}`,
      );
    }
  }
}

if (failures.length > 0) {
  console.error('Canonical docs examples failed:');
  for (const failure of failures) {
    console.error(`\n${failure}`);
  }
  process.exit(1);
}

console.log(
  `Verified ${canonical.size} canonical examples with \`fugue check\` and \`fugue test\` (${filesWithTests} declare tests).`,
);
