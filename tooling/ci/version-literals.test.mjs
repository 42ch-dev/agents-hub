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

test('current repository passes version-literals guard (V1-V5)', () => {
  assert.deepEqual(checkVersionLiterals(ROOT), []);
});

const ver = (...parts) => parts.join('.');

test('V1 catches numeric serverInfo.version in DSH fixture', () => {
  const dir = makeFixtureRepo();
  try {
    writeFileSync(
      join(dir, 'crates/agents-hub-fixtures/src/dsh.rs'),
      `let x = json!({"serverInfo": {"name": "deepseek-harness-sdk-runtime", "version": "${ver(1, 0, 0)}"}});\n`,
    );
    const violations = checkVersionLiterals(dir);
    assert.ok(violations.some((v) => v.startsWith('V1:')));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('V2 catches hardcoded live SDK string (caret, caret-minor, lock) and nsh-core tuple/comparison in Rust', () => {
  const dir = makeFixtureRepo();
  try {
    writeFileSync(
      join(dir, 'crates/agents-hub/src/sample.rs'),
      'let sdk = "1008.1.2";\nlet acp_lock = "1009.0.4";\nlet minor = "1004.5";\nlet lock = "1004.5.6";\nlet ok = installed >= (1003, 2, 1);\nlet msg = "requires >= 1003.2.1";\n',
    );
    const violations = checkVersionLiterals(dir);
    assert.equal(violations.filter((v) => v.startsWith('V2:')).length, 6);
    assert.equal(violations.filter((v) => v.startsWith('V5:')).length, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('V3 catches live SDK (caret, caret-minor, lock) and nsh-core literals inside tooling/ci', () => {
  const dir = makeFixtureRepo();
  try {
    writeFileSync(
      join(dir, 'tooling/ci/sample.test.mjs'),
      "const a = '1006.7.8';\nconst acp = '1009.0.4';\nconst m = '1004.5';\nconst l = '1004.5.6';\nconst b = text.replace('nsh-core = \"1003.2.1\"', 'nsh-core = \"1009.9\"');\n",
    );
    const violations = checkVersionLiterals(dir);
    assert.equal(violations.filter((v) => v.startsWith('V3:')).length, 5);
    assert.equal(violations.filter((v) => v.startsWith('V5:')).length, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('V4 catches ci.yml NSH_VERSION drift against nsh-core', () => {
  const dir = makeFixtureRepo();
  try {
    writeFileSync(
      join(dir, '.github/workflows/ci.yml'),
      'env:\n  NSH_VERSION: "v1003.2.0"\n',
    );
    const violations = checkVersionLiterals(dir);
    assert.equal(violations.filter((v) => v.startsWith('V4:')).length, 1);
    assert.equal(violations.filter((v) => v.startsWith('V5:')).length, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('V5 rejects realistic version literals across Rust and tooling/ci including prefixed and escaped forms', () => {
  const dir = makeFixtureRepo();
  try {
    writeFileSync(
      join(dir, 'crates/agents-hub/src/realistic.rs'),
      [
        `let a = "${ver(1, 2, 3)}";`,
        `let b = "${ver(1, 2)}";`,
        `let c = "${ver(0, 4, 5)}";`,
        `let d = "${ver(0, 7)}";`,
        `let e = "${ver(0, 0, 3)}";`,
        `let f = "=${ver(1, 2, 3)}";`,
        `let g = "^${ver(0, 4, 5)}";`,
        `let h = "~${ver(0, 0, 3)}";`,
        `let i = "{\\"version\\":\\"${ver(2, 0, 0)}\\"}";`,
        '',
      ].join('\n'),
    );
    writeFileSync(
      join(dir, 'tooling/ci/realistic.test.mjs'),
      `const x = '${ver(3, 4, 5)}';\nconst y = '^${ver(1, 2)}';\n`,
    );
    const v5 = checkVersionLiterals(dir).filter((v) => v.startsWith('V5:'));
    assert.equal(v5.length, 11);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('V5 accepts reserved synthetic versions, placeholders, IPv4 addresses, and comment lines', () => {
  const dir = makeFixtureRepo();
  try {
    writeFileSync(
      join(dir, 'crates/agents-hub/src/clean.rs'),
      [
        `// "${ver(1, 2, 3)}" in line comment`,
        `# "${ver(4, 5, 6)}" in hash comment`,
        `* "${ver(7, 8, 9)}" in block comment`,
        'let ok = ["1001.2.3", "1005.10.0", "0.9004.5", "0.9007", "0.0.9003", "0.0.0", "0.0.0-fixture", "fixture"];',
        'let addr = "127.0.0.1";',
        'let endpoint = "127.0.0.1:43117";',
        '',
      ].join('\n'),
    );
    assert.deepEqual(checkVersionLiterals(dir), []);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('V5 strips only inline JSON-RPC 2.0 tokens and still catches version literals on the same line', () => {
  const dir = makeFixtureRepo();
  try {
    writeFileSync(
      join(dir, 'crates/agents-hub/src/rpc.rs'),
      [
        'let ok1 = json!({"jsonrpc": "2.0", "id": 1});',
        'let ok2 = "{\\"jsonrpc\\":\\"2.0\\",\\"id\\":1}";',
        'if frame.get("jsonrpc").and_then(Value::as_str) != Some("2.0") { return; }',
        `let bad = r#"{"jsonrpc":"2.0","serverInfo":{"name":"probe","version":"${ver(1, 0, 0)}"}}"#;`,
        '',
      ].join('\n'),
    );
    const v5 = checkVersionLiterals(dir).filter((v) => v.startsWith('V5:'));
    assert.equal(v5.length, 1);
    assert.match(v5[0], new RegExp(`rpc\\.rs:4:.*"${ver(1, 0, 0).replaceAll('.', '\\.')}"`));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('V5 enforces reserved synthetic boundaries, catches attributes/derefs, and detects backtick/v-prefix/comparators', () => {
  const dir = makeFixtureRepo();
  try {
    writeFileSync(
      join(dir, 'crates/agents-hub/src/boundaries.rs'),
      [
        `let ok = ["1000.0.0", "0.9000.0", "0.0.9000", "v1.0"];`,
        `let bad_maj = "${ver(999, 0, 0)}";`,
        `let bad_min = "${ver(0, 8999, 0)}";`,
        `let bad_pat = "${ver(0, 0, 8999)}";`,
        `#![doc = "${ver(1, 2, 3)}"]`,
        `#[doc = "${ver(1, 2, 4)}"]`,
        `*target = "${ver(1, 2, 5)}";`,
        `let v_pref = "v${ver(2, 3, 4)}";`,
        `let ge = ">= ${ver(1, 2, 3)}";`,
        `let lt = "< ${ver(2, 0, 0)}";`,
        `let mismatched = r#"{\\"jsonrpc": "${ver(2, 0)}"}"#;`,
        `let float_ok = 3.14;`,
        '',
      ].join('\n'),
    );
    writeFileSync(
      join(dir, 'tooling/ci/boundaries.test.mjs'),
      [
        `const bt = \`${ver(3, 4, 5)}\`;`,
        `const bt_v = \`v${ver(3, 4, 6)}\`;`,
        `const cmp = "<= ${ver(4, 5, 6)}";`,
        `const ratio = 1 / 2.5;`,
        '',
      ].join('\n'),
    );
    const v5 = checkVersionLiterals(dir).filter((v) => v.startsWith('V5:'));
    assert.equal(v5.length, 13, v5.join('\n'));
    assert.ok(v5.some((v) => v.includes('boundaries.rs:2:') && v.includes(ver(999, 0, 0))));
    assert.ok(v5.some((v) => v.includes('boundaries.rs:3:') && v.includes(ver(0, 8999, 0))));
    assert.ok(v5.some((v) => v.includes('boundaries.rs:4:') && v.includes(ver(0, 0, 8999))));
    assert.ok(v5.some((v) => v.includes('boundaries.rs:5:')));
    assert.ok(v5.some((v) => v.includes('boundaries.rs:6:')));
    assert.ok(v5.some((v) => v.includes('boundaries.rs:7:')));
    assert.ok(v5.some((v) => v.includes('boundaries.rs:8:') && v.includes(`v${ver(2, 3, 4)}`)));
    assert.ok(v5.some((v) => v.includes('boundaries.rs:9:') && v.includes(`>= ${ver(1, 2, 3)}`)));
    assert.ok(v5.some((v) => v.includes('boundaries.rs:10:') && v.includes(`< ${ver(2, 0, 0)}`)));
    assert.ok(v5.some((v) => v.includes('boundaries.rs:11:') && v.includes(ver(2, 0))));
    assert.ok(v5.some((v) => v.includes('boundaries.test.mjs:1:') && v.includes(ver(3, 4, 5))));
    assert.ok(v5.some((v) => v.includes('boundaries.test.mjs:2:') && v.includes(`v${ver(3, 4, 6)}`)));
    assert.ok(v5.some((v) => v.includes('boundaries.test.mjs:3:') && v.includes(`<= ${ver(4, 5, 6)}`)));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('comment detection keeps derefs and JS private fields in scope while skipping trailing comments', () => {
  const dir = makeFixtureRepo();
  try {
    writeFileSync(
      join(dir, 'crates/agents-hub/src/comments.rs'),
      [
        `// "${ver(1, 1, 1)}" line comment`,
        `# "${ver(1, 1, 2)}" hash comment`,
        `* "${ver(1, 1, 3)}" block comment`,
        `let ok1 = "${ver(0, 0, 0)}"; // "${ver(1, 1, 4)}" trailing line comment`,
        `let ok2 = "${ver(0, 0, 0)}"; /* "${ver(1, 1, 5)}" trailing block comment */`,
        `* target = "${ver(1, 2, 3)}";`,
        `* ptr = "${ver(1, 2, 4)}";`,
        '',
      ].join('\n'),
    );
    writeFileSync(
      join(dir, 'tooling/ci/private-field.mjs'),
      [
        '#!/usr/bin/env node',
        `#value = "${ver(2, 3, 4)}";`,
        `const ok = '${ver(0, 0, 0)}'; // "${ver(2, 3, 5)}" trailing comment`,
        '',
      ].join('\n'),
    );
    const v5 = checkVersionLiterals(dir).filter((v) => v.startsWith('V5:'));
    assert.equal(v5.length, 3, v5.join('\n'));
    assert.ok(v5.some((v) => v.includes('comments.rs:6:') && v.includes(ver(1, 2, 3))));
    assert.ok(v5.some((v) => v.includes('comments.rs:7:') && v.includes(ver(1, 2, 4))));
    assert.ok(v5.some((v) => v.includes('private-field.mjs:2:') && v.includes(ver(2, 3, 4))));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('V5 flags no-space repeated, indexed, and numeric tuple deref assignments', () => {
  const dir = makeFixtureRepo();
  try {
    writeFileSync(
      join(dir, 'crates/agents-hub/src/deref.rs'),
      [
        `**slot = "${ver(1, 2, 3)}";`,
        `*slots[i] = "${ver(1, 2, 4)}";`,
        `*ptr.0 = "${ver(1, 2, 5)}";`,
        `* slots[i] = "${ver(1, 2, 6)}";`,
        `* ptr.0 = "${ver(1, 2, 7)}";`,
        '',
      ].join('\n'),
    );
    const v5 = checkVersionLiterals(dir).filter((v) => v.startsWith('V5:'));
    assert.equal(v5.length, 5, v5.join('\n'));
    assert.ok(v5.some((v) => v.includes('deref.rs:1:') && v.includes(ver(1, 2, 3))));
    assert.ok(v5.some((v) => v.includes('deref.rs:2:') && v.includes(ver(1, 2, 4))));
    assert.ok(v5.some((v) => v.includes('deref.rs:3:') && v.includes(ver(1, 2, 5))));
    assert.ok(v5.some((v) => v.includes('deref.rs:4:') && v.includes(ver(1, 2, 6))));
    assert.ok(v5.some((v) => v.includes('deref.rs:5:') && v.includes(ver(1, 2, 7))));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('skips block-comment continuation lines containing ; = ( while checking Rust derefs', () => {
  const dir = makeFixtureRepo();
  try {
    writeFileSync(
      join(dir, 'crates/agents-hub/src/block_comment.rs'),
      [
        '/*',
        ` * notes; use = (parens) with "${ver(7, 8, 9)}"`,
        ` * target = "${ver(7, 8, 10)}";`,
        ` * call(value); = "${ver(7, 8, 11)}"`,
        ' */',
        `* target = "${ver(1, 2, 3)}";`,
        `* ptr = "${ver(1, 2, 4)}";`,
        '',
      ].join('\n'),
    );
    const v5 = checkVersionLiterals(dir).filter((v) => v.startsWith('V5:'));
    assert.equal(v5.length, 2, v5.join('\n'));
    assert.ok(v5.some((v) => v.includes('block_comment.rs:6:') && v.includes(ver(1, 2, 3))));
    assert.ok(v5.some((v) => v.includes('block_comment.rs:7:') && v.includes(ver(1, 2, 4))));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
