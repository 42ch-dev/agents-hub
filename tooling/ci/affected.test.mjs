// The selector is exercised through its pure entry point with `cargo metadata`
// shapes from a synthetic workspace and a stand-in for `cargo tree`; the real
// Cargo resolver, Git and the workflow are asserted from the checked-in files.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import test from 'node:test';
import { classify, isGlobalTrigger, validateSelection } from './affected.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = join(HERE, '..', '..');
const ROOT_DIR = '/workspace';

// Build a `cargo metadata` document whose members live at crates/<name>. A dep
// with `active: false` is declared with a path but absent from the resolve
// graph, like an inactive optional dependency.
function workspace(specs, rootDir = ROOT_DIR) {
  const directory = (name) => `${rootDir}/crates/${name}`;
  const packages = specs.map((spec) => ({
    id: `path+file://${directory(spec.name)}#0.1.0`,
    name: spec.name,
    manifest_path: `${directory(spec.name)}/Cargo.toml`,
    dependencies: (spec.deps ?? []).map((dep) => ({
      name: dep.name,
      kind: dep.kind ?? null,
      optional: dep.optional ?? false,
      features: dep.features ?? [],
      path: directory(dep.name),
      target: null,
    })),
    targets: spec.targets ?? [{ kind: ['lib'], 'required-features': [] }],
  }));
  const packagesByName = new Map(packages.map((pkg) => [pkg.name, pkg]));
  const nodes = specs.map((spec) => ({
    id: packagesByName.get(spec.name).id,
    deps: (spec.deps ?? [])
      .filter((dep) => dep.active !== false)
      .map((dep) => ({
        pkg: packagesByName.get(dep.name).id,
        dep_kinds: [{ kind: dep.kind ?? null, target: null }],
      })),
  }));
  return { packages, resolve: { nodes }, workspace_members: packages.map((pkg) => pkg.id) };
}

// `cargo tree -f "{p}|{f}"` output for exactly the named members.
function treeFrom(featuresByName) {
  return (names) => {
    const chosen = names === null ? null : new Set(names);
    return [...featuresByName]
      .filter(([name]) => chosen === null || chosen.has(name))
      .map(([name, features]) => `${name}|${features.join(' ')}`)
      .join('\n');
  };
}

function select(specs, paths, { event = 'pull_request', tree } = {}) {
  const metadata = workspace(specs);
  const features = new Map(specs.map((spec) => [spec.name, []]));
  return classify({
    event,
    paths,
    metadata,
    rootDir: ROOT_DIR,
    tree: tree ?? treeFrom(features),
  }).args;
}

// A job's steps start at a six-space `- name:` or `- uses:`; splitting there
// keeps each step's keys and body together without parsing the YAML.
const STEP_START = /(?=^ {6}- (?:name|uses):)/m;


const leafAndOther = [{ name: 'leaf' }, { name: 'other' }];

test('a leaf-crate change selects only that crate', () => {
  assert.equal(select(leafAndOther, ['crates/leaf/src/lib.rs']), '-p leaf');
});

test('a change to a shared base selects the whole workspace', () => {
  const specs = [
    { name: 'base' },
    { name: 'mid', deps: [{ name: 'base' }] },
    { name: 'top', deps: [{ name: 'mid' }] },
  ];
  assert.equal(select(specs, ['crates/base/src/lib.rs']), '--workspace');
});

test('a selected package pulls its workspace dev-dependency closure in', () => {
  // The consumer dev-depends on runtime: narrowing must include runtime and
  // runtime's own consumers, not the consumer alone.
  const specs = [
    { name: 'runtime' },
    { name: 'consumer-tests', deps: [{ name: 'runtime', kind: 'dev' }] },
    { name: 'other' },
  ];
  assert.equal(
    select(specs, ['crates/consumer-tests/tests/consumer_mvp.rs']),
    '-p consumer-tests -p runtime',
  );
});

test('dev-dependencies of a selected package are included recursively', () => {
  // daemon dev-depends on knowledge and spi; knowledge normally depends on spi.
  const specs = [
    { name: 'spi' },
    { name: 'knowledge', deps: [{ name: 'spi' }] },
    {
      name: 'daemon',
      deps: [
        { name: 'knowledge', kind: 'dev' },
        { name: 'spi', kind: 'dev' },
      ],
    },
    { name: 'other' },
  ];
  assert.equal(
    select(specs, ['crates/daemon/src/lib.rs']),
    '-p daemon -p knowledge -p spi',
  );
});

test('a build-dependency consumer is selected', () => {
  const specs = [
    { name: 'tool' },
    { name: 'consumer', deps: [{ name: 'tool', kind: 'build' }] },
    { name: 'other' },
  ];
  assert.equal(select(specs, ['crates/tool/src/lib.rs']), '-p consumer -p tool');
});

test('an inactive optional path dependency still selects its consumer', () => {
  const specs = [
    { name: 'dep' },
    { name: 'consumer', deps: [{ name: 'dep', optional: true, active: false }] },
    { name: 'other' },
  ];
  assert.equal(select(specs, ['crates/dep/src/lib.rs']), '-p consumer -p dep');
});

test('a change touching two package roots selects both owners', () => {
  const specs = [{ name: 'a' }, { name: 'b' }, { name: 'c' }];
  assert.equal(select(specs, ['crates/a/src/lib.rs', 'crates/b/src/lib.rs']), '-p a -p b');
});

test('a member root is a path prefix, not a string prefix', () => {
  const specs = [{ name: 'foo' }, { name: 'foo-bar' }];
  assert.equal(select(specs, ['crates/foo-bar/src/lib.rs']), '-p foo-bar');
});

