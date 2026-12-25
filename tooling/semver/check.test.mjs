import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, sep } from 'node:path';
import test, { after } from 'node:test';
import { fileURLToPath } from 'node:url';

import { baselineTag } from '../git/baseline.mjs';
import {
  checkManifests,
  checkPublicApiEvolution,
  isSemver,
  main,
  parseToml,
  publishesToCratesIo,
  PUBLISHABLE,
} from './check.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));

const workspace = (root, version = '0.2.0', extra = '') =>
  writeFileSync(
    join(root, 'Cargo.toml'),
    `[workspace]\n[workspace.package]\nversion = "${version}"\n${extra}`,
  );

const crateToml = (
  root,
  name,
  { publish = 'true', deps = '', devDeps = '', features = '', extra = '' } = {},
) => {
  const dir = join(root, 'crates', name);
  mkdirSync(dir, { recursive: true });
  const body = [
    `[package]\nname = "${name}"\nversion.workspace = true\npublish = ${publish}\n`,
    features && `[features]\n${features}\n`,
    `[dependencies]\n${deps}\n`,
    devDeps && `[dev-dependencies]\n${devDeps}\n`,
    extra,
  ]
    .filter(Boolean)
    .join('');
  writeFileSync(join(dir, 'Cargo.toml'), body);
};

// The internal edges the two public crates ship: each entry lists the crates
// below it in publish order, and each pin carries the workspace version.
const PUBLIC_DEPS = {
  'agents-hub': [],
  'agents-hub-nshm': ['agents-hub'],
};

// `publish = false`: never packaged for the registry, so the rules above do not
// reach them.
const PRIVATE_CRATES = ['agents-hub-fixtures', 'agents-hub-conformance', 'agents-hub-loopback'];

const cleanFixture = (root) => {
  workspace(root);
  for (const name of PUBLISHABLE) {
    const deps = PUBLIC_DEPS[name]
      .map((dep) => `${dep} = { path = "../${dep}", version = "0.2.0" }\n`)
      .join('');
    crateToml(root, name, { deps });
  }
  for (const name of PRIVATE_CRATES) {
    crateToml(root, name, {
      publish: 'false',
      deps: 'agents-hub = { path = "../agents-hub" }\n',
    });
  }
};

const fixture = (fn) => {
  const root = mkdtempSync(join(tmpdir(), 'semver-check-'));
  scratch.push(root);
  fn(root);
  return root;
};

// Scratch dirs from fixture()/gitRepo() are removed even when a test fails.
const scratch = [];
after(() => {
  for (const dir of scratch.splice(0)) rmSync(dir, { recursive: true, force: true });
});

test('isSemver accepts release, pre-release and build forms', () => {
  assert.ok(isSemver('0.1.0'));
  assert.ok(isSemver('1.2.3-rc.1'));
  assert.ok(isSemver('1.2.3+sha.abc'));
  assert.ok(!isSemver('0.1'));
  assert.ok(!isSemver('v1.2.3'));
  assert.ok(!isSemver('1.2.3-'));
  assert.ok(!isSemver('01.2.3'));
  assert.ok(!isSemver('1.2.3-01'));
});

test('accepts an unset publish and every value that still targets crates.io', () => {
  assert.ok(publishesToCratesIo(undefined), 'an unset publish means the default registry');
  for (const publish of ['true', '"crates-io"', '["crates-io"]', '[ "crates-io" ]']) {
    const root = fixture(cleanFixture);
    crateToml(root, 'agents-hub', { publish });
    assert.deepEqual(checkManifests(root), [], `publish = ${publish} must be accepted`);
  }
});

test('rejects a publishable crate that lists another registry', () => {
  for (const publish of ['["other-registry"]', '["crates-io", "other-registry"]']) {
    const root = fixture(cleanFixture);
    crateToml(root, 'agents-hub', { publish });
    assert.ok(
      checkManifests(root).some(
        (e) => e.includes('agents-hub') && e.includes('other-registry'),
      ),
      `publish = ${publish} must be rejected`,
    );
  }
});

test('rejects each public crate that still has publish = false', () => {
  for (const name of PUBLISHABLE) {
    const root = fixture(cleanFixture);
    crateToml(root, name, { publish: 'false' });
    assert.ok(
      checkManifests(root).some((e) => e.includes(name) && e.includes('publish = false')),
      `${name} must be publishable`,
    );
  }
});

test('rejects an internal path dependency without version', () => {
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub-nshm', {
    deps: 'agents-hub = { path = "../agents-hub" }\n',
  });
  assert.ok(
    checkManifests(root).some(
      (e) => e.includes('agents-hub-nshm') && e.includes('agents-hub') && e.includes('version'),
    ),
  );
});

