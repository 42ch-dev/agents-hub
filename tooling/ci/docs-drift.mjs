#!/usr/bin/env node
// Public documentation SSOT drift and link guard.
//
//   node tooling/ci/docs-drift.mjs [--root <dir>]
//
// Exit 0 with one summary line when every check holds, exit 1 with
// `FAIL <check>: <detail>` lines on drift, exit 2 on usage errors.
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const DEFAULT_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');

function read(root, relPath) {
  return readFileSync(join(root, relPath), 'utf8');
}

function readJson(root, relPath) {
  return JSON.parse(read(root, relPath));
}

function parseTable(text, heading) {
  const lines = text.split(/\r?\n/);
  const start = lines.findIndex((line) => line.trim() === heading);
  if (start === -1) return { error: `missing section ${JSON.stringify(heading)}` };
  let index = start + 1;
  while (index < lines.length && !lines[index].trim().startsWith('|')) {
    if (lines[index].trim().startsWith('## ')) {
      return { error: `section ${JSON.stringify(heading)} has no table` };
    }
    index += 1;
  }
  if (index >= lines.length) return { error: `section ${JSON.stringify(heading)} has no table` };
  const tableLines = [];
  while (index < lines.length && lines[index].trim().startsWith('|')) {
    tableLines.push(lines[index].trim());
    index += 1;
  }
  if (tableLines.length < 2) return { error: `section ${JSON.stringify(heading)} table is incomplete` };
  const splitRow = (line) => {
    let row = line;
    if (row.startsWith('|')) row = row.slice(1);
    if (row.endsWith('|')) row = row.slice(0, -1);
    return row.split('|').map((cell) => cell.trim());
  };
  const headers = splitRow(tableLines[0]);
  const separator = splitRow(tableLines[1]);
  if (
    separator.length !== headers.length ||
    !separator.every((cell) => /^:?-{3,}:?$/.test(cell))
  ) {
    return { error: `section ${JSON.stringify(heading)} has a malformed table separator` };
  }
  const rows = [];
  for (let row = 2; row < tableLines.length; row += 1) {
    rows.push(splitRow(tableLines[row]));
  }
  return { headers, rows };
}

function transportInfo(transport) {
  if (!transport || typeof transport !== 'object') return null;
  const keys = Object.keys(transport);
  if (keys.length !== 1) return null;
  const kind = keys[0];
  const value = transport[kind];
  if (!value || typeof value !== 'object') return null;
  const detail = kind === 'acp' ? undefined : kind === 'native_sdk' ? value.sdk : value.protocol;
  const args = Array.isArray(value.args) ? value.args.map(String) : [];
  return { kind, detail, args };
}

function transportLabel(info) {
  if (!info) return '?';
  const base = info.kind === 'acp' ? '`acp`' : `\`${info.kind}\` (\`${info.detail}\`)`;
  return info.args.length ? `${base} args \`${info.args.join(' ')}\`` : base;
}

function bindingCell(binding) {
  const info = transportInfo(binding.transport);
  const profiles = Array.isArray(binding.profiles)
    ? binding.profiles.map((profile) => `\`${profile}\``).join(', ')
    : '?';
  return `\`${binding.id}\`: ${profiles} → ${transportLabel(info)}`;
}

function catalogCell(catalog) {
  if (!catalog) return '—';
  return `\`${catalog.binding}\` → \`${catalog.source}\``;
}

function harnessRow(entry) {
  const bindings = Array.isArray(entry.bindings) ? entry.bindings : [];
  const binding = bindings.length ? bindings.map(bindingCell).join('; ') : '?';
  const command = entry.command ? `\`${entry.command}\`` : '—';
  const aliases =
    entry.aliases && entry.aliases.length
      ? entry.aliases.map((alias) => `\`${alias}\``).join(', ')
      : '—';
  return [`\`${entry.id}\``, command, aliases, binding, catalogCell(entry.catalog)];
}

