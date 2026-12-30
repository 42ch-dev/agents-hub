#!/usr/bin/env node
// Release-surface lint for the publishable crates.
//
// Static checks always run. The `cargo semver-checks` API diff runs only once a
// `v*` baseline tag exists — before the first tag this script skips it, so it
// is safe on a brand-new history. The diff is blocking on a release tag commit;
// `--blocking` makes it blocking everywhere, for the release workflow's window
// between the merged release PR and the tag it is about to create.
//
// `--static` stops after the static checks. CI runs that: the API diff builds
// rustdoc JSON for the current and the baseline tree of every published crate,
// which costs minutes per crate, and off a release tag its verdict is only a
// warning. The release gate is where the diff has to block.

import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, relative, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { baselineTag, git, isShallow, SHALLOW_HINT } from '../git/baseline.mjs';

// The public crates, in the topological order of their internal dependencies:
// each manifest pins the registry version of the crates it actually depends on,
// so publishing in this order lets crates.io resolve every upload. The order is
// not a claim that each crate depends on every earlier one. `agents-hub-fixtures`,
// `agents-hub-conformance` and `agents-hub-loopback` are private
// (`publish = false`) and are not checked here.
export const PUBLISHABLE = ['agents-hub', 'agents-hub-nshm', 'agents-hub-cli'];

function walkRustSources(dir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      walkRustSources(full, out);
    } else if (entry.isFile() && entry.name.endsWith('.rs')) {
      out.push(full);
    }
  }
  return out;
}

// Resolve the directory a module's child modules live in, following Rust's
// `foo.rs` + `foo/` and `foo/mod.rs` layouts.
function moduleDirFor(srcDir, file) {
  if (file === join(srcDir, 'lib.rs')) return srcDir;
  const dir = dirname(file);
  return basename(file) === 'mod.rs' ? dir : join(dir, basename(file, '.rs'));
}

// Resolve a module path (`foo`, `crate::foo`, `self::foo`, `super::foo`) from
// the file that declares the `pub use` to its module file(s).
function resolveModuleFiles(srcDir, fromFile, modulePath) {
  const segments = modulePath.split('::').filter(Boolean);
  if (segments.length === 0) return [];
  let base;
  let index = 0;
  if (segments[0] === 'crate') {
    base = srcDir;
    index = 1;
  } else {
    base = moduleDirFor(srcDir, fromFile);
  }
  while (index < segments.length && (segments[index] === 'self' || segments[index] === 'super')) {
    if (segments[index] === 'super') base = dirname(base);
    index += 1;
  }
  if (index >= segments.length) return [];
  const target = join(base, ...segments.slice(index));
  return [`${target}.rs`, join(target, 'mod.rs')].filter((path) => existsSync(path));
}

// Source files that define the published Rust surface. The crate root is always
// audited; every other file under `src` qualifies when it declares an item
// re-exported through a `pub use`, covering exported driver and session modules
// while leaving crate-private modules alone. Private modules may contain public
// implementation types, so only exported items mark a file as public. `self`
// and glob re-exports select the referenced module tree; an unresolved module
// falls back to every source file rather than silently skipping the surface.
function publicApiSources(rootDir, crate) {
  const crateDir = join(rootDir, 'crates', crate);
  const srcDir = join(crateDir, 'src');
  if (!existsSync(srcDir)) return [];
  const files = walkRustSources(srcDir);
  const exported = new Set();
  const moduleSelectors = [];
  for (const path of files) {
    const source = maskNonCode(readFileSync(path, 'utf8'));
    for (const match of source.matchAll(/\bpub\s+use\s+([^;]+);/g)) {
      const statement = match[1].trim();
      const brace = statement.indexOf('{');
      const prefix = brace === -1 ? null : statement.slice(0, brace).replace(/::\s*$/, '').trim();
      const collect = (raw) => {
        const target = raw.trim().split(/\s+as\s+/)[0].trim();
        if (!target) return;
        if (target === '*' || target === 'self') {
          if (prefix) moduleSelectors.push({ path, module: prefix });
          return;
        }
        const name = target.split('::').pop();
        if (/^[A-Za-z_]\w*$/.test(name)) exported.add(name);
      };
      if (brace === -1) {
        if (statement.endsWith('::*')) {
          const module = statement.slice(0, -3).replace(/::\s*$/, '').trim();
          if (module) moduleSelectors.push({ path, module });
        } else {
          collect(statement);
        }
      } else {
        const body = statement.slice(brace + 1, statement.lastIndexOf('}'));
        for (const raw of body.split(',')) collect(raw);
      }
    }
  }
  const selected = new Set();
  for (const { path, module } of moduleSelectors) {
    const resolved = resolveModuleFiles(srcDir, path, module);
    if (resolved.length === 0) {
      for (const file of files) selected.add(file);
      continue;
    }
    for (const file of resolved) {
      selected.add(file);
      const dir =
        basename(file) === 'mod.rs' ? dirname(file) : join(dirname(file), basename(file, '.rs'));
      if (existsSync(dir)) {
        for (const nested of walkRustSources(dir)) selected.add(nested);
      }
    }
  }
  for (const path of files) {
    const relPath = relative(crateDir, path).split(sep).join('/');
    if (relPath === 'src/lib.rs' || exported.size === 0 || selected.has(path)) {
      selected.add(path);
      continue;
    }
    const source = readFileSync(path, 'utf8');
    if (
      [...exported].some((name) =>
        new RegExp(`\\bpub\\s+(?:enum|struct|type|trait|fn|const|static)\\s+${name}\\b`).test(
          source,
        ),
      )
    ) {
      selected.add(path);
    }
  }
  return files
    .filter((path) => selected.has(path))
    .map((path) => relative(crateDir, path).split(sep).join('/'));
}