test('a real cross-package move reports both the old and new owner', (t) => {
  const root = mkdtempSync(join(tmpdir(), 'affected-rename-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const env = {
    ...process.env,
    GIT_CONFIG_GLOBAL: '/dev/null',
    GIT_CONFIG_SYSTEM: '/dev/null',
    GIT_CONFIG_NOSYSTEM: '1',
    GIT_AUTHOR_NAME: 'test',
    GIT_AUTHOR_EMAIL: 'test@example.invalid',
    GIT_COMMITTER_NAME: 'test',
    GIT_COMMITTER_EMAIL: 'test@example.invalid',
  };
  const git = (...args) => {
    const result = spawnSync('git', args, { cwd: root, encoding: 'utf8', env });
    assert.equal(result.status, 0, `git ${args.join(' ')}: ${result.stderr}`);
    return result.stdout.trim();
  };
  git('init', '--quiet', '--initial-branch', 'main');
  git('config', 'commit.gpgsign', 'false');
  mkdirSync(join(root, 'crates/a/src'), { recursive: true });
  mkdirSync(join(root, 'crates/b/src'), { recursive: true });
  writeFileSync(join(root, 'crates/a/src/lib.rs'), 'pub fn moved() {}\n');
  writeFileSync(join(root, 'crates/b/src/lib.rs'), 'pub fn b() {}\n');
  git('add', '--all');
  git('commit', '--quiet', '-m', 'base');
  const base = git('rev-parse', 'HEAD');
  git('mv', 'crates/a/src/lib.rs', 'crates/b/src/moved.rs');
  git('commit', '--quiet', '-m', 'move across crates');
  const head = git('rev-parse', 'HEAD');
  const result = spawnSync(
    process.execPath,
    [
      '--input-type=module',
      '-e',
      `import { changedPaths } from ${JSON.stringify(pathToFileURL(join(HERE, 'affected.mjs')).href)}; console.log(JSON.stringify(changedPaths(process.argv[1], process.argv[2])))`,
      base,
      head,
    ],
    { cwd: root, encoding: 'utf8', env },
  );
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(JSON.parse(result.stdout), ['crates/a/src/lib.rs', 'crates/b/src/moved.rs']);
});

test('global paths always select the whole workspace', () => {
  const global = [
    'Cargo.toml',
    'Cargo.lock',
    '.cargo/config.toml',
    '.config/nextest.toml',
    '.github/workflows/ci.yml',
    'tooling/ci/affected.mjs',
    '.agents/specs/thing.md',
    'rust-toolchain.toml',
    'clippy.toml',
  ];
  for (const path of global) {
    assert.equal(select(leafAndOther, ['crates/leaf/src/lib.rs', path]), '--workspace', path);
  }
  // A crate's own manifest is inside its member root, so it is not global.
  assert.equal(isGlobalTrigger('crates/leaf/Cargo.toml'), false);
  // Paths that belong to no agents-hub member are not global triggers either.
  for (const path of ['.sqlx/query-abc.json', 'bindings/node/index.js', 'docs/guide.md', 'deny.toml']) {
    assert.equal(isGlobalTrigger(path), false, path);
  }
});

test('an empty, unreadable or unowned change selects the whole workspace', () => {
  assert.equal(select(leafAndOther, []), '--workspace');
  assert.equal(select(leafAndOther, ['README.md']), '--workspace');
  assert.equal(select(leafAndOther, ['crates/unknown/src/lib.rs']), '--workspace');
  const metadata = workspace(leafAndOther);
  assert.equal(
    classify({ event: 'pull_request', paths: ['crates/leaf/src/lib.rs'], metadata: {}, tree: () => '' })
      .args,
    '--workspace',
  );
});

test('only a pull request or merge queue may narrow the run', () => {
  const metadata = workspace(leafAndOther);
  const tree = treeFrom(new Map(leafAndOther.map((spec) => [spec.name, []])));
  for (const event of ['push', 'schedule', 'workflow_dispatch', undefined, '']) {
    const { args } = classify({
      event,
      paths: ['crates/leaf/src/lib.rs'],
      metadata,
      rootDir: ROOT_DIR,
      tree,
    });
    assert.equal(args, '--workspace', String(event));
  }
  const { args } = classify({
    event: 'merge_group',
    paths: ['crates/leaf/src/lib.rs'],
    metadata,
    rootDir: ROOT_DIR,
    tree,
  });
  assert.equal(args, '-p leaf');
});

test('the selection is deterministic and valid', () => {
  const specs = [{ name: 'a' }, { name: 'b' }, { name: 'c' }];
  const forward = select(specs, ['crates/a/src/lib.rs', 'crates/c/src/lib.rs']);
  assert.equal(forward, '-p a -p c');
  assert.equal(validateSelection('--workspace'), true);
  assert.equal(validateSelection('-p agents-hub -p agents-hub-nshm'), true);
  assert.equal(validateSelection('--workspace -p a'), false);
  assert.equal(validateSelection('-p  a'), false);
  assert.equal(validateSelection('junk'), false);
});

test('a feature activated by another workspace member pulls that member in', () => {
  const specs = [
    { name: 'lib' },
    { name: 'tool', deps: [{ name: 'lib' }] },
    { name: 'activator', deps: [{ name: 'lib', features: ['gated'] }] },
    { name: 'other' },
  ];
  const tree = (names) => {
    const chosen = new Set(names ?? ['lib', 'tool', 'activator']);
    chosen.add('lib');
    // The full workspace activates gated through activator. A subset that does
    // not include activator must lose it, then repair by adding that member.
    const gated = names === null || chosen.has('activator');
    return [...chosen]
      .sort()
      .map((name) => `${name}|${name === 'lib' && gated ? 'gated implied' : ''}`)
      .join('\n');
  };
  assert.equal(
    select(specs, ['crates/tool/src/lib.rs'], { tree }),
    '-p activator -p tool',
  );
});

test('a workspace dependency member losing a feature fails closed', () => {
  const specs = [
    { name: 'dep' },
    { name: 'consumer', deps: [{ name: 'dep' }] },
    { name: 'other' },
  ];
  const tree = (names) => {
    const chosen = new Set(names ?? ['dep', 'consumer', 'other']);
    chosen.add('dep');
    const full = names === null;
    return [...chosen]
      .sort()
      .map((name) => `${name}|${name === 'dep' && full ? 'gated' : ''}`)
      .join('\n');
  };
  assert.equal(select(specs, ['crates/consumer/src/lib.rs'], { tree }), '--workspace');
});

test('a feature mismatch without a workspace activator selects the whole workspace', () => {
  const specs = [
    { name: 'lib' },
    { name: 'tool', deps: [{ name: 'lib' }] },
    { name: 'activator', deps: [{ name: 'lib' }] },
  ];
  const tree = (names) => {
    const chosen = new Set(names ?? ['lib', 'tool', 'activator']);
    if (chosen.has('tool')) chosen.add('lib');
    const full = names === null;
    return [...chosen]
      .sort()
      .map((name) => `${name}|${name === 'tool' && full ? 'gated' : ''}`)
      .join('\n');
  };
  assert.equal(select(specs, ['crates/tool/src/lib.rs'], { tree }), '--workspace');
});

test('a deduplicated tree marker is not a feature', () => {
  const specs = [{ name: 'lib' }, { name: 'tool', deps: [{ name: 'lib' }] }, { name: 'other' }];
  const tree = (names) => {
    const chosen = new Set(names ?? ['lib', 'tool', 'other']);
    return [...chosen].sort().map((name) => `${name}|${name === 'lib' ? '(*) gated' : ''}`).join('\n');
  };
  assert.equal(select(specs, ['crates/lib/src/lib.rs'], { tree }), '-p lib -p tool');
});

test('an unmet required-features target selects the whole workspace', () => {
  const specs = [
    { name: 'lib', targets: [{ kind: ['test'], 'required-features': ['gated'] }] },
    { name: 'tool', deps: [{ name: 'lib' }] },
    { name: 'other' },
  ];
  assert.equal(select(specs, ['crates/lib/src/lib.rs']), '--workspace');
});

test('a feature-tree failure selects the whole workspace', () => {
  const tree = () => {
    throw new Error('cargo tree failed');
  };
  assert.equal(select(leafAndOther, ['crates/leaf/src/lib.rs'], { tree }), '--workspace');
});

test('the nextest ci profile keeps native semantics and bounds a hung test', () => {
  const config = readFileSync(join(ROOT, '.config/nextest.toml'), 'utf8');
  assert.match(
    config,
    /nextest-version\s*=\s*\{\s*required\s*=\s*"0\.9\.150",\s*recommended\s*=\s*"0\.9\.152"\s*\}/,
  );
  assert.match(config, /\[profile\.ci\]/);
  assert.match(config, /fail-fast\s*=\s*false/);
  assert.match(config, /retries\s*=\s*0/);
  assert.match(
    config,
    /slow-timeout\s*=\s*\{\s*period\s*=\s*"180s",\s*terminate-after\s*=\s*2,\s*grace-period\s*=\s*"10s"\s*\}/,
  );
  assert.match(config, /\[profile\.ci\.junit\]/);
  assert.match(config, /path\s*=\s*"junit\.xml"/);
  // A default-filter would change which tests run independently of selection.
  assert.doesNotMatch(config, /default-filter/);
});

test('the tests lane selects from the base copy and shards every event', () => {
  const workflow = readFileSync(join(ROOT, '.github/workflows/ci.yml'), 'utf8');
  const start = workflow.indexOf('\n  tests:');
  const end = workflow.indexOf('\n  nshm:');
  assert.ok(start > 0 && end > start, 'tests job found');
  const job = workflow.slice(start, end);

  // The clone must carry the merge base and the base's own classifier.
  assert.match(job, /fetch-depth: 0/);
  // Every event uses nextest, so its pinned install must not be event-gated.
  const install = job.split(STEP_START).find((block) => block.includes('nextest@0.9.152'));
  assert.ok(install, 'nextest install step found');
  assert.doesNotMatch(install, /^ {8}if:/m);

  // Trusted classifier: base-commit copy, validated output, no eval, and a
  // --workspace fallback for every failure.
  assert.ok(job.includes('git show "${BASE_SHA}:tooling/ci/affected.mjs"'));
  assert.ok(job.includes('selection=--workspace'));
  assert.ok(job.includes('^-p\\ [A-Za-z0-9_-]{1,64}'));
  assert.doesNotMatch(job, /\beval\b/);
  assert.match(
    job,
    /- name: Select affected packages\n\s+id: affected\n\s+if: github\.event_name == 'pull_request' \|\| github\.event_name == 'merge_group'/,
  );
  // Preparation creates the two-parent merge commit that the checkout and
  // selector share; a missing or invalid preparation falls back to --workspace.
  assert.ok(job.includes('steps.prepare-merge.outputs.sha'));
  assert.ok(job.includes('git merge-tree --write-tree'));
  assert.ok(!job.includes('github.event.pull_request.merge_commit_sha'));

  // Pull requests and merge queues run selected-package nextest plus doctests,
  // which nextest cannot run; main and schedule use the full workspace.
  assert.match(
    job,
    /cargo nextest run --locked "\$\{cargo_args\[@\]\}" "\$\{features\[@\]\}" "\$\{run_args\[@\]\}"/,
  );
  assert.match(job, /run_args=\(--profile ci --no-fail-fast "\$empty" --partition "slice:\$partition"\)/);
  assert.match(job, /cargo test --locked --doc "\$\{cargo_args\[@\]\}" "\$\{features\[@\]\}"/);
  // PD-9: never --all-features, which would enable loopback real-binaries and
  // conformance tier2; features are derived from the selection instead.
  assert.doesNotMatch(job, /--all-features/);
  assert.ok(job.includes('*" --workspace "* | *" -p agents-hub "*) groups+=(agents-hub/all-drivers) ;;'));
  assert.ok(
    job.includes('*" --workspace "* | *" -p agents-hub-nshm "*) groups+=(agents-hub-nshm/all-drivers) ;;'),
  );
  assert.ok(job.includes('features=(--features "$(IFS=,; echo "${groups[*]}")")'));
  // A failed nextest run must still report doctests; a failed setup or
  // selection has no selection to report and must not run them. Doctests also
  // run in one leg only, so the two halves never execute them twice.
  assert.match(
    job,
    /- name: Doctests\n\s+if: always\(\) && !cancelled\(\) && steps\.build-tests\.outcome == 'success' && matrix\.leg == 'shard-1' && \(github\.event_name != 'pull_request' && github\.event_name != 'merge_group' \|\| steps\.affected\.outcome == 'success'\)/,
  );
  // Exactly one doctest guard belongs to a step; cache saving uses shard-2.
  const doctestGuards = [...job.matchAll(/^ {8}if:.*matrix\.leg == 'shard-1'.*$/gm)];
  assert.equal(doctestGuards.length, 1, 'doctests are gated to the first leg once');

  // No event runs the native full workspace runner; build, execution and
  // doctests each default to the full workspace when selection produces no args.
  assert.doesNotMatch(job, /cargo test --locked --workspace(?:\s|$)/);
  for (const name of ['Build workspace tests', 'Workspace tests', 'Doctests']) {
    const block = job.split(STEP_START).find((part) => part.startsWith(`      - name: ${name}\n`));
    assert.ok(block, `${name} step found`);
    assert.match(block, /^ {10}args=--workspace$/m, `${name} retains the full-workspace fallback`);
  }
  // Only one main shard writes the shared immutable cache key.
  assert.ok(
    job.includes("save-if: ${{ github.ref == 'refs/heads/main' && matrix.leg == 'shard-2' }}"),
  );

  // Every event has two parallel legs; each executes one disjoint nextest slice.
  assert.match(
    job,
    /strategy:\n(?:\s*#.*\n)*\s+fail-fast: false\n(?:\s*#.*\n)*\s+matrix:\n(?:\s*#.*\n)*\s+leg: \[shard-1, shard-2\]/,
  );
  assert.doesNotMatch(job, /fromJSON/);
  assert.match(job, /shard-1\) partition=1\/2; empty=--no-tests=fail/);
  // A selection smaller than the number of slices leaves one leg empty, so
  // only the first leg fails on an empty slice.
  assert.match(job, /shard-2\) partition=2\/2; empty=--no-tests=pass/);
  assert.match(job, /--partition "slice:\$partition"/);

  // Diagnostics from a red leg must not collide with its sibling's upload.
  assert.ok(
    job.includes('name: test-diagnostics-${{ github.run_attempt }}-${{ matrix.leg }}'),
  );

  // JUnit timings are uploaded on every outcome under each leg's own name.
  assert.ok(job.includes('target/nextest/ci/junit.xml'));
  assert.ok(
    job.includes('name: nextest-junit-${{ github.run_attempt }}-${{ matrix.leg }}'),
  );
});

