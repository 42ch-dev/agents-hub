#!/usr/bin/env node
// Automated guard against hardcoded SDK / nsh-core version literals in code,
// fixtures, tests, and CI tooling. Reads live pins from Cargo.toml / Cargo.lock
// so this script itself never hardcodes a version number.
//
//   node tooling/ci/version-literals.mjs [--root <dir>]
//
// Exit 0 with one summary line when clean, exit 1 with `FAIL V<n>: ...` lines
// on violations, exit 2 on usage errors.
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import {
  readLockfileVersions,
  readManifestVersions,
  TARGET_SDKS,
} from './sdk-updates.mjs';

const DEFAULT_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');

function walkFiles(dir, suffix, out = []) {
  if (!existsSync(dir)) return out;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      walkFiles(full, suffix, out);
    } else if (entry.isFile() && entry.name.endsWith(suffix)) {
      out.push(full);
    }
  }
  return out;
}

function escapeRegExp(str) {
  return str.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function loadLiveVersions(root) {
  const sdkVersions = new Map();
  const lockPath = join(root, 'Cargo.lock');
  const lockText = existsSync(lockPath) ? readFileSync(lockPath, 'utf8') : '';

  for (const target of TARGET_SDKS) {
    const firstManifest = join(root, target.manifests[0]);
    if (!existsSync(firstManifest)) continue;
    const manifestText = readFileSync(firstManifest, 'utf8');
    for (const entry of readManifestVersions(manifestText, target.crate)) {
      sdkVersions.set(entry.version, target.crate);
    }
    if (target.pinStyle === 'caret' || target.pinStyle === 'caret-minor') {
      for (const ver of readLockfileVersions(lockText, target.crate)) {
        sdkVersions.set(ver, target.crate);
      }
    }
  }

  let nshCore = null;
  const nshmPath = join(root, 'crates/agents-hub-nshm/Cargo.toml');
  if (existsSync(nshmPath)) {
    const nshmText = readFileSync(nshmPath, 'utf8');
    const found = readManifestVersions(nshmText, 'nsh-core');
    if (found.length > 0) nshCore = found[0].version;
  }

  return { sdkVersions, nshCore };
}

const RUST_DEREF_ASSIGN =
  /^\*+\s*(?:\([^)]*\)|[A-Za-z_][A-Za-z0-9_]*(?:\s*\.\s*[A-Za-z0-9_]+(?:\s*\([^)]*\))?|\s*\[[^\]]*\])*)\s*(?:<<=|>>=|[+\-*/%&|^]?=(?!=))/;

function isCommentLine(line) {
  const trimmed = line.trim();
  if (trimmed.startsWith('//') || trimmed.startsWith('/*') || trimmed.startsWith('*/')) {
    return true;
  }
  if (trimmed.startsWith('*')) {
    if (trimmed === '*') return true;
    // Block-comment continuation, unless it is a Rust deref assignment.
    return /^\*\s/.test(trimmed) && !RUST_DEREF_ASSIGN.test(trimmed);
  }
  if (trimmed.startsWith('#')) {
    if (trimmed.startsWith('#[') || trimmed.startsWith('#![')) return false;
    if (trimmed.startsWith('#!')) return true;
    // `# ` starts a hash comment; `#field` is a JS private field.
    return trimmed === '#' || /^#\s/.test(trimmed);
  }
  return false;
}

// Strip comments while keeping string literals intact for V5 and carrying
// multiline block-comment state across lines.
function stripLineComments(line, isJs, inBlockComment) {
  let code = '';
  let index = 0;
  let quote = null;
  let open = inBlockComment;
  while (index < line.length) {
    const char = line[index];
    if (open) {
      const end = line.indexOf('*/', index);
      if (end === -1) return { code, inBlockComment: true };
      open = false;
      index = end + 2;
      continue;
    }
    if (quote) {
      code += char;
      if (char === '\\') {
        if (index + 1 < line.length) code += line[index + 1];
        index += 2;
        continue;
      }
      if (char === quote) quote = null;
      index += 1;
      continue;
    }
    if (char === '"' || (isJs && (char === "'" || char === '`'))) {
      quote = char;
      code += char;
      index += 1;
      continue;
    }
    if (!isJs && char === "'") {
      if (line[index + 1] === '\\') {
        const end = line.indexOf("'", index + 3);
        if (end !== -1 && end - index <= 8) {
          code += line.slice(index, end + 1);
          index = end + 1;
          continue;
        }
      } else if (line[index + 2] === "'") {
        code += line.slice(index, index + 3);
        index += 3;
        continue;
      }
      code += char;
      index += 1;
      continue;
    }
    if (char === '/' && line[index + 1] === '/') {
      code += ' ';
      break;
    }
    if (char === '/' && line[index + 1] === '*') {
      open = true;
      index += 2;
      continue;
    }
    code += char;
    index += 1;
  }
  return { code, inBlockComment: open };
}

