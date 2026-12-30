// The drift guard is exercised through its CLI against repository fixtures:
// one clean pass, one failed-closed case per axis (A1, A3-A6), and a live run
// against the checkout.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import {
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

import { stripTomlComment } from './docs-drift.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(HERE, '..', '..');
const SCRIPT = join(HERE, 'docs-drift.mjs');

const FIXTURE_FILES = [
  'Cargo.toml',
  'CHANGELOG.md',
  'README.md',
  'README.zh-CN.md',
  'LICENSE',
  'NOTICE',
  'apps/workbench/README.md',
  'crates/agents-hub/harnesses.json',
  'crates/agents-hub/Cargo.toml',
  'crates/agents-hub/README.md',
  'crates/agents-hub-nshm/Cargo.toml',
  'crates/agents-hub-nshm/README.md',
  'crates/agents-hub-cli/README.md',
  'scripts/real-binary-matrix.json',
];

function copyFixtureFile(root, relPath) {
  const source = join(REPO_ROOT, relPath);
  if (!existsSync(source)) return;
  const destination = join(root, relPath);
  mkdirSync(dirname(destination), { recursive: true });
  copyFileSync(source, destination);
}

function makeFixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'docs-drift-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const relPath of FIXTURE_FILES) copyFixtureFile(root, relPath);
  cpSync(join(REPO_ROOT, 'docs'), join(root, 'docs'), { recursive: true });
  const examplesDir = join(REPO_ROOT, 'examples');
  for (const name of readdirSync(examplesDir)) {
    copyFixtureFile(root, join('examples', name, 'README.md'));
  }
  return root;
}

function runDrift(root) {
  return spawnSync(process.execPath, [SCRIPT, '--root', root], { encoding: 'utf8' });
}

function mutate(root, relPath, transform) {
  const file = join(root, relPath);
  const before = readFileSync(file, 'utf8');
  const after = transform(before);
  assert.notEqual(after, before, `mutation did not change ${relPath}`);
  writeFileSync(file, after);
}

function assertFailsOn(result, axis) {
  assert.equal(
    result.status,
    1,
    `expected exit 1; stdout=${JSON.stringify(result.stdout)} stderr=${JSON.stringify(result.stderr)}`,
  );
  assert.match(result.stdout, new RegExp(`^FAIL ${axis}: `, 'm'));
}

function runSubtests(t, cases, run) {
  return Promise.all(cases.map((entry) => t.test(entry[0], (subtest) => run(subtest, ...entry.slice(1)))));
}

function workspaceVersion(root) {
  return readFileSync(join(root, 'Cargo.toml'), 'utf8').match(
    /\[workspace\.package\][\s\S]*?^version = "([^"]+)"/m,
  )[1];
}

function mutateJson(root, relPath, transform) {
  mutate(root, relPath, (text) => {
    const value = JSON.parse(text);
    transform(value);
    return `${JSON.stringify(value, null, 2)}\n`;
  });
}

test('a clean fixture passes', (t) => {
  const root = makeFixture(t);
  const result = runDrift(root);
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.match(result.stdout, /^docs-drift: ok /);
});

test('the repository checkout passes from any working directory', () => {
  const result = spawnSync(process.execPath, [SCRIPT], {
    cwd: tmpdir(),
    encoding: 'utf8',
  });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.match(result.stdout, /^docs-drift: ok /);
  assert.equal(result.stdout.trim().split('\n').length, 1);
});

test('stripTomlComment handles escaped quotes, backslashes, and single-quoted strings', () => {
  assert.equal(stripTomlComment('a = "x\\"#y" # real'), 'a = "x\\"#y" ');
  assert.equal(stripTomlComment('a = "C:\\\\" # real'), 'a = "C:\\\\" ');
  assert.equal(stripTomlComment("a = 'x#y' # real"), "a = 'x#y' ");
  assert.equal(stripTomlComment('# whole line'), '');
});

test('usage errors exit 2 without a summary', () => {
  for (const args of [['--unknown'], ['--root']]) {
    const result = spawnSync(process.execPath, [SCRIPT, ...args], { encoding: 'utf8' });
    assert.equal(result.status, 2);
    assert.equal(result.stdout, '');
    assert.match(result.stderr, /usage/);
  }
});

