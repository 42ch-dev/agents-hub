#!/usr/bin/env node
// Daily Rust SDK update scanner and SemVer caret manifest updater.
//
//   node tooling/ci/sdk-updates.mjs check [--crate <name>] [--json] [--root <dir>]
//   node tooling/ci/sdk-updates.mjs apply --crate <name> --version <x.y.z> [--root <dir>]
//
// Exit 0 on success, exit 1 on runtime/network/manifest errors, exit 2 on usage errors.
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const DEFAULT_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const USER_AGENT = 'agents-hub-sdk-updater (https://github.com/42ch-dev/agents-hub)';

// Rust SDKs tracked by the daily updater workflow.
// `pinStyle: 'caret'` compares against `Cargo.lock`, keeps `X.Y.Z` untouched
// for in-range updates, and bumps `X.Y.Z` (plain caret, never `=`) when a new
// version falls outside the caret range or migrates a legacy `=X.Y.Z` pin.
// `pinStyle: 'caret-minor'` compares against `Cargo.lock`, keeps `X.Y` untouched
// for in-range updates, and bumps `X.Y` when a new minor/major release ships.
export const TARGET_SDKS = [
  {
    crate: 'claude-codes',
    label: 'Claude Code',
    pinStyle: 'caret',
    manifests: ['crates/agents-hub/Cargo.toml'],
    feature: 'claude',
    notes: [
      'Check whether `scripts/real-binary-matrix.json` and `.agents/specs/tooling/reproducible-real-binary-matrix.md` need a corresponding Claude CLI version pin update.',
    ],
  },
  {
    crate: 'codex-codes',
    label: 'Codex',
    pinStyle: 'caret-minor',
    manifests: [
      'crates/agents-hub/Cargo.toml',
      'crates/agents-hub-fixtures/Cargo.toml',
    ],
    feature: 'codex',
    notes: [
      'Check Codex app-server protocol compatibility in `crates/agents-hub/src/native/shared/codex.rs` and any CLI version notes in `docs/supported-harnesses.md` / `scripts/real-binary-matrix.json`.',
    ],
  },
  {
    crate: 'deepseek-harness-sdk',
    label: 'DSH',
    pinStyle: 'caret',
    manifests: ['crates/agents-hub/Cargo.toml'],
    feature: 'dsh',
    notes: [
      'Keep DSH fixture `serverInfo.version` values as `"fixture"`; `tooling/ci/version-literals.mjs` guards `crates/agents-hub-fixtures/src/bin/dsh-fixture.rs` and `crates/agents-hub-conformance/src/bin/agents-hub-conformance/fixture_server.rs`.',
    ],
  },
  {
    crate: 'agent-client-protocol',
    label: 'ACP',
    pinStyle: 'caret',
    manifests: [
      'crates/agents-hub/Cargo.toml',
      'crates/agents-hub-fixtures/Cargo.toml',
    ],
    feature: 'acp',
    notes: [
      'Verify ACP `AgentCapabilities` schema compatibility in `crates/agents-hub/src/acp/`.',
    ],
  },
];

