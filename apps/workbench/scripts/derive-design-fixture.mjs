import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';

const args = process.argv.slice(2);
assert(args.length === 0 || (args.length === 1 && args[0] === '--check'),
  'Usage: node derive-design-fixture.mjs [--check]');
const source = new URL('../design/prototype-r3.html', import.meta.url);
const target = new URL('design-fixture.json', source);
const html = readFileSync(source, 'utf8');

// Read r3 declarations as text; never execute the embedded preview script.
function identifiers(pattern, text = html) {
  const names = new Set();
  for (const match of text.matchAll(pattern)) names.add(match[1]);
  assert(names.size, `No identifiers found for ${pattern}`);
  return [...names];
}

function tokens(selector) {
  const start = html.indexOf(`${selector} {`);
  assert(start >= 0, `Missing ${selector}`);
  const block = html.slice(start, html.indexOf('}', start));
  const values = {};
  for (const [, name, value] of block.matchAll(/--([\w-]+):\s*([^;]+);/g)) {
    assert(!Object.hasOwn(values, name), `Duplicate ${selector} token: ${name}`);
    values[name] = value.trim();
  }
  assert(Object.keys(values).length, `Empty ${selector}`);
  return values;
}

const light = tokens(':root[data-theme="light"]');
const dark = tokens(':root[data-theme="dark"]');
assert.deepEqual(Object.keys(light).sort(), Object.keys(dark).sort());
const fixture = {
  revision: identifiers(/data-revision="([\w-]+)"/g)[0],
  sha256: createHash('sha256').update(html).digest('hex'),
  shared: tokens(':root'),
  themes: { light, dark },
  components: identifiers(/\sid="([\w-]+)"/g),
  profiles: identifiers(/'([\w_]+)'/g, html.match(/const profiles = \[([^\]]+)\]/)?.[1] ?? ''),
  capabilities: identifiers(/^\s+(\w+):\[t\(/gm),
  states: {
    adaptation: identifiers(/'(ready|unadapted|probe_failed)'/g),
    support: identifiers(/'(supported|unobserved|not_implemented)'/g),
    controls: identifiers(/:(hover|active|disabled|focus-visible)\b/g),
  },
};
const output = JSON.stringify(fixture, null, 2) + '\n';
if (args.length) {
  const actual = readFileSync(target, 'utf8');
  if (actual !== output) {
    const lines = actual.split('\n');
    const expected = output.split('\n');
    const index = expected.findIndex((line, i) => line !== lines[i]);
    const i = index === -1 ? expected.length : index;
    console.error(`design-fixture.json drift at line ${i + 1}\n- ${lines[i] ?? '<EOF>'}\n+ ${expected[i] ?? '<EOF>'}`);
    process.exitCode = 1;
  }
} else {
  writeFileSync(target, output);
}