test('A1 fails when the harness table drifts from harnesses.json', (t) => {
  const root = makeFixture(t);
  mutate(root, 'docs/supported-harnesses.md', (text) =>
    text.replace(
      '| `codex` | `codex` | — |',
      '| `codex` | `codex-old` | — |',
    ),
  );
  assertFailsOn(runDrift(root), 'A1');
});

test('A1 fails when the manifest gains an unlisted harness', (t) => {
  const root = makeFixture(t);
  mutateJson(root, 'crates/agents-hub/harnesses.json', (manifest) => {
    manifest.entries.push({
      id: 'new-harness',
      command: 'new-harness',
      bindings: [{ id: 'agentic', profiles: ['agentic'], transport: { acp: { args: ['acp'] } } }],
    });
  });
  assertFailsOn(runDrift(root), 'A1');
});

test('A1 fails when manifest v2 bindings or catalog references are invalid', async (t) => {
  await runSubtests(
    t,
    [
      ['unsupported manifest version', (m) => { m.version = 1; }],
      ['unknown catalog binding', (m) => { m.entries.find((e) => e.id === 'codex').catalog.binding = 'missing'; }],
      ['empty bindings', (m) => { m.entries.find((e) => e.id === 'claude').bindings = []; }],
      ['duplicate binding id', (m) => { const o = m.entries.find((e) => e.id === 'omp'); o.bindings[1].id = o.bindings[0].id; }],
      ['duplicate profile within a single binding', (m) => { m.entries.find((e) => e.id === 'omp').bindings[1].profiles.push('pure_reasoning'); }],
    ],
    (subtest, transform) => {
      const root = makeFixture(subtest);
      mutateJson(root, 'crates/agents-hub/harnesses.json', transform);
      assertFailsOn(runDrift(root), 'A1');
    },
  );
  await t.test('cross-binding duplicate profile passes A1 when docs match', (subtest) => {
    const root = makeFixture(subtest);
    mutateJson(root, 'crates/agents-hub/harnesses.json', (manifest) => {
      manifest.entries.find((e) => e.id === 'dsh').bindings = [
        { id: 'agentic', profiles: ['agentic'], transport: { native_sdk: { sdk: 'dsh' } } },
        { id: 'acp', profiles: ['agentic'], transport: { acp: { args: ['--profile', 'acp'] } } },
      ];
    });
    const result = runDrift(root);
    assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
  });
});

test('A3 fails when MSRV, features or nsh-core drift', async (t) => {
  await runSubtests(
    t,
    [
      ['MSRV', 'Cargo.toml', (text) => text.replace(/rust-version\s*=\s*"[^"]+"/, 'rust-version = "1098.0"')],
      ['agents-hub features', 'crates/agents-hub/Cargo.toml', (text) => text.replace('pi-rpc = []\n', '')],
      ['nsh-core version', 'crates/agents-hub-nshm/Cargo.toml', (text) => text.replace(/nsh-core\s*=\s*"[^"]+"/, 'nsh-core = "1099.0"')],
    ],
    (subtest, file, transform) => {
      const root = makeFixture(subtest);
      mutate(root, file, transform);
      assertFailsOn(runDrift(root), 'A3');
    },
  );
});

test('A3 requires explicit MSRV rows when crate manifests diverge', (t) => {
  const root = makeFixture(t);
  const workspaceMsrv = readFileSync(join(root, 'Cargo.toml'), 'utf8').match(
    /rust-version\s*=\s*"([^"]+)"/,
  )[1];
  mutate(root, 'docs/hosts-and-platforms.md', (text) =>
    text.replace(
      /^\| agents-hub MSRV \(rust-version\) \|.*\n\| agents-hub-nshm MSRV \(rust-version\) \|.*$/m,
      `| MSRV (rust-version) | \`${workspaceMsrv}\` |`,
    ),
  );
  mutate(root, 'crates/agents-hub/Cargo.toml', (text) =>
    text.replace(/rust-version\s*=\s*"[^"]+"/, 'rust-version = "1099.9"'),
  );
  const undocumented = runDrift(root);
  assertFailsOn(undocumented, 'A3');
  assert.match(undocumented.stdout, /per-crate MSRVs differ/);

  mutate(root, 'docs/hosts-and-platforms.md', (text) =>
    text.replace(
      /^\| MSRV \(rust-version\) \| `[^`]+` \|$/m,
      `| agents-hub MSRV (rust-version) | \`1099.9\` |\n| agents-hub-nshm MSRV (rust-version) | \`${workspaceMsrv}\` |`,
    ),
  );
  const documented = runDrift(root);
  assert.equal(documented.status, 0, documented.stdout + documented.stderr);
});