test('PR CI nshm lane runs check and test as isolated cached legs', () => {
  const workflow = readFileSync(join(ROOT, '.github/workflows/ci.yml'), 'utf8');
  const start = workflow.indexOf('\n  nshm:');
  const end = workflow.indexOf('\n  msrv:');
  assert.ok(start > 0 && end > start, 'nshm job found');
  const job = workflow.slice(start, end);
  // No sqlx offline lane or Node bindings in the nshm job.
  assert.doesNotMatch(job, /SQLX_OFFLINE|\.sqlx|sqlx/i);

  // One leg per consumer command, on every event, and a failing leg must not
  // cancel its sibling.
  assert.match(
    job,
    /strategy:\n(?:\s*#.*\n)*\s+fail-fast: false\n(?:\s*#.*\n)*\s+matrix:\n(?:\s*#.*\n)*\s+mode: \[check, test\]/,
  );
  assert.ok(!job.includes('fromJSON'), 'both legs run on every event: no event-conditional matrix');

  // One step's own text, so a key found in a sibling step cannot satisfy an
  // assertion about this one.
  const step = (name) => {
    const block = job.split(STEP_START).find((part) => part.startsWith(`      - name: ${name}`));
    assert.ok(block, `${name} step found`);
    return block;
  };
  // The keys a step passes to its action: every line under its `with:`.
  const withBlock = (block, label) => {
    const lines = block.split('\n');
    const at = lines.findIndex((line) => line.trim() === 'with:');
    assert.notEqual(at, -1, `${label} has a with block`);
    const indent = lines[at].search(/\S/);
    const body = [];
    for (const line of lines.slice(at + 1)) {
      if (line.trim() !== '' && line.search(/\S/) <= indent) break;
      body.push(line);
    }
    return body.join('\n');
  };

  // The pinned bytes are proved by every leg, and before its cache is restored.
  const verify = job.indexOf('sha256sum -c -');
  const verifyVersion = job.indexOf('--version');
  const cargoRestoreStep = step('Restore Native Shell Cargo cache');
  const restoreStep = step('Restore Native Shell build cache');
  const saveStep = step('Save Native Shell build cache');
  const cargoSaveStep = step('Save Native Shell Cargo cache');
  assert.ok(verify > 0 && verifyVersion > verify, 'digest, then version');
  assert.ok(job.indexOf(cargoRestoreStep) > verifyVersion, 'verification precedes the Cargo restore');
  assert.ok(job.indexOf(restoreStep) > job.indexOf(cargoRestoreStep), 'Cargo restore precedes build restore');

  const cargoRestore = withBlock(cargoRestoreStep, 'Cargo restore');
  const restore = withBlock(restoreStep, 'restore');
  const save = withBlock(saveStep, 'save');
  const cargoSave = withBlock(cargoSaveStep, 'Cargo save');

  // The debug-zero schema and mode lead the primary key, ahead of the shared
  // inputs and the isolation segments (version, digest, compiler, locks).
  assert.match(
    restore,
    /^ {10}key: \$\{\{ runner\.os \}\}-nsh2-\$\{\{ matrix\.mode \}\}-debug0-\$\{\{ env\.NSH_VERSION \}\}-\$\{\{ env\.NSH_ARCHIVE_SHA256 \}\}-\$\{\{ env\.NSH_RUSTC \}\}-\$\{\{ hashFiles\('fixtures\/agents-hub-consumer\/nsh\.json', 'fixtures\/agents-hub-consumer\/nsh\.lock', 'Cargo\.lock'\) \}\}$/m,
  );
  // A lock-only change falls back to the same mode, schema, version, digest and
  // compiler prefix so gpui/nsh stay warm while Cargo fingerprints the delta.
  const prefixAt = restore.indexOf('restore-keys:');
  assert.notEqual(prefixAt, -1, 'build restore prefixes present');
  const prefixLines = restore
    .slice(prefixAt)
    .split('\n')
    .slice(1)
    .filter((line) => line.trim() !== '');
  assert.equal(prefixLines.length, 1, 'exactly one build restore prefix');
  assert.equal(
    prefixLines[0],
    '            ${{ runner.os }}-nsh2-${{ matrix.mode }}-debug0-${{ env.NSH_VERSION }}-${{ env.NSH_ARCHIVE_SHA256 }}-${{ env.NSH_RUSTC }}-',
  );
  // Slim debug-zero mold builds: the envs, the linker flag, and mold installed
  // before any cache restore.
  assert.ok(job.includes('CARGO_PROFILE_DEV_DEBUG: "0"'));
  assert.ok(job.includes('CARGO_PROFILE_TEST_DEBUG: "0"'));
  assert.ok(job.includes('RUSTFLAGS: "-C link-arg=-fuse-ld=mold"'));
  const installMold = job.indexOf('      - name: Install mold');
  assert.ok(
    installMold > verifyVersion && installMold < job.indexOf(cargoRestoreStep),
    'mold installs after the archive verification and before cache restore',
  );

  // Build and Cargo entries own disjoint paths, and each save writes back the
  // exact key its own restore computed.
  const buildPaths = ['fixtures/agents-hub-consumer/target', '~/.cache/nsh'];
  for (const path of buildPaths) {
    assert.ok(restore.includes(path), `restore path ${path}`);
    assert.ok(save.includes(path), `save path ${path}`);
    assert.ok(!cargoRestore.includes(path), `Cargo restore excludes ${path}`);
    assert.ok(!cargoSave.includes(path), `Cargo save excludes ${path}`);
  }
  for (const path of ['~/.cargo/registry', '~/.cargo/git']) {
    assert.ok(!restore.includes(path), `build restore excludes ${path}`);
    assert.ok(!save.includes(path), `build save excludes ${path}`);
    assert.ok(cargoRestore.includes(path), `Cargo restore path ${path}`);
    assert.ok(cargoSave.includes(path), `Cargo save path ${path}`);
  }
  assert.match(save, /^ {10}key: \$\{\{ steps\.nsh-cache\.outputs\.cache-primary-key \}\}$/m);
  assert.match(
    cargoSave,
    /^ {10}key: \$\{\{ steps\.nsh-cargo-cache\.outputs\.cache-primary-key \}\}$/m,
  );

  // Cargo dependencies are shared by both commands and identified by the lock.
  assert.match(
    cargoRestore,
    /^ {10}key: \$\{\{ runner\.os \}\}-nsh-cargo-\$\{\{ hashFiles\('Cargo\.lock'\) \}\}$/m,
  );
  assert.ok(!cargoRestore.includes('matrix.mode'), 'Cargo restore is mode-less');
  const cargoPrefixAt = cargoRestore.indexOf('restore-keys:');
  assert.notEqual(cargoPrefixAt, -1, 'Cargo restore prefixes present');
  const cargoPrefixLines = cargoRestore
    .slice(cargoPrefixAt)
    .split('\n')
    .slice(1)
    .filter((line) => line.trim() !== '');
  assert.ok(cargoPrefixLines.length > 0, 'at least one Cargo restore prefix');
  for (const line of cargoPrefixLines) {
    assert.match(line, /^ {12}\$\{\{ runner\.os \}\}-nsh-cargo-$/, line);
  }

  // Only main writes, and only over a restore miss. The two legs share the
  // mode-less Cargo entry, so only the check leg saves it.
  const saveCondition = "\n        if: github.ref == 'refs/heads/main' && ";
  assert.ok(saveStep.includes(`${saveCondition}steps.nsh-cache.outputs.cache-hit != 'true'\n`));
  assert.ok(
    cargoSaveStep.includes(
      `${saveCondition}matrix.mode == 'check' && steps.nsh-cargo-cache.outputs.cache-hit != 'true'\n`,
    ),
  );

  // Each leg executes only the command it is named for, and an unknown mode is
  // a failure rather than a silent pass. The test leg first runs one test to
  // initialize a fresh target workspace, then builds the latency helper
  // into its target, then runs the full suite including latency.
  const run = step('Run the consumer fixture');
  assert.ok(run.includes('cd fixtures/agents-hub-consumer'));
  assert.match(run, /^ {10}MODE: \$\{\{ matrix\.mode \}\}$/m);
  assert.match(run, /case "\$MODE" in\n\s+check\) nsh check ;;\n\s+test\)\n\s+nsh test agents-hub\.test\.tsx\n/);
  assert.match(run, /\*\) echo "::error::unexpected nshm mode \$MODE"; exit 1 ;;/);
  assert.doesNotMatch(run, /nsh check\n\s+nsh test/);
  assert.equal(run.match(/nsh check/g).length, 1);
  const initial = run.indexOf('nsh test agents-hub.test.tsx');
  const build = run.indexOf(
    'cargo build --locked -p agents-hub-dev --bin nshm-latency-fixture \\\n                --target-dir fixtures/agents-hub-consumer/target',
  );
  const install = run.indexOf('install -m 755 "$helper" \\\n                  fixtures/agents-hub-consumer/.nsh/rust/target/debug/nshm-latency-fixture');
  const full = run.lastIndexOf('nsh test\n');
  assert.ok(initial > 0 && build > initial, 'fresh target initialized before helper build');
  assert.ok(install > build, 'helper built before legacy install');
  // The helper builds into the cached fixture target (never the workspace
  // root target) and is installed into the legacy runner directory.
  assert.ok(!run.includes('target/debug/nshm-latency-fixture \\\n'), 'no root-target build');
  assert.ok(full > install, 'full suite after legacy helper install');
  assert.equal(run.match(/nsh test/g).length, 2);
  assert.doesNotMatch(run, /nsh-app-agents-hub-nshm|for runner in/, 'dead runner discovery removed');
  assert.ok(!job.includes('Build the latency fixture helper'), 'no separate helper step');
  assert.doesNotMatch(job, /Record Native Shell build start|Prune stale Native Shell target artifacts/);
  const diagnostic = step('Report Native Shell cache sizes');
  assert.ok(
    diagnostic.includes('du -sh fixtures/agents-hub-consumer/target ~/.cache/nsh 2>/dev/null || true'),
    'cache size diagnostic is non-failing',
  );
  assert.ok(job.indexOf(diagnostic) > job.indexOf(run), 'diagnostic follows the consumer test');

  assert.ok(
    job.indexOf(cargoRestoreStep) < job.indexOf(restoreStep) &&
      job.indexOf(restoreStep) < job.indexOf(run) &&
      job.indexOf(run) < job.indexOf(diagnostic) &&
      job.indexOf(diagnostic) < job.indexOf(saveStep) &&
      job.indexOf(saveStep) < job.indexOf(cargoSaveStep),
    'Cargo restore, build restore, consumer, diagnostic, build save, Cargo save',
  );

  // The required check keeps its name and depends on every matrix and code
  // lane, so any failed leg or job turns it red.
  const rust = workflow.slice(workflow.indexOf('\n  rust:'));
  assert.match(
    rust,
    /^ {4}needs: \[docs-only, lint, tests, nshm, msrv, clippy-features, nsh-consumers, docs, corpus\]$/m,
  );
  for (const lane of [
    'lint',
    'tests',
    'nshm',
    'msrv',
    'clippy-features',
    'nsh-consumers',
    'docs',
  ]) {
    const variable = `${lane.replaceAll('-', '_').toUpperCase()}_RESULT`;
    assert.ok(rust.includes(`${variable}: \${{ needs.${lane}.result }}`));
    assert.ok(rust.includes(`require_lane ${lane} "$${variable}"`));
  }
  assert.ok(rust.includes('DOCS_ONLY_RESULT: ${{ needs.docs-only.result }}'));
  assert.ok(rust.includes('DOCS_ONLY: ${{ needs.docs-only.outputs.is-docs-only }}'));
  assert.ok(rust.includes('if [ "$DOCS_ONLY_RESULT" = success ] && [ "$DOCS_ONLY" = true ]; then'));
  assert.match(rust, /skipped\)\n\s+if \[ "\$proven_docs_only" = true \]; then/);
  assert.ok(rust.includes('::error::%s was skipped without a proven docs-only verdict'));
  // corpus lints documentation itself and is never skippable behind docs-only.
  assert.ok(rust.includes('CORPUS_RESULT: ${{ needs.corpus.result }}'));
  assert.ok(rust.includes('if [ "$CORPUS_RESULT" = success ]; then'));
});

