#!/usr/bin/env node
// Public documentation SSOT drift and link guard.
//
//   node tooling/ci/docs-drift.mjs [--root <dir>]
//
// Exit 0 with one summary line when every check holds, exit 1 with
// `FAIL <check>: <detail>` lines on drift, exit 2 on usage errors.
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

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

function transportInfo(entry) {
  const transport = entry.transport;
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

function harnessRow(entry) {
  const info = transportInfo(entry);
  const transport = info
    ? info.kind === 'acp'
      ? '`acp`'
      : `\`${info.kind}\` (\`${info.detail}\`)`
    : '?';
  const command = entry.command ? `\`${entry.command}\`` : '—';
  const aliases =
    entry.aliases && entry.aliases.length
      ? entry.aliases.map((alias) => `\`${alias}\``).join(', ')
      : '—';
  const args = info && info.args.length ? `\`${info.args.join(' ')}\`` : '—';
  return [`\`${entry.id}\``, transport, command, aliases, args];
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
  if (!Array.isArray(manifest.entries)) return ['harnesses.json entries is not an array'];
  const parsed = parseTable(doc, '## Built-in harnesses');
  if (parsed.error) return [parsed.error];
  const expectedHeader = ['ID', 'Transport', 'Command', 'Aliases', 'Args'];
  if (
    parsed.headers.length !== expectedHeader.length ||
    parsed.headers.some((header, index) => header !== expectedHeader[index])
  ) {
    return [
      `header mismatch: expected ${JSON.stringify(expectedHeader)}, got ${JSON.stringify(parsed.headers)}`,
    ];
  }
  const entries = manifest.entries;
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

const CAPABILITY_FIELDS = [
  'streaming',
  'cancel',
  'zero_tool_seal',
  'destination_attestation',
  'permission_policy',
  'mcp_injection',
  'resume',
];

const MATRIX_FEATURES = ['acp', 'claude', 'codex', 'dsh', 'omp-rpc', 'pi-rpc'];
const MATRIX_HEADERS = [
  'Feature',
  'Transport',
  ...CAPABILITY_FIELDS,
  'agentic',
  'pure_reasoning',
  'one_shot',
  'listModels',
  'model_selection',
];

const DRIVER_SPECS = [
  {
    feature: 'acp',
    driver: 'AcpDriver',
    file: 'crates/agents-hub/src/acp/shared/mod.rs',
    declared: 'declared_capabilities',
    manifestEntry: null,
  },
  {
    feature: 'claude',
    driver: 'ClaudeDriver',
    file: 'crates/agents-hub/src/native/shared/claude.rs',
    declared: 'declared_capabilities',
    manifestEntry: 'claude',
  },
  {
    feature: 'codex',
    driver: 'CodexDriver',
    file: 'crates/agents-hub/src/native/shared/codex.rs',
    declared: 'declared',
    manifestEntry: 'codex',
  },
  {
    feature: 'dsh',
    driver: 'DshDriver',
    file: 'crates/agents-hub/src/native/shared/dsh.rs',
    declared: 'declared_capabilities',
    manifestEntry: 'dsh',
  },
  {
    feature: 'omp-rpc',
    driver: 'OmpRpcDriver',
    file: 'crates/agents-hub/src/native/shared/omp_rpc.rs',
    declared: 'declared_capabilities',
    manifestEntry: 'omp',
  },
  {
    feature: 'pi-rpc',
    driver: 'PiRpcDriver',
    file: 'crates/agents-hub/src/native/shared/pi_rpc.rs',
    declared: 'declared_capabilities',
    manifestEntry: 'pi',
  },
];

function findBalancedBlock(source, openBraceIndex) {
  let depth = 0;
  let index = openBraceIndex;
  while (index < source.length) {
    const char = source[index];
    if (char === '/' && source[index + 1] === '/') {
      const newline = source.indexOf('\n', index);
      if (newline === -1) return null;
      index = newline + 1;
      continue;
    }
    if (char === '/' && source[index + 1] === '*') {
      let level = 1;
      index += 2;
      while (index < source.length && level > 0) {
        if (source[index] === '/' && source[index + 1] === '*') {
          level += 1;
          index += 2;
        } else if (source[index] === '*' && source[index + 1] === '/') {
          level -= 1;
          index += 2;
        } else {
          index += 1;
        }
      }
      continue;
    }
    if (char === '"') {
      index += 1;
      while (index < source.length) {
        if (source[index] === '\\') {
          index += 2;
          continue;
        }
        if (source[index] === '"') {
          index += 1;
          break;
        }
        index += 1;
      }
      continue;
    }
    if (char === "'") {
      if (source[index + 1] === '\\') {
        const end = source.indexOf("'", index + 2);
        if (end !== -1 && end - index <= 8) {
          index = end + 1;
          continue;
        }
      } else if (source[index + 2] === "'") {
        index += 3;
        continue;
      }
      index += 1;
      continue;
    }
    if (char === '{') {
      depth += 1;
      index += 1;
      continue;
    }
    if (char === '}') {
      depth -= 1;
      index += 1;
      if (depth === 0) return source.slice(openBraceIndex, index);
      continue;
    }
    index += 1;
  }
  return null;
}

function extractBlock(source, pattern, label) {
  const match = pattern.exec(source);
  if (!match) return { error: `missing ${label}` };
  const open = match.index + match[0].lastIndexOf('{');
  const block = findBalancedBlock(source, open);
  if (!block) return { error: `unterminated ${label}` };
  return { block };
}

function parseCapabilities(block, label) {
  const capabilities = {};
  for (const field of CAPABILITY_FIELDS) {
    const match = new RegExp(`\\b${field}\\s*:\\s*(true|false)\\b`).exec(block);
    if (!match) return { error: `${label}: missing ${field}` };
    capabilities[field] = match[1] === 'true';
  }
  return { capabilities };
}

function parseSupports(block, name) {
  const match = new RegExp(
    `fn\\s+${name}\\s*\\(\\s*&self\\s*\\)\\s*->\\s*bool\\s*\\{\\s*(true|false)\\s*\\}`,
  ).exec(block);
  return match ? match[1] === 'true' : false;
}

function transportKindFor(spec, entries) {
  if (spec.feature === 'acp') {
    const entry = entries.find((candidate) => candidate.transport && 'acp' in candidate.transport);
    return entry ? 'acp' : null;
  }
  const entry = entries.find((candidate) => candidate.id === spec.manifestEntry);
  if (!entry || !entry.transport || typeof entry.transport !== 'object') return null;
  const keys = Object.keys(entry.transport);
  if (keys.length !== 1) return null;
  return keys[0];
}

function checkCapabilityMatrix(root) {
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
  const entries = Array.isArray(manifest.entries) ? manifest.entries : [];
  const parsed = parseTable(doc, '## Driver capability matrix');
  if (parsed.error) return [parsed.error];
  if (
    parsed.headers.length !== MATRIX_HEADERS.length ||
    parsed.headers.some((header, index) => header !== MATRIX_HEADERS[index])
  ) {
    return [
      `header mismatch: expected ${JSON.stringify(MATRIX_HEADERS)}, got ${JSON.stringify(parsed.headers)}`,
    ];
  }
  if (parsed.rows.length !== DRIVER_SPECS.length) {
    errors.push(`row count ${parsed.rows.length} differs from expected ${DRIVER_SPECS.length}`);
  }

  for (let index = 0; index < DRIVER_SPECS.length; index += 1) {
    const spec = DRIVER_SPECS[index];
    let source;
    try {
      source = read(root, spec.file);
    } catch (error) {
      errors.push(`${spec.feature}: cannot read ${spec.file}: ${error.message}`);
      continue;
    }
    const impl = extractBlock(
      source,
      new RegExp(`impl\\s+Driver\\s+for\\s+${spec.driver}\\s*\\{`),
      `impl Driver for ${spec.driver}`,
    );
    if (impl.error) {
      errors.push(`${spec.feature}: ${spec.file}: ${impl.error}`);
      continue;
    }
    let declaredBlock;
    if (spec.declared === 'declared_capabilities') {
      const extracted = extractBlock(
        source,
        /fn\s+declared_capabilities\s*\(\s*\)\s*->\s*Capabilities\s*\{/,
        'fn declared_capabilities',
      );
      if (extracted.error) {
        errors.push(`${spec.feature}: ${spec.file}: ${extracted.error}`);
        continue;
      }
      declaredBlock = extracted.block;
    } else {
      const extracted = extractBlock(
        impl.block,
        /fn\s+declared\s*\(\s*&self\s*\)\s*->\s*Capabilities\s*\{/,
        'fn declared',
      );
      if (extracted.error) {
        errors.push(`${spec.feature}: ${spec.file}: ${extracted.error}`);
        continue;
      }
      declaredBlock = extracted.block;
    }
    const capabilities = parseCapabilities(declaredBlock, `${spec.feature} declared`);
    if (capabilities.error) {
      errors.push(`${spec.feature}: ${spec.file}: ${capabilities.error}`);
      continue;
    }
    const caps = capabilities.capabilities;
    const oneShot = parseSupports(impl.block, 'supports_one_shot');
    const modelSelection = parseSupports(impl.block, 'supports_model_selection');
    const listModels = /fn\s+list_models\s*\(/.test(impl.block);
    const transportKind = transportKindFor(spec, entries);
    if (!transportKind) {
      errors.push(`${spec.feature}: cannot derive transport from harnesses.json`);
      continue;
    }

    const yesNo = (value) => (value ? 'yes' : 'no');
    const agentic = spec.feature !== 'omp-rpc' && caps.streaming && caps.cancel;
    const pureReasoning =
      caps.streaming && caps.zero_tool_seal && caps.destination_attestation;
    const expected = {
      Transport: `\`${transportKind}\``,
      streaming: yesNo(caps.streaming),
      cancel: yesNo(caps.cancel),
      zero_tool_seal: yesNo(caps.zero_tool_seal),
      destination_attestation: yesNo(caps.destination_attestation),
      permission_policy: yesNo(caps.permission_policy),
      mcp_injection: yesNo(caps.mcp_injection),
      resume: yesNo(caps.resume),
      agentic: yesNo(agentic),
      pure_reasoning: yesNo(pureReasoning),
      one_shot: yesNo(oneShot),
      listModels: yesNo(listModels),
      model_selection: yesNo(modelSelection),
    };

    const row = parsed.rows[index];
    if (!row) {
      errors.push(`${spec.feature}: missing capability row`);
      continue;
    }
    if (row.length !== MATRIX_HEADERS.length) {
      errors.push(
        `${spec.feature}: row has ${row.length} cells, expected ${MATRIX_HEADERS.length}`,
      );
      continue;
    }
    if (row[0] !== `\`${spec.feature}\``) {
      errors.push(
        `row ${index + 1} feature: expected ${JSON.stringify(`\`${spec.feature}\``)}, got ${JSON.stringify(row[0])}`,
      );
    }
    if (row[1] !== expected.Transport) {
      errors.push(
        `${spec.feature} Transport: expected ${JSON.stringify(expected.Transport)}, got ${JSON.stringify(row[1])}`,
      );
    }
    for (let column = 2; column < MATRIX_HEADERS.length; column += 1) {
      const header = MATRIX_HEADERS[column];
      const want = expected[header];
      const cell = row[column];
      const match = /^(yes|no)(?:\s+\([^()]*\))?$/.exec(cell);
      if (!match) {
        errors.push(
          `${spec.feature} ${header}: expected ${JSON.stringify(want)} (yes/no with optional parenthetical), got ${JSON.stringify(cell)}`,
        );
        continue;
      }
      if (match[1] !== want) {
        errors.push(
          `${spec.feature} ${header}: expected ${JSON.stringify(want)}, got ${JSON.stringify(cell)}`,
        );
      }
    }
  }
  return errors;
}

function parseTomlSections(text) {
  const sections = new Map();
  let current = '';
  const stripComment = (line) => {
    let inString = false;
    for (let index = 0; index < line.length; index += 1) {
      const char = line[index];
      if (char === '"' && line[index - 1] !== '\\') inString = !inString;
      if (char === '#' && !inString) return line.slice(0, index);
    }
    return line;
  };
  for (const rawLine of text.split(/\r?\n/)) {
    const line = stripComment(rawLine).trim();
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
  const hubFeatures = hub.get('features') ?? [];
  const nshmFeatures = nshm.get('features') ?? [];
  const version = tomlString(workspacePackage, 'version');
  const rustVersion = tomlString(workspacePackage, 'rust-version');
  const edition = tomlString(workspacePackage, 'edition');
  const hubDefault = tomlArray(hubFeatures, 'default');
  const nshCore = dependencyVersion(nshm.get('dependencies') ?? [], 'nsh-core');
  if (version === null) errors.push('Cargo.toml [workspace.package] version missing');
  if (rustVersion === null) errors.push('Cargo.toml [workspace.package] rust-version missing');
  if (edition === null) errors.push('Cargo.toml [workspace.package] edition missing');
  if (hubDefault === null) errors.push('crates/agents-hub/Cargo.toml features.default missing');
  if (nshCore === null) errors.push('crates/agents-hub-nshm/Cargo.toml nsh-core version missing');
  if (errors.length > 0) return errors;

  const expected = [
    ['Workspace version', `\`${version}\``],
    ['MSRV (rust-version)', `\`${rustVersion}\``],
    ['Rust edition', `\`${edition}\``],
    ['agents-hub default features', formatList(hubDefault)],
    ['agents-hub features', formatList(featureKeys(hubFeatures))],
    ['agents-hub-nshm features', formatList(featureKeys(nshmFeatures))],
    ['nsh-core', `\`${nshCore}\``],
  ];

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
  if (parsed.rows.length !== expected.length) {
    errors.push(`row count ${parsed.rows.length} differs from expected ${expected.length}`);
  }
  const limit = Math.max(parsed.rows.length, expected.length);
  for (let index = 0; index < limit; index += 1) {
    if (index >= parsed.rows.length) {
      errors.push(`missing row ${JSON.stringify(expected[index][0])}`);
      continue;
    }
    if (index >= expected.length) {
      errors.push(`extra row ${index + 1}: ${parsed.rows[index].join(' | ')}`);
      continue;
    }
    const row = parsed.rows[index];
    if (row.length !== 2) {
      errors.push(`row ${index + 1} has ${row.length} cells, expected 2`);
      continue;
    }
    const [label, want] = expected[index];
    if (row[0] !== label) {
      errors.push(`row ${index + 1} label: expected ${JSON.stringify(label)}, got ${JSON.stringify(row[0])}`);
    }
    if (row[1] !== want) {
      errors.push(
        `row ${JSON.stringify(label)} value: expected ${JSON.stringify(want)}, got ${JSON.stringify(row[1])}`,
      );
    }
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

function publicLinkFiles(root) {
  const files = ['README.md', 'README.zh-CN.md'];
  for (const relPath of walkFiles(root, join(root, 'docs')).sort()) {
    if (relPath.endsWith('.md')) files.push(`docs/${relPath}`);
  }
  const cratesDir = join(root, 'crates');
  if (existsSync(cratesDir)) {
    for (const name of readdirSync(cratesDir).sort()) {
      const relPath = `crates/${name}/README.md`;
      if (existsSync(join(root, relPath))) files.push(relPath);
    }
  }
  return [...new Set(files)].sort();
}

function markdownLinkTargets(text) {
  const targets = [];
  const lines = text.split(/\r?\n/);
  let fenced = false;
  let fenceMarker = '';
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    const fence = /^\s*(```|~~~)/.exec(line);
    if (fence) {
      if (!fenced) {
        fenced = true;
        fenceMarker = fence[1][0];
      } else if (fence[1][0] === fenceMarker) {
        fenced = false;
        fenceMarker = '';
      }
      continue;
    }
    if (fenced) continue;
    const inline = /!?\[[^\]]*\]\(([^)]+)\)/g;
    let match;
    while ((match = inline.exec(line)) !== null) {
      let raw = match[1].trim();
      if (raw.startsWith('<')) {
        const end = raw.indexOf('>');
        if (end !== -1) raw = raw.slice(1, end);
      } else {
        raw = raw.split(/\s+/)[0];
      }
      if (raw !== '') targets.push({ target: raw, line: index + 1 });
    }
    const reference = /^\s{0,3}\[[^\]]+\]:\s*(\S+)/.exec(line);
    if (reference) {
      let raw = reference[1].trim();
      if (raw.startsWith('<') && raw.endsWith('>')) raw = raw.slice(1, -1);
      if (raw !== '') targets.push({ target: raw, line: index + 1 });
    }
  }
  return targets;
}

function checkPublicLinks(root) {
  const errors = [];
  const files = publicLinkFiles(root);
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

function hygieneFiles(root) {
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
  return [...files].sort();
}

function checkPublicHygiene(root) {
  const errors = [];
  const pattern = /\.agents\/|\.mstar\/|\bI-\d{6}\b/g;
  for (const file of hygieneFiles(root)) {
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
    }
  }
  return errors;
}

const CHECKS = [
  ['A1', checkHarnessTable],
  ['A2', checkCapabilityMatrix],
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
  process.stdout.write('docs-drift: ok (A1-A6)\n');
  return 0;
}

process.exitCode = main(process.argv.slice(2));