// Closed wire/data shapes whose literals are the contract. They do not evolve
// by adding fields; capability rows mirror Capabilities::NAMES, seal/usage/stop
// shapes are fixed observations, and refusals expose exactly code/message.
const CLOSED_DATA_STRUCTS = new Set([
  'agents-hub:Attestation',
  'agents-hub:Capabilities',
  'agents-hub:CapabilitySupportSet',
  'agents-hub:FileId',
  'agents-hub:Refused',
  'agents-hub:SessionSeal',
  'agents-hub:TurnOutcome',
  'agents-hub:Usage',
  'agents-hub-nshm:CapabilitySupportView',
  'agents-hub-nshm:CapabilityView',
  'agents-hub-nshm:RefusalProbe',
  'agents-hub-nshm:RefusalView',
  'agents-hub-nshm:RuntimeView',
  'agents-hub-nshm:SpellingView',
  'agents-hub-nshm:StopView',
  'agents-hub-nshm:TurnOutcomeView',
  'agents-hub-nshm:UsageView',
]);

// Tables cargo rejects at package time when a path dep has no `version`.
// dev-dependencies are absent on purpose: see depTables().
const DEP_TABLES = ['dependencies', 'build-dependencies'];

const SEMVER =
  /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/;

// SemVer forbids leading zeros in the numeric core and in numeric prerelease
// identifiers; the plain regex above would accept `01.2.3` and `1.2.3-01`.
export const isSemver = (value) => {
  if (typeof value !== 'string') return false;
  const match = SEMVER.exec(value);
  if (!match) return false;
  if ([match[1], match[2], match[3]].some((part) => part.length > 1 && part.startsWith('0'))) {
    return false;
  }
  const prerelease = match[4];
  if (prerelease) {
    for (const identifier of prerelease.split('.')) {
      if (/^\d+$/.test(identifier) && identifier.length > 1 && identifier.startsWith('0')) {
        return false;
      }
    }
  }
  return true;
};

// The manifests this reads use single-line values only: scalars, arrays and
// inline tables. Dotted keys descend into nested objects; `#` comments end a
// line outside double-quoted strings.
export function parseToml(text) {
  const root = {};
  let table = root;
  // Quoted keys are legal TOML (`"foo" = ...`); compare them unquoted or the
  // dependency checks would look up `"foo"` and miss the entry.
  const key = (part) => unquote(part.trim());
  for (const raw of text.split('\n')) {
    const line = stripComment(raw).trim();
    if (!line) continue;
    const header = /^\[([^\]]+)\]$/.exec(line);
    if (header) {
      table = header[1].split('.').map(key).reduce((o, k) => (o[k] ??= {}), root);
      continue;
    }
    const kv = /^([^=]+?)\s*=\s*(.+)$/.exec(line);
    if (!kv) continue;
    const keys = kv[1].trim().split('.').map(key);
    const leaf = keys.pop();
    const target = keys.reduce((o, k) => (o[k] ??= {}), table);
    target[leaf] = unquote(kv[2].trim());
  }
  return root;
}

function stripComment(line) {
  let quote = null;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (quote === '"') {
      if (ch === '\\') i += 1;
      else if (ch === '"') quote = null;
    } else if (quote === "'") {
      if (ch === "'") quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '#') {
      return line.slice(0, i);
    }
  }
  return line;
}