test('rejects a quoted dependency key without version', () => {
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub-nshm', {
    deps: '"agents-hub" = { path = "../agents-hub" }\n',
  });
  assert.ok(
    checkManifests(root).some(
      (e) => e.includes('agents-hub-nshm') && e.includes('agents-hub') && e.includes('version'),
    ),
  );
});

test('rejects a path dependency in [build-dependencies] without version', () => {
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub', {
    extra: '\n[build-dependencies]\ncodegen = { path = "../codegen" }\n',
  });
  assert.ok(
    checkManifests(root).some(
      (e) =>
        e.includes('agents-hub') &&
        e.includes('build-dependencies') &&
        e.includes('codegen') &&
        e.includes('version'),
    ),
  );
});

test('checks target-specific dependency tables', () => {
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub', {
    extra: `\n[target.'cfg(unix)'.dependencies]\nfoo = { path = "../foo" }\n`,
  });
  assert.ok(
    checkManifests(root).some(
      (e) =>
        e.includes('agents-hub') &&
        e.includes(`[target.'cfg(unix)'.dependencies]`) &&
        e.includes('foo') &&
        e.includes('version'),
    ),
  );
});

test('checks target-specific build-dependency tables', () => {
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub', {
    extra: `\n[target.'cfg(unix)'.build-dependencies]\nfoo = { path = "../foo" }\n`,
  });
  assert.ok(
    checkManifests(root).some(
      (e) =>
        e.includes('agents-hub') &&
        e.includes(`[target.'cfg(unix)'.build-dependencies]`) &&
        e.includes('foo') &&
        e.includes('version'),
    ),
  );
});

test('resolves a workspace-inherited dependency against the root entry', () => {
  const root = fixture((r) => {
    workspace(r, '0.2.0', '\n[workspace.dependencies]\nfoo = { path = "crates/foo" }\n');
    for (const name of PUBLISHABLE) crateToml(r, name);
    crateToml(r, 'agents-hub', { deps: 'foo = { workspace = true }\n' });
  });
  assert.ok(
    checkManifests(root).some(
      (e) => e.includes('agents-hub') && e.includes('foo') && e.includes('version'),
    ),
  );
});

test('resolves a quoted key in [workspace.dependencies]', () => {
  // A quoted key is legal TOML; parseToml must unquote it to match the
  // member's `workspace = true` reference.
  const root = fixture((r) => {
    workspace(r, '0.2.0', '\n[workspace.dependencies]\n"foo" = { path = "crates/foo" }\n');
    for (const name of PUBLISHABLE) crateToml(r, name);
    crateToml(r, 'agents-hub', { deps: 'foo = { workspace = true }\n' });
  });
  assert.ok(
    checkManifests(root).some(
      (e) => e.includes('agents-hub') && e.includes('foo') && e.includes('version'),
    ),
  );
});

test('accepts a workspace-inherited dependency whose root entry pins a version', () => {
  const root = fixture((r) => {
    workspace(
      r,
      '0.2.0',
      '\n[workspace.dependencies]\nfoo = { path = "crates/foo", version = "0.2.0" }\n',
    );
    for (const name of PUBLISHABLE) crateToml(r, name);
    crateToml(r, 'agents-hub', { deps: 'foo = { workspace = true }\n' });
  });
  assert.deepEqual(checkManifests(root), []);
});

test('leaves path-only dev-dependencies alone', () => {
  // cargo drops versionless dev-deps from the packaged manifest instead of
  // failing, so a version there would flag a legal tree.
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub', {
    extra: `\n[dev-dependencies]\nfoo = { path = "../foo" }\n\n[target.'cfg(unix)'.dev-dependencies]\nfoo = { path = "../foo" }\n`,
  });
  assert.deepEqual(checkManifests(root), []);
});

test('parseToml descends dotted headers into nested tables', () => {
  const toml = parseToml(`[target.'cfg(unix)'.dependencies]\nfoo = { path = "../foo" }\n`);
  // Quoted TOML keys are the same keys unquoted, so the parser drops the quotes.
  assert.deepEqual(toml.target['cfg(unix)'].dependencies.foo, '{ path = "../foo" }');
});

test('parseToml strips comments only outside quoted strings', () => {
  const toml = parseToml(
    'escaped = "a\\"#b" # real comment\n' +
      'backslash = "C:\\\\" # real comment\n' +
      "literal = 'a#b' # real comment\n",
  );
  assert.equal(toml.escaped, 'a\\"#b');
  assert.equal(toml.backslash, 'C:\\\\');
  assert.equal(toml.literal, 'a#b');
});

test('rejects a fixture feature on agents-hub', () => {
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub', { features: 'fixture = []\n' });
  assert.ok(checkManifests(root).some((e) => e.includes('agents-hub') && e.includes('fixture')));
});

