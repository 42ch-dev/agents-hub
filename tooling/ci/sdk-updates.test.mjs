import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = join(HERE, '..', '..');

import {
  applySdkUpdate,
  checkSdkUpdates,
  compareSemver,
  isMinorSemver,
  isStableSemver,
  matchesCaretMinor,
  readLockfileVersions,
  readManifestVersions,
  rewriteManifestVersion,
  TARGET_SDKS,
} from './sdk-updates.mjs';

test('isStableSemver accepts only canonical X.Y.Z', () => {
  assert.equal(isStableSemver('0.2.4'), true);
  assert.equal(isStableSemver('2.1.353'), true);
  assert.equal(isStableSemver('5.9.0'), true);
  assert.equal(isStableSemver('01.2.3'), false);
  assert.equal(isStableSemver('1.2.3-rc.1'), false);
  assert.equal(isStableSemver('1.2.3+build.1'), false);
  assert.equal(isStableSemver('=1.2.3'), false);
  assert.equal(isStableSemver('1.2'), false);
});

test('compareSemver orders numerically across segments', () => {
  assert.equal(compareSemver('2.1.9', '2.1.10'), -1);
  assert.equal(compareSemver('2.1.349', '2.1.353'), -1);
  assert.equal(compareSemver('5.9.0', '5.9.0'), 0);
  assert.equal(compareSemver('5.10.0', '5.9.99'), 1);
  assert.throws(() => compareSemver('1.0.0-alpha.1', '1.0.0'));
});

test('rewriteManifestVersion updates inline table and preserves fields/comments/EOL', () => {
  const input = [
    '[package]',
    'name = "demo"',
    'claude-codes = "ignored-outside-deps"',
    '',
    '[dependencies]',
    'claude-codes = { version = "=2.1.349", default-features = false, features = ["async-client"], optional = true } # pinned',
    'other = "1.0.0"',
    '',
  ].join('\r\n');

  const out = rewriteManifestVersion(input, 'claude-codes', '2.1.353');
  assert.equal(out.count, 1);
  assert.deepEqual(out.previousVersions, ['=2.1.349']);
  assert.match(out.text, /\r\n/);
  assert.ok(out.text.includes('claude-codes = "ignored-outside-deps"'));
  assert.ok(
    out.text.includes(
      'claude-codes = { version = "=2.1.353", default-features = false, features = ["async-client"], optional = true } # pinned',
    ),
  );
  assert.ok(out.text.includes('other = "1.0.0"'));
});

test('rewriteManifestVersion updates string and quoted-key deps and rejects missing/non-dep entries', () => {
  const input = [
    '[target.\'cfg(unix)\'.dependencies]',
    '"deepseek-harness-sdk" = "=0.2.4"',
    '[features]',
    'dsh = ["dep:deepseek-harness-sdk"]',
    '',
  ].join('\n');

  const out = rewriteManifestVersion(input, 'deepseek-harness-sdk', '0.3.0');
  assert.equal(out.count, 1);
  assert.ok(out.text.includes('"deepseek-harness-sdk" = "=0.3.0"'));
  assert.ok(out.text.includes('dsh = ["dep:deepseek-harness-sdk"]'));

  assert.throws(
    () => rewriteManifestVersion(input, 'agent-client-protocol', '5.10.0'),
    /not found/,
  );
  assert.throws(
    () => rewriteManifestVersion(input, 'deepseek-harness-sdk', '0.3.0-rc.1'),
    /Invalid target version/,
  );
});

test('readManifestVersions parses inline tables, strings, and ignores comments', () => {
  const text = [
    '[dependencies]',
    '# agent-client-protocol = "=1.0.0"',
    'agent-client-protocol = { version = "=5.9.0", default-features = false }',
    '[dev-dependencies]',
    'claude-codes = "=2.1.349"',
    '',
  ].join('\n');

  assert.deepEqual(readManifestVersions(text, 'agent-client-protocol'), [
    { raw: '=5.9.0', version: '5.9.0' },
  ]);
  assert.deepEqual(readManifestVersions(text, 'claude-codes'), [
    { raw: '=2.1.349', version: '2.1.349' },
  ]);
});