function readManifest(path, errors) {
  try {
    return parseToml(readFileSync(path, 'utf8'));
  } catch {
    errors.push(`${path}: manifest missing or unreadable`);
    return null;
  }
}

// `[[bin]]` headers are not TOML tables the parser above models; scan the raw
// manifest the same way cargo discovers a binary target.
function hasBinSection(rawManifest) {
  return rawManifest
    .split('\n')
    .some((line) => /^\s*\[\[\s*bin\s*\]\]\s*$/.test(stripComment(line)));
}

// A crate with no library target ships no Rust API to diff; only its binary
// behavior is its contract. `[lib]` or `src/lib.rs` marks a library target.
export function isBinaryOnlyCrate(rootDir, crate, toml) {
  const crateDir = join(rootDir, 'crates', crate);
  const manifestPath = join(crateDir, 'Cargo.toml');
  const rawManifest = existsSync(manifestPath) ? readFileSync(manifestPath, 'utf8') : '';
  const hasLib = Boolean(toml?.lib) || existsSync(join(crateDir, 'src', 'lib.rs'));
  const hasBin = hasBinSection(rawManifest) || existsSync(join(crateDir, 'src', 'main.rs'));
  return !hasLib && hasBin;
}

// An internal path dependency is publishable only when it also pins `version`;
// cargo strips `path` on publish and resolves the declared version instead.
function depNeedsVersion(spec) {
  if (typeof spec === 'string')
    return /\bpath\s*=/.test(spec) && !/\bversion\s*=/.test(spec);
  return spec !== null && typeof spec === 'object' && 'path' in spec && !('version' in spec);
}

// `{ workspace = true }` defers `path`/`version` to the root entry, which is
// what cargo rewrites when packaging. Inline tables stay raw source text.
function inheritsWorkspace(spec) {
  if (typeof spec === 'string') return /\bworkspace\s*=\s*true\b/.test(spec);
  return spec !== null && typeof spec === 'object' && String(spec.workspace).trim() === 'true';
}

function extractDepVersion(spec) {
  if (spec !== null && typeof spec === 'object') {
    return typeof spec.version === 'string' ? spec.version : null;
  }
  if (typeof spec !== 'string') return null;
  const trimmed = spec.trim();
  if (trimmed.startsWith('{')) {
    const match = /(?:^|[\s,{])version\s*=\s*(?:"([^"]*)"|'([^']*)')/.exec(trimmed);
    return match ? (match[1] ?? match[2]) : null;
  }
  return trimmed;
}

// Rejects exact `=` SemVer requirements (e.g. `=1.2.3`, `= 0.2.5`, or
// `>=1.0, =1.2.3`) while allowing caret ranges, `>=`/`<=`/`!=`, and path-only
// workspace entries.
function hasExactPin(versionReq) {
  return versionReq
    .split(',')
    .map((clause) => clause.trim())
    .some((clause) => clause.startsWith('='));
}

// Every table cargo validates at package time, prefixed `target.<cfg>.` for
// target-specific entries. dev-dependencies are excluded: cargo drops
// versionless (and path-only) dev-deps from the packaged manifest instead of
// failing, so a version cannot be required there.
function depTables(toml) {
  const tables = [];
  for (const table of DEP_TABLES) {
    if (toml[table]) tables.push([table, toml[table]]);
  }
  for (const [cfg, section] of Object.entries(toml.target ?? {})) {
    // parseToml unquotes keys, so re-quote a non-bare cfg key to keep the
    // reported header valid TOML, e.g. `target.'cfg(unix)'.dependencies`.
    const label = /^[A-Za-z0-9_-]+$/.test(cfg) ? cfg : `'${cfg}'`;
    for (const table of DEP_TABLES) {
      if (section?.[table]) tables.push([`target.${label}.${table}`, section[table]]);
    }
  }
  return tables;
}

// `publish` gates where a crate may be uploaded. Unset and `true` mean the
// default registry; `["crates-io"]` (or the bare string) names it explicitly.
// Anything else — `false` or another registry — keeps the crate off crates.io.
export function publishesToCratesIo(publish) {
  if (publish === undefined || publish === 'true') return true;
  const value = publish.trim();
  const list = /^\[(.*)\]$/.exec(value);
  const entries = (list ? list[1].split(',') : [value])
    .map((entry) => unquote(entry.trim()))
    .filter(Boolean);
  return entries.length === 1 && entries[0] === 'crates-io';
}

