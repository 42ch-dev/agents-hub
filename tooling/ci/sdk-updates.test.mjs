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
  isCaretSemver,
  isMinorSemver,
  isStableSemver,
  matchesCaret,
  matchesCaretMinor,
  readLockfileVersions,
  readManifestVersions,
  rewriteManifestVersion,
  TARGET_SDKS,
} from './sdk-updates.mjs';

test('isStableSemver accepts only canonical X.Y.Z', () => {
  assert.equal(isStableSemver('1.0.0'), true);
  assert.equal(isStableSemver('2.3.4'), true);
  assert.equal(isStableSemver('3.4.5'), true);
  assert.equal(isStableSemver('01.2.3'), false);
  assert.equal(isStableSemver('1.2.3-rc.1'), false);
  assert.equal(isStableSemver('1.2.3+build.1'), false);
  assert.equal(isStableSemver('=1.2.3'), false);
  assert.equal(isStableSemver('1.2'), false);
});

test('compareSemver orders numerically across segments', () => {
  assert.equal(compareSemver('2.1.9', '2.1.10'), -1);
  assert.equal(compareSemver('2.3.4', '2.3.5'), -1);
  assert.equal(compareSemver('3.4.5', '3.4.5'), 0);
  assert.equal(compareSemver('99.10.0', '99.9.99'), 1);
  assert.throws(() => compareSemver('1.0.0-alpha.1', '1.0.0'));
});

test('isCaretSemver and matchesCaret follow Cargo SemVer rules for x.y.z, 0.y.z, and 0.0.z', () => {
  assert.equal(isCaretSemver('1.2.3'), true);
  assert.equal(isCaretSemver('^1.2.3'), true);
  assert.equal(isCaretSemver('=1.2.3'), false);
  assert.equal(isCaretSemver('~1.2.3'), false);
  assert.equal(isCaretSemver('1.2'), false);
  assert.equal(isCaretSemver('1.2.3-rc.1'), false);

  // x.y.z (x > 0): >=x.y.z, <(x+1).0.0
  assert.equal(matchesCaret('1.2.3', '1.2.2'), false);
  assert.equal(matchesCaret('1.2.3', '1.2.3'), true);
  assert.equal(matchesCaret('1.2.3', '1.2.9'), true);
  assert.equal(matchesCaret('1.2.3', '1.9.0'), true);
  assert.equal(matchesCaret('1.2.3', '2.0.0'), false);
  assert.equal(matchesCaret('^1.2.3', '1.4.0'), true);
  assert.equal(matchesCaret('^1.2.3', '2.0.0'), false);

  // 0.y.z (y > 0): >=0.y.z, <0.(y+1).0
  assert.equal(matchesCaret('0.4.5', '0.4.4'), false);
  assert.equal(matchesCaret('0.4.5', '0.4.5'), true);
  assert.equal(matchesCaret('0.4.5', '0.4.9'), true);
  assert.equal(matchesCaret('0.4.5', '0.5.0'), false);
  assert.equal(matchesCaret('0.4.5', '1.0.0'), false);

  // 0.0.z: ==0.0.z
  assert.equal(matchesCaret('0.0.3', '0.0.2'), false);
  assert.equal(matchesCaret('0.0.3', '0.0.3'), true);
  assert.equal(matchesCaret('0.0.3', '0.0.4'), false);
  assert.equal(matchesCaret('0.0.3', '0.1.0'), false);

  // Rejects non-caret operators
  assert.equal(matchesCaret('=1.2.3', '1.2.3'), false);
  assert.equal(matchesCaret('~1.2.3', '1.2.3'), false);
});