function validateManifestRoutes(manifest) {
  const errors = [];
  if (manifest.version !== 2) errors.push(`harnesses.json version is ${manifest.version}, expected 2`);
  if (!Array.isArray(manifest.entries)) return [...errors, 'harnesses.json entries is not an array'];
  for (const entry of manifest.entries) {
    if (!Array.isArray(entry.bindings) || entry.bindings.length === 0) {
      errors.push(`harness ${entry.id}: bindings must be a non-empty array`);
      continue;
    }
    const bindingIds = new Set();
    for (const binding of entry.bindings) {
      if (typeof binding.id !== 'string' || binding.id.trim() === '') {
        errors.push(`harness ${entry.id}: binding id must be non-empty`);
        continue;
      }
      if (bindingIds.has(binding.id)) {
        errors.push(`harness ${entry.id}: duplicate binding id ${JSON.stringify(binding.id)}`);
      }
      bindingIds.add(binding.id);
      if (!Array.isArray(binding.profiles) || binding.profiles.length === 0) {
        errors.push(`harness ${entry.id}: binding ${binding.id} has no profiles`);
        continue;
      }
      const profiles = new Set();
      for (const profile of binding.profiles) {
        if (profiles.has(profile)) {
          errors.push(`harness ${entry.id}: duplicate profile ${JSON.stringify(profile)}`);
        }
        profiles.add(profile);
      }
    }
    if (entry.catalog) {
      if (typeof entry.catalog.binding !== 'string' || !bindingIds.has(entry.catalog.binding)) {
        errors.push(
          `harness ${entry.id}: catalog binding ${JSON.stringify(entry.catalog.binding)} is not declared by the host`,
        );
      }
      if (typeof entry.catalog.source !== 'string' || entry.catalog.source.trim() === '') {
        errors.push(`harness ${entry.id}: catalog source must be non-empty`);
      }
    }
  }
  return errors;
}

function checkHarnessTable(root) {
  const errors = [];
  let manifest;
  let doc;
  try {
    manifest = readJson(root, 'crates/agents-hub/harnesses.json');
  } catch (error) {
    return [`cannot read crates/agents-hub/harnesses.json: ${error.message}`];
  }
  try {
    doc = read(root, 'docs/supported-harnesses.md');
  } catch (error) {
    return [`cannot read docs/supported-harnesses.md: ${error.message}`];
  }
  const routeErrors = validateManifestRoutes(manifest);
  if (routeErrors.some((error) => error.includes('entries is not an array'))) return routeErrors;
  errors.push(...routeErrors);
  const parsed = parseTable(doc, '## Built-in harnesses');
  if (parsed.error) return [parsed.error];
  const expectedHeader = ['ID', 'Command', 'Aliases', 'Bindings', 'Catalog'];
  if (
    parsed.headers.length !== expectedHeader.length ||
    parsed.headers.some((header, index) => header !== expectedHeader[index])
  ) {
    return [
      `header mismatch: expected ${JSON.stringify(expectedHeader)}, got ${JSON.stringify(parsed.headers)}`,
    ];
  }
  const entries = Array.isArray(manifest.entries) ? manifest.entries : [];
  if (parsed.rows.length !== entries.length) {
    errors.push(`row count ${parsed.rows.length} differs from manifest entries ${entries.length}`);
  }
  const limit = Math.max(parsed.rows.length, entries.length);
  for (let index = 0; index < limit; index += 1) {
    if (index >= parsed.rows.length) {
      errors.push(`missing row for manifest entry ${entries[index].id}`);
      continue;
    }
    if (index >= entries.length) {
      errors.push(`extra row ${index + 1}: ${parsed.rows[index].join(' | ')}`);
      continue;
    }
    const row = parsed.rows[index];
    if (row.length !== expectedHeader.length) {
      errors.push(`row ${index + 1} has ${row.length} cells, expected ${expectedHeader.length}`);
      continue;
    }
    const expected = harnessRow(entries[index]);
    for (let column = 0; column < expectedHeader.length; column += 1) {
      if (row[column] !== expected[column]) {
        errors.push(
          `row ${index + 1} (${entries[index].id}) ${expectedHeader[column]}: expected ${JSON.stringify(expected[column])}, got ${JSON.stringify(row[column])}`,
        );
      }
    }
  }
  return errors;
}

