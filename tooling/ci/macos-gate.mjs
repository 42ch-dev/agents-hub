#!/usr/bin/env node
// Fail-closed macOS relevance gate for a pull request.
//
//   node tooling/ci/macos-gate.mjs BASE_SHA HEAD_SHA
//
// Prints `true` when the macOS lane must run and `false` when it may be
// skipped. The workflow runs the copy the BASE commit carries, never the head's
// copy, so the judged change cannot narrow its own lane. The head commit is
// only input data to `git merge-base`/`git diff`.
//
// Every uncertainty — usage, missing or invalid SHA, Git failure, missing
// commit, empty diff — prints `true` and exits 0. A broken detector can never
// turn into a skip.
import { spawnSync } from 'node:child_process';

// The approved manifest/workflow/tooling surfaces and the whole agents-hub
// library, which the macOS lane compiles and tests. A change anywhere else
// cannot alter macOS-specific behavior.
const RELEVANT_FILES = new Set([
  '.github/workflows/ci.yml',
  'Cargo.lock',
  'Cargo.toml',
  'crates/agents-hub/Cargo.toml',
  'crates/agents-hub/harnesses.json',
]);
const RELEVANT_PREFIXES = ['crates/agents-hub/src/', 'tooling/ci/'];
const MAX_OUTPUT = 64 * 1024 * 1024;

export const isRelevant = (path) =>
  RELEVANT_FILES.has(path) || RELEVANT_PREFIXES.some((prefix) => path.startsWith(prefix));

function git(args) {
  const result = spawnSync('git', args, { encoding: 'utf8', maxBuffer: MAX_OUTPUT });
  if (result.error) throw new Error(`cannot run git: ${result.error.message}`);
  // Status before output: a partial list from a failed `git diff` must never be
  // read as the changed-file set.
  if (result.status !== 0) {
    throw new Error(`git ${args.join(' ')} failed: ${(result.stderr ?? '').trim()}`);
  }
  return result.stdout;
}

function hasCommit(sha) {
  const result = spawnSync('git', ['cat-file', '-e', `${sha}^{commit}`], { encoding: 'utf8' });
  return result.status === 0;
}

function classify(argv) {
  const [base, head, ...extra] = argv;
  if (!base || !head || extra.length > 0) {
    throw new Error('usage: node tooling/ci/macos-gate.mjs BASE_SHA HEAD_SHA');
  }
  if (!/^[0-9a-f]{40}$/i.test(base) || !/^[0-9a-f]{40}$/i.test(head)) {
    throw new Error('base and head must be full commit SHAs');
  }
  git(['cat-file', '-e', `${base}^{commit}`]);
  // A fork pull request's head commit is not in the base clone; fetch it by
  // SHA. If it is still absent, the checks below throw and fail closed.
  if (!hasCommit(head)) {
    spawnSync('git', ['fetch', '--quiet', '--no-tags', 'origin', head], { encoding: 'utf8' });
  }
  git(['cat-file', '-e', `${head}^{commit}`]);
  const mergeBase = git(['merge-base', base, head]).split('\n')[0].trim();
  if (mergeBase === '') throw new Error(`no merge base for ${base} and ${head}`);
  const paths = git(['diff', '--name-only', '--no-renames', '-z', mergeBase, head])
    .split('\0')
    .filter((path) => path !== '');
  // An empty change proves nothing: run macOS rather than skip.
  if (paths.length === 0) throw new Error('empty change');
  return paths.some(isRelevant);
}

try {
  process.stdout.write(`${classify(process.argv.slice(2))}\n`);
} catch (error) {
  process.stderr.write(`macos-gate: ${error.message}; running macOS\n`);
  process.stdout.write('true\n');
}