test('PR CI expanded Rust lanes keep the docs-only guard and exact commands', () => {
  const workflow = readFileSync(join(ROOT, '.github/workflows/ci.yml'), 'utf8');
  const guard =
    "!cancelled() && (github.event_name == 'push' || needs.docs-only.result != 'success' || needs.docs-only.outputs.is-docs-only != 'true')";
  const rustToolchain = 'dtolnay/rust-toolchain@39008827e6b4319a349e9a42dfc90579dd25f1ca';
  const nshManifest = readFileSync(join(ROOT, 'crates/agents-hub-nshm/Cargo.toml'), 'utf8');
  const nshCoreMatch = /^\s*nsh-core\s*=\s*"([^"]+)"/m.exec(nshManifest);
  assert.ok(nshCoreMatch, 'crates/agents-hub-nshm/Cargo.toml must pin nsh-core');
  const nshVersion = `v${nshCoreMatch[1]}`;
  const lanes = [
    {
      name: 'msrv',
      next: 'clippy-features',
      runner: 'ubuntu-latest',
      expected: [
        rustToolchain,
        'toolchain: ${{ steps.msrv.outputs.toolchain }}',
        'cargo check --locked -p "$CRATE" --all-targets',
      ],
      absent: [/cargo check[^\n]*--workspace/, /toolchain: 1\.97/],
    },
    {
      name: 'clippy-features',
      next: 'nsh-consumers',
      runner: 'ubuntu-latest',
      expected: [
        rustToolchain,
        'toolchain: stable',
        'components: clippy',
        'RUSTFLAGS: "-C link-arg=-fuse-ld=mold"',
        'tool: mold',
        'Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0',
        "shared-key: clippy-features-${{ hashFiles('Cargo.lock') }}",
        "save-if: ${{ github.ref == 'refs/heads/main' }}",
        'cache-on-failure: true',
        'tool: cargo-hack@0.6.48',
        'cargo hack --each-feature clippy --locked -p agents-hub -p agents-hub-nshm --all-targets -- -D warnings',
      ],
    },
    {
      name: 'nsh-consumers',
      next: 'docs',
      runner: 'ubuntu-latest',
      expected: [
        rustToolchain,
        'toolchain: stable',
        'CARGO_INCREMENTAL: "0"',
        'CARGO_PROFILE_DEV_DEBUG: "0"',
        'RUSTFLAGS: "-C link-arg=-fuse-ld=mold"',
        'tool: mold',
        `NSH_VERSION: "${nshVersion}"`,
        'NSH_ARCHIVE_SHA256: "2db39dbf996459f477d34d7ab95e730ec4af1902965fd0b6cb9ea34bc1a18ed6"',
        'https://github.com/longbridge/nsh/releases/download/$NSH_VERSION/$asset',
        "printf '%s  %s\\n' \"$NSH_ARCHIVE_SHA256\" \"$archive\" | sha256sum -c -",
        '[ "$actual" = "${NSH_VERSION#v}" ]',
        '- name: Run consumer\n        working-directory: ${{ matrix.consumer }}\n        run: ${{ matrix.command }}',
        '- consumer: apps/workbench\n            slug: workbench\n            mode: test\n            command: nsh test',
      ],
    },
    {
      name: 'docs',
      next: 'corpus',
      runner: 'ubuntu-latest',
      expected: [
        rustToolchain,
        'toolchain: stable',
        'RUSTDOCFLAGS: "-D warnings"',
        'cargo doc --locked --workspace --all-features --no-deps',
      ],
    },
  ];

  for (const lane of lanes) {
    const start = workflow.indexOf(`\n  ${lane.name}:`);
    const end = workflow.indexOf(`\n  ${lane.next}:`);
    assert.ok(start > 0 && end > start, `${lane.name} job found`);
    const job = workflow.slice(start, end);
    assert.match(job, /^ {4}needs: docs-only$/m, `${lane.name} needs the detector`);
    assert.ok(job.includes(`    if: "${guard}"`), `${lane.name} keeps the docs-only guard`);
    assert.match(job, new RegExp(`^ {4}runs-on: ${lane.runner}$`, 'm'), `${lane.name} runner`);
    for (const snippet of lane.expected) {
      assert.ok(job.includes(snippet), `${lane.name}: ${snippet}`);
    }
    for (const pattern of lane.absent ?? []) {
      assert.doesNotMatch(job, pattern, `${lane.name} excludes Linux-only setup`);
    }
  }

  const msrvStart = workflow.indexOf('\n  msrv:');
  const msrv = workflow.slice(msrvStart, workflow.indexOf('\n  clippy-features:'));
  assert.match(
    msrv,
    /^ {4}strategy:\n {6}fail-fast: false\n {6}matrix:\n {8}include:/m,
    'msrv keeps both crate legs when one fails',
  );
  assert.match(
    msrv,
    /- crate: agents-hub\n {12}manifest: crates\/agents-hub\/Cargo\.toml/,
  );
  assert.match(
    msrv,
    /- crate: agents-hub-nshm\n {12}manifest: crates\/agents-hub-nshm\/Cargo\.toml/,
  );
  assert.ok(msrv.includes('MANIFEST: ${{ matrix.manifest }}'));
  assert.ok(msrv.includes('tomllib.loads(Path(os.environ["MANIFEST"]).read_text())'));
  assert.ok(msrv.includes('manifest["package"].get("rust-version")'));
  assert.ok(msrv.includes('workspace["workspace"]["package"]["rust-version"]'));
  const start = workflow.indexOf('\n  nsh-consumers:');
  const nsh = workflow.slice(start, workflow.indexOf('\n  docs:'));
  const digest = nsh.indexOf('sha256sum -c -');
  const extract = nsh.indexOf('tar -xzf "$archive"');
  const version = nsh.indexOf('"$HOME/.nsh/bin/nsh" --version');
  const run = nsh.indexOf('run: ${{ matrix.command }}');
  assert.ok(
    digest > 0 && extract > digest && version > extract && run > version,
    'nsh bytes are verified before extraction, then the installed version, then consumers',
  );
  // Three parallel consumers with one matrix-driven command step, read-only
  // restore of the shared Cargo dependency cache, and per-consumer target cache
  // (saved only on main over a restore miss). Workbench runs its debug suite
  // (`CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0`); the two
  // examples type-check, one command per consumer so no entry pays for a
  // second full build.
  assert.match(
    nsh,
    /strategy:\n\s+fail-fast: false\n(?:\s+#.*\n)*\s+matrix:\n\s+include:\n\s+- consumer: apps\/workbench\n\s+slug: workbench\n\s+mode: test\n\s+command: nsh test\n\s+- consumer: examples\/mind-viewer-pure-reasoning\n\s+slug: mind-viewer-pure-reasoning\n\s+mode: check\n\s+command: nsh check\n\s+- consumer: examples\/mstar-factory-desktop\n\s+slug: mstar-factory-desktop\n\s+mode: check\n\s+command: nsh check/,
  );
  assert.equal(nsh.match(/run: \$\{\{ matrix\.command \}\}/g).length, 1, 'one matrix-driven consumer step');
  assert.ok(nsh.includes('working-directory: ${{ matrix.consumer }}'));
  assert.ok(!nsh.includes('run: nsh check'), 'commands come from the matrix');
  assert.ok(!nsh.includes('nsh test --release'), 'workbench runs debug suite in CI');
  const consumerStep = (name) => {
    const block = nsh.split(STEP_START).find((part) => part.startsWith(`      - name: ${name}`));
    assert.ok(block, `${name} step found`);
    return block;
  };
  const cargoRestore = consumerStep('Restore Native Shell Cargo cache');
  const consumerRestore = consumerStep('Restore Native Shell consumer build cache');
  const consumerSave = consumerStep('Save Native Shell consumer build cache');
  assert.match(
    cargoRestore,
    /key: \$\{\{ runner\.os \}\}-nsh-cargo-\$\{\{ hashFiles\('Cargo\.lock'\) \}\}/,
  );
  assert.ok(cargoRestore.includes('${{ runner.os }}-nsh-cargo-'), 'shared restore prefix');
  assert.ok(nsh.includes('Record the Rust compiler identity'), 'NSH_RUSTC recorded for cache key');
  assert.ok(
    nsh.indexOf('Record the Rust compiler identity') < version &&
      version < nsh.indexOf('Install mold') &&
      nsh.indexOf('Install mold') < nsh.indexOf(cargoRestore) &&
      nsh.indexOf(cargoRestore) < nsh.indexOf(consumerRestore) &&
      nsh.indexOf(consumerRestore) < run &&
      run < nsh.indexOf(consumerSave),
    'compiler identity, verification, mold, Cargo restore, consumer restore, run, consumer save',
  );
  assert.ok(consumerRestore.includes('${{ matrix.consumer }}/target'), 'consumer target cached');
  assert.ok(consumerRestore.includes('~/.cache/nsh'), 'nsh cache cached');
  assert.ok(!consumerRestore.includes('~/.cargo/registry'), 'Cargo cache stays separate');
  assert.match(
    consumerRestore,
    /key: \$\{\{ runner\.os \}\}-nsh-consumer-\$\{\{ matrix\.slug \}\}-\$\{\{ matrix\.mode \}\}-debug0-\$\{\{ env\.NSH_VERSION \}\}-\$\{\{ env\.NSH_ARCHIVE_SHA256 \}\}-\$\{\{ env\.NSH_RUSTC \}\}-\$\{\{ hashFiles\(format\('\{0\}\/nsh\.json', matrix\.consumer\), format\('\{0\}\/nsh\.lock', matrix\.consumer\)\) \}\}-\$\{\{ hashFiles\('Cargo\.lock'\) \}\}/,
  );
  assert.ok(
    consumerRestore.includes(
      "${{ runner.os }}-nsh-consumer-${{ matrix.slug }}-${{ matrix.mode }}-debug0-${{ env.NSH_VERSION }}-${{ env.NSH_ARCHIVE_SHA256 }}-${{ env.NSH_RUSTC }}-${{ hashFiles(format('{0}/nsh.json', matrix.consumer), format('{0}/nsh.lock', matrix.consumer)) }}-",
    ),
    'consumer restore fallback without Cargo.lock',
  );
  assert.ok(
    consumerRestore.includes(
      '${{ runner.os }}-nsh-consumer-${{ matrix.slug }}-${{ matrix.mode }}-debug0-${{ env.NSH_VERSION }}-${{ env.NSH_ARCHIVE_SHA256 }}-${{ env.NSH_RUSTC }}-',
    ),
    'consumer restore fallback without lock hashes',
  );
  assert.ok(
    consumerSave.includes(
      "\n        if: github.ref == 'refs/heads/main' && steps.nsh-consumer-cache.outputs.cache-hit != 'true'\n",
    ),
    'consumer cache saves only on main over a restore miss',
  );
  assert.ok(
    consumerSave.includes('key: ${{ steps.nsh-consumer-cache.outputs.cache-primary-key }}'),
    'consumer save writes exact primary key',
  );
  assert.ok(!consumerSave.includes('~/.cargo/registry'), 'Cargo cache stays read-only here');
  assert.equal(nsh.match(/actions\/cache\/save@/g).length, 1, 'only consumer build cache saves');
  const rust = workflow.slice(workflow.indexOf('\n  rust:'));
  assert.ok(!rust.includes('EVENT_NAME'), 'unused aggregate env removed');
});

