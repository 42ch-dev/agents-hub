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
  isBinaryOnlyCrate,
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

// The internal edges the three public crates ship: each entry lists the crates
// below it in publish order, and each pin carries the workspace version.
const PUBLIC_DEPS = {
  'agents-hub': [],
  'agents-hub-nshm': ['agents-hub'],
  'agents-hub-cli': ['agents-hub'],
};

const CLI_BIN = '\n[[bin]]\nname = "agents-hub"\npath = "src/main.rs"\n';

// `publish = false`: never packaged for the registry, so the rules above do not
// reach them.
const PRIVATE_CRATES = ['agents-hub-fixtures', 'agents-hub-conformance', 'agents-hub-loopback'];

const cleanFixture = (root) => {
  workspace(root);
  for (const name of PUBLISHABLE) {
    const deps = PUBLIC_DEPS[name]
      .map((dep) => `${dep} = { path = "../${dep}", version = "0.2.0" }\n`)
      .join('');
    crateToml(root, name, { deps, extra: name === 'agents-hub-cli' ? CLI_BIN : '' });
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

const assertHasError = (errors, terms, label) =>
  assert.ok(
    errors.some((e) => terms.every((term) => e.includes(term))),
    `${label}: ${JSON.stringify(errors)}`,
  );

test('isSemver accepts release, pre-release and build forms', () => {
  for (const ok of ['0.1.0', '1.2.3-rc.1', '1.2.3+sha.abc']) assert.ok(isSemver(ok), ok);
  for (const bad of ['0.1', 'v1.2.3', '1.2.3-', '01.2.3', '1.2.3-01']) assert.ok(!isSemver(bad), bad);
});

test('publish gates crates.io targets and rejects publish = false or other registries', () => {
  assert.ok(publishesToCratesIo(undefined), 'an unset publish means the default registry');
  for (const publish of ['true', '"crates-io"', '["crates-io"]', '[ "crates-io" ]']) {
    const root = fixture(cleanFixture);
    crateToml(root, 'agents-hub', { publish });
    assert.deepEqual(checkManifests(root), [], `publish = ${publish} must be accepted`);
  }
  for (const publish of ['["other-registry"]', '["crates-io", "other-registry"]']) {
    const root = fixture(cleanFixture);
    crateToml(root, 'agents-hub', { publish });
    assertHasError(checkManifests(root), ['agents-hub', 'other-registry'], `publish = ${publish}`);
  }
  for (const name of PUBLISHABLE) {
    const root = fixture(cleanFixture);
    crateToml(root, name, { publish: 'false' });
    assertHasError(checkManifests(root), [name, 'publish = false'], name);
  }
});

test('rejects versionless internal path dependencies across required tables', () => {
  const cases = [
    ['bare dep', 'agents-hub-nshm', { deps: 'agents-hub = { path = "../agents-hub" }\n' }, ['agents-hub-nshm', 'agents-hub', 'version']],
    ['quoted dep', 'agents-hub-nshm', { deps: '"agents-hub" = { path = "../agents-hub" }\n' }, ['agents-hub-nshm', 'agents-hub', 'version']],
    ['build-dependencies', 'agents-hub', { extra: '\n[build-dependencies]\ncodegen = { path = "../codegen" }\n' }, ['agents-hub', 'build-dependencies', 'codegen', 'version']],
    ['target dependencies', 'agents-hub', { extra: `\n[target.'cfg(unix)'.dependencies]\nfoo = { path = "../foo" }\n` }, ['agents-hub', "[target.'cfg(unix)'.dependencies]", 'foo', 'version']],
    ['target build-dependencies', 'agents-hub', { extra: `\n[target.'cfg(unix)'.build-dependencies]\nfoo = { path = "../foo" }\n` }, ['agents-hub', "[target.'cfg(unix)'.build-dependencies]", 'foo', 'version']],
  ];
  for (const [label, crate, opts, terms] of cases) {
    const root = fixture(cleanFixture);
    crateToml(root, crate, opts);
    assertHasError(checkManifests(root), terms, label);
  }
});

test('resolves workspace-inherited dependencies against root entries (bare, quoted, pinned)', () => {
  const cases = [
    ['unpinned bare', 'foo = { path = "crates/foo" }', false],
    // Quoted keys are legal TOML; parseToml must unquote to match `workspace = true`.
    ['unpinned quoted', '"foo" = { path = "crates/foo" }', false],
    ['pinned', 'foo = { path = "crates/foo", version = "0.2.0" }', true],
  ];
  for (const [label, entry, ok] of cases) {
    const root = fixture((r) => {
      workspace(r, '0.2.0', `\n[workspace.dependencies]\n${entry}\n`);
      for (const name of PUBLISHABLE) crateToml(r, name);
      crateToml(r, 'agents-hub', { deps: 'foo = { workspace = true }\n' });
    });
    if (ok) assert.deepEqual(checkManifests(root), [], label);
    else assertHasError(checkManifests(root), ['agents-hub', 'foo', 'version'], label);
  }
});

test('leaves path-only dev-dependencies and private crates unchecked', () => {
  // cargo drops versionless dev-deps from the packaged manifest, so flagging
  // them would reject a legal tree; private crates never publish at all.
  const root = fixture(cleanFixture);
  crateToml(root, 'agents-hub', {
    extra: `\n[dev-dependencies]\nfoo = { path = "../foo" }\n\n[target.'cfg(unix)'.dev-dependencies]\nfoo = { path = "../foo" }\n`,
  });
  crateToml(root, 'agents-hub-conformance', {
    publish: 'false',
    deps: 'agents-hub = { path = "../agents-hub" }\n',
    extra: '\n[build-dependencies]\ncodegen = { path = "../codegen" }\n',
  });
  assert.deepEqual(checkManifests(root), []);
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

test('checks agents-hub tarball surface, nshm bins, workspace SemVer, and clean baseline', () => {
  assert.deepEqual(checkManifests(fixture(cleanFixture)), []);

  for (const [label, mutate, terms] of [
    ['fixture feature', (r) => crateToml(r, 'agents-hub', { features: 'fixture = []\n' }), ['agents-hub', 'fixture']],
    ['[[bin]]', (r) => crateToml(r, 'agents-hub', { extra: '\n[[bin]]\nname = "probe"\npath = "src/bin/probe.rs"\n' }), ['agents-hub', '[[bin]]']],
    ['[[bin]] with comment', (r) => crateToml(r, 'agents-hub', { extra: '\n[[bin]] # fixture\nname = "probe"\npath = "src/bin/probe.rs"\n' }), ['agents-hub', '[[bin]]']],
    ['non-SemVer workspace', (r) => workspace(r, '0.2'), ['SemVer']],
  ]) {
    const root = fixture(cleanFixture);
    mutate(root);
    assertHasError(checkManifests(root), terms, label);
  }

  for (const [label, crate, opts] of [
    ['commented [[bin]]', 'agents-hub', { extra: '\n# [[bin]]\n' }],
    ['nshm [[bin]]', 'agents-hub-nshm', { deps: 'agents-hub = { path = "../agents-hub", version = "0.2.0" }\n', extra: '\n[[bin]]\nname = "nshm-latency-fixture"\npath = "src/bin/nshm-latency-fixture.rs"\n' }],
  ]) {
    const root = fixture(cleanFixture);
    crateToml(root, crate, opts);
    assert.deepEqual(checkManifests(root), [], label);
  }
});

test('enforces crates.io manifest rules on agents-hub-cli', () => {
  assert.ok(PUBLISHABLE.includes('agents-hub-cli'));
  for (const [label, opts, terms] of [
    [
      'publish = false',
      { publish: 'false', deps: 'agents-hub = { path = "../agents-hub", version = "0.2.0" }\n' },
      ['agents-hub-cli', 'publish = false'],
    ],
    [
      'versionless path dep',
      { deps: 'agents-hub = { path = "../agents-hub" }\n' },
      ['agents-hub-cli', '`agents-hub`', 'without `version`'],
    ],
    [
      'exact pin',
      { deps: 'agents-hub = { path = "../agents-hub", version = "=0.2.0" }\n' },
      ['agents-hub-cli', 'exact SemVer pin'],
    ],
  ]) {
    const root = fixture(cleanFixture);
    crateToml(root, 'agents-hub-cli', { ...opts, extra: CLI_BIN });
    assertHasError(checkManifests(root), terms, label);
  }
});

test('isBinaryOnlyCrate requires a binary target and no library target', () => {
  const root = fixture(cleanFixture);
  const toml = (crate) =>
    parseToml(readFileSync(join(root, 'crates', crate, 'Cargo.toml'), 'utf8'));
  assert.equal(isBinaryOnlyCrate(root, 'agents-hub-cli', toml('agents-hub-cli')), true);
  assert.equal(isBinaryOnlyCrate(root, 'agents-hub', toml('agents-hub')), false);

  const withLibSource = fixture(cleanFixture);
  apiSource(withLibSource, 'agents-hub-cli', 'lib.rs', '');
  assert.equal(
    isBinaryOnlyCrate(withLibSource, 'agents-hub-cli', toml('agents-hub-cli')),
    false,
    'src/lib.rs is a library target',
  );

  const withLibTable = fixture(cleanFixture);
  const libTableManifest =
    '[package]\nname = "agents-hub-cli"\nversion.workspace = true\npublish = true\n' +
    '[[bin]]\nname = "agents-hub"\npath = "src/main.rs"\n[lib]\nname = "agents_hub_cli"\n';
  writeFileSync(join(withLibTable, 'crates/agents-hub-cli/Cargo.toml'), libTableManifest);
  assert.equal(
    isBinaryOnlyCrate(withLibTable, 'agents-hub-cli', parseToml(libTableManifest)),
    false,
    '[lib] is a library target',
  );

  const withMainOnly = fixture(cleanFixture);
  writeFileSync(
    join(withMainOnly, 'crates/agents-hub-cli/Cargo.toml'),
    '[package]\nname = "agents-hub-cli"\nversion.workspace = true\npublish = true\n',
  );
  apiSource(withMainOnly, 'agents-hub-cli', 'main.rs', 'fn main() {}\n');
  assert.equal(
    isBinaryOnlyCrate(withMainOnly, 'agents-hub-cli', null),
    true,
    'src/main.rs is a binary target',
  );

  const neither = fixture(cleanFixture);
  writeFileSync(
    join(neither, 'crates/agents-hub-cli/Cargo.toml'),
    '[package]\nname = "agents-hub-cli"\nversion.workspace = true\npublish = true\n',
  );
  assert.equal(isBinaryOnlyCrate(neither, 'agents-hub-cli', null), false);
});

const apiSource = (root, crate, file, source) => {
  const path = join(root, 'crates', crate, 'src', file);
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, source);
};

test('checkPublicApiEvolution enforces non_exhaustive and masks char/string/comment text', () => {
  for (const [crate, file, source, expected] of [
    ['agents-hub', 'contracts.rs', 'pub enum Evolving { One }\n', /public enum Evolving must be #\[non_exhaustive\]/],
    ['agents-hub-nshm', 'views.rs', 'pub struct Request { pub prompt: String }\n', /public struct Request must be #\[non_exhaustive\]/],
    ['agents-hub', 'handles.rs', 'pub struct PublicTuple(pub String);\n', /public struct PublicTuple must be #\[non_exhaustive\]/],
    ['agents-hub', 'contracts.rs', ["const QUOTE: char = '\"';", 'pub enum Evolving { One }', "const END: char = '\"';", ''].join('\n'), /public enum Evolving must be #\[non_exhaustive\]/],
  ]) {
    const root = fixture(cleanFixture);
    apiSource(root, crate, file, source);
    assert.match(checkPublicApiEvolution(root)[0], expected);
  }

  const clean = fixture(cleanFixture);
  apiSource(clean, 'agents-hub', 'capability.rs', `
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
  assert.deepEqual(checkPublicApiEvolution(clean), []);
});

test('checkPublicApiEvolution skips binary-only crates but audits them when a library target exists', () => {
  const binary = fixture(cleanFixture);
  apiSource(binary, 'agents-hub-cli', 'main.rs', 'pub enum Cli { One }\n');
  assert.deepEqual(checkPublicApiEvolution(binary), []);

  const library = fixture(cleanFixture);
  apiSource(library, 'agents-hub-cli', 'lib.rs', 'pub enum Cli { One }\n');
  assert.match(checkPublicApiEvolution(library)[0], /public enum Cli must be #\[non_exhaustive\]/);
});

test('checkPublicApiEvolution follows pub use selectors and skips private modules', () => {
  const cases = [
    ['direct re-export', 'pub use driver::Driver;\n', [['driver.rs', 'pub struct Driver { pub prompt: String }\n'], ['internal.rs', 'pub struct Internal { pub prompt: String }\n']], /driver\.rs:1: public struct Driver must be #\[non_exhaustive\]/],
    ['nested path', 'pub use driver::Driver;\npub use foo::{bar::Baz};\n', [['driver.rs', 'pub struct Driver { prompt: String }\n'], ['foo/bar.rs', 'pub struct Baz { pub prompt: String }\n']], /foo\/bar\.rs:1: public struct Baz must be #\[non_exhaustive\]/],
    ['self re-export', 'pub use driver::Driver;\npub use foo::{self};\n', [['driver.rs', 'pub struct Driver { prompt: String }\n'], ['foo.rs', 'pub struct Foo { pub prompt: String }\n']], /foo\.rs:1: public struct Foo must be #\[non_exhaustive\]/],
    ['glob re-export', 'pub use driver::Driver;\npub use foo::*;\n', [['driver.rs', 'pub struct Driver { prompt: String }\n'], ['foo/mod.rs', 'pub mod nested;\n'], ['foo/nested.rs', 'pub struct Nested { pub prompt: String }\n']], /foo\/nested\.rs:1: public struct Nested must be #\[non_exhaustive\]/],
  ];
  for (const [label, lib, files, expected] of cases) {
    const root = fixture(cleanFixture);
    apiSource(root, 'agents-hub', 'lib.rs', lib);
    for (const [file, source] of files) apiSource(root, 'agents-hub', file, source);
    const errors = checkPublicApiEvolution(root);
    assert.equal(errors.length, 1, `${label}: ${errors.join('\n')}`);
    assert.match(errors[0], expected, label);
  }
});

test('rejects exact = SemVer pins and accepts caret, range, and path deps', () => {
  const cases = [
    ['direct string =1.2.3', 'foo = "=1.2.3"\n', ''],
    ['spaced string = 0.2.5', 'foo = "= 0.2.5"\n', ''],
    ['inline table', 'foo = { version = "=5.9.0", default-features = false }\n', ''],
    ['compound req', 'foo = { version = ">=1.0.0, =1.2.3" }\n', ''],
    ['build-dependencies', '', '\n[build-dependencies]\ncodegen = "=0.4.0"\n'],
    ['target-specific', '', `\n[target.'cfg(unix)'.dependencies]\nfoo = { version = "=1.0.0" }\n`],
  ];
  for (const [label, deps, extra] of cases) {
    const root = fixture(cleanFixture);
    crateToml(root, 'agents-hub', { deps, extra });
    assertHasError(checkManifests(root), ['agents-hub', 'exact SemVer pin'], label);
  }

  const ok = fixture(cleanFixture);
  crateToml(ok, 'agents-hub', {
    deps: [
      'a = "5.9.0"',
      'b = "0.169"',
      'c = ">=1.0, <2.0"',
      'd = "^1.2.3"',
      'e = { version = "0.2.5", optional = true }',
      'f = { version = ">=1.0.0, <=2.0.0" }',
    ].join('\n'),
  });
  assert.deepEqual(checkManifests(ok), []);
});

// Copies the checker and baseline helper into a git fixture, with a fake cargo
// on PATH so the CLI can be spawned from inside it.
function cliFixture(root, cargoBody) {
  mkdirSync(join(root, 'tooling', 'semver'), { recursive: true });
  mkdirSync(join(root, 'tooling', 'git'), { recursive: true });
  cpSync(join(HERE, 'check.mjs'), join(root, 'tooling', 'semver', 'check.mjs'));
  cpSync(join(HERE, '..', 'git', 'baseline.mjs'), join(root, 'tooling', 'git', 'baseline.mjs'));
  const bin = join(root, 'bin');
  mkdirSync(bin);
  writeFileSync(join(bin, 'cargo'), `#!/bin/sh\n${cargoBody}`, { mode: 0o755 });
  return bin;
}

const runCheck = (root, bin, ...args) =>
  spawnSync(process.execPath, ['tooling/semver/check.mjs', ...args], {
    cwd: root,
    encoding: 'utf8',
    env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
  });

const PROBE_OK = '[ "$1" = semver-checks ] && [ "$2" = --version ] && exit 0';

function withTaggedCli(cargoBody, fn, setup = cleanFixture) {
  gitRepo((ctx) => {
    setup(ctx.root);
    const body = typeof cargoBody === 'function' ? cargoBody(ctx.root) : cargoBody;
    const bin = cliFixture(ctx.root, body);
    ctx.git('add', '--all');
    ctx.git('commit', '--quiet', '-m', 'release 0.1.0');
    ctx.git('tag', 'v0.1.0');
    fn({ ...ctx, bin });
  });
}

test('main skips the API diff when the fixture dir has no v* tag', () => {
  assert.equal(main(fixture(cleanFixture)), 0);
});

test('the API diff blocks off a tag commit only with --blocking', () => {
  withTaggedCli(`${PROBE_OK}\nexit 100\n`, ({ root, bin, commit }) => {
    commit('breaking change');
    assert.equal(runCheck(root, bin).status, 0);
    assert.equal(runCheck(root, bin, '--blocking').status, 1);
  });
});

test('the API diff blocks on a release tag commit without --blocking', () => {
  withTaggedCli(`${PROBE_OK}\nexit 100\n`, ({ root, bin, git }) => {
    git('commit', '--quiet', '--allow-empty', '-m', 'release 0.2.0');
    git('tag', 'v0.2.0');
    const run = runCheck(root, bin);
    assert.equal(run.status, 1, run.stderr);
  });
});

test('--static checks the manifests and never runs the API diff', () => {
  withTaggedCli(
    (root) => `echo "$@" >> "${join(root, 'cargo-args.log')}"\nexit 100\n`,
    ({ root, bin, commit }) => {
      commit('breaking change');
      const log = join(root, 'cargo-args.log');
      const statik = runCheck(root, bin, '--static');
      assert.equal(statik.status, 0, statik.stderr);
      assert.equal(existsSync(log), false, 'the API diff must not run under --static');

      crateToml(root, 'agents-hub', { publish: 'false' });
      assert.equal(runCheck(root, bin, '--static').status, 1);

      const both = runCheck(root, bin, '--static', '--blocking');
      assert.equal(both.status, 1);
      assert.ok(both.stderr.includes('mutually exclusive'), both.stderr);
    },
  );
});

test('a tool failure in the API diff fails even when non-blocking', () => {
  withTaggedCli(
    `${PROBE_OK}\necho "error: invalid lint table" >&2\nexit 101\n`,
    ({ root, bin, commit }) => {
      commit('breaking change');
      assert.equal(runCheck(root, bin).status, 1);
      assert.equal(runCheck(root, bin, '--blocking').status, 1);
    },
  );
});

test('diffs the crates the baseline tag shipped and skips the names it did not publish', () => {
  withTaggedCli(
    (root) => `${PROBE_OK}\necho "$@" >> "${join(root, 'cargo-args.log')}"\nexit 100\n`,
    ({ root, bin, commit }) => {
      cleanFixture(root);
      commit('publish the runtime closure');

      const run = runCheck(root, bin);
      assert.equal(run.status, 0, run.stderr);
      const diffs = readFileSync(join(root, 'cargo-args.log'), 'utf8');
      assert.ok(diffs.includes('-p agents-hub'));
      assert.ok(diffs.includes('--all-features'));
      assert.ok(!diffs.includes('-p agents-hub-nshm'));
      assert.ok(run.stdout.includes('agents-hub-nshm was not published at v0.1.0'), run.stdout);
    },
    (root) => {
      workspace(root);
      crateToml(root, 'agents-hub', { deps: '' });
      crateToml(root, 'agents-hub-nshm', { publish: 'false', deps: '' });
      crateToml(root, 'agents-hub-cli', { deps: '', extra: CLI_BIN });
    },
  );
});

test('skips binary-only crates in the API diff even when the baseline tag published them', () => {
  withTaggedCli(
    (root) => `${PROBE_OK}\necho "$@" >> "${join(root, 'cargo-args.log')}"\nexit 0\n`,
    ({ root, bin, commit }) => {
      commit('next');
      const run = runCheck(root, bin);
      assert.equal(run.status, 0, run.stderr);
      const diffs = readFileSync(join(root, 'cargo-args.log'), 'utf8');
      assert.ok(diffs.includes('-p agents-hub '));
      assert.ok(!diffs.includes('-p agents-hub-cli'), diffs);
      assert.ok(run.stdout.includes('agents-hub-cli is a binary-only crate'), run.stdout);
    },
  );
});

test('checks default features separately when they differ from all features', () => {
  withTaggedCli(
    (root) => `${PROBE_OK}\necho "$@" >> "${join(root, 'cargo-args.log')}"\nexit 0\n`,
    ({ root, bin, commit }) => {
      commit('next');

      const run = runCheck(root, bin);
      assert.equal(run.status, 0, run.stderr);
      const lines = readFileSync(join(root, 'cargo-args.log'), 'utf8').trim().split('\n');
      const base = '--locked semver-checks check-release --manifest-path Cargo.toml -p';
      assert.ok(lines.includes(`${base} agents-hub --baseline-rev v0.1.0 --all-features`), lines.join('\n'));
      assert.equal(lines.some((l) => l.includes('-p agents-hub ') && l.includes('--default-features')), false);
      assert.ok(lines.includes(`${base} agents-hub-nshm --baseline-rev v0.1.0 --all-features`), lines.join('\n'));
      assert.ok(lines.includes(`${base} agents-hub-nshm --baseline-rev v0.1.0 --default-features`), lines.join('\n'));
    },
    (root) => {
      workspace(root);
      crateToml(root, 'agents-hub', {
        deps: '',
        features: 'default = ["all-drivers"]\nacp = []\nall-drivers = ["acp"]',
      });
      crateToml(root, 'agents-hub-nshm', {
        deps: 'agents-hub = { path = "../agents-hub", version = "0.2.0" }\n',
        features: 'default = []\nacp = ["agents-hub/acp"]',
      });
      crateToml(root, 'agents-hub-cli', { deps: '', extra: CLI_BIN });
    },
  );
});

test('isolates CARGO_TARGET_DIR outside the workspace and clears stale target/semver-checks', () => {
  withTaggedCli(
    (root) => {
      const staleRoot = join(root, 'target', 'semver-checks');
      const log = join(root, 'cargo-env.log');
      return `${PROBE_OK}
if [ -e "${staleRoot}" ]; then state=exists; else state=removed; fi
printf '%s\\t%s\\n' "$CARGO_TARGET_DIR" "$state" >> "${log}"
exit 0
`;
    },
    ({ root, bin, commit }) => {
      commit('next');
      const staleRoot = join(root, 'target', 'semver-checks');
      mkdirSync(join(staleRoot, 'git-v0_1_0'), { recursive: true });
      writeFileSync(join(staleRoot, 'git-v0_1_0', 'sentinel'), 'stale');

      const run = runCheck(root, bin);
      assert.equal(run.status, 0, run.stderr);
      assert.equal(existsSync(staleRoot), false);
      const lines = readFileSync(join(root, 'cargo-env.log'), 'utf8').trim().split('\n');
      assert.ok(lines.length > 0, 'cargo semver-checks must have been invoked');
      for (const line of lines) {
        const [targetDir, staleState] = line.split('\t');
        assert.ok(targetDir && targetDir !== root && !targetDir.startsWith(`${root}${sep}`), targetDir);
        assert.equal(staleState, 'removed');
        assert.equal(existsSync(targetDir), false);
      }
    },
  );
});

test('fails closed when the baseline manifest cannot be read', () => {
  withTaggedCli(`${PROBE_OK}\nexit 0\n`, ({ root, bin, commit }) => {
    const rev = spawnSync('git', ['rev-parse', 'v0.1.0:crates/agents-hub-nshm/Cargo.toml'], {
      cwd: root,
      encoding: 'utf8',
    });
    assert.equal(rev.status, 0, rev.stderr);
    const manifest = rev.stdout.trim();
    rmSync(join(root, '.git', 'objects', manifest.slice(0, 2), manifest.slice(2)));
    commit('this head');

    const run = runCheck(root, bin);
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

test('baselineTag selects the newest eligible stable vX.Y.Z tag', () => {
  assert.equal(baselineTag(fixture(cleanFixture)), null);
  const scenarios = [
    ['empty repo', [], null],
    ['first release and progression', [['c1', 'v0.1.0', null], ['c2', null, 'v0.1.0'], ['c3', 'v0.2.0', 'v0.1.0'], ['c4', null, 'v0.2.0']]],
    ['non-release tag between releases', [['c1', 'v0.1.0'], ['c2', 'nightly-1'], ['c3', 'v0.2.0']], 'v0.1.0'],
    ['prerelease tags only', [['c1', 'v0.1.0-rc.1'], ['c2', 'v0.1.0-rc.2']], null],
    ['stable preferred over newer prerelease', [['c1', 'v0.1.0'], ['c2', 'v0.2.0-rc.1'], ['c3', 'v0.2.0', 'v0.1.0'], ['c4', null, 'v0.2.0']]],
    ['short alias ignored off-tag', [['c1', 'v1.9.0'], ['c2', 'v2']], 'v1.9.0'],
    ['short alias skipped on release parent', [['c1', 'v1.9.0'], ['c2', 'v2'], ['c3', 'v2.0.0']], 'v1.9.0'],
  ];
  for (const [label, steps, finalExpected] of scenarios) {
    gitRepo(({ root, git, commit }) => {
      for (const [name, tag, expected] of steps) {
        commit(name);
        if (tag) git('tag', tag);
        if (expected !== undefined) assert.equal(baselineTag(root), expected, `${label} @ ${name}`);
      }
      if (finalExpected !== undefined) assert.equal(baselineTag(root), finalExpected, label);
    });
  }
});
