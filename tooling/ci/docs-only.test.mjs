// The classifier is driven through the real script against throwaway Git
// repositories: real commits, real merge bases, real renames.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const HERE = dirname(fileURLToPath(import.meta.url));
const SCRIPT = join(HERE, 'docs-only.mjs');
const GATE = join(HERE, 'docs-only-gate.sh');
// The trusted classifier a fixture repository commits at its base.
const CLASSIFIER = readFileSync(SCRIPT, 'utf8');

// No dependence on the developer's global or system Git config.
const GIT_ENV = {
  GIT_CONFIG_GLOBAL: '/dev/null',
  GIT_CONFIG_SYSTEM: '/dev/null',
  GIT_CONFIG_NOSYSTEM: '1',
  GIT_AUTHOR_NAME: 'test',
  GIT_AUTHOR_EMAIL: 'test@example.invalid',
  GIT_COMMITTER_NAME: 'test',
  GIT_COMMITTER_EMAIL: 'test@example.invalid',
};

function sandbox() {
  const root = mkdtempSync(join(tmpdir(), 'docs-only-'));
  const env = { ...process.env, ...GIT_ENV };
  const git = (...args) => {
    const result = spawnSync('git', args, { cwd: root, encoding: 'utf8', env });
    assert.equal(result.status, 0, `git ${args.join(' ')}: ${result.stderr}`);
    return result.stdout.trim();
  };
  git('init', '--quiet', '--initial-branch', 'main');
  git('config', 'commit.gpgsign', 'false');
  git('config', 'tag.gpgsign', 'false');
  const write = (path, body = 'body\n') => {
    const absolute = join(root, path);
    mkdirSync(dirname(absolute), { recursive: true });
    writeFileSync(absolute, body);
  };
  const commit = (message) => {
    git('add', '--all');
    git('commit', '--quiet', '-m', message);
    return git('rev-parse', 'HEAD');
  };
  const run = (args, extraEnv = {}) =>
    spawnSync(process.execPath, [SCRIPT, ...args], {
      cwd: root,
      encoding: 'utf8',
      env: { ...env, ...extraEnv },
    });
  const runGate = (args, extraEnv = {}) =>
    spawnSync('bash', [GATE, ...args], {
      cwd: root,
      encoding: 'utf8',
      env: { ...env, ...extraEnv },
    });
  return { root, git, write, commit, run, runGate };
}

// Every case starts from a commit holding code, so only the reviewed change is
// under test.
function withCode(t) {
  const s = sandbox();
  t.after(() => rmSync(s.root, { recursive: true, force: true }));
  s.write('crates/lib.rs', 'pub fn a() {}\n');
  const base = s.commit('base');
  return { ...s, base };
}

function assertClassification(result, expected, label) {
  assert.equal(result.status, 0, label ? `${label}: ${result.stderr}` : result.stderr);
  assert.equal(result.stdout, `${expected}\n`, label);
}

function assertFailsClosed(result, pattern) {
  assert.notEqual(result.status, 0);
  assert.equal(result.stdout, '');
  if (pattern) assert.match(result.stderr, pattern);
}

test('a change confined to documentation is true', (t) => {
  const s = withCode(t);
  for (const path of [
    'README.md',
    'README.zh-CN.md',
    '.agents/specs/thing.md',
    'docs/guide.md',
    'LICENSE',
    'NOTICE',
  ]) {
    s.write(path);
  }
  for (const path of ['.agents/.gitkeep', '.agents/specs/.gitkeep', 'docs/.gitkeep']) {
    s.write(path, '');
  }
  assertClassification(s.run([s.base, s.commit('docs')]), 'true');
});

test('a change only to the capability matrix is not documentation', (t) => {
  const s = withCode(t);
  s.write('docs/supported-harnesses.md');
  assertClassification(s.run([s.base, s.commit('capability matrix')]), 'false');
});

test('a change with documentation and code is false', (t) => {
  const s = withCode(t);
  s.write('README.md');
  s.write('crates/lib.rs', 'pub fn b() {}\n');
  assertClassification(s.run([s.base, s.commit('docs and code')]), 'false');
});

// One representative per allowlist/denylist boundary of isDocumentation():
// non-doc suffix below each root, root .gitkeep vs nested /.gitkeep, Markdown
// outside doc roots, non-README root Markdown, and nested README* paths.
test('a non-documentation file keeps the change non-doc', async (t) => {
  const s = withCode(t);
  const paths = [
    '.agents/run.sh',
    '.gitkeep',
    'docs/assets/architecture.svg',
    'crates/agents-hub-fixtures/tests/fixtures/answer.md',
    'CONTRIBUTING.md',
    'README-fixtures/input.md',
  ];
  for (const [index, path] of paths.entries()) {
    await t.test(path, () => {
      s.git('checkout', '--quiet', '-B', `non-doc-${index}`, s.base);
      s.write('README.md');
      s.write(path, path.endsWith('.gitkeep') ? '' : 'x\n');
      assertClassification(s.run([s.base, s.commit(`non-doc ${path}`)]), 'false', path);
    });
  }
});