const STABLE_SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
const CARET_SEMVER = /^\^?(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
const MINOR_SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
const DEP_SECTION_RE =
  /^(?:dependencies|dev-dependencies|build-dependencies|workspace\.dependencies|target\..+\.(?:dependencies|dev-dependencies|build-dependencies))$/;

export function isStableSemver(value) {
  return typeof value === 'string' && STABLE_SEMVER.test(value);
}

export function isCaretSemver(value) {
  return typeof value === 'string' && CARET_SEMVER.test(value);
}

export function isMinorSemver(value) {
  return typeof value === 'string' && MINOR_SEMVER.test(value);
}

// Cargo caret semantics for full X.Y.Z requirements:
// - `X.Y.Z` (X > 0): matches >=X.Y.Z, <(X+1).0.0
// - `0.Y.Z` (Y > 0): matches >=0.Y.Z, <0.(Y+1).0
// - `0.0.Z`: matches ==0.0.Z
export function matchesCaret(caretReq, version) {
  if (!isCaretSemver(caretReq) || !isStableSemver(version)) return false;
  const normalized = caretReq.startsWith('^') ? caretReq.slice(1) : caretReq;
  const [reqMaj, reqMin, reqPatch] = normalized.split('.').map(Number);
  const [maj, min, patch] = version.split('.').map(Number);
  if (reqMaj > 0) {
    return maj === reqMaj && (min > reqMin || (min === reqMin && patch >= reqPatch));
  }
  if (reqMin > 0) {
    return maj === 0 && min === reqMin && patch >= reqPatch;
  }
  return maj === 0 && min === 0 && patch === reqPatch;
}

export function matchesCaretMinor(minorReq, version) {
  if (!isMinorSemver(minorReq) || !isStableSemver(version)) return false;
  const [reqMaj, reqMin] = minorReq.split('.').map(Number);
  const [maj, min] = version.split('.').map(Number);
  if (reqMaj === 0) return maj === 0 && min === reqMin;
  return maj === reqMaj && min >= reqMin;
}

export function toMinorSemver(version) {
  if (!isStableSemver(version)) {
    throw new Error(`Expected stable X.Y.Z semver value, got ${JSON.stringify(version)}`);
  }
  const [maj, min] = version.split('.');
  return `${maj}.${min}`;
}

export function compareSemver(a, b) {
  if (!isStableSemver(a) || !isStableSemver(b)) {
    throw new Error(`Expected stable X.Y.Z semver values, got ${JSON.stringify(a)} and ${JSON.stringify(b)}`);
  }
  const pa = a.split('.').map(Number);
  const pb = b.split('.').map(Number);
  for (let i = 0; i < 3; i += 1) {
    if (pa[i] !== pb[i]) return pa[i] < pb[i] ? -1 : 1;
  }
  return 0;
}

function escapeRegExp(str) {
  return str.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function splitCodeAndComment(line) {
  let inDouble = false;
  let inSingle = false;
  let escaped = false;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (inDouble) {
      if (escaped) {
        escaped = false;
      } else if (ch === '\\') {
        escaped = true;
      } else if (ch === '"') {
        inDouble = false;
      }
      continue;
    }
    if (inSingle) {
      if (ch === "'") inSingle = false;
      continue;
    }
    if (ch === '"') inDouble = true;
    else if (ch === "'") inSingle = true;
    else if (ch === '#') return [line.slice(0, i), line.slice(i)];
  }
  return [line, ''];
}

function parseVersionRequirement(raw) {
  const trimmed = raw.trim();
  const stripped = trimmed.replace(/^[=^~]\s*/, '');
  return { raw: trimmed, version: stripped };
}

function isDepSection(section) {
  return DEP_SECTION_RE.test(section);
}

/**
 * Rewrite caret (`X.Y.Z`) or caret-minor (`X.Y`) version entries for `crate`
 * inside TOML dependency tables. Never emits exact `=` pins. Preserves
 * comments, formatting, inline-table fields, and line endings.
 */
export function rewriteManifestVersion(tomlText, crate, newVersion, { pinStyle = 'caret' } = {}) {
  let formattedVersion;
  if (pinStyle === 'caret-minor') {
    if (!isMinorSemver(newVersion)) {
      throw new Error(`Invalid target minor version ${JSON.stringify(newVersion)}; expected X.Y`);
    }
    formattedVersion = newVersion;
  } else if (pinStyle === 'caret') {
    if (!isStableSemver(newVersion)) {
      throw new Error(`Invalid target version ${JSON.stringify(newVersion)}; expected stable X.Y.Z`);
    }
    formattedVersion = newVersion;
  } else {
    throw new Error(`Unsupported pinStyle ${JSON.stringify(pinStyle)}; expected 'caret' or 'caret-minor'`);
  }
  const eol = tomlText.includes('\r\n') ? '\r\n' : '\n';
  const lines = tomlText.split(/\r?\n/);
  const keyPat = `(?:${escapeRegExp(crate)}|"${escapeRegExp(crate)}")`;
  const stringDepRe = new RegExp(`^(\\s*${keyPat}\\s*=\\s*)(["'])([^"']+)\\2(\\s*)$`);
  const tableDepRe = new RegExp(`^(\\s*${keyPat}\\s*=\\s*\\{.*)$`);
  const versionFieldRe = /(\bversion\s*=\s*)(["'])([^"']+)\2/;

  let currentSection = '';
  let count = 0;
  const previousVersions = [];

  const updated = lines.map((line) => {
    const [code, comment] = splitCodeAndComment(line);
    const trimmed = code.trim();
    const sectionMatch = /^\[([^\]]+)\]$/.exec(trimmed);
    if (sectionMatch) {
      currentSection = sectionMatch[1].trim();
      return line;
    }
    if (!isDepSection(currentSection) || !trimmed) {
      return line;
    }

    const strMatch = stringDepRe.exec(code);
    if (strMatch) {
      previousVersions.push(strMatch[3]);
      count += 1;
      return `${strMatch[1]}${strMatch[2]}${formattedVersion}${strMatch[2]}${strMatch[4]}${comment}`;
    }

    if (tableDepRe.test(code)) {
      const vMatch = versionFieldRe.exec(code);
      if (!vMatch) {
        throw new Error(`Dependency ${crate} in [${currentSection}] has an inline table without a version field`);
      }
      previousVersions.push(vMatch[3]);
      count += 1;
      const replaced = code.replace(versionFieldRe, `$1$2${formattedVersion}$2`);
      return `${replaced}${comment}`;
    }

    return line;
  });

  if (count === 0) {
    throw new Error(`Dependency ${crate} not found in any dependency table`);
  }

  return {
    text: updated.join(eol),
    count,
    previousVersions,
  };
}

export function readLockfileVersions(lockText, crate) {
  const lines = lockText.split(/\r?\n/);
  const versions = [];
  let inPkg = false;
  let pkgName = null;
  let pkgVersion = null;

  const flush = () => {
    if (inPkg && pkgName === crate && pkgVersion) {
      versions.push(pkgVersion);
    }
    pkgName = null;
    pkgVersion = null;
  };

  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed === '[[package]]') {
      flush();
      inPkg = true;
      continue;
    }
    if (trimmed.startsWith('[')) {
      flush();
      inPkg = false;
      continue;
    }
    if (!inPkg) continue;
    const nameMatch = /^name\s*=\s*"([^"]+)"$/.exec(trimmed);
    if (nameMatch) pkgName = nameMatch[1];
    const verMatch = /^version\s*=\s*"([^"]+)"$/.exec(trimmed);
    if (verMatch) pkgVersion = verMatch[1];
  }
  flush();
  return versions;
}