test('rejects a [[bin]] target on agents-hub', () => {
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub', {
    extra: '\n[[bin]]\nname = "probe"\npath = "src/bin/probe.rs"\n',
  });
  assert.ok(checkManifests(root).some((e) => e.includes('agents-hub') && e.includes('[[bin]]')));
});

test('rejects a commented [[bin]] header on agents-hub', () => {
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub', {
    extra: '\n[[bin]] # fixture\nname = "probe"\npath = "src/bin/probe.rs"\n',
  });
  assert.ok(checkManifests(root).some((e) => e.includes('agents-hub') && e.includes('[[bin]]')));
});

test('ignores a commented-out [[bin]] header on agents-hub', () => {
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub', { extra: '\n# [[bin]]\n' });
  assert.deepEqual(checkManifests(root), []);
});

test('accepts a [[bin]] target on agents-hub-nshm', () => {
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub-nshm', {
    deps: 'agents-hub = { path = "../agents-hub", version = "0.2.0" }\n',
    extra: '\n[[bin]]\nname = "nshm-latency-fixture"\npath = "src/bin/nshm-latency-fixture.rs"\n',
  });
  assert.deepEqual(checkManifests(root), []);
});

test('rejects a non-SemVer workspace version', () => {
  const root = fixture((r) => {
    workspace(r, '0.2');
    for (const name of PUBLISHABLE) crateToml(r, name);
  });
  assert.ok(checkManifests(root).some((e) => e.includes('SemVer')));
});

test('accepts a clean publishable workspace', () => {
  const root = fixture(cleanFixture);
  assert.deepEqual(checkManifests(root), []);
});

const apiSource = (root, crate, file, source) => {
  const path = join(root, 'crates', crate, 'src', file);
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, source);
};