test('rewriteManifestVersion emits plain caret, preserves fields/comments/EOL, and never writes =', () => {
  const input = [
    '[package]',
    'name = "demo"',
    'claude-codes = "ignored-outside-deps"',
    '',
    '[dependencies]',
    'claude-codes = { version = "=1.2.3", default-features = false, features = ["async-client"], optional = true } # pinned',
    'other = "1.0.0"',
    '',
  ].join('\r\n');

  const out = rewriteManifestVersion(input, 'claude-codes', '1.2.4');
  assert.equal(out.count, 1);
  assert.deepEqual(out.previousVersions, ['=1.2.3']);
  assert.match(out.text, /\r\n/);
  assert.ok(out.text.includes('claude-codes = "ignored-outside-deps"'));
  assert.ok(
    out.text.includes(
      'claude-codes = { version = "1.2.4", default-features = false, features = ["async-client"], optional = true } # pinned',
    ),
  );
  assert.ok(out.text.includes('other = "1.0.0"'));
  assert.throws(
    () => rewriteManifestVersion(input, 'claude-codes', '1.2.4', { pinStyle: 'exact' }),
    /Unsupported pinStyle/,
  );
});

test('rewriteManifestVersion updates string and quoted-key deps and rejects missing/non-dep entries', () => {
  const input = [
    '[target.\'cfg(unix)\'.dependencies]',
    '"deepseek-harness-sdk" = "=1.0.0"',
    '[features]',
    'dsh = ["dep:deepseek-harness-sdk"]',
    '',
  ].join('\n');

  const out = rewriteManifestVersion(input, 'deepseek-harness-sdk', '1.1.0');
  assert.equal(out.count, 1);
  assert.ok(out.text.includes('"deepseek-harness-sdk" = "1.1.0"'));
  assert.ok(out.text.includes('dsh = ["dep:deepseek-harness-sdk"]'));

  assert.throws(
    () => rewriteManifestVersion(input, 'agent-client-protocol', '4.10.0'),
    /not found/,
  );
  assert.throws(
    () => rewriteManifestVersion(input, 'deepseek-harness-sdk', '1.1.0-rc.1'),
    /Invalid target version/,
  );
});

test('readManifestVersions parses inline tables, strings, and ignores comments', () => {
  const text = [
    '[dependencies]',
    '# agent-client-protocol = "=1.0.0"',
    'agent-client-protocol = { version = "=3.4.5", default-features = false }',
    '[dev-dependencies]',
    'claude-codes = "=1.2.3"',
    '',
  ].join('\n');

  assert.deepEqual(readManifestVersions(text, 'agent-client-protocol'), [
    { raw: '=3.4.5', version: '3.4.5' },
  ]);
  assert.deepEqual(readManifestVersions(text, 'claude-codes'), [
    { raw: '=1.2.3', version: '1.2.3' },
  ]);
});