export function readManifestVersions(tomlText, crate) {
  const lines = tomlText.split(/\r?\n/);
  const keyPat = `(?:${escapeRegExp(crate)}|"${escapeRegExp(crate)}")`;
  const stringDepRe = new RegExp(`^\\s*${keyPat}\\s*=\\s*["']([^"']+)["']\\s*$`);
  const tableDepRe = new RegExp(`^\\s*${keyPat}\\s*=\\s*\\{.*$`);
  const versionFieldRe = /\bversion\s*=\s*["']([^"']+)["']/;

  let currentSection = '';
  const found = [];

  for (const line of lines) {
    const [code] = splitCodeAndComment(line);
    const trimmed = code.trim();
    const sectionMatch = /^\[([^\]]+)\]$/.exec(trimmed);
    if (sectionMatch) {
      currentSection = sectionMatch[1].trim();
      continue;
    }
    if (!isDepSection(currentSection) || !trimmed) continue;

    const strMatch = stringDepRe.exec(code);
    if (strMatch) {
      found.push(parseVersionRequirement(strMatch[1]));
      continue;
    }
    if (tableDepRe.test(code)) {
      const vMatch = versionFieldRe.exec(code);
      if (!vMatch) {
        throw new Error(`Dependency ${crate} in [${currentSection}] has no version field`);
      }
      found.push(parseVersionRequirement(vMatch[1]));
    }
  }

  return found;
}

export async function fetchLatestStableVersion(crate, fetchImpl = fetch) {
  const url = `https://crates.io/api/v1/crates/${encodeURIComponent(crate)}`;
  const res = await fetchImpl(url, {
    headers: {
      'User-Agent': USER_AGENT,
      Accept: 'application/json',
    },
  });
  if (!res.ok) {
    throw new Error(`crates.io returned HTTP ${res.status} for ${crate}`);
  }
  const data = await res.json();
  const latest = data?.crate?.max_stable_version;
  if (!isStableSemver(latest)) {
    throw new Error(`crates.io returned invalid max_stable_version for ${crate}: ${JSON.stringify(latest)}`);
  }
  return {
    latest,
    updatedAt: data?.crate?.updated_at ?? null,
    repository: data?.crate?.repository ?? null,
  };
}

