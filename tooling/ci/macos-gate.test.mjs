// The macOS gate is driven through the real helper and the workflow's embedded
// fallback against throwaway Git repositories: real commits, merge bases and
// failures. The workflow's scheduling and aggregate semantics are asserted from
// the checked-in YAML.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { isRelevant } from './macos-gate.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = join(HERE, '..', '..');
const GATE = join(HERE, 'macos-gate.mjs');
const WORKFLOW = join(ROOT, '.github/workflows/ci.yml');
const HELPER = readFileSync(GATE, 'utf8');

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
  const root = mkdtempSync(join(tmpdir(), 'macos-gate-'));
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
  const runGate = (args, extraEnv = {}) =>
    spawnSync(process.execPath, [GATE, ...args], {
      cwd: root,
      encoding: 'utf8',
      env: { ...env, ...extraEnv },
    });
  return { root, git, write, commit, runGate };
}

function withCode(t) {
  const s = sandbox();
  t.after(() => rmSync(s.root, { recursive: true, force: true }));
  s.write('crates/lib.rs', 'pub fn a() {}\n');
  const base = s.commit('base');
  return { ...s, base };
}

function withTrustedBase(t) {
  const s = withCode(t);
  s.write('tooling/ci/macos-gate.mjs', HELPER);
  return { ...s, base: s.commit('base carries the gate') };
}

test('relevant paths run macOS', () => {
  for (const path of [
    'crates/agents-hub/src/supervise/mod.rs',
    'crates/agents-hub/Cargo.toml',
    'Cargo.toml',
    'Cargo.lock',
    '.github/workflows/ci.yml',
    'tooling/ci/affected.mjs',
  ]) {
    assert.equal(isRelevant(path), true, path);
  }
});

test('irrelevant paths skip macOS', () => {
  for (const path of [
    'crates/agents-hub/src/lib.rs',
    'crates/agents-hub-nshm/src/lib.rs',
    'apps/workbench/package.json',
    'README.md',
    '.github/workflows/sdk-updates.yml',
    'tooling/release/release.mjs',
  ]) {
    assert.equal(isRelevant(path), false, path);
  }
});

test('a relevant change runs macOS', (t) => {
  const s = withTrustedBase(t);
  s.write('crates/agents-hub/src/supervise/mod.rs');
  const head = s.commit('supervise');

  const result = s.runGate([s.base, head]);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, 'true\n');
});

test('an irrelevant code change skips macOS', (t) => {
  const s = withTrustedBase(t);
  s.write('crates/agents-hub/src/lib.rs', 'pub fn b() {}\n');
  const head = s.commit('lib');

  const result = s.runGate([s.base, head]);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, 'false\n');
});

test('a documentation change skips macOS', (t) => {
  const s = withTrustedBase(t);
  s.write('README.md');
  s.write('docs/guide.md');
  const head = s.commit('docs');

  const result = s.runGate([s.base, head]);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, 'false\n');
});

test('a missing or invalid SHA fails closed to run', (t) => {
  const s = withTrustedBase(t);
  for (const args of [
    [],
    [s.base],
    [s.base, '0'.repeat(40)],
    ['not-a-sha', s.base],
    [s.base, ''],
  ]) {
    const result = s.runGate(args);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, 'true\n', JSON.stringify(args));
  }
});

test('an empty diff fails closed to run', (t) => {
  const s = withTrustedBase(t);

  const result = s.runGate([s.base, s.base]);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, 'true\n');
});

test('a Git failure fails closed to run', (t) => {
  const s = withTrustedBase(t);
  s.write('crates/agents-hub/src/lib.rs', 'pub fn b() {}\n');
  const head = s.commit('lib');
  const fake = join(s.root, 'fake-bin');
  mkdirSync(fake);
  writeFileSync(join(fake, 'git'), '#!/bin/sh\nexit 1\n', { mode: 0o755 });

  const result = s.runGate([s.base, head], { PATH: `${fake}:${process.env.PATH}` });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, 'true\n');
});