// Basic/literal string values lose their quotes; other values (booleans, arrays,
// inline tables) stay raw so checks match on their source text.
function unquote(value) {
  return value.length >= 2 &&
    ((value.startsWith('"') && value.endsWith('"')) ||
      (value.startsWith("'") && value.endsWith("'")))
    ? value.slice(1, -1)
    : value;
}
function maskNonCode(source) {
  return source
    .replace(/\/\*[\s\S]*?\*\//g, (comment) => comment.replace(/[^\n]/g, ' '))
    .replace(/\/\/[^\n]*/g, (comment) => ' '.repeat(comment.length))
    .replace(/'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^'\\\n])'/g, (literal) =>
      literal.replace(/[^\n]/g, ' '),
    )
    .replace(/r(#+)?"[\s\S]*?"\1/g, (literal) => literal.replace(/[^\n]/g, ' '))
    .replace(/"(?:\\.|[^"\\])*"/g, (literal) => literal.replace(/[^\n]/g, ' '));
}

function declarationParts(source, start) {
  let depth = 0;
  for (let index = start; index < source.length; index += 1) {
    if (source[index] === ';' && depth === 0) {
      return { body: '', prefix: source.slice(start, index) };
    }
    if (source[index] === '{') depth += 1;
    if (source[index] === '}') {
      depth -= 1;
      if (depth === 0) {
        return { body: source.slice(start, index), prefix: source.slice(start, index) };
      }
    }
  }
  return { body: '', prefix: '' };
}