export function stripTomlComment(line) {
  let quote = null;
  for (let index = 0; index < line.length; index += 1) {
    const char = line[index];
    if (quote === '"') {
      if (char === '\\') index += 1;
      else if (char === '"') quote = null;
    } else if (quote === "'") {
      if (char === "'") quote = null;
    } else if (char === '"' || char === "'") {
      quote = char;
    } else if (char === '#') {
      return line.slice(0, index);
    }
  }
  return line;
}

function parseTomlSections(text) {
  const sections = new Map();
  let current = '';
  for (const rawLine of text.split(/\r?\n/)) {
    const line = stripTomlComment(rawLine).trim();
    if (line === '') continue;
    const header = /^\[([^\]]+)\]$/.exec(line);
    if (header) {
      current = header[1].trim();
      if (!sections.has(current)) sections.set(current, []);
      continue;
    }
    if (!sections.has(current)) sections.set(current, []);
    sections.get(current).push(line);
  }
  return sections;
}

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function tomlString(lines, key) {
  const pattern = new RegExp(`^${escapeRegExp(key)}\\s*=\\s*"([^"]*)"\\s*$`);
  for (const line of lines ?? []) {
    const match = pattern.exec(line);
    if (match) return match[1];
  }
  return null;
}

function effectiveTomlString(lines, workspaceLines, key) {
  const direct = tomlString(lines, key);
  if (direct !== null) return direct;
  const dotted = new RegExp(String.raw`^${escapeRegExp(key)}\.workspace\s*=\s*true\s*$`);
  const inline = new RegExp(String.raw`^${escapeRegExp(key)}\s*=\s*\{\s*workspace\s*=\s*true\s*\}\s*$`);
  for (const line of lines ?? []) {
    if (dotted.test(line) || inline.test(line)) return tomlString(workspaceLines, key);
  }
  return null;
}

function tomlArray(lines, key) {
  const startPattern = new RegExp(`^${escapeRegExp(key)}\\s*=\\s*\\[`);
  const all = lines ?? [];
  for (let index = 0; index < all.length; index += 1) {
    if (!startPattern.test(all[index])) continue;
    let text = all[index].slice(all[index].indexOf('['));
    while (!text.includes(']') && index + 1 < all.length) {
      index += 1;
      text += ` ${all[index]}`;
    }
    const end = text.indexOf(']');
    if (end === -1) return null;
    const inner = text.slice(0, end + 1);
    const values = [];
    const stringPattern = /"([^"]*)"/g;
    let match;
    while ((match = stringPattern.exec(inner)) !== null) values.push(match[1]);
    return values;
  }
  return null;
}

function featureKeys(lines) {
  const keys = [];
  for (const line of lines ?? []) {
    const match = /^([A-Za-z0-9_-]+)\s*=\s*\[/.exec(line);
    if (match && match[1] !== 'default') keys.push(match[1]);
  }
  return keys;
}

function dependencyVersion(lines, name) {
  for (const line of lines ?? []) {
    const simple = new RegExp(`^${escapeRegExp(name)}\\s*=\\s*"([^"]*)"\\s*$`).exec(line);
    if (simple) return simple[1];
    const table = new RegExp(`^${escapeRegExp(name)}\\s*=\\s*\\{([^}]*)\\}`).exec(line);
    if (table) {
      const version = /\bversion\s*=\s*"([^"]*)"/.exec(table[1]);
      if (version) return version[1];
    }
  }
  return null;
}

function formatList(values) {
  if (!values || values.length === 0) return '`none`';
  return values.map((value) => `\`${value}\``).join(', ');
}

