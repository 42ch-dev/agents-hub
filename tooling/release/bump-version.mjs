#!/usr/bin/env node
/**
 * Bump the workspace version: `[workspace.package] version` in `Cargo.toml`,
 * every workspace member `[[package]]` version in `Cargo.lock`, every
 * `[workspace.dependencies]` path-dependency requirement in the root manifest, and
 * every inline `version = "..."` requirement on a path dependency between members.
 *
 * Every `nsh.json` that depends on `agents-hub-nshm` and every `nsh.lock` that
 * locks it carry the same version so `nsh check` accepts the workspace version.
 *
 * Member manifests take their own version from `version.workspace = true`, but a
 * path dependency (`{ path = "crates/agents-hub", version = "0.1.0" }` in the
 * root manifest, or `{ path = "../agents-hub", version = "0.1.0" }` inline in a
 * member) still carries a number whose `^` requirement would reject the bumped
 * version.
 *
 * The plain move is forward-only. `--prerelease` is the one backward step it
 * allows: it walks a stable workspace version to a prerelease of the same core
 * (`0.2.0 -> 0.2.0-alpha.1`), which is the cut an agent prepares.
 *
 * CLI: node tooling/release/bump-version.mjs <X.Y.Z[-pre]> [--prerelease]
 *
 * @module tooling/release/bump-version
 */

import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  parseVersion,
  readWorkspaceVersion,
  repoRoot,
  resolveNextVersion,
  tableBody,
  workspacePackageSection,
} from "./next-version.mjs";

/**
 * @param {string} contents Cargo.toml
 * @returns {string[]} Member directories relative to the workspace root.
 */
export function parseWorkspaceMembers(contents) {
  const body = tableBody(contents, "workspace").match(/^members\s*=\s*\[([\s\S]*?)\]/m)?.[1];
  if (body === undefined) {
    throw new Error("Cargo.toml: missing [workspace].members array");
  }
  const paths = [...body.replace(/#.*$/gm, "").matchAll(/"([^"]+)"/g)].map(([, path]) => path);
  if (paths.some((path) => /[*?[\]]/.test(path))) {
    throw new Error("Cargo.toml: workspace members must be explicit paths, not globs");
  }
  return paths;
}

/**
 * @param {string} contents A member Cargo.toml.
 * @returns {string}
 */
export function parsePackageName(contents) {
  const name = tableBody(contents, "package").match(/^name\s*=\s*"([^"]+)"/m)?.[1];
  if (!name) {
    throw new Error("Cargo.toml: missing [package].name");
  }
  return name;
}

/**
 * @param {string} contents Cargo.toml
 * @param {string} version
 * @returns {string}
 */
export function replaceWorkspaceVersion(contents, version) {
  const section = workspacePackageSection(contents);
  const pattern = /^version\s*=\s*"[^"]*"/m;
  // Match, not changed-string: a first release keeps the same version text.
  if (!pattern.test(section)) {
    throw new Error('Cargo.toml: missing version = "..." in [workspace.package]');
  }
  return contents.replace(section, () => section.replace(pattern, `version = "${version}"`));
}

/**
 * @param {string} contents Cargo.lock
 * @param {string} packageName
 * @param {string} version
 * @returns {string}
 */
export function replaceLockVersion(contents, packageName, version) {
  const escaped = packageName.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const pattern = new RegExp(
    `(\\[\\[package\\]\\]\\nname = "${escaped}"\\nversion = ")[^"]+(")`,
  );
  if (!pattern.test(contents)) {
    throw new Error(`Cargo.lock: missing [[package]] entry for ${packageName}`);
  }
  return contents.replace(pattern, `$1${version}$2`);
}

/**
 * Rewrite the `version` requirement of every inline dependency on a workspace
 * member. A dependency counts as internal when its `path` resolves to a member
 * directory, or when its name is a member package name. External dependencies
 * carry no `path` and are left alone.
 *
 * shortcut: only single-line inline tables are rewritten; a member dependency
 * spread over several lines is left as is.
 *
 * @param {string} contents A member Cargo.toml.
 * @param {{ dir: string; name: string }} self
 * @param {{ dir: string; name: string }[]} members
 * @param {string} version
 * @returns {string}
 */