test('the lint lane runs the semver and core-only gates without sqlx', () => {
  const workflow = readFileSync(join(ROOT, '.github/workflows/ci.yml'), 'utf8');
  const start = workflow.indexOf('\n  lint:');
  const end = workflow.indexOf('\n  tests:');
  assert.ok(start > 0 && end > start, 'lint job found');
  const job = workflow.slice(start, end);
  assert.ok(job.includes('node tooling/semver/check.mjs --static'));
  assert.ok(job.includes('cargo check --locked -p agents-hub --no-default-features --all-targets'));
  assert.ok(
    job.includes("grep -E 'agent-client-protocol|tokio-util|claude-codes|codex-codes|deepseek-harness-sdk'"),
  );
  assert.ok(
    job.includes(
      'cargo clippy --locked --workspace --all-targets --features agents-hub/all-drivers,agents-hub-nshm/all-drivers -- -D warnings',
    ),
  );
  assert.ok(job.includes("shared-key: lint-${{ hashFiles('Cargo.lock') }}"));
  assert.ok(job.includes('cache-workspace-crates: true'));
  const setupNode = job.indexOf(
    'actions/setup-node@8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce',
  );
  const realCargoStep = [
    '      - name: Release preflight real-Cargo regression',
    '        run: node --test --test-name-pattern="checks and lists a dependent workspace package with real Cargo offline" tooling/release/release.test.mjs',
  ].join('\n');
  assert.ok(
    job.includes(realCargoStep),
    'lint lane runs the release preflight real-Cargo regression by exact test name',
  );
  assert.ok(
    job.indexOf(realCargoStep) > setupNode && setupNode > 0,
    'real-Cargo regression runs after setup-node',
  );
  assert.doesNotMatch(job, /sqlx|bindings|viewer/i);
  assert.doesNotMatch(job, /--all-features/);
});

