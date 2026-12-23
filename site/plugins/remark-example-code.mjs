import fs from 'node:fs';
import path from 'node:path';

const FILE_OPTION = /\bfile=(?:"([^"]+)"|'([^']+)')/;
const LINES_OPTION = /\blines=(?:"([^"]+)"|'([^']+)')/;
const HAS_FILE_OPTION = /\bfile=/;
const HAS_LINES_OPTION = /\blines=/;
const HAS_TITLE_OPTION = /\btitle=/;

/**
 * Parse `file="..."` and optional `lines="..."` from a fenced code block's
 * metadata. Returns null when the block is not an example transclusion.
 */
export function parseExampleCodeMeta(meta) {
  if (typeof meta !== 'string') {
    return null;
  }

  const file = meta.match(FILE_OPTION);
  const lines = meta.match(LINES_OPTION);

  if (!file) {
    if (HAS_FILE_OPTION.test(meta)) {
      throw new Error(
        'malformed `file` option; use file="examples/path/to/file.fugue"',
      );
    }
    if (lines || HAS_LINES_OPTION.test(meta)) {
      throw new Error(
        '`lines` is only valid together with a `file` option',
      );
    }
    return null;
  }

  if (HAS_LINES_OPTION.test(meta) && !lines) {
    throw new Error(
      'malformed `lines` option; use lines="10-20"',
    );
  }

  return {
    file: file[1] ?? file[2],
    ...(lines ? {lines: lines[1] ?? lines[2]} : {}),
  };
}

function selectLines(lines, spec, relativePath) {
  const selected = new Set();

  for (const token of spec.split(',')) {
    const range = token.trim().match(/^(\d+)(?:-(\d+))?$/);
    if (!range) {
      throw new Error(
        `invalid lines range \`${spec}\` for ${relativePath}; use lines="10-20"`,
      );
    }

    const start = Number(range[1]);
    const end = range[2] === undefined ? start : Number(range[2]);
    if (start < 1 || end < start) {
      throw new Error(
        `invalid lines range \`${token.trim()}\` for ${relativePath}; use lines="10-20"`,
      );
    }
    if (end > lines.length) {
      throw new Error(
        `line range \`${token.trim()}\` is outside ${relativePath} (1-${lines.length})`,
      );
    }

    for (let line = start; line <= end; line += 1) {
      selected.add(line - 1);
    }
  }

  return lines.filter((_, index) => selected.has(index));
}

/**
 * Load a repository file (or a line range from it) for a docs code block.
 * Paths are resolved from the repository root and may not escape it.
 */
export function loadExampleCode(repoRoot, {file, lines}) {
  if (path.isAbsolute(file)) {
    throw new Error(
      `example path \`${file}\` must be relative to the repository root`,
    );
  }

  const absolutePath = path.resolve(repoRoot, file);
  const relative = path.relative(repoRoot, absolutePath);

  if (
    !relative ||
    relative.startsWith(`..${path.sep}`) ||
    relative === '..' ||
    path.isAbsolute(relative)
  ) {
    throw new Error(
      `example path \`${file}\` must stay inside the repository`,
    );
  }

  const relativePath = relative.split(path.sep).join('/');
  let source;
  try {
    const stat = fs.statSync(absolutePath);
    if (!stat.isFile()) {
      throw new Error('not a file');
    }
    source = fs.readFileSync(absolutePath, 'utf8');
  } catch (error) {
    throw new Error(
      `cannot read example \`${relativePath}\`: ${error.message}`,
    );
  }

  const allLines = source.replace(/\r\n?/g, '\n').replace(/\n$/, '').split('\n');
  const content = lines
    ? selectLines(allLines, lines, relativePath)
    : allLines;

  return {
    content: content.join('\n'),
    label: lines ? `${relativePath}:${lines}` : relativePath,
    relativePath,
  };
}

function findRepoRoot(sourcePath) {
  if (!sourcePath) {
    throw new Error('cannot resolve example files without a source file path');
  }

  let directory = path.dirname(path.resolve(sourcePath));
  for (;;) {
    if (
      fs.existsSync(path.join(directory, 'docusaurus.config.ts')) ||
      fs.existsSync(path.join(directory, 'docusaurus.config.js')) ||
      fs.existsSync(path.join(directory, 'docusaurus.config.mjs'))
    ) {
      return path.dirname(directory);
    }
    const parent = path.dirname(directory);
    if (parent === directory) {
      throw new Error(`cannot find the Docusaurus site directory for ${sourcePath}`);
    }
    directory = parent;
  }
}

function visitCodeNodes(node, visitor) {
  if (!node || typeof node !== 'object') {
    return;
  }
  if (node.type === 'code') {
    visitor(node);
  }
  if (Array.isArray(node.children)) {
    for (const child of node.children) {
      visitCodeNodes(child, visitor);
    }
  }
}

/**
 * Remark plugin: replace code fences that carry `file="..."` (and optional
 * `lines="..."`) with the canonical file contents before Docusaurus renders
 * them. Adds the repository-relative path as the code block title unless the
 * fence already has an explicit `title="..."`.
 */
export default function remarkExampleCode() {
  return (tree, file) => {
    const sourcePath = file?.path;
    let repoRoot;

    visitCodeNodes(tree, (node) => {
      if (typeof node.meta !== 'string') {
        return;
      }

      const options = parseExampleCodeMeta(node.meta);
      if (!options) {
        return;
      }

      repoRoot ??= findRepoRoot(sourcePath);
      const {content, label} = loadExampleCode(repoRoot, options);

      node.value = content;
      let meta = node.meta
        .replace(FILE_OPTION, '')
        .replace(LINES_OPTION, '')
        .replace(/\s+/g, ' ')
        .trim();

      if (!HAS_TITLE_OPTION.test(meta)) {
        const title = label.replaceAll('\\', '\\\\').replaceAll('"', '\\"');
        meta = `title="${title}"${meta ? ` ${meta}` : ''}`;
      }
      node.meta = meta || undefined;
    });
  };
}