export function replacePathDependencyVersions(contents, baseDir, members, version) {
  const internalDirs = new Set(members.map((member) => resolve(member.dir)));
  return contents.replace(
    /^(\s*)([A-Za-z0-9_-]+)\s*=\s*\{([^}]*)\}(.*)$/gm,
    (line, indent, name, body, tail) => {
      const path = body.match(/(?:^|,)\s*path\s*=\s*"([^"]+)"/)?.[1];
      // A path is what makes a dependency internal; a bare name that happens to
      // match a member is an external crate with the same name.
      if (path === undefined) {
        return line;
      }
      const internal = internalDirs.has(resolve(baseDir, path));
      if (!internal) {
        return line;
      }
      const requirement = /(^|,)(\s*version\s*=\s*)"[^"]*"/;
      if (!requirement.test(body)) {
        return line;
      }
      return `${indent}${name} = {${body.replace(requirement, `$1$2"${version}"`)}}${tail}`;
    },
  );
}

/**
 * Rewrite the `version` requirement of every inline dependency on a workspace
 * member in a member manifest.
 *
 * @param {string} contents A member Cargo.toml.
 * @param {{ dir: string; name: string }} self
 * @param {{ dir: string; name: string }[]} members
 * @param {string} version
 * @returns {string}
 */
export function replaceMemberDependencyVersions(contents, self, members, version) {
  return replacePathDependencyVersions(contents, self.dir, members, version);
}

/**
 * Rewrite the `version` requirement of every `[workspace.dependencies]` entry
 * that points at a workspace member, so `agents-hub = { path = ..., version }`
 * inherited by members moves with the workspace version.
 *
 * @param {string} contents Root Cargo.toml.
 * @param {string} root Workspace root directory.
 * @param {{ dir: string; name: string }[]} members
 * @param {string} version
 * @returns {string}
 */
export function replaceWorkspaceDependencyVersions(contents, root, members, version) {
  if (!contents.includes("[workspace.dependencies]\n")) {
    return contents;
  }
  const section = tableBody(contents, "workspace.dependencies");
  const updated = replacePathDependencyVersions(section, root, members, version);
  return updated === section ? contents : contents.replace(section, () => updated);
}

/**
 * The one spelling a version may be written as: no surrounding whitespace, no
 * build metadata, no reordered prerelease identifiers. Every rewrite below uses
 * this string, so what was validated is exactly what lands in the manifests.
 *
 * @param {string} text
 * @returns {string | null}
 */
export function canonicalVersion(text) {
  if (typeof text !== "string" || text === "" || text !== text.trim()) {
    return null;
  }
  const parsed = parseVersion(text);
  if (parsed === null) {
    return null;
  }
  const core = `${parsed.major}.${parsed.minor}.${parsed.patch}`;
  return parsed.prerelease === null ? core : `${core}-${parsed.prerelease.join(".")}`;
}

const NSH_DEPENDENCY = "agents-hub-nshm";
const NSH_SKIP_DIRS = new Set([".git", "target", ".nsh", "node_modules", ".mstar"]);