test('A3 requires explicit default-feature rows when crate defaults diverge', (t) => {
  const root = makeFixture(t);
  mutate(root, 'docs/hosts-and-platforms.md', (text) =>
    text.replace(/^\| agents-hub-nshm default features \|.*\n/m, ''),
  );
  mutate(root, 'crates/agents-hub-nshm/Cargo.toml', (text) =>
    text.replace('default = []', 'default = ["acp"]'),
  );
  const undocumented = runDrift(root);
  assertFailsOn(undocumented, 'A3');
  assert.match(undocumented.stdout, /per-crate default features differ/);

  mutate(root, 'docs/hosts-and-platforms.md', (text) =>
    text.replace(
      /^(\| agents-hub default features \| .*)$/m,
      '$1\n| agents-hub-nshm default features | `acp` |',
    ),
  );
  const documented = runDrift(root);
  assert.equal(documented.status, 0, documented.stdout + documented.stderr);
});

test('A3 tracks the NSHM all-drivers default contract', (t) => {
  const root = makeFixture(t);
  mutate(root, 'crates/agents-hub-nshm/Cargo.toml', (text) =>
    text.replace('default = []', 'default = ["all-drivers"]'),
  );
  assertFailsOn(runDrift(root), 'A3');
  mutate(root, 'docs/hosts-and-platforms.md', (text) =>
    text.replace(
      /^\| agents-hub-nshm default features \| `none` \|$/m,
      '| agents-hub-nshm default features | `all-drivers` |',
    ),
  );
  const documented = runDrift(root);
  assert.equal(documented.status, 0, documented.stdout + documented.stderr);

  mutate(root, 'docs/hosts-and-platforms.md', (text) =>
    text.replace(/^(\| agents-hub-nshm features \|.*), `all-drivers` \|$/m, '$1 |'),
  );
  assertFailsOn(runDrift(root), 'A3');
});

test('A4 fails when matrix entries drift from the manifest', (t) =>
  runSubtests(
    t,
    [
      ['missing entry', (m) => { m.runtimes = m.runtimes.filter((r) => r.entry !== 'claude'); }],
      ['command mismatch', (m) => { m.runtimes.find((r) => r.entry === 'claude').command = 'claude-old'; }],
      ['duplicate entry', (m) => { m.runtimes.push({ ...m.runtimes[0] }); }],
    ],
    (subtest, transform) => {
      const root = makeFixture(subtest);
      mutateJson(root, 'scripts/real-binary-matrix.json', transform);
      assertFailsOn(runDrift(root), 'A4');
    },
  ));

test('A5 fails on broken, forbidden, escaping or crate-relative links', (t) =>
  runSubtests(
    t,
    [
      ['broken local link', 'README.md', '\n[missing](docs/missing.md)\n', /broken local link/],
      ['forbidden .agents target', 'README.md', '\n[internal](.agents/specs/thing.md)\n', /forbidden link target/],
      ['escaping link', 'README.md', '\n[outside](../../../outside.md)\n', /link escapes repository root/],
      ['relative crate README link', 'crates/agents-hub/README.md', '\n[quickstart](docs/quickstart-rust.md)\n', /relative Markdown link not allowed in crate README/],
      ['relative NSHM crate README link', 'crates/agents-hub-nshm/README.md', '\n[quickstart](docs/quickstart-nshm.md)\n', /relative Markdown link not allowed in crate README/],
      ['relative CLI crate README link', 'crates/agents-hub-cli/README.md', '\n[quickstart](docs/cli.md)\n', /relative Markdown link not allowed in crate README/],
      ['broken link in example README', 'examples/mind-viewer-pure-reasoning/README.md', '\n[missing](missing.md)\n', /broken local link/],
      ['forbidden link in example README', 'examples/mind-viewer-pure-reasoning/README.md', '\n[internal](../../.agents/specs/thing.md)\n', /forbidden link target/],
    ],
    (subtest, file, suffix, pattern) => {
      const root = makeFixture(subtest);
      mutate(root, file, (text) => `${text}${suffix}`);
      const result = runDrift(root);
      assertFailsOn(result, 'A5');
      assert.match(result.stdout, pattern);
    },
  ));

