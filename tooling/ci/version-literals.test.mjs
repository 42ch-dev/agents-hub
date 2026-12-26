import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { checkVersionLiterals } from './version-literals.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = join(HERE, '..', '..');

function makeFixtureRepo() {
  const dir = mkdtempSync(join(tmpdir(), 'agents-hub-verlint-'));
  mkdirSync(join(dir, 'crates/agents-hub/src'), { recursive: true });
  mkdirSync(join(dir, 'crates/agents-hub-fixtures/src'), { recursive: true });
  mkdirSync(join(dir, 'crates/agents-hub-nshm'), { recursive: true });
  mkdirSync(join(dir, 'tooling/ci'), { recursive: true });
  mkdirSync(join(dir, '.github/workflows'), { recursive: true });

  writeFileSync(
    join(dir, 'crates/agents-hub/Cargo.toml'),
    [
      '[dependencies]',
      'claude-codes = { version = "1008.1.2", optional = true }',
      'codex-codes = { version = "1004.5", optional = true }',
      'deepseek-harness-sdk = { version = "1006.7.8", optional = true }',
      'agent-client-protocol = { version = "1009.0.1", optional = true }',
      '',
    ].join('\n'),
  );
  writeFileSync(
    join(dir, 'crates/agents-hub-fixtures/Cargo.toml'),
    [
      '[dependencies]',
      'codex-codes = { version = "1004.5" }',
      'agent-client-protocol = { version = "1009.0.1" }',
      '',
    ].join('\n'),
  );
  writeFileSync(
    join(dir, 'crates/agents-hub-nshm/Cargo.toml'),
    '[dependencies]\nnsh-core = "1003.2.1"\n',
  );
  writeFileSync(
    join(dir, 'Cargo.lock'),
    [
      '[[package]]',
      'name = "codex-codes"',
      'version = "1004.5.6"',
      '',
      '[[package]]',
      'name = "agent-client-protocol"',
      'version = "1009.0.4"',
      '',
    ].join('\n'),
  );
  writeFileSync(
    join(dir, '.github/workflows/ci.yml'),
    'env:\n  NSH_VERSION: "v1003.2.1"\n',
  );
  return dir;
}

function withFixture(t, fn) {
  const dir = makeFixtureRepo();
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  fn(dir);
}

test('current repository passes version-literals guard (V1-V4)', () => {
  assert.deepEqual(checkVersionLiterals(ROOT), []);
});

test('V1 catches numeric serverInfo.version in DSH fixture', (t) => {
  withFixture(t, (dir) => {
    writeFileSync(
      join(dir, 'crates/agents-hub-fixtures/src/dsh.rs'),
      'let x = json!({"serverInfo": {"name": "deepseek-harness-sdk-runtime", "version": "1.0.0"}});\n',
    );
    const violations = checkVersionLiterals(dir);
    assert.ok(violations.some((v) => v.startsWith('V1:')));
  });
});

test('V2 catches hardcoded live SDK string (caret, caret-minor, lock) and nsh-core tuple/comparison in Rust', (t) => {
  withFixture(t, (dir) => {
    writeFileSync(
      join(dir, 'crates/agents-hub/src/sample.rs'),
      'let sdk = "1008.1.2";\nlet acp_lock = "1009.0.4";\nlet minor = "1004.5";\nlet lock = "1004.5.6";\nlet ok = installed >= (1003, 2, 1);\nlet msg = "requires >= 1003.2.1";\n',
    );
    const violations = checkVersionLiterals(dir);
    assert.equal(violations.filter((v) => v.startsWith('V2:')).length, 6);
  });
});

test('V3 catches live SDK (caret, caret-minor, lock) and nsh-core literals inside tooling/ci', (t) => {
  withFixture(t, (dir) => {
    writeFileSync(
      join(dir, 'tooling/ci/sample.test.mjs'),
      "const a = '1006.7.8';\nconst acp = '1009.0.4';\nconst m = '1004.5';\nconst l = '1004.5.6';\nconst b = text.replace('nsh-core = \"1003.2.1\"', 'nsh-core = \"1009.9\"');\n",
    );
    const violations = checkVersionLiterals(dir);
    assert.equal(violations.filter((v) => v.startsWith('V3:')).length, 5);
  });
});

test('V4 catches ci.yml NSH_VERSION drift against nsh-core', (t) => {
  withFixture(t, (dir) => {
    writeFileSync(
      join(dir, '.github/workflows/ci.yml'),
      'env:\n  NSH_VERSION: "v1003.2.0"\n',
    );
    const violations = checkVersionLiterals(dir);
    assert.equal(violations.filter((v) => v.startsWith('V4:')).length, 1);
  });
});