test('the corpus lane always runs the pinned CLI lints and tooling tests', () => {
  const workflow = readFileSync(join(ROOT, '.github/workflows/ci.yml'), 'utf8');
  const start = workflow.indexOf('\n  corpus:');
  const end = workflow.indexOf('\n  rust:');
  assert.ok(start > 0 && end > start, 'corpus job found');
  const job = workflow.slice(start, end);
  assert.doesNotMatch(job, /^\s+needs:/m);
  assert.ok(job.includes('@mstar-harness/cli@6.0.0-rc.2'));
  assert.ok(job.includes('mstar-harness lint .agents/specs --type specs'));
  assert.ok(job.includes('mstar-harness lint .agents/adr --type adr'));
  assert.ok(
    job.includes(
      'node --test tooling/ci/affected.test.mjs tooling/ci/docs-only.test.mjs tooling/ci/docs-drift.test.mjs tooling/ci/sdk-updates.test.mjs tooling/ci/version-literals.test.mjs tooling/semver/check.test.mjs tooling/release/release.test.mjs',
    ),
  );
  assert.ok(job.includes('node tooling/ci/docs-drift.mjs'));
  assert.ok(job.includes('node tooling/ci/version-literals.mjs'));
  assert.ok(job.includes('bash tooling/ci/test-supervisor.test.sh'));
  assert.doesNotMatch(job, /\bbun\b|viewer|sqlx/i);
});