function checkVersionFacts(root) {
  const errors = [];
  let workspaceText;
  let hubText;
  let nshmText;
  let doc;
  try {
    workspaceText = read(root, 'Cargo.toml');
    hubText = read(root, 'crates/agents-hub/Cargo.toml');
    nshmText = read(root, 'crates/agents-hub-nshm/Cargo.toml');
    doc = read(root, 'docs/hosts-and-platforms.md');
  } catch (error) {
    return [`cannot read inputs: ${error.message}`];
  }
  const workspace = parseTomlSections(workspaceText);
  const hub = parseTomlSections(hubText);
  const nshm = parseTomlSections(nshmText);
  const workspacePackage = workspace.get('workspace.package') ?? [];
  const hubPackage = hub.get('package') ?? [];
  const nshmPackage = nshm.get('package') ?? [];
  const hubFeatures = hub.get('features') ?? [];
  const nshmFeatures = nshm.get('features') ?? [];
  const hubRustVersion = effectiveTomlString(hubPackage, workspacePackage, 'rust-version');
  const nshmRustVersion = effectiveTomlString(nshmPackage, workspacePackage, 'rust-version');
  const edition = tomlString(workspacePackage, 'edition');
  const hubDefault = tomlArray(hubFeatures, 'default');
  const nshmDefault = tomlArray(nshmFeatures, 'default');
  const nshCore = dependencyVersion(nshm.get('dependencies') ?? [], 'nsh-core');
  if (hubRustVersion === null) errors.push('crates/agents-hub/Cargo.toml package.rust-version missing');
  if (nshmRustVersion === null) errors.push('crates/agents-hub-nshm/Cargo.toml package.rust-version missing');
  if (edition === null) errors.push('Cargo.toml [workspace.package] edition missing');
  if (hubDefault === null) errors.push('crates/agents-hub/Cargo.toml features.default missing');
  if (nshmDefault === null) errors.push('crates/agents-hub-nshm/Cargo.toml features.default missing');
  if (nshCore === null) errors.push('crates/agents-hub-nshm/Cargo.toml nsh-core version missing');
  if (errors.length > 0) return errors;

  const parsed = parseTable(doc, '## Version and feature facts');
  if (parsed.error) return [...errors, parsed.error];
  const expectedHeader = ['Fact', 'Value'];
  if (
    parsed.headers.length !== expectedHeader.length ||
    parsed.headers.some((header, index) => header !== expectedHeader[index])
  ) {
    return [
      ...errors,
      `header mismatch: expected ${JSON.stringify(expectedHeader)}, got ${JSON.stringify(parsed.headers)}`,
    ];
  }

  const rows = new Map();
  for (let index = 0; index < parsed.rows.length; index += 1) {
    const row = parsed.rows[index];
    if (row.length !== 2) {
      errors.push(`row ${index + 1} has ${row.length} cells, expected 2`);
      continue;
    }
    if (rows.has(row[0])) {
      errors.push(`duplicate row ${JSON.stringify(row[0])}`);
      continue;
    }
    rows.set(row[0], { value: row[1], row: index + 1 });
  }

  const consumed = new Set();
  const checkRow = (label, want) => {
    consumed.add(label);
    const row = rows.get(label);
    if (!row) {
      errors.push(`missing row ${JSON.stringify(label)}`);
      return;
    }
    if (row.value !== want) {
      errors.push(
        `row ${JSON.stringify(label)} value: expected ${JSON.stringify(want)}, got ${JSON.stringify(row.value)}`,
      );
    }
  };

  checkRow('Rust edition', `\`${edition}\``);
  checkRow('agents-hub features', formatList(featureKeys(hubFeatures)));
  checkRow('agents-hub-nshm features', formatList(featureKeys(nshmFeatures)));
  checkRow('nsh-core', `\`${nshCore}\``);

  const hubMsrvLabel = 'agents-hub MSRV (rust-version)';
  const nshmMsrvLabel = 'agents-hub-nshm MSRV (rust-version)';
  if (rows.has(hubMsrvLabel) || rows.has(nshmMsrvLabel)) {
    checkRow(hubMsrvLabel, `\`${hubRustVersion}\``);
    checkRow(nshmMsrvLabel, `\`${nshmRustVersion}\``);
  } else if (rows.has('MSRV (rust-version)')) {
    if (hubRustVersion !== nshmRustVersion) {
      errors.push(
        'per-crate MSRVs differ; add explicit agents-hub MSRV (rust-version) and agents-hub-nshm MSRV (rust-version) rows',
      );
      consumed.add('MSRV (rust-version)');
    } else {
      checkRow('MSRV (rust-version)', `\`${hubRustVersion}\``);
    }
  } else {
    errors.push(`missing row ${JSON.stringify(hubMsrvLabel)}`);
    errors.push(`missing row ${JSON.stringify(nshmMsrvLabel)}`);
  }

  const hubDefaultLabel = 'agents-hub default features';
  const nshmDefaultLabel = 'agents-hub-nshm default features';
  if (rows.has(nshmDefaultLabel)) {
    checkRow(hubDefaultLabel, formatList(hubDefault));
    checkRow(nshmDefaultLabel, formatList(nshmDefault));
  } else {
    const defaultsEqual =
      hubDefault.length === nshmDefault.length &&
      hubDefault.every((value, index) => value === nshmDefault[index]);
    if (!defaultsEqual) {
      errors.push(
        'per-crate default features differ; add explicit agents-hub default features and agents-hub-nshm default features rows',
      );
      consumed.add(hubDefaultLabel);
    } else {
      checkRow(hubDefaultLabel, formatList(hubDefault));
    }
  }

  for (const [label, row] of rows) {
    if (!consumed.has(label)) errors.push(`extra row ${row.row}: ${label}`);
  }
  return errors;
}