const DOC_VERSION_SPECS = [
  {
    path: "docs/hosts-and-platforms.md",
    rules: [
      {
        label: "workspace version row",
        pattern: /^(\| Workspace version \| `)[^`]+(` \|)$/m,
        replace: (version, prefix, suffix) => `${prefix}${version}${suffix}`,
      },
    ],
  },
  {
    path: "README.md",
    rules: [
      {
        label: "current version line",
        pattern: /^(Current version: `)[^`]+(` \(GitHub (?:pre-)?release \/ tag `v)[^`]+(`\)\.)$/m,
        replace: (version, prefix, _mid, suffix) => {
          const kind = version.includes("-") ? "pre-release" : "release";
          return `${prefix}${version}\` (GitHub ${kind} / tag \`v${version}${suffix}`;
        },
      },
    ],
  },
  {
    path: "README.zh-CN.md",
    rules: [
      {
        label: "current version line",
        pattern: /^(当前版本：`)[^`]+(`（GitHub (?:预)?发布 \/ 标签 `v)[^`]+(`）。)/m,
        replace: (version, prefix, _mid, suffix) => {
          const kind = version.includes("-") ? "预发布" : "发布";
          return `${prefix}${version}\`（GitHub ${kind} / 标签 \`v${version}${suffix}`;
        },
      },
    ],
  },
  {
    path: "docs/quickstart-rust.md",
    rules: [
      {
        label: "dependency version snippet",
        pattern: /^(agents-hub = \{ version = ")[^"]+(",)/m,
        replace: (version, prefix, suffix) => `${prefix}${version}${suffix}`,
      },
      {
        label: "git tag snippet",
        pattern: /^(agents-hub = \{ git = "https:\/\/github\.com\/42ch-dev\/agents-hub", tag = "v)[^"]+(",)/m,
        replace: (version, prefix, suffix) => `${prefix}${version}${suffix}`,
      },
    ],
  },
  {
    path: "docs/quickstart-nshm.md",
    rules: [
      {
        label: "nsh.json dependency version snippet",
        pattern: /("agents-hub-nshm"\s*:\s*\{\s*"version"\s*:\s*")[^"]+(")/,
        replace: (version, prefix, suffix) => `${prefix}${version}${suffix}`,
      },
    ],
  },
  {
    path: "crates/agents-hub/README.md",
    rules: [
      {
        label: "crate version line",
        pattern: /^(Version `)[^`]+(` · Rust edition )/m,
        replace: (version, prefix, suffix) => `${prefix}${version}${suffix}`,
      },
    ],
  },
  {
    path: "crates/agents-hub-nshm/README.md",
    rules: [
      {
        label: "crate version line",
        pattern: /^(Version `)[^`]+(` · Rust edition )/m,
        replace: (version, prefix, suffix) => `${prefix}${version}${suffix}`,
      },
      {
        label: "nsh.json dependency version snippet",
        pattern: /("agents-hub-nshm"\s*:\s*\{\s*"version"\s*:\s*")[^"]+(")/,
        replace: (version, prefix, suffix) => `${prefix}${version}${suffix}`,
      },
    ],
  },
];

export const DOC_VERSION_FILES = DOC_VERSION_SPECS.map((spec) => spec.path);

/**
 * Rewrite version strings inside one tracked documentation file, failing closed
 * if any expected version marker is missing.
 *
 * @param {string} relPath
 * @param {string} contents
 * @param {string} version
 * @returns {string}
 */
export function replaceDocVersions(relPath, contents, version) {
  const spec = DOC_VERSION_SPECS.find((entry) => entry.path === relPath);
  if (!spec) {
    throw new Error(`Unknown doc version file: ${relPath}`);
  }
  let updated = contents;
  for (const rule of spec.rules) {
    if (!rule.pattern.test(updated)) {
      throw new Error(`${relPath}: missing ${rule.label}`);
    }
    updated = updated.replace(rule.pattern, (_match, ...args) => {
      // Strip trailing (offset, wholeString) arguments supplied by String.replace.
      const groups = args.slice(0, -2);
      return rule.replace(version, ...groups);
    });
  }
  return updated;
}

/**
 * Compute documentation version rewrites for files present in `root` before any
 * file is written, keeping bumps atomic and allowing minimal fixture workspaces.
 *
 * @param {string} root
 * @param {string} version
 * @returns {{ path: string; contents: string }[]}
 */
function collectDocUpdates(root, version) {
  const updates = [];
  for (const spec of DOC_VERSION_SPECS) {
    const absPath = join(root, spec.path);
    if (!existsSync(absPath)) {
      continue;
    }
    const original = readFileSync(absPath, "utf8");
    const contents = replaceDocVersions(spec.path, original, version);
    if (contents !== original) {
      updates.push({ path: absPath, contents });
    }
  }
  return updates;
}

/**
 * Collect every `nsh.json` and `nsh.lock` under `root`, skipping build and VCS trees.
 *
 * @param {string} dir
 * @param {{ kind: "nsh.json" | "nsh.lock"; path: string }[]} [found]
 * @returns {{ kind: "nsh.json" | "nsh.lock"; path: string }[]}
 */
function listNshFiles(dir, found = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      if (!NSH_SKIP_DIRS.has(entry.name)) {
        listNshFiles(join(dir, entry.name), found);
      }
    } else if (entry.isFile() && (entry.name === "nsh.json" || entry.name === "nsh.lock")) {
      found.push({ kind: entry.name, path: join(dir, entry.name) });
    }
  }
  return found;
}

/**
 * Rewrite the `agents-hub-nshm` dependency version in an `nsh.json` document.
 * Files without that dependency are left untouched.
 *
 * @param {string} contents
 * @param {string} path
 * @param {string} version
 * @returns {string}
 */
export function replaceNshJsonVersion(contents, path, version) {
  let data;
  try {
    data = JSON.parse(contents);
  } catch (error) {
    throw new Error(`${path}: invalid JSON: ${error instanceof Error ? error.message : String(error)}`);
  }
  const dependency = data?.dependencies?.[NSH_DEPENDENCY];
  if (dependency === undefined) {
    return contents;
  }
  if (typeof dependency !== "object" || dependency === null || Array.isArray(dependency)) {
    throw new Error(`${path}: dependencies.${NSH_DEPENDENCY} must be an object`);
  }
  if (dependency.version === version) {
    return contents;
  }
  dependency.version = version;
  return `${JSON.stringify(data, null, 2)}\n`;
}

/**
 * Rewrite every `agents-hub-nshm` package version in an `nsh.lock` document.
 * Locks without that package are left untouched.
 *
 * @param {string} contents
 * @param {string} path
 * @param {string} version
 * @returns {string}
 */
export function replaceNshLockVersion(contents, path, version) {
  let data;
  try {
    data = JSON.parse(contents);
  } catch (error) {
    throw new Error(`${path}: invalid JSON: ${error instanceof Error ? error.message : String(error)}`);
  }
  if (data?.packages === undefined) {
    return contents;
  }
  if (!Array.isArray(data.packages)) {
    throw new Error(`${path}: packages must be an array`);
  }
  const packages = data.packages.filter((entry) => entry?.name === NSH_DEPENDENCY);
  if (packages.length === 0 || packages.every((entry) => entry.version === version)) {
    return contents;
  }
  for (const entry of packages) {
    entry.version = version;
  }
  return `${JSON.stringify(data, null, 2)}\n`;
}

/**
 * Compute the nsh.json/nsh.lock rewrites for a bump without writing them, so a
 * malformed file refuses the bump before any file changes.
 *
 * @param {string} root
 * @param {string} version
 * @returns {{ path: string; contents: string }[]}
 */
function collectNshUpdates(root, version) {
  const updates = [];
  for (const { kind, path } of listNshFiles(root)) {
    const original = readFileSync(path, "utf8");
    const contents =
      kind === "nsh.json"
        ? replaceNshJsonVersion(original, path, version)
        : replaceNshLockVersion(original, path, version);
    if (contents !== original) {
      updates.push({ path, contents });
    }
  }
  return updates;
}


/**
 * @param {string} root
 * @param {string} target
 * @param {{ prerelease?: boolean }} [options]
 * @returns {{ current: string; members: string[]; version: string }}
 */
export function bumpVersion(root, target, { prerelease = false } = {}) {
  const current = readWorkspaceVersion(root);
  const version = canonicalVersion(target);
  if (version === null) {
    throw new Error(`Invalid or noncanonical version: ${JSON.stringify(target)}`);
  }
  // One rule with next-version: forward-only, except the same-core prerelease move.
  if (resolveNextVersion(current, version, root, { prerelease }) !== version) {
    throw new Error(`Refusing to bump ${current} to ${version}.`);
  }
  // Every read and validation that can refuse the bump happens before the first
  // write, so a rejected bump leaves the Cargo manifests as they were.
  const cargoPath = join(root, "Cargo.toml");
  const cargo = readFileSync(cargoPath, "utf8");
  const manifests = parseWorkspaceMembers(cargo).map((memberPath) => {
    const dir = join(root, memberPath);
    const contents = readFileSync(join(dir, "Cargo.toml"), "utf8");
    return { dir, contents, name: parsePackageName(contents) };
  });
  const members = manifests.map((manifest) => manifest.name);

  const lockPath = join(root, "Cargo.lock");
  let lock = readFileSync(lockPath, "utf8");
  for (const member of members) {
    lock = replaceLockVersion(lock, member, version);
  }
  const updatedManifests = manifests.map((manifest) => ({
    dir: manifest.dir,
    contents: replaceMemberDependencyVersions(manifest.contents, manifest, manifests, version),
    original: manifest.contents,
  }));
  const updatedCargo = replaceWorkspaceDependencyVersions(
    replaceWorkspaceVersion(cargo, version),
    root,
    manifests,
    version,
  );
  const nshUpdates = collectNshUpdates(root, version);
  const docUpdates = collectDocUpdates(root, version);

  for (const manifest of updatedManifests) {
    if (manifest.contents !== manifest.original) {
      writeFileSync(join(manifest.dir, "Cargo.toml"), manifest.contents, "utf8");
    }
  }
  writeFileSync(cargoPath, updatedCargo, "utf8");
  writeFileSync(lockPath, lock, "utf8");
  for (const update of nshUpdates) {
    writeFileSync(update.path, update.contents, "utf8");
  }
  for (const update of docUpdates) {
    writeFileSync(update.path, update.contents, "utf8");
  }
  return { current, members, version };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const argv = process.argv.slice(2);
  const flags = argv.filter((arg) => arg.startsWith("-"));
  const positional = argv.filter((arg) => !arg.startsWith("-"));
  const unknown = flags.filter((flag) => flag !== "--prerelease");
  if (positional.length !== 1 || unknown.length > 0) {
    console.error(
      `Usage: node tooling/release/bump-version.mjs <X.Y.Z[-pre]> [--prerelease]` +
        (unknown.length > 0 ? `\nunknown argument: ${unknown[0]}` : ""),
    );
    process.exit(1);
  }
  try {
    const { current, members, version } = bumpVersion(repoRoot(), positional[0], {
      prerelease: flags.includes("--prerelease"),
    });
    console.log(
      `Bumped workspace version ${current} -> ${version} (${members.length} lock entries: ${members.join(", ")}).`,
    );
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  }
}