test('the workflow pins its triggers, permissions and actions', () => {
  const workflow = readFileSync(join(ROOT, '.github/workflows/ci.yml'), 'utf8');
  assert.match(workflow, /branches: \[main\]/);
  assert.ok(workflow.includes('types: [checks_requested]'));
  assert.ok(workflow.includes("cron: '17 3 * * *'"));
  assert.ok(workflow.includes('permissions:\n  contents: read\n'));
  for (const action of [
    'actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1',
    'actions/setup-node@8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce',
    'dtolnay/rust-toolchain@39008827e6b4319a349e9a42dfc90579dd25f1ca',
    'taiki-e/install-action@062d82859d20a0f57c83c675991076a8024f2d02',
    'Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0',
    'actions/cache/restore@55cc8345863c7cc4c66a329aec7e433d2d1c52a9',
    'actions/cache/save@55cc8345863c7cc4c66a329aec7e433d2d1c52a9',
    'actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9',
  ]) {
    assert.ok(workflow.includes(action), action);
  }
  // No workflow may use a mutable tag or branch reference.
  for (const line of workflow.split('\n').filter((l) => l.trim().startsWith('uses:'))) {
    assert.match(line, /uses: [A-Za-z0-9_.-]+\/[A-Za-z0-9_./-]+@[0-9a-f]{40} /, line);
  }
});