test('a missing base helper is handled by the inline fallback', (t) => {
  const s = withCode(t);
  const workflow = readFileSync(WORKFLOW, 'utf8');
  const lines = workflow.split('\n');
  const start = lines.findIndex((line) => line.trim() === '# >>> macos-gate fallback');
  const end = lines.findIndex((line, index) => index > start && line.trim() === '# <<< macos-gate fallback');
  assert.notEqual(start, -1, 'fallback start marker missing');
  assert.notEqual(end, -1, 'fallback end marker missing');
  const dir = mkdtempSync(join(tmpdir(), 'macos-gate-fallback-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const program = join(dir, 'fallback.sh');
  writeFileSync(program, `${lines.slice(start, end + 1).join('\n')}\n`);

  // A base without the helper: fallback classifies relevant and irrelevant.
  s.write('crates/agents-hub/src/supervise/mod.rs');
  const relevant = s.commit('supervise');
  let result = spawnSync('/bin/bash', [program], {
    cwd: s.root,
    encoding: 'utf8',
    env: { ...process.env, ...GIT_ENV, BASE_SHA: s.base, HEAD_SHA: relevant },
  });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, 'true\n');

  s.git('checkout', '--quiet', '--force', s.base);
  s.write('crates/agents-hub/src/lib.rs', 'pub fn b() {}\n');
  const irrelevant = s.commit('lib');
  result = spawnSync('/bin/bash', [program], {
    cwd: s.root,
    encoding: 'utf8',
    env: { ...process.env, ...GIT_ENV, BASE_SHA: s.base, HEAD_SHA: irrelevant },
  });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, 'false\n');

  // Missing SHA, empty diff and Git failure all fail closed.
  for (const [base, head] of [
    ['', irrelevant],
    [s.base, ''],
    [s.base, s.base],
    ['0'.repeat(40), irrelevant],
  ]) {
    result = spawnSync('/bin/bash', [program], {
      cwd: s.root,
      encoding: 'utf8',
      env: { ...process.env, ...GIT_ENV, BASE_SHA: base, HEAD_SHA: head },
    });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, 'true\n', `${base} ${head}`);
  }
});

test('the workflow evaluates the gate from BASE and fails closed', () => {
  const workflow = readFileSync(WORKFLOW, 'utf8');
  assert.match(
    workflow,
    /^concurrency:\n {2}group: ci-\$\{\{ github\.workflow \}\}-\$\{\{ github\.event\.pull_request\.number \|\| github\.ref \}\}\n {2}cancel-in-progress: \$\{\{ github\.event_name == 'pull_request' \}\}$/m,
  );

  const gateStart = workflow.indexOf('\n  macos-gate:');
  const gateEnd = workflow.indexOf('\n  lint:');
  assert.ok(gateStart > 0 && gateEnd > gateStart, 'macos-gate job found');
  const gate = workflow.slice(gateStart, gateEnd);
  assert.ok(gate.includes('ref: ${{ github.event.pull_request.base.sha }}'));
  assert.ok(gate.includes('git show "${BASE_SHA}:tooling/ci/macos-gate.mjs"'));
  assert.ok(gate.includes('run-macos: ${{ steps.check.outputs.run-macos }}'));
  assert.ok(gate.includes('BASE_SHA: ${{ github.event.pull_request.base.sha }}'));
  assert.ok(gate.includes('HEAD_SHA: ${{ github.event.pull_request.head.sha }}'));
  assert.doesNotMatch(gate, /\beval\b/);

  const macosStart = workflow.indexOf('\n  macos:');
  const macos = workflow.slice(macosStart, workflow.indexOf('\n  clippy-features:'));
  assert.match(macos, /^ {4}needs: \[docs-only, macos-gate\]$/m);
  assert.ok(macos.includes("needs.macos-gate.outputs.run-macos == 'false'"));
  assert.ok(macos.includes("needs.docs-only.outputs.is-docs-only == 'true'"));
  assert.ok(macos.includes('runs-on: macos-latest'));

  const rust = workflow.slice(workflow.indexOf('\n  rust:'));
  assert.match(
    rust,
    /^ {4}needs: \[docs-only, macos-gate, lint, tests, nshm, msrv, macos, clippy-features, nsh-consumers, docs, corpus\]$/m,
  );
  assert.ok(rust.includes('MACOS_GATE_RESULT: ${{ needs.macos-gate.result }}'));
  assert.ok(rust.includes('MACOS_RUN: ${{ needs.macos-gate.outputs.run-macos }}'));
  assert.ok(
    rust.includes('if [ "$lane" = macos ] && [ "$MACOS_GATE_RESULT" = success ] && [ "$MACOS_RUN" = false ]; then'),
  );
});

test('pushes, schedules and merge queues run macOS without the PR gate', () => {
  const workflow = readFileSync(WORKFLOW, 'utf8');
  const gateStart = workflow.indexOf('\n  macos-gate:');
  const gate = workflow.slice(gateStart, workflow.indexOf('\n  lint:'));
  assert.ok(gate.includes("github.event_name == 'pull_request'"));
  // No event check in the macOS lane skips push, schedule or merge_group.
  const macosStart = workflow.indexOf('\n  macos:');
  const macos = workflow.slice(macosStart, workflow.indexOf('\n  clippy-features:'));
  assert.ok(macos.includes("github.event_name == 'pull_request' &&"));
});