test('caret-minor helpers and Cargo.lock parsing work for codex-codes', async () => {
  assert.equal(isMinorSemver('0.7'), true);
  assert.equal(isMinorSemver('0.7.0'), false);
  assert.equal(matchesCaretMinor('0.7', '0.7.5'), true);
  assert.equal(matchesCaretMinor('0.7', '0.8.0'), false);
  assert.equal(matchesCaretMinor('1.2', '1.5.0'), true);
  assert.equal(matchesCaretMinor('1.2', '2.0.0'), false);

  const lockSample = [
    '[[package]]',
    'name = "codex-codes"',
    'version = "0.7.1"',
    '',
    '[[package]]',
    'name = "other"',
    'version = "1.0.0"',
    '',
  ].join('\n');
  assert.deepEqual(readLockfileVersions(lockSample, 'codex-codes'), ['0.7.1']);

  const dir = mkdtempSync(join(tmpdir(), 'agents-hub-codex-test-'));
  try {
    mkdirSync(join(dir, 'crates/agents-hub'), { recursive: true });
    mkdirSync(join(dir, 'crates/agents-hub-fixtures'), { recursive: true });
    writeFileSync(
      join(dir, 'crates/agents-hub/Cargo.toml'),
      '[dependencies]\ncodex-codes = { version = "0.7", default-features = false, features = ["async-client"], optional = true }\n',
    );
    writeFileSync(
      join(dir, 'crates/agents-hub-fixtures/Cargo.toml'),
      '[dependencies]\ncodex-codes = { version = "0.7", default-features = false, features = ["async-client"] }\n',
    );
    writeFileSync(join(dir, 'Cargo.lock'), lockSample);

    const mockFetch = async () => ({
      ok: true,
      status: 200,
      async json() {
        return { crate: { max_stable_version: '0.7.5', updated_at: '2026-12-18T00:00:00Z' } };
      },
    });

    const [res] = await checkSdkUpdates({ root: dir, crate: 'codex-codes', fetchImpl: mockFetch });
    assert.equal(res.current, '0.7.1');
    assert.equal(res.latest, '0.7.5');
    assert.equal(res.updateAvailable, true);

    // In-range patch update leaves X.Y manifest untouched (Cargo.lock only).
    const patchApply = applySdkUpdate({ root: dir, crate: 'codex-codes', version: '0.7.5' });
    assert.equal(patchApply.touched.length, 0);
    assert.match(readFileSync(join(dir, 'crates/agents-hub/Cargo.toml'), 'utf8'), /"0\.7"/);

    // Out-of-range minor update bumps both manifests preserving X.Y caret style.
    const minorApply = applySdkUpdate({ root: dir, crate: 'codex-codes', version: '0.8.0' });
    assert.equal(minorApply.touched.length, 2);
    assert.match(readFileSync(join(dir, 'crates/agents-hub/Cargo.toml'), 'utf8'), /"0\.8"/);
    assert.match(readFileSync(join(dir, 'crates/agents-hub-fixtures/Cargo.toml'), 'utf8'), /"0\.8"/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('checkSdkUpdates compares caret SDKs against Cargo.lock, keeps in-range lower bounds, bumps out-of-range, and migrates/rejects legacy =', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'agents-hub-sdk-test-'));
  try {
    mkdirSync(join(dir, 'crates/agents-hub'), { recursive: true });
    mkdirSync(join(dir, 'crates/agents-hub-fixtures'), { recursive: true });

    writeFileSync(
      join(dir, 'crates/agents-hub/Cargo.toml'),
      [
        '[dependencies]',
        'claude-codes = { version = "1.2.3", default-features = false }',
        'codex-codes = { version = "0.7", default-features = false }',
        'deepseek-harness-sdk = { version = "0.4.5", default-features = false }',
        'agent-client-protocol = { version = "3.4.5", default-features = false }',
        '',
      ].join('\n'),
    );
    writeFileSync(
      join(dir, 'crates/agents-hub-fixtures/Cargo.toml'),
      [
        '[dependencies]',
        'codex-codes = { version = "0.7", default-features = false }',
        'agent-client-protocol = { version = "3.4.5", features = ["stdio"] }',
        '',
      ].join('\n'),
    );
    writeFileSync(
      join(dir, 'Cargo.lock'),
      [
        '[[package]]',
        'name = "claude-codes"',
        'version = "1.2.3"',
        '',
        '[[package]]',
        'name = "codex-codes"',
        'version = "0.7.1"',
        '',
        '[[package]]',
        'name = "deepseek-harness-sdk"',
        'version = "0.4.5"',
        '',
        '[[package]]',
        'name = "agent-client-protocol"',
        'version = "3.4.7"',
        '',
      ].join('\n'),
    );

    const mockFetch = async (url) => {
      const latestMap = {
        'claude-codes': '1.2.4',
        'codex-codes': '0.7.5',
        'deepseek-harness-sdk': '0.5.0',
        'agent-client-protocol': '3.4.7',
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
    assert.equal(results.find((r) => r.crate === 'deepseek-harness-sdk').updateAvailable, true);
    const acp = results.find((r) => r.crate === 'agent-client-protocol');
    assert.equal(acp.current, '3.4.7');
    assert.equal(acp.updateAvailable, false);

    // In-range caret update leaves manifest lower bound untouched (Cargo.lock only).
    const inRange = applySdkUpdate({ root: dir, crate: 'claude-codes', version: '1.2.4' });
    assert.equal(inRange.touched.length, 0);
    assert.match(
      readFileSync(join(dir, 'crates/agents-hub/Cargo.toml'), 'utf8'),
      /claude-codes = \{ version = "1\.2\.3"/,
    );

    // Out-of-range 0.y.z minor bump updates manifest to plain caret without `=`.
    const dshBump = applySdkUpdate({ root: dir, crate: 'deepseek-harness-sdk', version: '0.5.0' });
    assert.equal(dshBump.touched.length, 1);
    assert.equal(dshBump.touched[0].nextVersion, '0.5.0');
    assert.match(
      readFileSync(join(dir, 'crates/agents-hub/Cargo.toml'), 'utf8'),
      /deepseek-harness-sdk = \{ version = "0\.5\.0"/,
    );

    // Out-of-range x.y.z major bump updates both manifests to plain caret without `=`.
    const acpBump = applySdkUpdate({ root: dir, crate: 'agent-client-protocol', version: '4.0.0' });
    assert.equal(acpBump.touched.length, 2);
    assert.match(
      readFileSync(join(dir, 'crates/agents-hub/Cargo.toml'), 'utf8'),
      /agent-client-protocol = \{ version = "4\.0\.0"/,
    );
    assert.match(
      readFileSync(join(dir, 'crates/agents-hub-fixtures/Cargo.toml'), 'utf8'),
      /agent-client-protocol = \{ version = "4\.0\.0"/,
    );

    // Drift across manifests is rejected.
    writeFileSync(
      join(dir, 'crates/agents-hub-fixtures/Cargo.toml'),
      '[dependencies]\nagent-client-protocol = { version = "3.4.5" }\n',
    );
    await assert.rejects(
      () => checkSdkUpdates({ root: dir, crate: 'agent-client-protocol', fetchImpl: mockFetch }),
      /Inconsistent versions/,
    );

    // Legacy `=` pin is rejected by checkSdkUpdates and migrated to plain caret by applySdkUpdate.
    writeFileSync(
      join(dir, 'crates/agents-hub/Cargo.toml'),
      '[dependencies]\nclaude-codes = { version = "=1.2.3", default-features = false }\n',
    );
    await assert.rejects(
      () => checkSdkUpdates({ root: dir, crate: 'claude-codes', fetchImpl: mockFetch }),
      /not a caret X\.Y\.Z requirement/,
    );
    const migrated = applySdkUpdate({ root: dir, crate: 'claude-codes', version: '1.2.3' });
    assert.equal(migrated.touched.length, 1);
    assert.equal(migrated.touched[0].nextVersion, '1.2.3');
    assert.match(
      readFileSync(join(dir, 'crates/agents-hub/Cargo.toml'), 'utf8'),
      /claude-codes = \{ version = "1\.2\.3"/,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('TARGET_SDKS match current repository manifests and Cargo.lock consistently', () => {
  const lockText = readFileSync(join(ROOT, 'Cargo.lock'), 'utf8');
  for (const target of TARGET_SDKS) {
    const versions = [];
    const raws = [];
    for (const relPath of target.manifests) {
      const content = readFileSync(join(ROOT, relPath), 'utf8');
      const found = readManifestVersions(content, target.crate);
      assert.ok(found.length > 0, `${target.crate} missing in ${relPath}`);
      versions.push(...found.map((f) => f.version));
      raws.push(...found.map((f) => f.raw));
    }
    assert.equal(
      new Set(versions).size,
      1,
      `${target.crate} versions differ across manifests: ${versions.join(', ')}`,
    );
    const lockVersions = [...new Set(readLockfileVersions(lockText, target.crate))];
    assert.equal(lockVersions.length, 1, `${target.crate} lock count unexpected: ${lockVersions.join(', ')}`);
    if (target.pinStyle === 'caret-minor') {
      assert.ok(isMinorSemver(raws[0]), `${target.crate} pin is not X.Y: ${raws[0]}`);
      assert.ok(matchesCaretMinor(versions[0], lockVersions[0]), `${target.crate} lock mismatch`);
    } else {
      assert.ok(raws.every((r) => isCaretSemver(r)), `${target.crate} pin is not caret X.Y.Z: ${raws.join(', ')}`);
      assert.ok(matchesCaret(versions[0], lockVersions[0]), `${target.crate} lock mismatch`);
    }
  }
});