test('a source renamed into a documentation path is false', (t) => {
  const s = withCode(t);
  s.write('.agents/.gitkeep', '');
  s.git('mv', 'crates/lib.rs', '.agents/lib.md');
  assertClassification(s.run([s.base, s.commit('rename into docs')]), 'false');
});

test('a documentation rename is true only when it stays documentation', (t) => {
  const s = withCode(t);
  s.write('.agents/guide.md');
  const base = s.commit('docs');
  for (const [index, [destination, expected]] of [
    ['crates/guide.rs', 'false'],
    ['.agents/handbook.md', 'true'],
  ].entries()) {
    s.git('checkout', '--quiet', '-B', `rename-${index}`, base);
    s.git('mv', '.agents/guide.md', destination);
    assertClassification(s.run([base, s.commit(`rename to ${destination}`)]), expected, destination);
  }
});

test('an empty change is false', (t) => {
  const s = withCode(t);
  assertClassification(s.run([s.base, s.base]), 'false');
});

test('an unknown SHA fails without a classification', (t) => {
  const s = withCode(t);
  assertFailsClosed(s.run([s.base, '0'.repeat(40)]));
});

test('a merge base ignores what only the base side changed', (t) => {
  const s = withCode(t);
  s.git('checkout', '--quiet', '-b', 'feature');
  s.write('.agents/feature.md');
  const feature = s.commit('feature docs');
  s.git('checkout', '--quiet', 'main');
  s.write('crates/other.rs', 'pub fn c() {}\n');
  s.write('README.md');
  const baseTip = s.commit('base code and docs');
  assertClassification(s.run([baseTip, feature]), 'true');
});

test('names with spaces and newlines parse from the NUL-delimited list', (t) => {
  const s = withCode(t);
  s.write('.agents/name with space.md');
  s.write('.agents/line\nbreak.md');
  assertClassification(s.run([s.base, s.commit('odd names')]), 'true');
});

test('a Git that prints a documentation path then fails never yields true', (t) => {
  const s = withCode(t);
  s.write('.agents/guide.md');
  const head = s.commit('docs');
  const mergeBase = s.git('merge-base', s.base, head);
  const fake = join(s.root, 'fake-bin');
  mkdirSync(fake);
  writeFileSync(
    join(fake, 'git'),
    `#!/bin/sh
case "$1" in
  merge-base) printf '%s\\n' '${mergeBase}'; exit 0 ;;
  diff) printf '.agents/guide.md\\0'; exit 1 ;;
esac
exit 1
`,
    { mode: 0o755 },
  );
  // The merge base succeeded; the failure is the diff that printed a
  // documentation path first.
  assertFailsClosed(s.run([s.base, head], { PATH: fake }), /git diff .* failed/);
});

test('a missing Git fails without a classification', (t) => {
  const s = withCode(t);
  const empty = join(s.root, 'empty-bin');
  mkdirSync(empty);
  assertFailsClosed(s.run([s.base, s.base], { PATH: empty }));
});

test('no arguments is a usage error, not a classification', (t) => {
  const s = sandbox();
  t.after(() => rmSync(s.root, { recursive: true, force: true }));
  assertFailsClosed(s.run([]), /usage/);
});

// The gate is the trusted side of the judgement: it must run the classifier the
// base commit carries, because a pull request may rewrite the classifier.

function withTrustedBase(t) {
  const s = withCode(t);
  s.write('tooling/ci/docs-only.mjs', CLASSIFIER);
  return { ...s, base: s.commit('base carries the classifier') };
}

test('the gate reports a pure-documentation change as true', (t) => {
  const s = withTrustedBase(t);
  s.write('README.md');
  s.write('NOTICE', 'notice\n');
  assertClassification(s.runGate([s.base, s.commit('docs')]), 'true');
});

test('the gate runs the base classifier even when the head rewrites it', (t) => {
  const s = withTrustedBase(t);
  // A head classifier that always claims "pure docs", plus a real code change:
  // executing the head's copy would print true.
  s.write('tooling/ci/docs-only.mjs', '#!/usr/bin/env node\nconsole.log("true");\n');
  s.write('crates/lib.rs', 'pub fn b() {}\n');
  assertClassification(
    s.runGate([s.base, s.commit('head rewrites the classifier and adds code')]),
    'false',
  );
});

test('gate fails closed on missing, failing, or unexpected base classifier and unknown head', async (t) => {
  const cases = [
    ['base without classifier', null, /has no tooling\/ci\/docs-only\.mjs/],
    ['failing base classifier', '#!/usr/bin/env node\nprocess.exit(1);\n', /exited 1/],
    [
      'unexpected base classifier output',
      '#!/usr/bin/env node\nconsole.log("maybe");\n',
      /unexpected result/,
    ],
  ];
  for (const [name, classifier, pattern] of cases) {
    await t.test(name, (subtest) => {
      const s = withCode(subtest);
      if (classifier) s.write('tooling/ci/docs-only.mjs', classifier);
      const base = classifier ? s.commit(name) : s.base;
      s.write('README.md');
      assertFailsClosed(s.runGate([base, s.commit('docs')]), pattern);
    });
  }
  await t.test('head commit not in clone', (subtest) => {
    const s = withTrustedBase(subtest);
    assertFailsClosed(s.runGate([s.base, '0'.repeat(40)]), /head commit .* is not in this clone/);
  });
});
