#!/usr/bin/env node
/**
 * Bump the workspace version: `[workspace.package] version` in `Cargo.toml`,
 * every workspace member `[[package]]` version in `Cargo.lock`, every
 * `[workspace.dependencies]` path-dependency requirement in the root manifest, and
 * every inline `version = "..."` requirement on a path dependency between members.
 *
 * Every `nsh.json` that depends on `agents-hub-nshm` or `agents-hub-dev` and
 * every `nsh.lock` that locks either carries the same version so `nsh check`
 * accepts the workspace version.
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

import { readdirSync, readFileSync, writeFileSync } from "node:fs";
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

const NSH_DEPENDENCIES = ["agents-hub-nshm", "agents-hub-dev"];
const NSH_SKIP_DIRS = new Set([".git", "target", ".nsh", "node_modules", ".mstar"]);

/**
 * Read the top-level members of the JSON object at `open` without reformatting
 * the source, so version edits leave compact arrays and indentation untouched.
 *
 * @param {string} text
 * @param {number} open Index of the opening brace.
 * @returns {{ close: number; members: Map<string, { valueStart: number; valueEnd: number }> }}
 */
function objectMembers(text, open) {
  const members = new Map();
  const skipSpace = (index) => {
    while (index < text.length && /\s/.test(text[index])) index += 1;
    return index;
  };
  const stringEnd = (index) => {
    for (index += 1; index < text.length; index += 1) {
      if (text[index] === "\\") index += 1;
      else if (text[index] === '"') return index + 1;
    }
    return text.length;
  };
  const valueEnd = (index) => {
    if (text[index] === '"') return stringEnd(index);
    if (text[index] === "{" || text[index] === "[") {
      let depth = 0;
      for (let cursor = index; cursor < text.length; cursor += 1) {
        if (text[cursor] === '"') {
          cursor = stringEnd(cursor) - 1;
        } else if (text[cursor] === "{" || text[cursor] === "[") {
          depth += 1;
        } else if (text[cursor] === "}" || text[cursor] === "]") {
          depth -= 1;
          if (depth === 0) return cursor + 1;
        }
      }
      return text.length;
    }
    let cursor = index;
    while (cursor < text.length && !/[\s,}\]]/.test(text[cursor])) cursor += 1;
    return cursor;
  };
  let index = open + 1;
  let close = text.length;
  while (index < text.length) {
    index = skipSpace(index);
    if (text[index] === "}") {
      close = index;
      break;
    }
    if (text[index] === ",") {
      index += 1;
      continue;
    }
    if (text[index] !== '"') break;
    const keyEnd = stringEnd(index);
    const key = JSON.parse(text.slice(index, keyEnd));
    index = skipSpace(keyEnd);
    if (text[index] !== ":") break;
    index = skipSpace(index + 1);
    const end = valueEnd(index);
    members.set(key, { valueStart: index, valueEnd: end });
    index = end;
  }
  return { close, members };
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
 * Rewrite the `agents-hub-nshm` and `agents-hub-dev` dependency versions in an
 * `nsh.json` document, editing only each version value so compact arrays and
 * surrounding formatting survive. Files without those dependencies are left
 * untouched.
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
  const dependencies = data?.dependencies;
  if (
    dependencies === undefined ||
    dependencies === null ||
    typeof dependencies !== "object" ||
    Array.isArray(dependencies)
  ) {
    return contents;
  }
  const root = objectMembers(contents, contents.indexOf("{"));
  const depsSpan = root.members.get("dependencies");
  const deps = depsSpan ? objectMembers(contents, depsSpan.valueStart) : null;
  const updates = [];
  for (const name of NSH_DEPENDENCIES) {
    const dependency = dependencies[name];
    if (dependency === undefined) continue;
    if (typeof dependency !== "object" || dependency === null || Array.isArray(dependency)) {
      throw new Error(`${path}: dependencies.${name} must be an object`);
    }
    if (dependency.version === version) continue;
    const depSpan = deps?.members.get(name);
    if (!depSpan) continue;
    const { close, members } = objectMembers(contents, depSpan.valueStart);
    const versionSpan = members.get("version");
    if (versionSpan) {
      updates.push({
        start: versionSpan.valueStart,
        end: versionSpan.valueEnd,
        text: JSON.stringify(version),
      });
      continue;
    }
    const outerLineStart = contents.lastIndexOf("\n", depSpan.valueStart) + 1;
    const outerIndent = /^[ \t]*/.exec(contents.slice(outerLineStart))[0];
    const innerIndent = `${outerIndent}  `;
    const afterOpen = depSpan.valueStart + 1 + /^\s*/.exec(contents.slice(depSpan.valueStart + 1))[0].length;
    if (contents.slice(depSpan.valueStart + 1, close).trim() === "") {
      updates.push({
        start: depSpan.valueStart + 1,
        end: close,
        text: `\n${innerIndent}"version": ${JSON.stringify(version)}\n${outerIndent}`,
      });
    } else {
      updates.push({
        start: depSpan.valueStart + 1,
        end: afterOpen,
        text: `\n${innerIndent}"version": ${JSON.stringify(version)},\n${innerIndent}`,
      });
    }
  }
  if (updates.length === 0) return contents;
  updates.sort((left, right) => right.start - left.start);
  let updated = contents;
  for (const update of updates) {
    updated = updated.slice(0, update.start) + update.text + updated.slice(update.end);
  }
  return updated;
}

/**
 * Rewrite every `agents-hub-nshm` and `agents-hub-dev` package version in an
 * `nsh.lock` document. Locks without those packages are left untouched.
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
  const packages = data.packages.filter((entry) => NSH_DEPENDENCIES.includes(entry?.name));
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