function countValues(values) {
  const counts = new Map();
  for (const value of values) counts.set(value, (counts.get(value) ?? 0) + 1);
  return counts;
}

function checkRealBinaryMatrix(root) {
  const errors = [];
  let manifest;
  let matrix;
  try {
    manifest = readJson(root, 'crates/agents-hub/harnesses.json');
    matrix = readJson(root, 'scripts/real-binary-matrix.json');
  } catch (error) {
    return [`cannot read inputs: ${error.message}`];
  }
  if (!Array.isArray(manifest.entries)) return ['harnesses.json entries is not an array'];
  if (!Array.isArray(matrix.runtimes)) return ['real-binary-matrix.json runtimes is not an array'];
  const manifestCommands = new Map();
  const manifestIds = [];
  for (const entry of manifest.entries) {
    manifestIds.push(entry.id);
    if (!manifestCommands.has(entry.id)) manifestCommands.set(entry.id, entry.command ?? null);
  }
  const matrixEntries = matrix.runtimes.map((runtime) => runtime.entry);
  for (const [id, count] of countValues(manifestIds)) {
    if (count > 1) errors.push(`duplicate harness id: ${id} (${count} entries)`);
  }
  for (const [entry, count] of countValues(matrixEntries)) {
    if (count > 1) errors.push(`duplicate matrix entry: ${entry} (${count} rows)`);
  }
  const manifestSet = new Set(manifestIds);
  const matrixSet = new Set(matrixEntries);
  for (const id of manifestIds) {
    if (!matrixSet.has(id)) errors.push(`matrix missing manifest entry: ${id}`);
  }
  for (const entry of matrixEntries) {
    if (!manifestSet.has(entry)) errors.push(`matrix extra entry not in manifest: ${entry}`);
  }
  for (const runtime of matrix.runtimes) {
    if (!manifestSet.has(runtime.entry)) continue;
    const expectedCommand = manifestCommands.get(runtime.entry) ?? null;
    if ((runtime.command ?? null) !== expectedCommand) {
      errors.push(
        `command mismatch for ${runtime.entry}: manifest ${JSON.stringify(expectedCommand)}, matrix ${JSON.stringify(runtime.command ?? null)}`,
      );
    }
  }
  return errors;
}

function walkFiles(root, absDir, baseDir = absDir) {
  const files = [];
  let entries;
  try {
    entries = readdirSync(absDir, { withFileTypes: true });
  } catch {
    return files;
  }
  for (const entry of entries) {
    const absPath = join(absDir, entry.name);
    const relPath = relative(baseDir, absPath).split(sep).join('/');
    if (entry.isDirectory()) {
      files.push(...walkFiles(root, absPath, baseDir));
    } else if (entry.isFile()) {
      files.push(relPath);
    }
  }
  return files;
}

function publicDocFiles(root) {
  const files = new Set(['README.md', 'README.zh-CN.md']);
  for (const relPath of walkFiles(root, join(root, 'docs'))) {
    if (relPath.endsWith('.md')) files.add(`docs/${relPath}`);
  }
  const cratesDir = join(root, 'crates');
  if (existsSync(cratesDir)) {
    for (const name of readdirSync(cratesDir)) {
      const relPath = `crates/${name}/README.md`;
      if (existsSync(join(root, relPath))) files.add(relPath);
    }
  }
  const examplesDir = join(root, 'examples');
  if (existsSync(examplesDir)) {
    for (const name of readdirSync(examplesDir)) {
      const relPath = `examples/${name}/README.md`;
      if (existsSync(join(root, relPath))) files.add(relPath);
    }
  }
  if (existsSync(join(root, 'apps/workbench/README.md'))) files.add('apps/workbench/README.md');
  return [...files].sort();
}