test('caret-minor helpers and Cargo.lock parsing work for codex-codes', async () => {
  assert.equal(isMinorSemver('0.169'), true);
  assert.equal(isMinorSemver('0.169.0'), false);
  assert.equal(matchesCaretMinor('0.169', '0.169.41'), true);
  assert.equal(matchesCaretMinor('0.169', '0.170.0'), false);
  assert.equal(matchesCaretMinor('1.2', '1.5.0'), true);
  assert.equal(matchesCaretMinor('1.2', '2.0.0'), false);

  const lockSample = [
    '[[package]]',
    'name = "codex-codes"',
    'version = "0.169.36"',
    '',
    '[[package]]',
    'name = "other"',
    'version = "1.0.0"',
    '',
  ].join('\n');
  assert.deepEqual(readLockfileVersions(lockSample, 'codex-codes'), ['0.169.36']);

  const dir = mkdtempSync(join(tmpdir(), 'agents-hub-codex-test-'));
  try {
    mkdirSync(join(dir, 'crates/agents-hub'), { recursive: true });
    mkdirSync(join(dir, 'crates/agents-hub-fixtures'), { recursive: true });
    writeFileSync(
      join(dir, 'crates/agents-hub/Cargo.toml'),
      '[dependencies]\ncodex-codes = { version = "0.169", default-features = false, features = ["async-client"], optional = true }\n',
    );
    writeFileSync(
      join(dir, 'crates/agents-hub-fixtures/Cargo.toml'),
      '[dependencies]\ncodex-codes = { version = "0.169", default-features = false, features = ["async-client"] }\n',
    );
    writeFileSync(join(dir, 'Cargo.lock'), lockSample);

    const mockFetch = async () => ({
      ok: true,
      status: 200,
      async json() {
        return { crate: { max_stable_version: '0.169.41', updated_at: '2026-12-18T00:00:00Z' } };
      },
    });

    const [res] = await checkSdkUpdates({ root: dir, crate: 'codex-codes', fetchImpl: mockFetch });
    assert.equal(res.current, '0.169.36');
    assert.equal(res.latest, '0.169.41');
    assert.equal(res.updateAvailable, true);

    // In-range patch update leaves X.Y manifest untouched (Cargo.lock only).
    const patchApply = applySdkUpdate({ root: dir, crate: 'codex-codes', version: '0.169.41' });
    assert.equal(patchApply.touched.length, 0);
    assert.match(readFileSync(join(dir, 'crates/agents-hub/Cargo.toml'), 'utf8'), /"0\.169"/);

    // Out-of-range minor update bumps both manifests preserving X.Y caret style.
    const minorApply = applySdkUpdate({ root: dir, crate: 'codex-codes', version: '0.170.0' });
    assert.equal(minorApply.touched.length, 2);
    assert.match(readFileSync(join(dir, 'crates/agents-hub/Cargo.toml'), 'utf8'), /"0\.170"/);
    assert.match(readFileSync(join(dir, 'crates/agents-hub-fixtures/Cargo.toml'), 'utf8'), /"0\.170"/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('checkSdkUpdates detects newer stable versions, skips equal/older, and catches drift across manifests', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'agents-hub-sdk-test-'));
  try {
    mkdirSync(join(dir, 'crates/agents-hub'), { recursive: true });
    mkdirSync(join(dir, 'crates/agents-hub-fixtures'), { recursive: true });

    writeFileSync(
      join(dir, 'crates/agents-hub/Cargo.toml'),
      [
        '[dependencies]',
        'claude-codes = { version = "=2.1.349", default-features = false }',
        'codex-codes = { version = "0.169", default-features = false }',
        'deepseek-harness-sdk = { version = "=0.2.4", default-features = false }',
        'agent-client-protocol = { version = "=5.9.0", default-features = false }',
        '',
      ].join('\n'),
    );
    writeFileSync(
      join(dir, 'crates/agents-hub-fixtures/Cargo.toml'),
      [
        '[dependencies]',
        'codex-codes = { version = "0.169", default-features = false }',
        'agent-client-protocol = { version = "=5.9.0", features = ["stdio"] }',
        '',
      ].join('\n'),
    );
    writeFileSync(
      join(dir, 'Cargo.lock'),
      '[[package]]\nname = "codex-codes"\nversion = "0.169.36"\n',
    );

    const mockFetch = async (url) => {
      const latestMap = {
        'claude-codes': '2.1.353',
        'codex-codes': '0.169.41',
        'deepseek-harness-sdk': '0.2.4',
        'agent-client-protocol': '5.8.0',
      };
      const name = url.split('/').pop();
      return {
        ok: true,
        status: 200,
        async json() {
          return { crate: { max_stable_version: latestMap[name], updated_at: '2026-12-18T00:00:00Z' } };
        },
      };
    };

    const results = await checkSdkUpdates({ root: dir, fetchImpl: mockFetch });
    assert.equal(results.length, 4);
    assert.equal(results.find((r) => r.crate === 'claude-codes').updateAvailable, true);
    assert.equal(results.find((r) => r.crate === 'codex-codes').updateAvailable, true);
    assert.equal(results.find((r) => r.crate === 'deepseek-harness-sdk').updateAvailable, false);
    assert.equal(results.find((r) => r.crate === 'agent-client-protocol').updateAvailable, false);

    const applied = applySdkUpdate({ root: dir, crate: 'agent-client-protocol', version: '5.10.0' });
    assert.equal(applied.touched.length, 2);
    assert.match(
      readFileSync(join(dir, 'crates/agents-hub/Cargo.toml'), 'utf8'),
      /agent-client-protocol = \{ version = "=5\.10\.0"/,
    );
    assert.match(
      readFileSync(join(dir, 'crates/agents-hub-fixtures/Cargo.toml'), 'utf8'),
      /agent-client-protocol = \{ version = "=5\.10\.0"/,
    );

    writeFileSync(
      join(dir, 'crates/agents-hub-fixtures/Cargo.toml'),
      '[dependencies]\nagent-client-protocol = { version = "=5.9.0" }\n',
    );
    await assert.rejects(
      () => checkSdkUpdates({ root: dir, crate: 'agent-client-protocol', fetchImpl: mockFetch }),
      /Inconsistent versions/,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('TARGET_SDKS match current repository manifests consistently', () => {
  const lockText = readFileSync(join(ROOT, 'Cargo.lock'), 'utf8');
  for (const target of TARGET_SDKS) {
    const versions = [];
    for (const relPath of target.manifests) {
      const content = readFileSync(join(ROOT, relPath), 'utf8');
      const found = readManifestVersions(content, target.crate);
      assert.ok(found.length > 0, `${target.crate} missing in ${relPath}`);
      versions.push(...found.map((f) => f.version));
    }
    assert.equal(
      new Set(versions).size,
      1,
      `${target.crate} versions differ across manifests: ${versions.join(', ')}`,
    );
    if (target.pinStyle === 'caret-minor') {
      assert.ok(isMinorSemver(versions[0]), `${target.crate} pin is not X.Y: ${versions[0]}`);
      const lockVersions = [...new Set(readLockfileVersions(lockText, target.crate))];
      assert.equal(lockVersions.length, 1, `${target.crate} lock count unexpected: ${lockVersions.join(', ')}`);
      assert.ok(matchesCaretMinor(versions[0], lockVersions[0]), `${target.crate} lock mismatch`);
    } else {
      assert.ok(isStableSemver(versions[0]), `${target.crate} pin is not stable X.Y.Z: ${versions[0]}`);
    }
  }
});
