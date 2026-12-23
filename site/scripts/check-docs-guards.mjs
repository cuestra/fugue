import {spawnSync} from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import {fileURLToPath} from 'node:url';

const siteDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const repoRoot = path.dirname(siteDir);
const tempSite = fs.mkdtempSync(path.join(repoRoot, '.docs-guard-'));

function run(command, args, cwd) {
  const result = spawnSync(command, args, {
    cwd,
    encoding: 'utf8',
    env: process.env,
  });
  if (result.error) {
    throw new Error(`failed to run ${command}: ${result.error.message}`);
  }
  return result;
}

function outputOf(result) {
  return `${result.stdout ?? ''}${result.stderr ?? ''}`.trim();
}

function copySite() {
  for (const entry of fs.readdirSync(siteDir)) {
    if (['node_modules', 'build', '.docusaurus'].includes(entry)) {
      continue;
    }
    fs.cpSync(path.join(siteDir, entry), path.join(tempSite, entry), {
      recursive: true,
    });
  }
  fs.symlinkSync(
    path.join(siteDir, 'node_modules'),
    path.join(tempSite, 'node_modules'),
    process.platform === 'win32' ? 'junction' : 'dir',
  );
}

let failed = false;

try {
  copySite();

  const brokenExample = path.join(
    tempSite,
    'docs',
    'reference',
    'guard-broken-example.md',
  );
  fs.writeFileSync(
    brokenExample,
    [
      '---',
      'title: Guard broken example',
      '---',
      '',
      '```fugue file="examples/__docs_guard_missing__.fugue"',
      '```',
      '',
      '```fugue file="examples/tutorial/presence-thunder/presence_thunder.fugue" lines="9999-10000"',
      '```',
      '',
    ].join('\n'),
  );

  const snippetResult = run(
    process.execPath,
    [path.join(tempSite, 'scripts', 'check-snippets.mjs')],
    tempSite,
  );
  const snippetOutput = outputOf(snippetResult);
  if (snippetResult.status === 0) {
    throw new Error(
      'check:snippets unexpectedly passed with a missing file and invalid line range',
    );
  }
  if (
    !snippetOutput.includes('__docs_guard_missing__.fugue') ||
    !snippetOutput.includes('outside examples/tutorial/presence-thunder/presence_thunder.fugue')
  ) {
    throw new Error(
      `check:snippets did not report both the missing file and bad line range:\n${snippetOutput}`,
    );
  }
  console.log(
    'Guard OK: a missing embedded example and an invalid line range fail check:snippets.',
  );

  fs.rmSync(brokenExample);

  const baselineCommandsResult = run(
    process.execPath,
    [path.join(tempSite, 'scripts', 'check-docs-commands.mjs')],
    tempSite,
  );
  if (baselineCommandsResult.status !== 0) {
    throw new Error(
      `check:commands failed on the unmodified docs:\n${outputOf(baselineCommandsResult)}`,
    );
  }

  const legacyCommand = path.join(
    tempSite,
    'docs',
    'reference',
    'guard-legacy-command.md',
  );
  fs.writeFileSync(
    legacyCommand,
    [
      '---',
      'title: Guard legacy command',
      '---',
      '',
      '```sh',
      'cargo run -q -p fugue-cli --bin fugue -- check show.fugue',
      '```',
      '',
    ].join('\n'),
  );

  const commandsResult = run(
    process.execPath,
    [path.join(tempSite, 'scripts', 'check-docs-commands.mjs')],
    tempSite,
  );
  const commandsOutput = outputOf(commandsResult);
  if (commandsResult.status === 0) {
    throw new Error('check:commands unexpectedly passed with a legacy fugue-cli command');
  }
  if (
    !commandsOutput.includes('guard-legacy-command.md:6') ||
    !commandsOutput.includes('legacy fugue-cli command')
  ) {
    throw new Error(
      `check:commands did not report the legacy command:\n${commandsOutput}`,
    );
  }
  console.log(
    'Guard OK: legacy fugue-cli and cargo run commands in public docs fail check:commands.',
  );

  fs.rmSync(legacyCommand);

  const brokenLink = path.join(
    tempSite,
    'docs',
    'reference',
    'guard-broken-link.md',
  );
  fs.writeFileSync(
    brokenLink,
    [
      '---',
      'title: Guard broken link',
      '---',
      '',
      '[missing page](/reference/__docs_guard_missing__/)',
      '',
    ].join('\n'),
  );

  const pnpm = process.platform === 'win32' ? 'pnpm.cmd' : 'pnpm';
  const buildResult = run(pnpm, ['exec', 'docusaurus', 'build'], tempSite);
  const buildOutput = outputOf(buildResult);
  if (buildResult.status === 0) {
    throw new Error(
      'Docusaurus build unexpectedly passed with a broken internal link',
    );
  }
  if (!/broken links/i.test(buildOutput)) {
    throw new Error(
      `Docusaurus build failed without reporting a broken link:\n${buildOutput}`,
    );
  }
  const configSource = fs.readFileSync(
    path.join(tempSite, 'docusaurus.config.ts'),
    'utf8',
  );
  if (
    !/onBrokenLinks:\s*'throw'/.test(configSource) ||
    !/onBrokenAnchors:\s*'throw'/.test(configSource)
  ) {
    throw new Error(
      'docusaurus.config.ts must keep onBrokenLinks and onBrokenAnchors set to throw',
    );
  }
  const githubLinks = (
    configSource.match(/https:\/\/github\.com\/cuestra\/fugue/g) ?? []
  ).length;
  if (
    githubLinks < 3 ||
    !/editUrl:\s*'https:\/\/github\.com\/cuestra\/fugue\/edit\/main\/site\/'/.test(
      configSource,
    )
  ) {
    throw new Error(
      'docusaurus.config.ts must link the navbar and footer to GitHub and keep docs editUrl enabled',
    );
  }
  console.log(
    'Guard OK: a broken internal link fails the Docusaurus build; link, anchor and GitHub config checks stay active.',
  );
} catch (error) {
  failed = true;
  console.error(`Docs guard check failed: ${error.message}`);
} finally {
  fs.rmSync(tempSite, {recursive: true, force: true});
}

process.exit(failed ? 1 : 0);