function markdownLinkTargets(text) {
  const targets = [];
  const lines = text.split(/\r?\n/);
  const masked = [];
  let fenced = false;
  let fenceChar = '';
  let fenceLength = 0;
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    const fence = /^\s*(`{3,}|~{3,})(.*)$/.exec(line);
    if (fence) {
      if (!fenced) {
        fenced = true;
        fenceChar = fence[1][0];
        fenceLength = fence[1].length;
      } else if (
        fence[1][0] === fenceChar &&
        fence[1].length >= fenceLength &&
        fence[2].trim() === ''
      ) {
        fenced = false;
        fenceChar = '';
        fenceLength = 0;
      }
      masked.push(' '.repeat(line.length));
      continue;
    }
    if (fenced) {
      masked.push(' '.repeat(line.length));
      continue;
    }
    masked.push(line);
    const reference = /^\s{0,3}\[[^\]]+\]:\s*(\S+)/.exec(line);
    if (reference) {
      let raw = reference[1].trim();
      if (raw.startsWith('<') && raw.endsWith('>')) raw = raw.slice(1, -1);
      if (raw !== '') targets.push({ target: raw, line: index + 1 });
    }
  }
  const body = masked
    .join('\n')
    .replace(/(`+)(?!`)([\s\S]*?)(?<!`)\1(?!`)/g, (span) => span.replace(/[^\n]/g, ' '));
  const opener = /!?\[[^\]]*\]\(/g;
  let match;
  while ((match = opener.exec(body)) !== null) {
    const start = match.index + match[0].length;
    let depth = 1;
    let index = start;
    while (index < body.length && depth > 0) {
      const char = body[index];
      if (char === '\\') index += 2;
      else {
        if (char === '(') depth += 1;
        else if (char === ')') depth -= 1;
        index += 1;
      }
    }
    if (depth !== 0) continue;
    let raw = body.slice(start, index - 1).trim();
    if (raw.startsWith('<')) {
      const end = raw.indexOf('>');
      if (end !== -1) raw = raw.slice(1, end);
    } else {
      raw = raw.split(/\s+/)[0];
    }
    if (raw !== '') {
      const line = body.slice(0, match.index).split('\n').length;
      targets.push({ target: raw, line });
    }
    opener.lastIndex = index;
  }
  return targets;
}

function checkPublicLinks(root) {
  const errors = [];
  const files = publicDocFiles(root);
  for (const file of files) {
    let text;
    try {
      text = read(root, file);
    } catch (error) {
      errors.push(`${file}: cannot read: ${error.message}`);
      continue;
    }
    const crateReadme = /^crates\/[^/]+\/README\.md$/.test(file);
    for (const { target, line } of markdownLinkTargets(text)) {
      if (target.startsWith('#')) continue;
      const rawSegments = target.split(/[\\/]/).filter(Boolean);
      if (rawSegments.includes('.agents') || rawSegments.includes('.mstar')) {
        errors.push(`${file}:${line}: forbidden link target ${JSON.stringify(target)}`);
      }
      const external = /^[A-Za-z][A-Za-z0-9+.-]*:/.test(target) || target.startsWith('//');
      if (external) continue;
      if (crateReadme) {
        errors.push(
          `${file}:${line}: relative Markdown link not allowed in crate README: ${JSON.stringify(target)}`,
        );
        continue;
      }
      let local = target;
      const hash = local.indexOf('#');
      if (hash !== -1) local = local.slice(0, hash);
      const query = local.indexOf('?');
      if (query !== -1) local = local.slice(0, query);
      if (local === '') continue;
      try {
        local = decodeURIComponent(local);
      } catch {
        errors.push(`${file}:${line}: invalid link encoding ${JSON.stringify(target)}`);
        continue;
      }
      const localSegments = local.split(/[\\/]/).filter(Boolean);
      if (localSegments.includes('.agents') || localSegments.includes('.mstar')) {
        if (!errors.some((error) => error.startsWith(`${file}:${line}: forbidden link target`))) {
          errors.push(`${file}:${line}: forbidden link target ${JSON.stringify(target)}`);
        }
        continue;
      }
      const resolved = local.startsWith('/')
        ? resolve(root, `.${local}`)
        : resolve(root, dirname(file), local);
      const relPath = relative(root, resolved);
      if (relPath === '..' || relPath.startsWith(`..${sep}`) || isAbsolute(relPath)) {
        errors.push(`${file}:${line}: link escapes repository root: ${JSON.stringify(target)}`);
        continue;
      }
      if (!existsSync(resolved)) {
        errors.push(`${file}:${line}: broken local link ${JSON.stringify(target)}`);
      }
    }
  }
  return errors;
}

function checkPublicHygiene(root) {
  const errors = [];
  const pattern = /\.agents\/|\.mstar\/|\bI-\d{6}\b/g;
  let version = null;
  try {
    const workspacePackage = parseTomlSections(read(root, 'Cargo.toml')).get('workspace.package') ?? [];
    version = tomlString(workspacePackage, 'version');
  } catch (error) {
    errors.push(`Cargo.toml: cannot read: ${error.message}`);
  }
  if (version === null) {
    errors.push('Cargo.toml [workspace.package] version missing');
  } else {
    const escaped = escapeRegExp(version);
    pattern.lastIndex = 0;
    const before = '(?<![0-9A-Za-z.-])';
    const after = '(?![0-9A-Za-z-]|\\.[0-9])';
    const versionPatterns = [
      new RegExp(`${before}${escaped}${after}`, 'g'),
      new RegExp(`${before}v${escaped}${after}`, 'g'),
    ];
    for (const file of publicDocFiles(root)) {
      let text;
      try {
        text = read(root, file);
      } catch (error) {
        errors.push(`${file}: cannot read: ${error.message}`);
        continue;
      }
      const lines = text.split(/\r?\n/);
      for (let index = 0; index < lines.length; index += 1) {
        pattern.lastIndex = 0;
        let match;
        while ((match = pattern.exec(lines[index])) !== null) {
          errors.push(`${file}:${index + 1}: forbidden public docs reference ${JSON.stringify(match[0])}`);
        }
        for (const versionPattern of versionPatterns) {
          versionPattern.lastIndex = 0;
          while ((match = versionPattern.exec(lines[index])) !== null) {
            errors.push(
              `${file}:${index + 1}: forbidden release version literal ${JSON.stringify(match[0])}`,
            );
          }
        }
      }
    }
    return errors;
  }
  return errors;
}

const CHECKS = [
  ['A1', checkHarnessTable],
  ['A3', checkVersionFacts],
  ['A4', checkRealBinaryMatrix],
  ['A5', checkPublicLinks],
  ['A6', checkPublicHygiene],
];

function usage() {
  process.stderr.write('usage: node tooling/ci/docs-drift.mjs [--root <dir>]\n');
}

function main(argv) {
  let root = DEFAULT_ROOT;
  for (let index = 0; index < argv.length; index += 1) {
    if (argv[index] === '--root') {
      const value = argv[index + 1];
      if (value === undefined || value === '' || value.startsWith('--')) {
        usage();
        return 2;
      }
      root = resolve(value);
      index += 1;
    } else {
      usage();
      return 2;
    }
  }
  if (!existsSync(root) || !statSync(root).isDirectory()) {
    process.stderr.write(`docs-drift: --root is not a directory: ${root}\n`);
    return 2;
  }

  let failed = false;
  for (const [id, check] of CHECKS) {
    let errors;
    try {
      errors = check(root);
    } catch (error) {
      errors = [error instanceof Error ? error.message : String(error)];
    }
    for (const detail of errors) {
      failed = true;
      process.stdout.write(`FAIL ${id}: ${String(detail).replace(/\r?\n/g, ' ')}\n`);
    }
  }
  if (failed) return 1;
  process.stdout.write('docs-drift: ok (A1, A3-A6)\n');
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exitCode = main(process.argv.slice(2));
}