// Every public enum evolves. A public-field struct evolves unless it is one of
// the closed data shapes above; opaque, unit and tuple structs expose no fields
// to construct and cannot break through field addition.
export function checkPublicApiEvolution(rootDir) {
  const errors = [];
  for (const crate of PUBLISHABLE) {
    const manifestPath = join(rootDir, 'crates', crate, 'Cargo.toml');
    const toml = existsSync(manifestPath) ? parseToml(readFileSync(manifestPath, 'utf8')) : null;
    if (isBinaryOnlyCrate(rootDir, crate, toml)) continue;
    for (const file of publicApiSources(rootDir, crate)) {
      const path = join(rootDir, 'crates', crate, file);
      if (!existsSync(path)) continue;
      const source = maskNonCode(readFileSync(path, 'utf8'));
      const declarations = /(?:^|\n)[ \t]*pub[ \t]+(enum|struct)[ \t]+([A-Za-z_]\w*)/g;
      for (const match of source.matchAll(declarations)) {
        const [, kind, name] = match;
        const { body, prefix } = declarationParts(source, match.index + match[0].length);
        if (kind === 'struct') {
          const namedFields = body && /(?:^|[\n{;])[ \t]*pub[ \t]+[A-Za-z_]/.test(`\n${body}`);
          const tupleFields = /\([^)]*\)\s*$/.test(prefix) && /(?:^|[,(])[ \t]*pub[ \t]+/.test(prefix);
          if (!namedFields && !tupleFields) continue;
          if (CLOSED_DATA_STRUCTS.has(`${crate}:${name}`)) continue;
        }
        const attributes = source.slice(0, match.index).match(/(?:#\[[^\]]*\]\s*)+$/)?.[0] ?? '';
        if (!attributes.includes('#[non_exhaustive]')) {
          const line = source.slice(0, match.index).split('\n').length;
          errors.push(`${path}:${line}: public ${kind} ${name} must be #[non_exhaustive]`);
        }
      }
    }
  }
  return errors;
}

// Static lints only — no git, no cargo. Returns the list of violations.
export function checkManifests(rootDir) {
  const errors = [];

  const root = readManifest(join(rootDir, 'Cargo.toml'), errors);
  if (root) {
    const version = root.workspace?.package?.version;
    if (!isSemver(version)) {
      errors.push(
        `Cargo.toml: [workspace.package] version ${JSON.stringify(version)} is not valid SemVer`,
      );
    }
  }

  for (const crate of PUBLISHABLE) {
    const toml = readManifest(join(rootDir, 'crates', crate, 'Cargo.toml'), errors);
    if (!toml) continue;
    const pkg = toml.package ?? {};

    if (!publishesToCratesIo(pkg.publish)) {
      errors.push(
        `${crate}: publishable crate has \`publish = ${pkg.publish}\`; a published crate's ` +
          `value must be unset, \`true\`, or \`["crates-io"]\``,
      );
    }

    for (const [table, deps] of depTables(toml)) {
      for (const [dep, spec] of Object.entries(deps ?? {})) {
        // `{ workspace = true }` carries no path of its own; the root entry it
        // resolves to is what cargo rewrites on publish.
        const resolved = inheritsWorkspace(spec)
          ? root?.workspace?.dependencies?.[dep]
          : spec;
        if (resolved !== undefined && depNeedsVersion(resolved)) {
          errors.push(
            `${crate}: [${table}] \`${dep}\` uses \`path\` without \`version\`; it cannot resolve on crates.io`,
          );
        }
        const versionReq = resolved !== undefined ? extractDepVersion(resolved) : null;
        if (versionReq !== null && hasExactPin(versionReq)) {
          errors.push(
            `${crate}: [${table}] \`${dep}\` uses exact SemVer pin ${JSON.stringify(versionReq)}; use a caret range instead`,
          );
        }
      }
    }

    if (crate === 'agents-hub') {
      // Static guard for the published tarball: test fixtures and binaries live
      // in agents-hub-fixtures, never in the public crate.
      if (toml.features && 'fixture' in toml.features) {
        errors.push(`agents-hub: \`fixture\` is a test-only feature and must not ship in the published crate`);
      }
      const source = readFileSync(join(rootDir, 'crates', crate, 'Cargo.toml'), 'utf8');
      if (hasBinSection(source)) {
        errors.push(`agents-hub: a \`[[bin]]\` target must not ship in the published crate`);
      }
    }
  }

  errors.push(...checkPublicApiEvolution(rootDir));
  return errors;
}

// Feature arrays are single-line TOML the parser keeps as raw source text.
function featureNames(raw) {
  if (typeof raw !== 'string') return [];
  return [...raw.matchAll(/"([^"]+)"/g)].map((match) => match[1]);
}

// A separate default-feature run is needed only when `default` does not enable
// every feature the all-features run covers.
function defaultFeaturesDiffer(features) {
  if (!features || typeof features !== 'object') return false;
  const all = Object.keys(features).filter((name) => name !== 'default');
  if (all.length === 0) return false;
  const reached = new Set();
  const stack = featureNames(features.default ?? '[]');
  while (stack.length) {
    const name = stack.pop();
    if (name === 'default' || reached.has(name) || !(name in features)) continue;
    reached.add(name);
    stack.push(...featureNames(features[name]));
  }
  return all.some((name) => !reached.has(name));
}

function hasSemverChecks(cwd) {
  try {
    execFileSync('cargo', ['semver-checks', '--version'], { cwd, stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
}

// The API baseline of a crate is the version the baseline tag shipped: a crate
// that release kept private has no shipped API to stay compatible with, so
// there is nothing to diff against until its first upload. A manifest absent
// from the tag answers the same way — the crate did not exist yet. A failed Git
// read does not: it throws, because a gate that cannot read its baseline must
// not pass.
function publishableAtBaseline(rootDir, tag, crate) {
  const path = `crates/${crate}/Cargo.toml`;
  // List first so "absent from the tag" and "git could not answer" stay apart;
  // `git show` fails the same way for both.
  const listed = git(rootDir, ['ls-tree', '--name-only', tag, '--', path]);
  if (listed === null) throw new Error(`could not list ${path} at ${tag}`);
  if (listed.trim() === '') return false;
  const manifest = git(rootDir, ['show', `${tag}:${path}`]);
  if (manifest === null) throw new Error(`could not read ${path} at ${tag}`);
  return publishesToCratesIo(parseToml(manifest).package?.publish);
}

export function main(rootDir = repoRoot(), { blocking: forceBlocking = false, staticOnly = false } = {}) {
  const errors = checkManifests(rootDir);
  if (errors.length) {
    for (const error of errors) console.error(`error: ${error}`);
    console.error('SemVer policy violations');
    return 1;
  }
  if (staticOnly) return 0;

  const tag = baselineTag(rootDir);
  if (!tag) {
    if (isShallow(rootDir)) {
      console.error(`error: ${SHALLOW_HINT}`);
      return 1;
    }
    console.log('no baseline tag; API diff check skipped');
    return 0;
  }

  if (git(rootDir, ['cat-file', '-e', `${tag}^{commit}`]) === null) {
    console.error(
      `error: baseline tag ${tag} is not in this clone; a shallow checkout hides the previous ` +
        'release. Fetch the tags and their history (actions/checkout: fetch-depth: 0).',
    );
    return 1;
  }

  if (!hasSemverChecks(rootDir)) {
    console.error(`error: baseline tag ${tag} exists but cargo-semver-checks is not installed`);
    console.error('install it with: cargo install cargo-semver-checks --locked');
    return 1;
  }

  // Blocking on a release tag commit (HEAD is an exact v* tag): that tag is the
  // release, so an API break must fail. Off a tag commit a breaking change lands
  // with the release PR's version bump — report it as a warning and let the
  // tag-time check enforce it. `--blocking` forces it for the release workflow,
  // which checks the merged PR before creating the tag: the baseline is then
  // still the newest released tag.
  const blocking =
    forceBlocking ||
    git(rootDir, ['describe', '--tags', '--exact-match', '--match', 'v*', 'HEAD']) !== null;
  if (!blocking) {
    console.log(`API diff against ${tag} is non-blocking until a release tag lands`);
  }

  // Clear any stale in-tree baseline clone and run cargo-semver-checks with a
  // temporary CARGO_TARGET_DIR outside rootDir so its baseline clone cannot
  // collide with itself or the workspace manifests.
  rmSync(join(rootDir, 'target', 'semver-checks'), { recursive: true, force: true });
  const targetDir = mkdtempSync(join(tmpdir(), 'agents-hub-semver-'));

  try {
    for (const crate of PUBLISHABLE) {
      const manifest = parseToml(
        readFileSync(join(rootDir, 'crates', crate, 'Cargo.toml'), 'utf8'),
      );
      if (isBinaryOnlyCrate(rootDir, crate, manifest)) {
        console.log(`${crate} is a binary-only crate; its API diff is skipped`);
        continue;
      }
      let publishable;
      try {
        publishable = publishableAtBaseline(rootDir, tag, crate);
      } catch (error) {
        console.error(`error: ${error.message}; the API diff needs a readable baseline`);
        return 1;
      }
      if (!publishable) {
        console.log(`${crate} was not published at ${tag}; its API diff is skipped until the first upload`);
        continue;
      }
      const modes = ['--all-features'];
      if (defaultFeaturesDiffer(manifest.features)) modes.push('--default-features');
      for (const mode of modes) {
        // Exit status decides what happened: cargo-semver-checks exits 100 for a
        // completed check with violations; any other failure — a build error, an
        // invalid lint table, a signal or a spawn failure — means the API diff
        // never ran, so it fails in every mode instead of passing as a warning.
        const result = spawnSync(
          'cargo',
          [
            '--locked',
            'semver-checks',
            'check-release',
            '--manifest-path',
            'Cargo.toml',
            '-p',
            crate,
            '--baseline-rev',
            tag,
            mode,
          ],
          { cwd: rootDir, env: { ...process.env, CARGO_TARGET_DIR: targetDir }, encoding: 'utf8' },
        );
        if (result.stdout) process.stdout.write(result.stdout);
        if (result.stderr) process.stderr.write(result.stderr);
        if (result.status === 0) continue;
        if (result.status !== 100) {
          console.error(
            `error: the API diff for ${crate} vs ${tag} (${mode}) could not run (cargo semver-checks tool failure)`,
          );
          return 1;
        }
        if (blocking) {
          console.error(`error: cargo semver-checks reported violations in ${crate} vs ${tag} (${mode})`);
          return 1;
        }
        console.error(
          `warning: cargo semver-checks reported violations in ${crate} vs ${tag} (${mode}, non-blocking)`,
        );
      }
    }
  } finally {
    rmSync(targetDir, { recursive: true, force: true });
  }
  return 0;
}

function repoRoot() {
  return join(dirname(fileURLToPath(import.meta.url)), '..', '..');
}

// CLI: `--blocking` forces the API diff to block off a tag commit; `--static`
// skips the API diff entirely. The two are contradictory — `--blocking` exists
// to make the diff decide the exit status, and `--static` never runs it — so
// passing both is a usage error rather than a silently weakened release gate.
// Any other argument is a usage error.
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  const unknown = args.filter((arg) => arg !== '--blocking' && arg !== '--static');
  if (unknown.length) {
    console.error(
      `Usage: node tooling/semver/check.mjs [--blocking] [--static]\nunknown argument: ${unknown[0]}`,
    );
    process.exit(1);
  }
  if (args.includes('--blocking') && args.includes('--static')) {
    console.error('Usage: node tooling/semver/check.mjs [--blocking] [--static]\n--blocking and --static are mutually exclusive');
    process.exit(1);
  }
  process.exit(
    main(undefined, { blocking: args.includes('--blocking'), staticOnly: args.includes('--static') }),
  );
}
