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

const CAPABILITY_FIELDS = [
  'streaming',
  'cancel',
  'permission_policy',
  'mcp_injection',
  'resume',
];
const PURE_REASONING_FIELDS = ['zero_tool_seal', 'destination_attestation'];
const STRUCTURED_SHOT_FIELDS = ['output_schema'];
const CATALOG_SOURCE_LITERALS = {
  CodexModelList: 'codex_model_list',
  OmpRpcAvailableModels: 'omp_rpc_available_models',
  KimiProviderList: 'kimi_provider_list',
  OpencodeModels: 'opencode_models',
  PiRpcAvailableModels: 'pi_rpc_available_models',
  DshDumpConfig: 'dsh_dump_config',
  CliRecipe: 'cli_recipe',
};

const MATRIX_HEADERS = [
  'Feature',
  'Transport',
  ...CAPABILITY_FIELDS,
  'agentic',
  'pure_reasoning',
  'structured_shot',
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
    feature: 'omp-structured-shot',
    driver: 'OmpStructuredShotDriver',
    file: 'crates/agents-hub/src/native/shared/omp_structured_shot.rs',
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

function stripRustComments(source) {
  let out = '';
  let index = 0;
  while (index < source.length) {
    const char = source[index];
    if (char === '/' && source[index + 1] === '/') {
      while (index < source.length && source[index] !== '\n') {
        out += ' ';
        index += 1;
      }
      continue;
    }
    if (char === '/' && source[index + 1] === '*') {
      let depth = 1;
      out += '  ';
      index += 2;
      while (index < source.length && depth > 0) {
        if (source[index] === '/' && source[index + 1] === '*') {
          depth += 1;
          out += '  ';
          index += 2;
        } else if (source[index] === '*' && source[index + 1] === '/') {
          depth -= 1;
          out += '  ';
          index += 2;
        } else {
          out += source[index] === '\n' ? '\n' : ' ';
          index += 1;
        }
      }
      continue;
    }
    if (char === '"') {
      out += char;
      index += 1;
      while (index < source.length) {
        out += source[index];
        if (source[index] === '\\' && index + 1 < source.length) {
          out += source[index + 1];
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
          out += source.slice(index, end + 1);
          index = end + 1;
          continue;
        }
      } else if (source[index + 2] === "'") {
        out += source.slice(index, index + 3);
        index += 3;
        continue;
      }
    }
    out += char;
    index += 1;
  }
  return out;
}

function parseCapabilities(block, label) {
  const code = stripRustComments(block);
  const capabilities = {};
  for (const field of CAPABILITY_FIELDS) {
    const match = new RegExp(`\\b${field}\\s*:\\s*(true|false)\\b`).exec(code);
    if (!match) return { error: `${label}: missing ${field}` };
    capabilities[field] = match[1] === 'true';
  }
  return { capabilities };
}

const SUPPORT_LEVEL_LITERALS = {
  Supported: 'supported',
  NotImplemented: 'not_implemented',
  ProtocolUnsupported: 'protocol_unsupported',
  Unobserved: 'unobserved',
};

function parseSupportedProfiles(impl, label) {
  const code = stripRustComments(impl.block);
  const declarations = code.match(/\bfn\s+supported_profiles\s*\(/g) || [];
  if (declarations.length !== 1) {
    return {
      error: `${label}: expected one supported_profiles override, found ${declarations.length}`,
    };
  }
  const block = extractBlock(
    code,
    /fn\s+supported_profiles\s*\(\s*&self\s*\)\s*->\s*Vec<SessionProfile>\s*\{/,
    `${label}: supported_profiles`,
  );
  if (block.error) return { error: block.error };
  const body = stripRustComments(block.block.slice(1, -1)).replace(/\s+/g, ' ').trim();
  const vec = /^vec!\s*\[([^\]]*)\]$/.exec(body);
  if (!vec) return { error: `${label}: unrecognized supported_profiles override` };
  const items = vec[1].trim() === '' ? [] : vec[1].split(',').map((item) => item.trim());
  const order = ['Agentic', 'PureReasoning', 'StructuredShot'];
  const profiles = [];
  for (const item of items) {
    const match = /^SessionProfile::(Agentic|PureReasoning|StructuredShot)$/.exec(item);
    if (!match) {
      return { error: `${label}: unrecognized supported_profiles entry ${JSON.stringify(item)}` };
    }
    if (profiles.includes(match[1])) {
      return { error: `${label}: duplicate supported_profiles entry ${match[1]}` };
    }
    profiles.push(match[1]);
  }
  const sorted = [...profiles].sort((a, b) => order.indexOf(a) - order.indexOf(b));
  if (sorted.join(',') !== profiles.join(',')) {
    return { error: `${label}: supported_profiles entries are not in SessionProfile::ALL order` };
  }
  return { profiles };
}

function parsePureReasoningLiteral(body, label) {
  const normalized = stripRustComments(body).replace(/\s+/g, ' ').trim();
  const all =
    /^PureReasoningSupport::all\(\s*CapabilitySupport::(Supported|NotImplemented|ProtocolUnsupported|Unobserved)\s*\)$/.exec(
      normalized,
    );
  if (all) {
    const level = SUPPORT_LEVEL_LITERALS[all[1]];
    return { levels: { zero_tool_seal: level, destination_attestation: level } };
  }
  const literal =
    /^PureReasoningSupport\s*\{\s*zero_tool_seal\s*:\s*CapabilitySupport::(Supported|NotImplemented|ProtocolUnsupported|Unobserved)\s*,\s*destination_attestation\s*:\s*CapabilitySupport::(Supported|NotImplemented|ProtocolUnsupported|Unobserved)\s*,?\s*\}$/.exec(
      normalized,
    );
  if (literal) {
    return {
      levels: {
        zero_tool_seal: SUPPORT_LEVEL_LITERALS[literal[1]],
        destination_attestation: SUPPORT_LEVEL_LITERALS[literal[2]],
      },
    };
  }
  return { error: `${label}: unrecognized pure_reasoning_support levels` };
}

function parsePureReasoningSupport(impl, source, label) {
  const code = stripRustComments(impl.block);
  const declarations = code.match(/\bfn\s+pure_reasoning_support\s*\(/g) || [];
  if (declarations.length === 0) {
    return {
      levels: {
        zero_tool_seal: 'protocol_unsupported',
        destination_attestation: 'protocol_unsupported',
      },
    };
  }
  if (declarations.length !== 1) {
    return {
      error: `${label}: expected one pure_reasoning_support override, found ${declarations.length}`,
    };
  }
  const block = extractBlock(
    code,
    /fn\s+pure_reasoning_support\s*\(\s*&self\s*\)\s*->\s*PureReasoningSupport\s*\{/,
    `${label}: pure_reasoning_support`,
  );
  if (block.error) return { error: block.error };
  const body = stripRustComments(block.block.slice(1, -1)).replace(/\s+/g, ' ').trim();
  if (/^pure_reasoning_support\s*\(\s*\)$/.test(body)) {
    const helper = extractBlock(
      stripRustComments(source),
      /fn\s+pure_reasoning_support\s*\(\s*\)\s*->\s*PureReasoningSupport\s*\{/,
      `${label}: pure_reasoning_support helper`,
    );
    if (helper.error) return { error: helper.error };
    return parsePureReasoningLiteral(
      helper.block.slice(1, -1),
      `${label}: pure_reasoning_support helper`,
    );
  }
  return parsePureReasoningLiteral(body, `${label}: pure_reasoning_support`);
}

function isPureReasoningSupported(levels) {
  return levels.zero_tool_seal === 'supported' && levels.destination_attestation === 'supported';
}

function parseStructuredShotLiteral(body, label) {
  const normalized = stripRustComments(body).replace(/\s+/g, ' ').trim();
  const all =
    /^StructuredShotSupport::all\(\s*CapabilitySupport::(Supported|NotImplemented|ProtocolUnsupported|Unobserved)\s*\)$/.exec(
      normalized,
    );
  if (all) {
    return { levels: { output_schema: SUPPORT_LEVEL_LITERALS[all[1]] } };
  }
  const literal =
    /^StructuredShotSupport\s*\{\s*output_schema\s*:\s*CapabilitySupport::(Supported|NotImplemented|ProtocolUnsupported|Unobserved)\s*,?\s*\}$/.exec(
      normalized,
    );
  if (literal) {
    return { levels: { output_schema: SUPPORT_LEVEL_LITERALS[literal[1]] } };
  }
  return { error: `${label}: unrecognized structured_shot_support levels` };
}

function parseStructuredShotSupport(impl, source, label) {
  const code = stripRustComments(impl.block);
  const declarations = code.match(/\bfn\s+structured_shot_support\s*\(/g) || [];
  if (declarations.length === 0) {
    return { levels: { output_schema: 'protocol_unsupported' } };
  }
  if (declarations.length !== 1) {
    return {
      error: `${label}: expected at most one structured_shot_support override, found ${declarations.length}`,
    };
  }
  const block = extractBlock(
    code,
    /fn\s+structured_shot_support\s*\(\s*&self\s*\)\s*->\s*StructuredShotSupport\s*\{/,
    `${label}: structured_shot_support`,
  );
  if (block.error) return { error: block.error };
  const body = stripRustComments(block.block.slice(1, -1)).replace(/\s+/g, ' ').trim();
  if (/^structured_shot_support\s*\(\s*\)$/.test(body)) {
    const helper = extractBlock(
      stripRustComments(source),
      /fn\s+structured_shot_support\s*\(\s*\)\s*->\s*StructuredShotSupport\s*\{/,
      `${label}: structured_shot_support helper`,
    );
    if (helper.error) return { error: helper.error };
    return parseStructuredShotLiteral(
      helper.block.slice(1, -1),
      `${label}: structured_shot_support helper`,
    );
  }
  return parseStructuredShotLiteral(body, `${label}: structured_shot_support`);
}

function isStructuredShotSupported(levels) {
  return levels.output_schema === 'supported';
}

function parseSupportsCatalog(impl, label) {
  const code = stripRustComments(impl.block);
  const declarations = code.match(/\bfn\s+supports_catalog\s*\(/g) || [];
  if (declarations.length === 0) return { sources: [] };
  if (declarations.length !== 1) {
    return {
      error: `${label}: expected at most one supports_catalog override, found ${declarations.length}`,
    };
  }
  const block = extractBlock(
    code,
    /fn\s+supports_catalog\s*\(\s*&self\s*,\s*source\s*:\s*CatalogSource\s*\)\s*->\s*bool\s*\{/,
    `${label}: supports_catalog`,
  );
  if (block.error) return { error: block.error };
  const body = stripRustComments(block.block.slice(1, -1));
  const tokens = body.match(/[A-Za-z_][A-Za-z0-9_]*|::|=|;|\(|\)|&&|\|/g) || [];
  if (tokens.join(' ') === 'let _ = source ; false') return { sources: [] };
  const normalized = body.replace(/\s+/g, ' ').trim();
  const sourcesPattern = /CatalogSource::[A-Za-z]+(?:\s*\|\s*CatalogSource::[A-Za-z]+)*/;
  const list = sourcesPattern.exec(body);
  if (
    !list ||
    !/^(?:matches!\(\s*source\s*,\s*CatalogSource::[A-Za-z]+(?:\s*\|\s*CatalogSource::[A-Za-z]+)*\s*\)|matches!\(\s*source\s*,\s*CatalogSource::[A-Za-z]+(?:\s*\|\s*CatalogSource::[A-Za-z]+)*\s*\)\s*&&\s*matches!\(\s*self\.model_config\s*,\s*ModelConfig::Loopback\(_\)\s*\))$/.test(
      normalized,
    )
  ) {
    return { error: `${label}: unrecognized supports_catalog override` };
  }
  const sources = [...list[0].matchAll(/CatalogSource::([A-Za-z]+)/g)].map((match) => {
    const literal = CATALOG_SOURCE_LITERALS[match[1]];
    return literal;
  });
  if (sources.some((source) => source === undefined)) {
    return { error: `${label}: unrecognized supports_catalog source` };
  }
  return { sources };
}

function checkDeclaredDelegation(impl, helperBlock, label) {
  const declared = extractBlock(
    impl.block,
    /fn\s+declared\s*\(\s*&self\s*\)\s*->\s*Capabilities\s*\{/,
    'fn declared',
  );
  if (declared.error) return `${label}: ${declared.error}`;
  const body = stripRustComments(declared.block.slice(1, -1)).trim();
  if (/^declared_capabilities\s*\(\s*\)$/.test(body)) return null;
  const literalStart = /^Capabilities\s*\{/.exec(body);
  const open = body.indexOf('{');
  const literal = literalStart && open !== -1 ? findBalancedBlock(body, open) : null;
  if (!literal || body.slice(open + literal.length).trim() !== '') {
    return `${label}: unrecognized fn declared body`;
  }
  const helper = parseCapabilities(helperBlock, label);
  if (helper.error) return helper.error;
  const overridden = parseCapabilities(literal, label);
  if (overridden.error) return overridden.error;
  const diff = CAPABILITY_FIELDS.find(
    (field) => helper.capabilities[field] !== overridden.capabilities[field],
  );
  return diff
    ? `${label}: fn declared literal differs from declared_capabilities (${diff})`
    : null;
}

function parseSupports(block, name, label) {
  const code = stripRustComments(block);
  const declarations = code.match(new RegExp(`\\bfn\\s+${name}\\s*\\(`, 'g')) || [];
  if (declarations.length === 0) return { value: false };
  const match = new RegExp(
    `\\bfn\\s+${name}\\s*\\(\\s*&self\\s*\\)\\s*->\\s*bool\\s*\\{\\s*(true|false)\\s*\\}`,
  ).exec(code);
  if (declarations.length !== 1 || !match) {
    return { error: `${label}: unrecognized ${name} override` };
  }
  return { value: match[1] === 'true' };
}

const CONTRACTS_SOURCE = 'crates/agents-hub/src/contracts.rs';
const HUB_SOURCE = 'crates/agents-hub/src/hub.rs';
const PROFILE_CONTRACTS = ['PureReasoning', 'StructuredShotTask'];

function parseContractRequiredCapabilities(source, contract) {
  const impl = extractBlock(source, new RegExp(`impl\\s+${contract}\\s*\\{`), `impl ${contract}`);
  if (impl.error) return { error: impl.error };
  const block = extractBlock(
    impl.block,
    /fn\s+required_capabilities\s*\(\s*\)\s*->\s*super::Capabilities\s*\{/,
    `${contract}::required_capabilities`,
  );
  if (block.error) return { error: block.error };
  return parseCapabilities(block.block, `${contract}::required_capabilities`);
}

function parseAgenticRequiredCapabilities(source) {
  const impl = extractBlock(source, /impl\s+SessionProfile\s*\{/, 'impl SessionProfile');
  if (impl.error) return { error: impl.error };
  const block = extractBlock(
    impl.block,
    /fn\s+agentic_capabilities\s*\(\s*\)\s*->\s*super::Capabilities\s*\{/,
    'SessionProfile::agentic_capabilities',
  );
  if (block.error) return { error: block.error };
  return parseCapabilities(block.block, 'SessionProfile::agentic_capabilities');
}

function admissionRuleDepth(code, index) {
  let depth = 0;
  let inString = false;
  for (let cursor = 0; cursor < index; cursor += 1) {
    const char = code[cursor];
    if (inString) {
      if (char === '\\') cursor += 1;
      else if (char === '"') inString = false;
      continue;
    }
    if (char === '"') inString = true;
    else if (char === '{') depth += 1;
    else if (char === '}') depth -= 1;
  }
  return depth;
}

function compactRustBlock(block) {
  return stripRustComments(block)
    .replace(/\s+/g, ' ')
    .replace(/\s+\./g, '.')
    .replace(/\s+,/g, ',')
    .trim();
}

function findTopLevelRule(code, pattern, label, name) {
  const global = new RegExp(pattern.source, 'g');
  const matches = [...code.matchAll(global)];
  if (matches.length !== 1) {
    return { error: `${label}: expected one ${name}, found ${matches.length}` };
  }
  const [match] = matches;
  if (admissionRuleDepth(code, match.index) !== 1) {
    return { error: `${label}: ${name} must run unconditionally at function top level` };
  }
  const prefix = code.slice(0, match.index).trimEnd();
  if (!['{', ';', '}'].includes(prefix[prefix.length - 1] ?? '')) {
    return { error: `${label}: ${name} must be an unconditional top-level statement` };
  }
  return { index: match.index, pattern };
}

function parseAdmissionRules(source) {
  const code = stripRustComments(source);
  const banned =
    /\bDriverId::|\brequired_capabilities\b|\bsupports_[a-z_]+\b|\bmatch\s+options\.profile\b/;
  const resolveBinding = extractBlock(
    code,
    /fn\s+resolve_profile_binding\b[^{]*\{/,
    'AgentsHub::resolve_profile_binding',
  );
  if (resolveBinding.error) return { error: resolveBinding.error };
  const resolveCode = compactRustBlock(resolveBinding.block);
  const explicitHeader = findTopLevelRule(
    resolveCode,
    /if let Some\(id\) = binding_id \{/,
    'resolve_profile_binding',
    'explicit binding branch',
  );
  if (explicitHeader.error) return { error: explicitHeader.error };
  const orderedHeader = findTopLevelRule(
    resolveCode,
    /for binding in verified\.bindings_for_profile\(profile\) \{/,
    'resolve_profile_binding',
    'ordered binding lookup',
  );
  if (orderedHeader.error) return { error: orderedHeader.error };
  if (explicitHeader.index >= orderedHeader.index) {
    return {
      error:
        'resolve_profile_binding: explicit binding branch must run before ordered binding lookup',
    };
  }
  const explicitBlock = extractBlock(
    resolveBinding.block,
    /if\s+let\s+Some\(id\)\s*=\s*binding_id\s*\{/,
    'resolve_profile_binding explicit branch',
  );
  if (explicitBlock.error) return { error: explicitBlock.error };
  const explicitCode = compactRustBlock(explicitBlock.block);
  const explicitRules = [
    [
      'explicit binding lookup',
      /let binding = verified\.bindings\.iter\(\)\.find\(\|binding\| binding\.id == id && binding\.profiles\.contains\(&profile\)\)\.ok_or_else\(\|\| Refused::from\(Refusal::InvalidInput\)\)\?;/,
    ],
    [
      'explicit driver lookup by binding transport',
      /let driver = self\.driver\(&binding\.transport\)\?;/,
    ],
    [
      'explicit supported_profiles admission',
      /if !driver\.supported_profiles\(\)\.contains\(&profile\) \{ return Err\(Refusal::Unsupported\.into\(\)\); \}/,
    ],
  ];
  const explicitPositions = {};
  for (const [name, pattern] of explicitRules) {
    const found = findTopLevelRule(explicitCode, pattern, 'resolve_profile_binding', name);
    if (found.error) return { error: found.error };
    explicitPositions[name] = found.index;
  }
  if (
    !(
      explicitPositions['explicit binding lookup'] <
        explicitPositions['explicit driver lookup by binding transport'] &&
      explicitPositions['explicit driver lookup by binding transport'] <
        explicitPositions['explicit supported_profiles admission']
    )
  ) {
    return {
      error:
        'resolve_profile_binding: expected explicit binding lookup, driver lookup, then supported_profiles admission',
    };
  }
  const orderedBlock = extractBlock(
    resolveBinding.block,
    /for\s+binding\s+in\s+verified\.bindings_for_profile\(profile\)\s*\{/,
    'resolve_profile_binding ordered loop',
  );
  if (orderedBlock.error) return { error: orderedBlock.error };
  const orderedCode = compactRustBlock(orderedBlock.block);
  const orderedDriver = findTopLevelRule(
    orderedCode,
    /match self\.driver\(&binding\.transport\) \{/,
    'resolve_profile_binding',
    'ordered driver lookup by binding transport',
  );
  if (orderedDriver.error) return { error: orderedDriver.error };
  if (!/Ok\(driver\) if driver\.supported_profiles\(\)\.contains\(&profile\)/.test(orderedCode)) {
    return {
      error: 'resolve_profile_binding: expected ordered supported_profiles admission',
    };
  }
  const resolveRejects = (
    resolveCode.match(/return Err\(Refusal::Unsupported\.into\(\)\);/g) || []
  ).length;
  if (resolveRejects !== 1) {
    return {
      error: `resolve_profile_binding: unrecognized Unsupported admission rule(s): ${resolveRejects}`,
    };
  }
  if (banned.test(resolveCode)) {
    return {
      error:
        'resolve_profile_binding: unrecognized admission rule outside binding lookup and supported_profiles',
    };
  }

  const open = extractBlock(
    code,
    /pub\s+async\s+fn\s+open_session\b[^{]*\{/,
    'AgentsHub::open_session',
  );
  if (open.error) return { error: open.error };
  const openCode = compactRustBlock(open.block);
  const rules = [
    [
      'resolve_profile_binding lookup',
      /let \(binding, driver\) = self\.resolve_profile_binding\(runtime, options\.profile, options\.binding\.as_deref\(\)\)\?;/,
    ],
    [
      'shared admission validation',
      /crate::contracts::validate_admission\(&\*driver, &options\)\?;/,
    ],
    [
      'driver.open call',
      /let session = driver\.open\(runtime, &self\.registry, options\)\.await\.(?:map_err|inspect_err)\(/,
    ],
  ];
  const positions = {};
  let remainder = openCode;
  for (const [name, pattern] of rules) {
    const found = findTopLevelRule(remainder, pattern, 'open_session', name);
    if (found.error) return { error: found.error };
    positions[name] = found.index;
    remainder = remainder.replace(new RegExp(pattern.source, 'g'), ' ');
  }
  const order = [
    ['resolve_profile_binding lookup', 'shared admission validation'],
    ['shared admission validation', 'driver.open call'],
  ];
  for (const [before, after] of order) {
    if (positions[before] >= positions[after]) {
      return { error: `open_session: ${before} must run before ${after}` };
    }
  }
  const openCalls = [...openCode.matchAll(/\bdriver\.open\s*\(/g)];
  if (openCalls.length !== 1) {
    return { error: 'open_session: expected one driver.open call' };
  }
  const rejects = (remainder.match(/return Err\(Refusal::Unsupported\.into\(\)\);/g) || []).length;
  if (rejects !== 0) {
    return { error: `open_session: unrecognized Unsupported admission rule(s): ${rejects}` };
  }
  if (banned.test(remainder)) {
    return {
      error: 'open_session: unrecognized admission rule outside binding lookup, supported_profiles and option checks',
    };
  }
  return {};
}

const EXPECTED_TRANSPORT_KIND = {
  acp: 'acp',
  claude: 'native_sdk',
  codex: 'native_sdk',
  dsh: 'native_sdk',
  'omp-rpc': 'rpc',
  'omp-structured-shot': 'headless',
  'pi-rpc': 'rpc',
};

function entryBindings(entry) {
  return Array.isArray(entry.bindings) ? entry.bindings : [];
}

function transportKindFor(spec, entries) {
  const expected = EXPECTED_TRANSPORT_KIND[spec.feature];
  if (!expected) return null;
  const candidates = spec.manifestEntry
    ? entries.filter((entry) => entry.id === spec.manifestEntry)
    : entries;
  for (const entry of candidates) {
    for (const binding of entryBindings(entry)) {
      const info = transportInfo(binding.transport);
      if (info && info.kind === expected) return info.kind;
    }
  }
  return null;
}

function driverFeatureForTransport(transport) {
  const info = transportInfo(transport);
  if (!info) return null;
  if (info.kind === 'acp') return 'acp';
  if (info.kind === 'native_sdk') {
    if (info.detail === 'claude') return 'claude';
    if (info.detail === 'codex') return 'codex';
    if (info.detail === 'dsh') return 'dsh';
  }
  if (info.kind === 'rpc') {
    if (info.detail === 'omp-rpc') return 'omp-rpc';
    if (info.detail === 'pi-rpc') return 'pi-rpc';
  }
  if (info.kind === 'headless' && info.detail === 'omp-headless') {
    return 'omp-structured-shot';
  }
  return null;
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
  let hubFeatures;
  try {
    hubFeatures = parseTomlSections(read(root, 'crates/agents-hub/Cargo.toml')).get('features') ?? [];
  } catch (error) {
    return [`cannot read crates/agents-hub/Cargo.toml: ${error.message}`];
  }
  const matrixFeatures = featureKeys(hubFeatures).filter((feature) => feature !== 'all-drivers');
  const driverSpecs = matrixFeatures.map((feature) =>
    DRIVER_SPECS.find((spec) => spec.feature === feature),
  );
  const unknownFeatures = matrixFeatures.filter((feature, index) => !driverSpecs[index]);
  if (unknownFeatures.length > 0) {
    return unknownFeatures.map((feature) => `${feature}: no capability-matrix driver spec`);
  }
  const entries = Array.isArray(manifest.entries) ? manifest.entries : [];
  let contractsSource;
  let hubSource;
  try {
    contractsSource = read(root, CONTRACTS_SOURCE);
  } catch (error) {
    errors.push(`cannot read ${CONTRACTS_SOURCE}: ${error.message}`);
  }
  try {
    hubSource = read(root, HUB_SOURCE);
  } catch (error) {
    errors.push(`cannot read ${HUB_SOURCE}: ${error.message}`);
  }
  const requiredCapabilities = {};
  if (contractsSource !== undefined) {
    for (const contract of PROFILE_CONTRACTS) {
      const parsed = parseContractRequiredCapabilities(contractsSource, contract);
      if (parsed.error) errors.push(`${CONTRACTS_SOURCE}: ${parsed.error}`);
      else requiredCapabilities[contract] = parsed.capabilities;
    }
    const agentic = parseAgenticRequiredCapabilities(contractsSource);
    if (agentic.error) errors.push(`${CONTRACTS_SOURCE}: ${agentic.error}`);
    else requiredCapabilities.Agentic = agentic.capabilities;
  }
  let admission;
  if (hubSource !== undefined) {
    admission = parseAdmissionRules(hubSource);
    if (admission.error) errors.push(`${HUB_SOURCE}: ${admission.error}`);
  }
  if (errors.length > 0) return errors;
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
  if (parsed.rows.length !== driverSpecs.length) {
    errors.push(`row count ${parsed.rows.length} differs from expected ${driverSpecs.length}`);
  }
  const pureParsed = parseTable(doc, '### PureReasoning profile support');
  if (pureParsed.error) return [pureParsed.error];
  const pureHeaders = ['Feature', ...PURE_REASONING_FIELDS];
  if (
    pureParsed.headers.length !== pureHeaders.length ||
    pureParsed.headers.some((header, index) => header !== pureHeaders[index])
  ) {
    return [
      `PureReasoning header mismatch: expected ${JSON.stringify(pureHeaders)}, got ${JSON.stringify(pureParsed.headers)}`,
    ];
  }
  if (pureParsed.rows.length !== driverSpecs.length) {
    errors.push(
      `PureReasoning row count ${pureParsed.rows.length} differs from expected ${driverSpecs.length}`,
    );
  }
  const structuredShotParsed = parseTable(doc, '### StructuredShot profile support');
  if (structuredShotParsed.error) return [structuredShotParsed.error];
  const structuredShotHeaders = ['Feature', ...STRUCTURED_SHOT_FIELDS];
  if (
    structuredShotParsed.headers.length !== structuredShotHeaders.length ||
    structuredShotParsed.headers.some((header, index) => header !== structuredShotHeaders[index])
  ) {
    return [
      `StructuredShot header mismatch: expected ${JSON.stringify(structuredShotHeaders)}, got ${JSON.stringify(structuredShotParsed.headers)}`,
    ];
  }
  if (structuredShotParsed.rows.length !== driverSpecs.length) {
    errors.push(
      `StructuredShot row count ${structuredShotParsed.rows.length} differs from expected ${driverSpecs.length}`,
    );
  }
  const catalogSupportByFeature = new Map();
  const declaredModelProviders = [];

  for (let index = 0; index < driverSpecs.length; index += 1) {
    const spec = driverSpecs[index];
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
      const declaredError = checkDeclaredDelegation(
        impl,
        extracted.block,
        `${spec.feature}: ${spec.file}`,
      );
      if (declaredError) {
        errors.push(declaredError);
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
    const parsedProfiles = parseSupportedProfiles(impl, `${spec.feature}: ${spec.file}`);
    if (parsedProfiles.error) {
      errors.push(parsedProfiles.error);
      continue;
    }
    const parsedPure = parsePureReasoningSupport(impl, source, `${spec.feature}: ${spec.file}`);
    if (parsedPure.error) {
      errors.push(parsedPure.error);
      continue;
    }
    const profiles = parsedProfiles.profiles;
    const pureLevels = parsedPure.levels;
    const parsedStructuredShot = parseStructuredShotSupport(
      impl,
      source,
      `${spec.feature}: ${spec.file}`,
    );
    if (parsedStructuredShot.error) {
      errors.push(parsedStructuredShot.error);
      continue;
    }
    const structuredShotLevels = parsedStructuredShot.levels;
    const catalogSupport = parseSupportsCatalog(impl, `${spec.feature}: ${spec.file}`);
    if (catalogSupport.error) {
      errors.push(catalogSupport.error);
      continue;
    }
    catalogSupportByFeature.set(spec.feature, catalogSupport);
    const modelSelectionSupport = parseSupports(
      impl.block,
      'supports_model_selection',
      `${spec.feature} ${spec.file}`,
    );
    if (modelSelectionSupport.error) {
      errors.push(modelSelectionSupport.error);
      continue;
    }
    const modelProviderSupport = parseSupports(
      impl.block,
      'supports_model_provider',
      `${spec.feature} ${spec.file}`,
    );
    if (modelProviderSupport.error) {
      errors.push(modelProviderSupport.error);
      continue;
    }
    if (modelProviderSupport.value && !modelSelectionSupport.value) {
      errors.push(`${spec.feature}: supports_model_provider requires supports_model_selection`);
      continue;
    }
    if (modelProviderSupport.value) declaredModelProviders.push(spec.feature);
    const listModels =
      /fn\s+list_models\s*\(/.test(impl.block) && catalogSupport.sources.length > 0;
    const transportKind = transportKindFor(spec, entries);
    if (!transportKind) {
      errors.push(`${spec.feature}: cannot derive transport from harnesses.json`);
      continue;
    }

    const yesNo = (value) => (value ? 'yes' : 'no');
    const covers = (declaredCaps, required) =>
      CAPABILITY_FIELDS.every((field) => !required[field] || declaredCaps[field]);
    const profileErrors = [];
    for (const profile of profiles) {
      if (profile === 'Agentic' && !covers(caps, requiredCapabilities.Agentic)) {
        profileErrors.push(
          `${spec.feature} supported_profiles includes Agentic but declared() does not cover SessionProfile::agentic_capabilities()`,
        );
      }
      if (
        profile === 'PureReasoning' &&
        (!covers(caps, requiredCapabilities.PureReasoning) || !isPureReasoningSupported(pureLevels))
      ) {
        profileErrors.push(
          `${spec.feature} supported_profiles includes PureReasoning but declared()/pure_reasoning_support() do not satisfy it`,
        );
      }
      if (
        profile === 'StructuredShot' &&
        (!covers(caps, requiredCapabilities.StructuredShotTask) || !isStructuredShotSupported(structuredShotLevels))
      ) {
        profileErrors.push(
          `${spec.feature} supported_profiles includes StructuredShot but declared()/structured_shot_support() do not satisfy it`,
        );
      }
    }
    if (profileErrors.length > 0) {
      errors.push(...profileErrors);
      continue;
    }
    const modelSelection = modelSelectionSupport.value;
    const expected = {
      Transport: `\`${transportKind}\``,
      agentic: yesNo(profiles.includes('Agentic')),
      pure_reasoning: yesNo(profiles.includes('PureReasoning')),
      structured_shot: yesNo(profiles.includes('StructuredShot')),
      listModels: yesNo(listModels),
      model_selection: yesNo(modelSelection),
    };
    for (const field of CAPABILITY_FIELDS) {
      expected[field] = yesNo(caps[field]);
    }
    const pureRow = pureParsed.rows[index];
    if (!pureRow) {
      errors.push(`${spec.feature}: missing PureReasoning profile support row`);
    } else if (pureRow.length !== pureHeaders.length) {
      errors.push(
        `${spec.feature}: PureReasoning row has ${pureRow.length} cells, expected ${pureHeaders.length}`,
      );
    } else {
      if (pureRow[0] !== `\`${spec.feature}\``) {
        errors.push(
          `PureReasoning row ${index + 1} feature: expected ${JSON.stringify(`\`${spec.feature}\``)}, got ${JSON.stringify(pureRow[0])}`,
        );
      }
      for (let column = 1; column < pureHeaders.length; column += 1) {
        const header = pureHeaders[column];
        const want = pureLevels[header];
        if (pureRow[column] !== want) {
          errors.push(
            `${spec.feature} PureReasoning ${header}: expected ${JSON.stringify(want)}, got ${JSON.stringify(pureRow[column])}`,
          );
        }
      }
    }

    const structuredShotRow = structuredShotParsed.rows[index];
    if (!structuredShotRow) {
      errors.push(`${spec.feature}: missing StructuredShot profile support row`);
    } else if (structuredShotRow.length !== structuredShotHeaders.length) {
      errors.push(
        `${spec.feature}: StructuredShot row has ${structuredShotRow.length} cells, expected ${structuredShotHeaders.length}`,
      );
    } else {
      if (structuredShotRow[0] !== `\`${spec.feature}\``) {
        errors.push(
          `StructuredShot row ${index + 1} feature: expected ${JSON.stringify(`\`${spec.feature}\``)}, got ${JSON.stringify(structuredShotRow[0])}`,
        );
      }
      for (let column = 1; column < structuredShotHeaders.length; column += 1) {
        const header = structuredShotHeaders[column];
        const want = structuredShotLevels[header];
        if (structuredShotRow[column] !== want) {
          errors.push(
            `${spec.feature} StructuredShot ${header}: expected ${JSON.stringify(want)}, got ${JSON.stringify(structuredShotRow[column])}`,
          );
        }
      }
    }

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
  for (const entry of entries) {
    if (!entry.catalog) continue;
    const binding = entryBindings(entry).find(
      (candidate) => candidate.id === entry.catalog.binding,
    );
    if (!binding) {
      errors.push(
        `harness ${entry.id}: catalog binding ${JSON.stringify(entry.catalog.binding)} is not declared by the host`,
      );
      continue;
    }
    if (!Object.values(CATALOG_SOURCE_LITERALS).includes(entry.catalog.source)) {
      errors.push(`harness ${entry.id}: unknown catalog source ${JSON.stringify(entry.catalog.source)}`);
    }
    if (entry.catalog.source === 'cli_recipe') {
      // The hub runs manifest cli_recipe recipes without consulting the binding driver.
      continue;
    }
    const feature = driverFeatureForTransport(binding.transport);
    if (!feature) {
      errors.push(`harness ${entry.id}: catalog binding transport has no built-in driver`);
      continue;
    }
    const support = catalogSupportByFeature.get(feature);
    if (!support) {
      errors.push(`harness ${entry.id}: catalog driver ${feature} supports_catalog unavailable`);
      continue;
    }
    if (!support.sources.includes(entry.catalog.source)) {
      errors.push(
        `harness ${entry.id}: catalog source ${entry.catalog.source} is not accepted by ${feature} supports_catalog`,
      );
    }
  }
  if (errors.length === 0) {
    const documented = /supports_model_provider\(\)`?\s*\(([^)]*)\)/.exec(doc);
    const documentedProviders = documented
      ? [...documented[1].matchAll(/`([^`]+)`/g)].map((match) => match[1])
      : null;
    if (!documentedProviders) {
      errors.push('docs/supported-harnesses.md: missing supports_model_provider driver list');
    } else if (documentedProviders.join(',') !== declaredModelProviders.join(',')) {
      errors.push(
        `docs/supported-harnesses.md: supports_model_provider list expected ${JSON.stringify(declaredModelProviders)}, got ${JSON.stringify(documentedProviders)}`,
      );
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

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exitCode = main(process.argv.slice(2));
}