test('the release preflight pins Node before the SemVer API diff', () => {
  const workflow = readFileSync(join(ROOT, '.github/workflows/release.yml'), 'utf8');
  const preflight = workflow.slice(
    workflow.indexOf('\n  preflight:'),
    workflow.indexOf('\n  publish-agents-hub:'),
  );
  const setup = preflight.indexOf(
    'uses: actions/setup-node@8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce # v7',
  );
  const semver = preflight.indexOf('node tooling/semver/check.mjs --blocking');
  assert.ok(setup > 0 && semver > setup, 'setup-node precedes the SemVer API diff');
  assert.match(preflight, /^ {10}node-version: 24\.18\.1$/m);
  assert.match(preflight, /^ {10}package-manager-cache: false$/m);
});

test('the SDK update workflow uses only github.token and documents its CI trigger note', () => {
  const workflow = readFileSync(join(ROOT, '.github/workflows/sdk-updates.yml'), 'utf8');
  assert.doesNotMatch(workflow, /SDK_UPDATE_TOKEN|HAS_CUSTOM_TOKEN|CUSTOM_TOKEN|secrets\./);
  assert.ok(workflow.includes('${{ github.token }}'));
  assert.ok(workflow.includes('GitHub does not fire\n# `pull_request` workflows for PRs created with `github.token`'));
  assert.ok(workflow.includes('# close/reopen the PR (or push an update) to trigger full CI.'));
});

test('PR CI has no macOS job or gate and the macOS workflow runs only on main, schedule and dispatch', () => {
  const workflow = readFileSync(join(ROOT, '.github/workflows/ci.yml'), 'utf8');
  assert.doesNotMatch(workflow, /^ {2}macos(-gate)?:/m);
  assert.doesNotMatch(workflow, /macos-gate|needs\.macos|macos-latest/);
  const macos = readFileSync(join(ROOT, '.github/workflows/macos.yml'), 'utf8');
  assert.match(macos, /^on:\n {2}push:\n {4}branches: \[main\]\n {2}schedule:\n {4}- cron: '[0-9 ]+ \* \* \*'\n {2}workflow_dispatch:$/m);
  assert.doesNotMatch(macos, /pull_request|merge_group/);
  assert.ok(macos.includes('permissions:\n  contents: read\n'));
  assert.match(macos, /^concurrency:\n {2}group: [^\n]+\n {2}cancel-in-progress: false$/m);
  assert.match(macos, /^ {4}runs-on: macos-latest$/m);
  assert.match(macos, /^\s*- run: cargo test --locked -p agents-hub -p agents-hub-fixtures$/m);
  for (const line of macos.split('\n').filter((l) => l.includes('cargo test'))) {
    assert.doesNotMatch(line, /--lib/, line);
  }
  assert.ok(macos.includes('actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1'));
  assert.ok(macos.includes('dtolnay/rust-toolchain@39008827e6b4319a349e9a42dfc90579dd25f1ca'));
  assert.ok(macos.includes('Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0'));
  assert.ok(macos.includes("shared-key: macos-${{ hashFiles('Cargo.lock') }}"));
  assert.ok(macos.includes("save-if: ${{ github.ref == 'refs/heads/main' }}"));
  assert.ok(macos.includes('cache-on-failure: true'));
  for (const line of macos.split('\n').filter((l) => l.trim().startsWith('uses:'))) {
    assert.match(line, /uses: [A-Za-z0-9_.-]+\/[A-Za-z0-9_./-]+@[0-9a-f]{40} /, line);
  }
});
test('the Windows workflow runs the all-targets check and library tests strictly off PRs', () => {
  const workflow = readFileSync(join(ROOT, '.github/workflows/windows.yml'), 'utf8');
  assert.match(workflow, /^on:\n {2}push:\n {4}branches: \[main\]\n {2}schedule:\n {4}- cron: '[0-9 ]+ \* \* \*'\n {2}workflow_dispatch:$/m);
  assert.doesNotMatch(workflow, /pull_request|merge_group/);
  assert.ok(workflow.includes('permissions:\n  contents: read\n'));
  assert.match(workflow, /^concurrency:\n {2}group: windows-\$\{\{ github\.ref \}\}\n {2}cancel-in-progress: false$/m);
  assert.match(workflow, /^ {4}runs-on: windows-latest$/m);
  assert.ok(workflow.includes('cargo check --locked -p agents-hub --all-targets --all-features'));
  assert.ok(workflow.includes('cargo test --locked -p agents-hub --lib'));
  for (const action of [
    'actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1',
    'dtolnay/rust-toolchain@39008827e6b4319a349e9a42dfc90579dd25f1ca',
    'Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0',
  ]) {
    assert.ok(workflow.includes(action), action);
  }
  for (const line of workflow.split('\n').filter((l) => l.trim().startsWith('uses:'))) {
    assert.match(line, /uses: [A-Za-z0-9_.-]+\/[A-Za-z0-9_./-]+@[0-9a-f]{40} /, line);
  }
});

test('the Nix workflow validates the locked flake and can generate a lock artifact strictly off PRs', () => {
  const workflow = readFileSync(join(ROOT, '.github/workflows/nix.yml'), 'utf8');
  assert.match(workflow, /^on:\n {2}push:\n {4}branches: \[main\]\n {2}schedule:\n {4}- cron: '[0-9 ]+ \* \* \*'\n {2}workflow_dispatch:\n {4}inputs:/m);
  assert.doesNotMatch(workflow, /pull_request|merge_group/);
  assert.ok(workflow.includes('permissions:\n  contents: read\n'));
  assert.match(workflow, /^concurrency:\n {2}group: nix-\$\{\{ github\.ref \}\}\n {2}cancel-in-progress: false$/m);
  assert.match(workflow, /^ {4}runs-on: ubuntu-latest$/m);
  assert.ok(workflow.includes('update_lock:'));
  assert.match(workflow, /type: boolean\n\s+default: false/);
  assert.ok(workflow.includes('nix flake lock'));
  assert.ok(workflow.includes('nix flake metadata --no-update-lock-file --no-write-lock-file --json'));
  assert.ok(workflow.includes('git diff --exit-code flake.lock'));
  assert.ok(workflow.includes('nix flake check --no-build'));
  assert.ok(workflow.includes("nix develop --command sh -c 'rustc --version && node --version'"));
  assert.ok(workflow.includes('path: flake.lock'));
  for (const action of [
    'actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1',
    'DeterminateSystems/nix-installer-action@3138316df39ed29be04236d7ffc686fa525866aa',
    'DeterminateSystems/magic-nix-cache-action@84c0677f58dcedf3b91f8223ce36a9ea5b3c84b7',
    'actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9',
  ]) {
    assert.ok(workflow.includes(action), action);
  }
  for (const line of workflow.split('\n').filter((l) => l.trim().startsWith('uses:'))) {
    assert.match(line, /uses: [A-Za-z0-9_.-]+\/[A-Za-z0-9_./-]+@[0-9a-f]{40} /, line);
  }
});
test('the Nix flake selects Node 24 from the pinned nixpkgs input', () => {
  const flake = readFileSync(join(ROOT, 'flake.nix'), 'utf8');
  assert.ok(flake.includes('inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-25.05"'));
  assert.ok(flake.includes('nodejs_24'));
  assert.doesNotMatch(flake, /nodejs_22/);
});