test('A5 parses multiline Markdown links with source line numbers', (t) =>
  runSubtests(
    t,
    [
      ['broken multiline link', 'quickstart-missing.md', /broken local link/],
      ['forbidden multiline link', '../.agents/specs/thing.md', /forbidden link target/],
    ],
    (subtest, replacement, pattern) => {
      const root = makeFixture(subtest);
      const before = readFileSync(join(root, 'docs/supported-harnesses.md'), 'utf8');
      const line = before.slice(0, before.indexOf('[Native Shell')).split('\n').length;
      mutate(root, 'docs/supported-harnesses.md', (text) =>
        text.replace('quickstart-nshm.md', replacement),
      );
      const result = runDrift(root);
      assertFailsOn(result, 'A5');
      assert.match(result.stdout, pattern);
      assert.match(result.stdout, new RegExp(`docs/supported-harnesses\\.md:${line}: `));
    },
  ));

test('A5 ignores inline code spans, longer fences, and accepts parenthesized URLs', (t) => {
  const root = makeFixture(t);
  writeFileSync(join(root, 'docs/local(1).md'), '# local\n');
  mutate(root, 'README.md', (text) =>
    [
      text,
      '',
      '`[inline code](docs/missing.md)`',
      '',
      '````md',
      '```',
      '[fenced code](docs/missing.md)',
      '```',
      '````',
      '',
      '[parenthesized](docs/local(1).md)',
      '',
    ].join('\n'),
  );
  const result = runDrift(root);
  assert.equal(result.status, 0, result.stdout + result.stderr);
});

test('A6 rejects the workspace version literal and v-prefixed form in public docs', (t) => {
  const version = workspaceVersion(REPO_ROOT);
  const files = [
    ['root README', 'README.md'],
    ['crate README', 'crates/agents-hub/README.md'],
    ['NSHM crate README', 'crates/agents-hub-nshm/README.md'],
    ['CLI crate README', 'crates/agents-hub-cli/README.md'],
    ['Workbench README', 'apps/workbench/README.md'],
  ];
  const forms = [
    ['exact literal', `\nRelease ${version}.\n`],
    ['v-prefixed literal', `\nTag v${version}.\n`],
  ];
  return runSubtests(
    t,
    files.flatMap(([label, file]) => forms.map(([form, suffix]) => [`${label} ${form}`, file, suffix])),
    (subtest, file, suffix) => {
      const root = makeFixture(subtest);
      mutate(root, file, (text) => `${text}${suffix}`);
      assertFailsOn(runDrift(root), 'A6');
    },
  );
});

test('A6 ignores dotted extensions around the workspace version', (t) => {
  const root = makeFixture(t);
  const version = workspaceVersion(root);
  mutate(root, 'README.md', (text) => `${text}\nBuild 1.${version}.\nPatch ${version}.1.\n`);
  const result = runDrift(root);
  assert.equal(result.status, 0, result.stdout + result.stderr);
});

test('A6 fails on internal-path or issue-id references in public docs', (t) =>
  runSubtests(
    t,
    [
      ['.agents reference', 'docs/quickstart-rust.md', '\nInternal notes: .agents/specs/thing.md\n'],
      ['.mstar reference', 'docs/hosts-and-platforms.md', '\nPlan: .mstar/plans/example.md\n'],
      ['issue-shaped id', 'README.md', '\nTracking I-000123.\n'],
      ['example README issue id', 'examples/mind-viewer-pure-reasoning/README.md', '\nWaiver I-123456.\n'],
    ],
    (subtest, file, suffix) => {
      const root = makeFixture(subtest);
      mutate(root, file, (text) => `${text}${suffix}`);
      assertFailsOn(runDrift(root), 'A6');
    },
  ));