export function selectTargets(crateName) {
  if (!crateName) return TARGET_SDKS;
  const match = TARGET_SDKS.find((entry) => entry.crate === crateName);
  if (!match) {
    const allowed = TARGET_SDKS.map((entry) => entry.crate).join(', ');
    throw new Error(`Unknown SDK crate ${JSON.stringify(crateName)}; expected one of: ${allowed}`);
  }
  return [match];
}

export async function checkSdkUpdates({
  root = DEFAULT_ROOT,
  crate = null,
  fetchImpl = fetch,
} = {}) {
  const targets = selectTargets(crate);
  const results = [];

  for (const target of targets) {
    const rawEntries = [];
    for (const relPath of target.manifests) {
      const content = readFileSync(join(root, relPath), 'utf8');
      const versions = readManifestVersions(content, target.crate);
      if (versions.length === 0) {
        throw new Error(`Dependency ${target.crate} not found in ${relPath}`);
      }
      rawEntries.push(...versions);
    }

    const distinct = [...new Set(rawEntries.map((entry) => entry.version))];
    if (distinct.length !== 1) {
      throw new Error(
        `Inconsistent versions for ${target.crate} across ${target.manifests.join(', ')}: ${distinct.join(', ')}`,
      );
    }
    let current = distinct[0];
    let manifestVersion = rawEntries[0].raw;

    if (target.pinStyle === 'caret-minor') {
      const invalid = rawEntries.find((entry) => !isMinorSemver(entry.raw.replace(/^\^/, '')));
      if (invalid) {
        throw new Error(
          `Current manifest version for ${target.crate} is not an X.Y caret requirement: ${JSON.stringify(invalid.raw)}`,
        );
      }
      const lockText = readFileSync(join(root, 'Cargo.lock'), 'utf8');
      const lockVersions = [...new Set(readLockfileVersions(lockText, target.crate))];
      if (lockVersions.length !== 1) {
        throw new Error(
          `Expected exactly one locked version for ${target.crate} in Cargo.lock, found: ${lockVersions.join(', ') || 'none'}`,
        );
      }
      current = lockVersions[0];
      if (!isStableSemver(current)) {
        throw new Error(
          `Locked version for ${target.crate} is not a stable X.Y.Z: ${JSON.stringify(current)}`,
        );
      }
      if (!matchesCaretMinor(distinct[0], current)) {
        throw new Error(
          `Locked version ${current} for ${target.crate} does not satisfy manifest requirement ${distinct[0]}`,
        );
      }
    } else if (target.pinStyle === 'caret') {
      const invalid = rawEntries.find((entry) => !isCaretSemver(entry.raw));
      if (invalid) {
        throw new Error(
          `Current manifest version for ${target.crate} is not a caret X.Y.Z requirement: ${JSON.stringify(invalid.raw)}`,
        );
      }
      const lockText = readFileSync(join(root, 'Cargo.lock'), 'utf8');
      const lockVersions = [...new Set(readLockfileVersions(lockText, target.crate))];
      if (lockVersions.length !== 1) {
        throw new Error(
          `Expected exactly one locked version for ${target.crate} in Cargo.lock, found: ${lockVersions.join(', ') || 'none'}`,
        );
      }
      current = lockVersions[0];
      if (!isStableSemver(current)) {
        throw new Error(
          `Locked version for ${target.crate} is not a stable X.Y.Z: ${JSON.stringify(current)}`,
        );
      }
      if (!matchesCaret(distinct[0], current)) {
        throw new Error(
          `Locked version ${current} for ${target.crate} does not satisfy manifest requirement ${distinct[0]}`,
        );
      }
    } else {
      throw new Error(`Unsupported pinStyle ${JSON.stringify(target.pinStyle)} for ${target.crate}`);
    }

    const { latest, updatedAt, repository } = await fetchLatestStableVersion(target.crate, fetchImpl);
    const updateAvailable = compareSemver(current, latest) < 0;

    results.push({
      crate: target.crate,
      label: target.label,
      pinStyle: target.pinStyle,
      manifestVersion,
      current,
      latest,
      updateAvailable,
      manifests: target.manifests,
      feature: target.feature,
      notes: target.notes,
      updatedAt,
      repository,
    });
  }

  return results;
}