test('rejects a public enum without non_exhaustive', () => {
  const root = fixture(cleanFixture);
  apiSource(root, 'agents-hub', 'contracts.rs', 'pub enum Evolving { One }\n');
  assert.match(checkPublicApiEvolution(root)[0], /public enum Evolving must be #\[non_exhaustive\]/);
});

test('rejects a growable public-field struct without non_exhaustive', () => {
  const root = fixture(cleanFixture);
  apiSource(root, 'agents-hub-nshm', 'views.rs', 'pub struct Request { pub prompt: String }\n');
  assert.match(checkPublicApiEvolution(root)[0], /public struct Request must be #\[non_exhaustive\]/);
});

test('rejects a public tuple struct field without non_exhaustive', () => {
  const root = fixture(cleanFixture);
  apiSource(root, 'agents-hub', 'handles.rs', 'pub struct PublicTuple(pub String);\n');
  assert.match(checkPublicApiEvolution(root)[0], /public struct PublicTuple must be #\[non_exhaustive\]/);
});

test('accepts annotated enums and structs, opaque structs and closed data shapes', () => {
  const root = fixture(cleanFixture);
  apiSource(root, 'agents-hub', 'capability.rs', `
    #[non_exhaustive]
    pub enum Evolving { One }
    #[non_exhaustive]
    pub struct Request { pub prompt: String }
    pub struct Opaque { prompt: String }
    pub struct Unit;
    pub struct Tuple(String);
    pub struct Capabilities { pub streaming: bool }
    pub(crate) enum Internal { One }
    // pub enum Commented { One }
    const TEXT: &str = "pub enum Text { One }";
  `);
  assert.deepEqual(checkPublicApiEvolution(root), []);
});

test('masks Rust char literals before string masking', () => {
  const root = fixture(cleanFixture);
  apiSource(root, 'agents-hub', 'contracts.rs', [
    "const QUOTE: char = '\"';",
    'pub enum Evolving { One }',
    "const END: char = '\"';",
    '',
  ].join('\n'));
  assert.match(
    checkPublicApiEvolution(root)[0],
    /public enum Evolving must be #\[non_exhaustive\]/,
  );
});

test('scans files that declare publicly re-exported items and skips crate-private modules', () => {
  const root = fixture(cleanFixture);
  apiSource(root, 'agents-hub', 'lib.rs', 'pub use driver::Driver;\n');
  apiSource(root, 'agents-hub', 'driver.rs', 'pub struct Driver { pub prompt: String }\n');
  apiSource(root, 'agents-hub', 'internal.rs', 'pub struct Internal { pub prompt: String }\n');
  const errors = checkPublicApiEvolution(root);
  assert.equal(errors.length, 1, errors.join('\n'));
  assert.match(errors[0], /driver\.rs:1: public struct Driver must be #\[non_exhaustive\]/);
});

test('selects files behind nested-path pub use segments', () => {
  const root = fixture(cleanFixture);
  apiSource(root, 'agents-hub', 'lib.rs', 'pub use driver::Driver;\npub use foo::{bar::Baz};\n');
  apiSource(root, 'agents-hub', 'driver.rs', 'pub struct Driver { prompt: String }\n');
  apiSource(root, 'agents-hub', 'foo/bar.rs', 'pub struct Baz { pub prompt: String }\n');
  const errors = checkPublicApiEvolution(root);
  assert.equal(errors.length, 1, errors.join('\n'));
  assert.match(errors[0], /foo\/bar\.rs:1: public struct Baz must be #\[non_exhaustive\]/);
});

test('selects the referenced module for pub use self re-exports', () => {
  const root = fixture(cleanFixture);
  apiSource(root, 'agents-hub', 'lib.rs', 'pub use driver::Driver;\npub use foo::{self};\n');
  apiSource(root, 'agents-hub', 'driver.rs', 'pub struct Driver { prompt: String }\n');
  apiSource(root, 'agents-hub', 'foo.rs', 'pub struct Foo { pub prompt: String }\n');
  const errors = checkPublicApiEvolution(root);
  assert.equal(errors.length, 1, errors.join('\n'));
  assert.match(errors[0], /foo\.rs:1: public struct Foo must be #\[non_exhaustive\]/);
});

test('selects the referenced module tree for glob pub use re-exports', () => {
  const root = fixture(cleanFixture);
  apiSource(root, 'agents-hub', 'lib.rs', 'pub use driver::Driver;\npub use foo::*;\n');
  apiSource(root, 'agents-hub', 'driver.rs', 'pub struct Driver { prompt: String }\n');
  apiSource(root, 'agents-hub', 'foo/mod.rs', 'pub mod nested;\n');
  apiSource(root, 'agents-hub', 'foo/nested.rs', 'pub struct Nested { pub prompt: String }\n');
  const errors = checkPublicApiEvolution(root);
  assert.equal(errors.length, 1, errors.join('\n'));
  assert.match(errors[0], /foo\/nested\.rs:1: public struct Nested must be #\[non_exhaustive\]/);
});

test('leaves a private crate unchecked, including its versionless path dependencies', () => {
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub-conformance', {
    publish: 'false',
    deps: 'agents-hub = { path = "../agents-hub" }\n',
    extra: '\n[build-dependencies]\ncodegen = { path = "../codegen" }\n',
  });
  assert.deepEqual(checkManifests(root), []);
});

test('rejects exact = SemVer pins in publishable crate dependencies', () => {
  const cases = [
    { label: 'direct string =1.2.3', deps: 'foo = "=1.2.3"\n', extra: '' },
    { label: 'spaced string = 0.2.5', deps: 'foo = "= 0.2.5"\n', extra: '' },
    {
      label: 'inline table { version = "=5.9.0" }',
      deps: 'foo = { version = "=5.9.0", default-features = false }\n',
      extra: '',
    },
    {
      label: 'compound req with exact clause',
      deps: 'foo = { version = ">=1.0.0, =1.2.3" }\n',
      extra: '',
    },
    {
      label: 'build-dependencies exact pin',
      deps: '',
      extra: '\n[build-dependencies]\ncodegen = "=0.4.0"\n',
    },
    {
      label: 'target-specific dependencies exact pin',
      deps: '',
      extra: `\n[target.'cfg(unix)'.dependencies]\nfoo = { version = "=1.0.0" }\n`,
    },
  ];
  for (const tc of cases) {
    const root = fixture(cleanFixture);
    crateToml(root, 'agents-hub', { deps: tc.deps, extra: tc.extra });
    assert.ok(
      checkManifests(root).some((e) => e.includes('agents-hub') && e.includes('exact SemVer pin')),
      `${tc.label} must be rejected`,
    );
  }
});

test('accepts caret, range, and path dependencies without exact = pins', () => {
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub', {
    deps: [
      'a = "5.9.0"',
      'b = "0.169"',
      'c = ">=1.0, <2.0"',
      'd = "^1.2.3"',
      'e = { version = "0.2.5", optional = true }',
      'f = { version = ">=1.0.0, <=2.0.0" }',
    ].join('\n'),
  });
  assert.deepEqual(checkManifests(root), []);
});

test('main skips the API diff when the fixture dir has no v* tag', () => {
  const root = fixture(cleanFixture);
  assert.equal(main(root), 0);
});

test('the API diff blocks off a tag commit only with --blocking', () => {
  gitRepo(({ root, git, commit }) => {
    cleanFixture(root);
    mkdirSync(join(root, 'tooling', 'semver'), { recursive: true });
    mkdirSync(join(root, 'tooling', 'git'), { recursive: true });
    cpSync(join(HERE, 'check.mjs'), join(root, 'tooling', 'semver', 'check.mjs'));
    cpSync(join(HERE, '..', 'git', 'baseline.mjs'), join(root, 'tooling', 'git', 'baseline.mjs'));

    // A fake cargo: the tool probe passes; the diff exits 100, a completed
    // check with violations.
    const bin = join(root, 'bin');
    mkdirSync(bin);
    writeFileSync(
      join(bin, 'cargo'),
      '#!/bin/sh\n[ "$1" = semver-checks ] && [ "$2" = --version ] && exit 0\nexit 100\n',
      { mode: 0o755 },
    );

    git('add', '--all');
    git('commit', '--quiet', '-m', 'release 0.1.0');
    git('tag', 'v0.1.0');
    commit('breaking change');

    const run = (...args) =>
      spawnSync(process.execPath, ['tooling/semver/check.mjs', ...args], {
        cwd: root,
        encoding: 'utf8',
        env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
      });

    // Off a tag commit the break is only a warning: the release PR's version
    // bump makes it releasable.
    assert.equal(run().status, 0);
    // The release workflow checks before tagging, so there it must fail.
    assert.equal(run('--blocking').status, 1);
  });
});

test('the API diff blocks on a release tag commit without --blocking', () => {
  gitRepo(({ root, git }) => {
    cleanFixture(root);
    mkdirSync(join(root, 'tooling', 'semver'), { recursive: true });
    mkdirSync(join(root, 'tooling', 'git'), { recursive: true });
    cpSync(join(HERE, 'check.mjs'), join(root, 'tooling', 'semver', 'check.mjs'));
    cpSync(join(HERE, '..', 'git', 'baseline.mjs'), join(root, 'tooling', 'git', 'baseline.mjs'));

    // Same fake cargo: the tool probe passes, every diff exits 100.
    const bin = join(root, 'bin');
    mkdirSync(bin);
    writeFileSync(
      join(bin, 'cargo'),
      '#!/bin/sh\n[ "$1" = semver-checks ] && [ "$2" = --version ] && exit 0\nexit 100\n',
      { mode: 0o755 },
    );

    git('add', '--all');
    git('commit', '--quiet', '-m', 'release 0.1.0');
    git('tag', 'v0.1.0');
    git('commit', '--quiet', '--allow-empty', '-m', 'release 0.2.0');
    git('tag', 'v0.2.0');

    // HEAD is exactly v0.2.0: that tag is the release, so a break fails even
    // without --blocking.
    const run = spawnSync(process.execPath, ['tooling/semver/check.mjs'], {
      cwd: root,
      encoding: 'utf8',
      env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
    });
    assert.equal(run.status, 1, run.stderr);
  });
});

test('--static checks the manifests and never runs the API diff', () => {
  gitRepo(({ root, git, commit }) => {
    cleanFixture(root);
    mkdirSync(join(root, 'tooling', 'semver'), { recursive: true });
    mkdirSync(join(root, 'tooling', 'git'), { recursive: true });
    cpSync(join(HERE, 'check.mjs'), join(root, 'tooling', 'semver', 'check.mjs'));
    cpSync(join(HERE, '..', 'git', 'baseline.mjs'), join(root, 'tooling', 'git', 'baseline.mjs'));

    // A baseline tag exists, so the default run would diff; this fake cargo
    // records every invocation so the test can prove none happened.
    const bin = join(root, 'bin');
    mkdirSync(bin);
    const log = join(root, 'cargo-args.log');
    writeFileSync(
      join(bin, 'cargo'),
      `#!/bin/sh\necho "$@" >> "${log}"\nexit 100\n`,
      { mode: 0o755 },
    );

    git('add', '--all');
    git('commit', '--quiet', '-m', 'release 0.1.0');
    git('tag', 'v0.1.0');
    commit('breaking change');

    const run = (...args) =>
      spawnSync(process.execPath, ['tooling/semver/check.mjs', ...args], {
        cwd: root,
        encoding: 'utf8',
        env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
      });

    assert.equal(run('--static').status, 0, run('--static').stderr);
    assert.equal(existsSync(log), false, 'the API diff must not run under --static');

    // A static violation still fails: --static drops the diff, not the rules.
    crateToml(root, 'agents-hub', { publish: 'false' });
    assert.equal(run('--static').status, 1);

    // --blocking exists to make the diff decide the exit status, so pairing it
    // with --static is refused instead of quietly weakening the release gate.
    const both = run('--static', '--blocking');
    assert.equal(both.status, 1);
    assert.ok(both.stderr.includes('mutually exclusive'), both.stderr);
  });
});

test('a tool failure in the API diff fails even when non-blocking', () => {
  gitRepo(({ root, git, commit }) => {
    cleanFixture(root);
    mkdirSync(join(root, 'tooling', 'semver'), { recursive: true });
    mkdirSync(join(root, 'tooling', 'git'), { recursive: true });
    cpSync(join(HERE, 'check.mjs'), join(root, 'tooling', 'semver', 'check.mjs'));
    cpSync(join(HERE, '..', 'git', 'baseline.mjs'), join(root, 'tooling', 'git', 'baseline.mjs'));

    // The tool probe passes, then every diff exits 101 with a diagnostic that
    // matches none of the old text patterns — no diff ever ran, so
    // non-blocking must not wave it through as a warning.
    const bin = join(root, 'bin');
    mkdirSync(bin);
    writeFileSync(
      join(bin, 'cargo'),
      '#!/bin/sh\n[ "$1" = semver-checks ] && [ "$2" = --version ] && exit 0\necho "error: invalid lint table" >&2\nexit 101\n',
      { mode: 0o755 },
    );

    git('add', '--all');
    git('commit', '--quiet', '-m', 'release 0.1.0');
    git('tag', 'v0.1.0');
    commit('breaking change');

    const run = (...args) =>
      spawnSync(process.execPath, ['tooling/semver/check.mjs', ...args], {
        cwd: root,
        encoding: 'utf8',
        env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
      });

    assert.equal(run().status, 1);
    assert.equal(run('--blocking').status, 1);
  });
});


test('diffs the crates the baseline tag shipped and skips the names it did not publish', () => {
  gitRepo(({ root, git, commit }) => {
    // v0.1.0 shipped agents-hub and kept agents-hub-nshm private: nshm owes no
    // compatible API until its first upload.
    workspace(root);
    crateToml(root, 'agents-hub', { deps: '' });
    crateToml(root, 'agents-hub-nshm', { publish: 'false', deps: '' });
    mkdirSync(join(root, 'tooling', 'semver'), { recursive: true });
    mkdirSync(join(root, 'tooling', 'git'), { recursive: true });
    cpSync(join(HERE, 'check.mjs'), join(root, 'tooling', 'semver', 'check.mjs'));
    cpSync(join(HERE, '..', 'git', 'baseline.mjs'), join(root, 'tooling', 'git', 'baseline.mjs'));
    git('add', '--all');
    git('commit', '--quiet', '-m', 'release 0.1.0');
    git('tag', 'v0.1.0');
    // This head makes all six public.
    cleanFixture(root);
    commit('publish the runtime closure');

    const bin = join(root, 'bin');
    mkdirSync(bin);
    const log = join(root, 'cargo-args.log');
    writeFileSync(
      join(bin, 'cargo'),
      `#!/bin/sh\n[ "$1" = semver-checks ] && [ "$2" = --version ] && exit 0\necho "$@" >> "${log}"\nexit 100\n`,
      { mode: 0o755 },
    );

    const run = spawnSync(process.execPath, ['tooling/semver/check.mjs'], {
      cwd: root,
      encoding: 'utf8',
      env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
    });
    assert.equal(run.status, 0, run.stderr);

    const diffs = readFileSync(log, 'utf8');
    assert.ok(diffs.includes('-p agents-hub'), 'agents-hub shipped at v0.1.0 and must be diffed');
    assert.ok(diffs.includes('--all-features'), 'the API diff must cover every feature');
    assert.ok(!diffs.includes('-p agents-hub-nshm'), 'agents-hub-nshm was not published at v0.1.0');
    assert.ok(
      run.stdout.includes('agents-hub-nshm was not published at v0.1.0'),
      run.stdout,
    );
  });
});

test('checks default features separately when they differ from all features', () => {
  gitRepo(({ root, git, commit }) => {
    workspace(root);
    crateToml(root, 'agents-hub', {
      deps: '',
      features: 'default = ["all-drivers"]\nacp = []\nall-drivers = ["acp"]',
    });
    crateToml(root, 'agents-hub-nshm', {
      deps: 'agents-hub = { path = "../agents-hub", version = "0.2.0" }\n',
      features: 'default = []\nacp = ["agents-hub/acp"]',
    });
    mkdirSync(join(root, 'tooling', 'semver'), { recursive: true });
    mkdirSync(join(root, 'tooling', 'git'), { recursive: true });
    cpSync(join(HERE, 'check.mjs'), join(root, 'tooling', 'semver', 'check.mjs'));
    cpSync(join(HERE, '..', 'git', 'baseline.mjs'), join(root, 'tooling', 'git', 'baseline.mjs'));
    git('add', '--all');
    git('commit', '--quiet', '-m', 'release 0.1.0');
    git('tag', 'v0.1.0');
    commit('next');

    const bin = join(root, 'bin');
    mkdirSync(bin);
    const log = join(root, 'cargo-args.log');
    writeFileSync(
      join(bin, 'cargo'),
      `#!/bin/sh\n[ "$1" = semver-checks ] && [ "$2" = --version ] && exit 0\necho "$@" >> "${log}"\nexit 0\n`,
      { mode: 0o755 },
    );

    const run = spawnSync(process.execPath, ['tooling/semver/check.mjs'], {
      cwd: root,
      encoding: 'utf8',
      env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
    });
    assert.equal(run.status, 0, run.stderr);

    const lines = readFileSync(log, 'utf8').trim().split('\n');
    assert.ok(
      lines.includes(
        '--locked semver-checks check-release --manifest-path Cargo.toml -p agents-hub --baseline-rev v0.1.0 --all-features',
      ),
      lines.join('\n'),
    );
    assert.equal(
      lines.some(
        (line) => line.includes('-p agents-hub ') && line.includes('--default-features'),
      ),
      false,
      'agents-hub default features cover all features; no separate default run',
    );
    assert.ok(
      lines.includes(
        '--locked semver-checks check-release --manifest-path Cargo.toml -p agents-hub-nshm --baseline-rev v0.1.0 --all-features',
      ),
      lines.join('\n'),
    );
    assert.ok(
      lines.includes(
        '--locked semver-checks check-release --manifest-path Cargo.toml -p agents-hub-nshm --baseline-rev v0.1.0 --default-features',
      ),
      lines.join('\n'),
    );
  });
});

test('isolates CARGO_TARGET_DIR outside the workspace and clears stale target/semver-checks', () => {
  gitRepo(({ root, git, commit }) => {
    cleanFixture(root);
    mkdirSync(join(root, 'tooling', 'semver'), { recursive: true });
    mkdirSync(join(root, 'tooling', 'git'), { recursive: true });
    cpSync(join(HERE, 'check.mjs'), join(root, 'tooling', 'semver', 'check.mjs'));
    cpSync(join(HERE, '..', 'git', 'baseline.mjs'), join(root, 'tooling', 'git', 'baseline.mjs'));
    git('add', '--all');
    git('commit', '--quiet', '-m', 'release 0.1.0');
    git('tag', 'v0.1.0');
    commit('next');

    const staleRoot = join(root, 'target', 'semver-checks');
    mkdirSync(join(staleRoot, 'git-v0_1_0'), { recursive: true });
    writeFileSync(join(staleRoot, 'git-v0_1_0', 'sentinel'), 'stale');

    const bin = join(root, 'bin');
    mkdirSync(bin);
    const log = join(root, 'cargo-env.log');
    writeFileSync(
      join(bin, 'cargo'),
      `#!/bin/sh
[ "$1" = semver-checks ] && [ "$2" = --version ] && exit 0
if [ -e "${staleRoot}" ]; then state=exists; else state=removed; fi
printf '%s\\t%s\\n' "$CARGO_TARGET_DIR" "$state" >> "${log}"
exit 0
`,
      { mode: 0o755 },
    );

    const run = spawnSync(process.execPath, ['tooling/semver/check.mjs'], {
      cwd: root,
      encoding: 'utf8',
      env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
    });
    assert.equal(run.status, 0, run.stderr);
    assert.equal(existsSync(staleRoot), false);

    const lines = readFileSync(log, 'utf8').trim().split('\n');
    assert.ok(lines.length > 0, 'cargo semver-checks must have been invoked');
    for (const line of lines) {
      const [targetDir, staleState] = line.split('\t');
      assert.ok(targetDir, 'CARGO_TARGET_DIR must be set');
      assert.notEqual(targetDir, root, 'CARGO_TARGET_DIR must not equal rootDir');
      assert.equal(
        targetDir.startsWith(`${root}${sep}`),
        false,
        `CARGO_TARGET_DIR (${targetDir}) must live outside rootDir (${root})`,
      );
      assert.equal(staleState, 'removed', 'stale target/semver-checks must be removed before running');
      assert.equal(existsSync(targetDir), false, `temp CARGO_TARGET_DIR (${targetDir}) must be removed`);
    }
  });
});

test('fails closed when the baseline manifest cannot be read', () => {
  gitRepo(({ root, git, commit }) => {
    cleanFixture(root);
    mkdirSync(join(root, 'tooling', 'semver'), { recursive: true });
    mkdirSync(join(root, 'tooling', 'git'), { recursive: true });
    cpSync(join(HERE, 'check.mjs'), join(root, 'tooling', 'semver', 'check.mjs'));
    cpSync(join(HERE, '..', 'git', 'baseline.mjs'), join(root, 'tooling', 'git', 'baseline.mjs'));
    git('add', '--all');
    git('commit', '--quiet', '-m', 'release 0.1.0');
    git('tag', 'v0.1.0');
    // The tag's tree still lists the manifest, but its blob is gone: `ls-tree`
    // answers, `git show` does not. A gate that cannot read its baseline must
    // fail rather than treat the crate as unpublished.
    const rev = spawnSync('git', ['rev-parse', 'v0.1.0:crates/agents-hub-nshm/Cargo.toml'], {
      cwd: root,
      encoding: 'utf8',
    });
    assert.equal(rev.status, 0, rev.stderr);
    const manifest = rev.stdout.trim();
    rmSync(join(root, '.git', 'objects', manifest.slice(0, 2), manifest.slice(2)));
    commit('this head');

    const bin = join(root, 'bin');
    mkdirSync(bin);
    writeFileSync(
      join(bin, 'cargo'),
      '#!/bin/sh\n[ "$1" = semver-checks ] && [ "$2" = --version ] && exit 0\nexit 0\n',
      { mode: 0o755 },
    );

    const run = spawnSync(process.execPath, ['tooling/semver/check.mjs'], {
      cwd: root,
      encoding: 'utf8',
      env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
    });
    assert.equal(run.status, 1, run.stdout + run.stderr);
    assert.ok(run.stderr.includes('could not read'), run.stderr);
    assert.ok(!run.stdout.includes('was not published at v0.1.0'), run.stdout);
  });
});

function gitRepo(fn) {
  const root = mkdtempSync(join(tmpdir(), 'semver-check-'));
  scratch.push(root);
  const git = (...args) => {
    const result = spawnSync('git', ['-c', 'commit.gpgsign=false', ...args], { cwd: root, encoding: 'utf8' });
    assert.equal(result.status, 0, `git ${args.join(' ')}: ${result.stderr}`);
  };
  git('init', '--quiet', '--initial-branch', 'main');
  git('config', 'user.email', 'test@example.invalid');
  git('config', 'user.name', 'test');
  git('config', 'tag.gpgsign', 'false');
  const commit = (name) => {
    writeFileSync(join(root, name), name);
    git('add', name);
    git('commit', '--quiet', '-m', name);
  };
  fn({ root, git, commit });
  return root;
}

test('baselineTag is null without a v* tag or any git history', () => {
  // A directory that is not a repository at all answers "no baseline" too.
  assert.equal(baselineTag(fixture(cleanFixture)), null);
  gitRepo(({ root }) => assert.equal(baselineTag(root), null));
});

test('baselineTag is the previous stable tag on a tag commit and the newest stable tag elsewhere', () => {
  gitRepo(({ root, git, commit }) => {
    commit('one');
    assert.equal(baselineTag(root), null);
    git('tag', 'v0.1.0');
    // On the first release's own commit there is no predecessor to diff against.
    assert.equal(baselineTag(root), null);
    commit('two');
    assert.equal(baselineTag(root), 'v0.1.0');
    git('tag', 'v0.2.0');
    assert.equal(baselineTag(root), 'v0.1.0');
    commit('three');
    assert.equal(baselineTag(root), 'v0.2.0');
  });
});

test('baselineTag ignores a non-release tag between two releases', () => {
  gitRepo(({ root, git, commit }) => {
    commit('one');
    git('tag', 'v0.1.0');
    commit('two');
    git('tag', 'nightly-1');
    commit('three');
    git('tag', 'v0.2.0');
    // The non-release tag sits on the parent commit but is not a baseline.
    assert.equal(baselineTag(root), 'v0.1.0');
  });
});

test('baselineTag is null when only prerelease tags exist', () => {
  gitRepo(({ root, git, commit }) => {
    commit('one');
    git('tag', 'v0.1.0-rc.1');
    // A prerelease claims no registry version, so it is never a baseline.
    assert.equal(baselineTag(root), null);
    commit('two');
    git('tag', 'v0.1.0-rc.2');
    assert.equal(baselineTag(root), null);
  });
});

test('baselineTag prefers a stable tag over a newer prerelease', () => {
  gitRepo(({ root, git, commit }) => {
    commit('one');
    git('tag', 'v0.1.0');
    commit('two');
    git('tag', 'v0.2.0-rc.1');
    commit('three');
    git('tag', 'v0.2.0');
    // -v:refname puts v0.2.0-rc.1 first, but the rc is not a stable baseline.
    assert.equal(baselineTag(root), 'v0.1.0');
    commit('four');
    assert.equal(baselineTag(root), 'v0.2.0');
  });
});

test('baselineTag ignores a short alias tag that version sort ranks first', () => {
  gitRepo(({ root, git, commit }) => {
    commit('one');
    git('tag', 'v1.9.0');
    commit('two');
    // `v2` is a moving alias, not a release; only a full vX.Y.Z is a baseline.
    git('tag', 'v2');
    assert.equal(baselineTag(root), 'v1.9.0');
  });
});

test('baselineTag skips an alias tag on the parent of a release commit', () => {
  gitRepo(({ root, git, commit }) => {
    commit('one');
    git('tag', 'v1.9.0');
    commit('two');
    git('tag', 'v2');
    commit('three');
    git('tag', 'v2.0.0');
    // HEAD is the v2.0.0 release; the alias on its parent must not be the
    // predecessor the API diff compares against.
    assert.equal(baselineTag(root), 'v1.9.0');
  });
});