function stripInlineV5Exemptions(line) {
  return line
    // Escaped or unescaped JSON-RPC envelope field: "jsonrpc": "2.0"
    .replace(/(?<!\\)(\\*)(["'])jsonrpc\1\2\s*:\s*\1\2(?:2\.0)\1\2/g, '')
    // Explicit JSON-RPC protocol check expression: .get("jsonrpc")... ==/!= Some("2.0")
    .replace(
      /\.get\(\s*["']jsonrpc["']\s*\)(?:\.and_then\([^)]*\))?\s*(?:!=|==)\s*Some\(\s*["']2\.0["']\s*\)/g,
      '',
    );
}

function isReservedSyntheticVersion(major, minor, patch) {
  if (major > 0) return major >= 1000;
  if (minor > 0) return minor >= 9000;
  if (patch !== null && patch > 0) return patch >= 9000;
  return true;
}

const V5_LITERAL_RE = /(\\*)(["'`])((?:(?:>=|<=|==|>|<|=|\^|~)\s*|v)?)(\d+)\.(\d+)(?:\.(\d+))?\1\2/g;

function checkV5Line(line, rel, lineNumber, violations) {
  const scrubbed = stripInlineV5Exemptions(line);
  for (const match of scrubbed.matchAll(V5_LITERAL_RE)) {
    const prefix = match[3];
    const major = Number(match[4]);
    const minor = Number(match[5]);
    const patch = match[6] !== undefined ? Number(match[6]) : null;
    if (prefix === 'v' && patch === null) continue;
    if (isReservedSyntheticVersion(major, minor, patch)) continue;
    const raw = `${prefix}${match[4]}.${match[5]}${match[6] !== undefined ? `.${match[6]}` : ''}`;
    violations.push(
      `V5: ${rel}:${lineNumber}: hardcoded realistic version literal "${raw}" (use reserved synthetic >= 1000.x.y / 0.9000+.y / 0.0.9000+ or "fixture"/"0.0.0-fixture")`,
    );
  }
}

export function checkVersionLiterals(root = DEFAULT_ROOT) {
  const violations = [];
  const { sdkVersions, nshCore } = loadLiveVersions(root);

  const rsFiles = walkFiles(join(root, 'crates'), '.rs');
  const dshNumericServerInfoRe =
    /"deepseek-harness-sdk-runtime"\s*,\s*"version"\s*:\s*"\d/;

  let nshTupleRe = null;
  let nshCompareRe = null;
  if (nshCore && /^\d+\.\d+\.\d+$/.test(nshCore)) {
    const [maj, min, patch] = nshCore.split('.');
    nshTupleRe = new RegExp(`\\(\\s*${maj}\\s*,\\s*${min}\\s*,\\s*${patch}\\s*\\)`);
    nshCompareRe = new RegExp(`>=\\s*${escapeRegExp(nshCore)}\\b`);
  }

  for (const full of rsFiles) {
    const rel = relative(root, full).replace(/\\/g, '/');
    const lines = readFileSync(full, 'utf8').split(/\r?\n/);
    let inBlockComment = false;
    for (let i = 0; i < lines.length; i += 1) {
      const line = lines[i];
      const startedInBlockComment = inBlockComment;
      const stripped = stripLineComments(line, false, inBlockComment);
      inBlockComment = stripped.inBlockComment;
      const code = stripped.code;
      if (code.trim() === '') continue;
      if (!startedInBlockComment && isCommentLine(line)) continue;

      // V1: DSH fixture serverInfo must never hardcode a numeric runtime version.
      if (dshNumericServerInfoRe.test(code)) {
        violations.push(
          `V1: ${rel}:${i + 1}: hardcoded numeric serverInfo.version for deepseek-harness-sdk-runtime (use "fixture")`,
        );
      }

      // V2: Rust source/tests must not embed a live tracked SDK exact version string
      // or a hardcoded nsh-core minimum-version tuple/message.
      for (const [ver, crate] of sdkVersions) {
        const quotedRe = new RegExp(`"${escapeRegExp(ver)}"`);
        if (quotedRe.test(code)) {
          violations.push(
            `V2: ${rel}:${i + 1}: hardcoded live ${crate} version literal "${ver}" (derive from Cargo metadata or use a non-version placeholder)`,
          );
        }
      }
      if (nshTupleRe && nshTupleRe.test(code)) {
        violations.push(
          `V2: ${rel}:${i + 1}: hardcoded nsh-core version tuple for ${nshCore} (read crates/agents-hub-nshm/Cargo.toml)`,
        );
      }
      if (nshCompareRe && nshCompareRe.test(code)) {
        violations.push(
          `V2: ${rel}:${i + 1}: hardcoded nsh-core version string ">= ${nshCore}" (read crates/agents-hub-nshm/Cargo.toml)`,
        );
      }

      // V5: reject any quoted realistic-range numeric SemVer literal.
      checkV5Line(code, rel, i + 1, violations);
    }
  }

  // V3: tooling/ci/*.mjs must not embed live tracked SDK or nsh-core version literals.
  const toolingFiles = walkFiles(join(root, 'tooling/ci'), '.mjs');
  for (const full of toolingFiles) {
    const rel = relative(root, full).replace(/\\/g, '/');
    const lines = readFileSync(full, 'utf8').split(/\r?\n/);
    let inBlockComment = false;
    for (let i = 0; i < lines.length; i += 1) {
      const line = lines[i];
      const startedInBlockComment = inBlockComment;
      const stripped = stripLineComments(line, true, inBlockComment);
      inBlockComment = stripped.inBlockComment;
      const code = stripped.code;
      if (code.trim() === '') continue;
      if (!startedInBlockComment && isCommentLine(line)) continue;
      for (const [ver, crate] of sdkVersions) {
        const litRe = new RegExp(`["']=?${escapeRegExp(ver)}["']`);
        if (litRe.test(code)) {
          violations.push(
            `V3: ${rel}:${i + 1}: hardcoded live ${crate} version literal "${ver}" (use synthetic test versions or read Cargo.toml/Cargo.lock)`,
          );
        }
      }
      if (nshCore) {
        const nshAssignRe = new RegExp(`nsh-core\\s*=\\s*\\\\?"${escapeRegExp(nshCore)}\\\\?"`);
        if (nshAssignRe.test(code)) {
          violations.push(
            `V3: ${rel}:${i + 1}: hardcoded nsh-core pin "${nshCore}" (use a regex instead of a literal version)`,
          );
        }
      }

      // V5: reject any quoted realistic-range numeric SemVer literal.
      checkV5Line(code, rel, i + 1, violations);
    }
  }

  // V4: .github/workflows/ci.yml NSH_VERSION must match crates/agents-hub-nshm/Cargo.toml.
  const ciPath = join(root, '.github/workflows/ci.yml');
  if (nshCore && existsSync(ciPath)) {
    const lines = readFileSync(ciPath, 'utf8').split(/\r?\n/);
    let foundNsh = false;
    for (let i = 0; i < lines.length; i += 1) {
      const match = /^\s*NSH_VERSION:\s*"?v?([^"\s]+)"?\s*$/.exec(lines[i]);
      if (!match) continue;
      foundNsh = true;
      if (match[1] !== nshCore) {
        violations.push(
          `V4: .github/workflows/ci.yml:${i + 1}: NSH_VERSION (${match[1]}) differs from nsh-core (${nshCore}) in crates/agents-hub-nshm/Cargo.toml`,
        );
      }
    }
    if (!foundNsh) {
      violations.push('V4: .github/workflows/ci.yml: missing NSH_VERSION pin');
    }
  }

  return violations;
}

function main(argv) {
  let root = DEFAULT_ROOT;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--root') {
      const value = argv[++i];
      if (!value || value.startsWith('--')) {
        console.error('usage: node tooling/ci/version-literals.mjs [--root <dir>]');
        return 2;
      }
      root = resolve(value);
    } else {
      console.error('usage: node tooling/ci/version-literals.mjs [--root <dir>]');
      return 2;
    }
  }
  if (!existsSync(root) || !statSync(root).isDirectory()) {
    console.error(`version-literals: --root is not a directory: ${root}`);
    return 2;
  }

  const violations = checkVersionLiterals(root);
  if (violations.length > 0) {
    for (const v of violations) console.log(`FAIL ${v}`);
    return 1;
  }
  console.log('version-literals: ok (V1-V5)');
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exitCode = main(process.argv.slice(2));
}