export function applySdkUpdate({ root = DEFAULT_ROOT, crate, version }) {
  const [target] = selectTargets(crate);
  if (!isStableSemver(version)) {
    throw new Error(`Invalid version ${JSON.stringify(version)}; expected stable X.Y.Z`);
  }

  const touched = [];
  for (const relPath of target.manifests) {
    const fullPath = join(root, relPath);
    const original = readFileSync(fullPath, 'utf8');
    if (target.pinStyle === 'caret-minor') {
      const existing = readManifestVersions(original, target.crate);
      if (existing.length === 0) {
        throw new Error(`Dependency ${target.crate} not found in ${relPath}`);
      }
      if (
        existing.every(
          (entry) =>
            isMinorSemver(entry.raw.replace(/^\^/, '')) &&
            matchesCaretMinor(entry.version, version),
        )
      ) {
        continue;
      }
      const nextMinor = toMinorSemver(version);
      const result = rewriteManifestVersion(original, target.crate, nextMinor, {
        pinStyle: 'caret-minor',
      });
      if (result.text !== original) {
        writeFileSync(fullPath, result.text, 'utf8');
        touched.push({
          manifest: relPath,
          count: result.count,
          previousVersions: result.previousVersions,
          nextVersion: nextMinor,
        });
      }
      continue;
    }

    const existing = readManifestVersions(original, target.crate);
    if (existing.length === 0) {
      throw new Error(`Dependency ${target.crate} not found in ${relPath}`);
    }
    if (
      existing.every((entry) => isCaretSemver(entry.raw) && matchesCaret(entry.raw, version))
    ) {
      continue;
    }
    const result = rewriteManifestVersion(original, target.crate, version, {
      pinStyle: 'caret',
    });
    if (result.text !== original) {
      writeFileSync(fullPath, result.text, 'utf8');
      touched.push({
        manifest: relPath,
        count: result.count,
        previousVersions: result.previousVersions,
        nextVersion: version,
      });
    }
  }
  return { crate: target.crate, version, pinStyle: target.pinStyle, touched };
}

function parseArgs(argv) {
  const args = argv.slice(2);
  const command = args.shift();
  const options = { command, json: false, root: DEFAULT_ROOT, crate: null, version: null };

  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === '--json') {
      options.json = true;
    } else if (arg === '--root') {
      options.root = resolve(args[++i] ?? '');
      if (!args[i]) throw new Error('--root requires a directory');
    } else if (arg === '--crate') {
      options.crate = args[++i] ?? '';
      if (!options.crate) throw new Error('--crate requires a crate name');
    } else if (arg === '--version') {
      options.version = args[++i] ?? '';
      if (!options.version) throw new Error('--version requires a semver string');
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }

  return options;
}

function formatTable(results) {
  const lines = ['Crate | Label | Current | Latest | Update'];
  lines.push('--- | --- | --- | --- | ---');
  for (const r of results) {
    lines.push(`${r.crate} | ${r.label} | ${r.current} | ${r.latest} | ${r.updateAvailable ? 'yes' : 'no'}`);
  }
  return lines.join('\n');
}

async function main() {
  let options;
  try {
    options = parseArgs(process.argv);
    if (options.command !== 'check' && options.command !== 'apply') {
      throw new Error('Usage: sdk-updates.mjs <check|apply> [options]');
    }
    if (options.command === 'apply' && (!options.crate || !options.version)) {
      throw new Error('apply requires --crate <name> and --version <x.y.z>');
    }
  } catch (err) {
    console.error(err.message);
    process.exit(2);
  }

  try {
    if (options.command === 'check') {
      const results = await checkSdkUpdates({ root: options.root, crate: options.crate });
      if (options.json) {
        console.log(JSON.stringify(results));
      } else {
        console.log(formatTable(results));
      }
      return;
    }

    const applied = applySdkUpdate({
      root: options.root,
      crate: options.crate,
      version: options.version,
    });
    console.log(JSON.stringify(applied));
  } catch (err) {
    console.error(`ERROR: ${err.message}`);
    process.exit(1);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main();
}
