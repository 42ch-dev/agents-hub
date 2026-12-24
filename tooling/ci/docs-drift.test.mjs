// The drift guard is exercised through its CLI against repository fixtures:
// one clean pass, one failed-closed case per axis (A1-A6), and a live run
// against the checkout.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import {
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

import { stripTomlComment } from './docs-drift.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(HERE, '..', '..');
const SCRIPT = join(HERE, 'docs-drift.mjs');

const FIXTURE_FILES = [
  'Cargo.toml',
  'CHANGELOG.md',
  'README.md',
  'README.zh-CN.md',
  'LICENSE',
  'NOTICE',
  'apps/workbench/README.md',
  'crates/agents-hub/harnesses.json',
  'crates/agents-hub/Cargo.toml',
  'crates/agents-hub/README.md',
  'crates/agents-hub/src/acp/shared/mod.rs',
  'crates/agents-hub/src/contracts.rs',
  'crates/agents-hub/src/hub.rs',
  'crates/agents-hub/src/native/shared/claude.rs',
  'crates/agents-hub/src/native/shared/codex.rs',
  'crates/agents-hub/src/native/shared/dsh.rs',
  'crates/agents-hub/src/native/shared/omp_rpc.rs',
  'crates/agents-hub/src/native/shared/omp_structured_shot.rs',
  'crates/agents-hub/src/native/shared/pi_rpc.rs',
  'crates/agents-hub-nshm/Cargo.toml',
  'crates/agents-hub-nshm/README.md',
  'scripts/real-binary-matrix.json',
];

function copyFixtureFile(root, relPath) {
  const source = join(REPO_ROOT, relPath);
  if (!existsSync(source)) return;
  const destination = join(root, relPath);
  mkdirSync(dirname(destination), { recursive: true });
  copyFileSync(source, destination);
}

function makeFixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'docs-drift-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const relPath of FIXTURE_FILES) copyFixtureFile(root, relPath);
  cpSync(join(REPO_ROOT, 'docs'), join(root, 'docs'), { recursive: true });
  const examplesDir = join(REPO_ROOT, 'examples');
  for (const name of readdirSync(examplesDir)) {
    copyFixtureFile(root, join('examples', name, 'README.md'));
  }
  return root;
}

function runDrift(root) {
  return spawnSync(process.execPath, [SCRIPT, '--root', root], { encoding: 'utf8' });
}

function mutate(root, relPath, transform) {
  const file = join(root, relPath);
  const before = readFileSync(file, 'utf8');
  const after = transform(before);
  assert.notEqual(after, before, `mutation did not change ${relPath}`);
  writeFileSync(file, after);
}

function assertFailsOn(result, axis) {
  assert.equal(
    result.status,
    1,
    `expected exit 1; stdout=${JSON.stringify(result.stdout)} stderr=${JSON.stringify(result.stderr)}`,
  );
  assert.match(result.stdout, new RegExp(`^FAIL ${axis}: `, 'm'));
}

test('a clean fixture passes with one summary line', (t) => {
  const root = makeFixture(t);
  const result = runDrift(root);
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.match(result.stdout, /^docs-drift: ok \(A1-A6\)\n$/);
});

test('the repository checkout passes from any working directory', () => {
  const result = spawnSync(process.execPath, [SCRIPT], {
    cwd: tmpdir(),
    encoding: 'utf8',
  });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.match(result.stdout, /^docs-drift: ok /);
  assert.equal(result.stdout.trim().split('\n').length, 1);
});

test('stripTomlComment handles escaped quotes, backslashes, and single-quoted strings', () => {
  assert.equal(stripTomlComment('a = "x\\"#y" # real'), 'a = "x\\"#y" ');
  assert.equal(stripTomlComment('a = "C:\\\\" # real'), 'a = "C:\\\\" ');
  assert.equal(stripTomlComment("a = 'x#y' # real"), "a = 'x#y' ");
  assert.equal(stripTomlComment('# whole line'), '');
});

test('usage errors exit 2 without a summary', () => {
  for (const args of [['--unknown'], ['--root']]) {
    const result = spawnSync(process.execPath, [SCRIPT, ...args], { encoding: 'utf8' });
    assert.equal(result.status, 2);
    assert.equal(result.stdout, '');
    assert.match(result.stderr, /usage/);
  }
});

test('A1 fails when the harness table drifts from harnesses.json', (t) => {
  const root = makeFixture(t);
  mutate(root, 'docs/supported-harnesses.md', (text) =>
    text.replace(
      '| `codex` | `codex` | — |',
      '| `codex` | `codex-old` | — |',
    ),
  );
  assertFailsOn(runDrift(root), 'A1');
});

test('A1 fails when the manifest gains an unlisted harness', (t) => {
  const root = makeFixture(t);
  mutate(root, 'crates/agents-hub/harnesses.json', (text) => {
    const manifest = JSON.parse(text);
    manifest.entries.push({
      id: 'new-harness',
      command: 'new-harness',
      bindings: [
        {
          id: 'agentic',
          profiles: ['agentic'],
          transport: { acp: { args: ['acp'] } },
        },
      ],
    });
    return `${JSON.stringify(manifest, null, 2)}\n`;
  });
  assertFailsOn(runDrift(root), 'A1');
});

test('A1 fails when manifest v2 bindings or catalog references are invalid', async (t) => {
  const cases = [
    {
      name: 'unsupported manifest version',
      transform: (manifest) => {
        manifest.version = 1;
      },
    },
    {
      name: 'unknown catalog binding',
      transform: (manifest) => {
        manifest.entries.find((entry) => entry.id === 'codex').catalog.binding = 'missing';
      },
    },
    {
      name: 'empty bindings',
      transform: (manifest) => {
        manifest.entries.find((entry) => entry.id === 'claude').bindings = [];
      },
    },
    {
      name: 'duplicate binding id',
      transform: (manifest) => {
        const omp = manifest.entries.find((entry) => entry.id === 'omp');
        omp.bindings[1].id = omp.bindings[0].id;
      },
    },
    {
      name: 'duplicate profile within a single binding',
      transform: (manifest) => {
        const omp = manifest.entries.find((entry) => entry.id === 'omp');
        omp.bindings[1].profiles.push('pure_reasoning');
      },
    },
  ];
  await Promise.all(
    cases.map(async ({ name, transform }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, 'crates/agents-hub/harnesses.json', (text) => {
          const manifest = JSON.parse(text);
          transform(manifest);
          return `${JSON.stringify(manifest, null, 2)}\n`;
        });
        assertFailsOn(runDrift(root), 'A1');
      });
    }),
  );
  await t.test('cross-binding duplicate profile passes A1 when docs match', (subtest) => {
    const root = makeFixture(subtest);
    mutate(root, 'crates/agents-hub/harnesses.json', (text) => {
      const manifest = JSON.parse(text);
      const dsh = manifest.entries.find((entry) => entry.id === 'dsh');
      dsh.bindings = [
        { id: 'agentic', profiles: ['agentic'], transport: { native_sdk: { sdk: 'dsh' } } },
        { id: 'acp', profiles: ['agentic'], transport: { acp: { args: ['--profile', 'acp'] } } },
      ];
      return `${JSON.stringify(manifest, null, 2)}\n`;
    });
    const result = runDrift(root);
    assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
  });
});

test('A2 fails when a capability-matrix cell drifts', (t) => {
  const root = makeFixture(t);
  mutate(root, 'docs/supported-harnesses.md', (text) =>
    text.replace(
      '| `claude` | `native_sdk` | yes | yes | yes | yes | yes | yes | no | yes | no | yes |',
      '| `claude` | `native_sdk` | no | yes | yes | yes | yes | yes | no | yes | no | yes |',
    ),
  );
  assertFailsOn(runDrift(root), 'A2');
});

test('A2 fails when a driver declaration drifts from the matrix', (t) => {
  const root = makeFixture(t);
  mutate(root, 'crates/agents-hub/src/native/shared/claude.rs', (text) =>
    text.replace(
      'fn declared_capabilities() -> Capabilities {\n    Capabilities {\n        streaming: true,\n        cancel: true,\n        permission_policy: true,',
      'fn declared_capabilities() -> Capabilities {\n    Capabilities {\n        streaming: true,\n        cancel: true,\n        permission_policy: false,',
    ),
  );
  assertFailsOn(runDrift(root), 'A2');
});

test('A2 fails on overridden or malformed Driver::declared bodies', async (t) => {
  const cases = [
    {
      name: 'different literal override',
      replacement: `Capabilities {
            streaming: false,
            cancel: true,
            permission_policy: false,
            mcp_injection: false,
            resume: false,
        }`,
    },
    {
      name: 'malformed declared body',
      replacement: 'declared_capabilities();',
    },
  ];
  await Promise.all(
    cases.map(async ({ name, replacement }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, 'crates/agents-hub/src/native/shared/claude.rs', (text) =>
          text.replace(
            '    fn declared(&self) -> Capabilities {\n        declared_capabilities()\n    }',
            `    fn declared(&self) -> Capabilities {\n        ${replacement}\n    }`,
          ),
        );
        assertFailsOn(runDrift(root), 'A2');
      });
    }),
  );
});

test('A2 fails when contracts.rs required capabilities drift or cannot be parsed', async (t) => {
  const cases = [
    {
      name: 'SessionProfile::agentic_capabilities changes',
      transform: (text) =>
        text.replace(
          'super::Capabilities {\n            streaming: true,\n            cancel: true,\n            permission_policy: false,\n            mcp_injection: false,\n            resume: false,',
          'super::Capabilities {\n            streaming: true,\n            cancel: true,\n            permission_policy: true,\n            mcp_injection: false,\n            resume: false,',
        ),
    },
    {
      name: 'PureReasoning required capability changes',
      transform: (text) =>
        text.replace(
          'super::Capabilities {\n            streaming: true,\n            cancel: false,\n            permission_policy: false,\n            mcp_injection: false,\n            resume: false,',
          'super::Capabilities {\n            streaming: true,\n            cancel: false,\n            permission_policy: false,\n            mcp_injection: false,\n            resume: true,',
        ),
    },
    {
      name: 'StructuredShotTask required capability is non-literal',
      transform: (text) => {
        const marker = 'impl StructuredShotTask {';
        const index = text.indexOf(marker);
        if (index === -1) throw new Error('missing StructuredShotTask impl');
        return (
          text.slice(0, index) +
          text.slice(index).replace('streaming: true,', 'streaming: enabled(),')
        );
      },
    },
    {
      name: 'unrecognized contract block',
      transform: (text) => text.replace('impl PureReasoning {', 'impl PureReasoningRenamed {'),
    },
    {
      name: 'non-literal required capability',
      transform: (text) =>
        text.replace(
          'streaming: true,\n            cancel: true,',
          'streaming: enabled(),\n            cancel: true,',
        ),
    },
  ];
  await Promise.all(
    cases.map(async ({ name, transform }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, 'crates/agents-hub/src/contracts.rs', transform);
        assertFailsOn(runDrift(root), 'A2');
      });
    }),
  );
});

test('A2 fails when hub.rs admission rules drift or cannot be parsed', async (t) => {
  const cases = [
    {
      name: 'supported_profiles admission changed',
      transform: (text) =>
        text.replace(
          '!driver.supported_profiles().contains(&profile)',
          'driver.supported_profiles().is_empty()',
        ),
    },
    {
      name: 'supported_profiles admission gated to Agentic only',
      transform: (text) =>
        text.replace(
          '            if !driver.supported_profiles().contains(&profile) {\n                return Err(Refusal::Unsupported.into());\n            }',
          '            if profile == SessionProfile::Agentic {\n                if !driver.supported_profiles().contains(&profile) {\n                    return Err(Refusal::Unsupported.into());\n                }\n            }',
        ),
    },
    {
      name: 'binding lookup changed',
      transform: (text) =>
        text.replace(
          'for binding in verified.bindings_for_profile(profile)',
          'for binding in &verified.bindings',
        ),
    },
    {
      name: 'driver lookup by binding transport changed',
      transform: (text) =>
        text.replace(
          'let driver = self.driver(&binding.transport)?;',
          'let driver = self.driver(&binding.transport).map_err(|_| Refusal::Unsupported)?;',
        ),
    },
    {
      name: 'shared admission validation changed',
      transform: (text) =>
        text.replace(
          'crate::contracts::validate_admission(&*driver, &options)?;',
          'crate::contracts::validate_session_options(&*driver, &options)?;',
        ),
    },
    {
      name: 'shared admission validation gated to Agentic only',
      transform: (text) =>
        text.replace(
          '        crate::contracts::validate_admission(&*driver, &options)?;',
          '        if options.profile == SessionProfile::Agentic {\n            crate::contracts::validate_admission(&*driver, &options)?;\n        }',
        ),
    },
    {
      name: 'shared admission validation removed',
      transform: (text) =>
        text.replace(
          '        crate::contracts::validate_admission(&*driver, &options)?;\n',
          '',
        ),
    },
    {
      name: 'shared admission validation after driver.open',
      transform: (text) =>
        text
          .replace('        crate::contracts::validate_admission(&*driver, &options)?;\n', '')
          .replace(
            '        Ok(Box::new(BoundedSession::new(session, None).with_auth(',
            '        crate::contracts::validate_admission(&*driver, &options)?;\n        Ok(Box::new(BoundedSession::new(session, None).with_auth(',
          ),
    },
    {
      name: 'DriverId hardcode rejected',
      transform: (text) =>
        text.replace(
          'if !driver.supported_profiles().contains(&profile)',
          'if driver.id() == DriverId::OmpRpc || !driver.supported_profiles().contains(&profile)',
        ),
    },
    {
      name: 'required_capabilities comparison reintroduced',
      transform: (text) =>
        text.replace(
          'let driver = self.driver(&binding.transport)?;',
          'let _ = PureReasoning::required_capabilities();\n        let driver = self.driver(&binding.transport)?;',
        ),
    },
    {
      name: 'profile match reintroduced',
      transform: (text) =>
        text.replace(
          'let (binding, driver) =\n            self.resolve_profile_binding(runtime, options.profile, options.binding.as_deref())?;',
          'match options.profile { _ => {} }\n        let (binding, driver) =\n            self.resolve_profile_binding(runtime, options.profile, options.binding.as_deref())?;',
        ),
    },
  ];
  await Promise.all(
    cases.map(async ({ name, transform }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, 'crates/agents-hub/src/hub.rs', transform);
        assertFailsOn(runDrift(root), 'A2');
      });
    }),
  );
});

test('A2 fails on present but unrecognized structured_shot_support or supports_* overrides', async (t) => {
  const cases = [
    {
      name: 'non-literal structured_shot_support override',
      file: 'crates/agents-hub/src/native/shared/codex.rs',
      transform: (text) =>
        text.replace(
          'fn structured_shot_support(&self) -> StructuredShotSupport {\n        StructuredShotSupport::all(CapabilitySupport::Supported)\n    }',
          'fn structured_shot_support(&self) -> StructuredShotSupport {\n        StructuredShotSupport::default()\n    }',
        ),
      pattern: /unrecognized structured_shot_support/,
    },
    {
      name: 'non-literal supports_model_selection override',
      file: 'crates/agents-hub/src/native/shared/codex.rs',
      transform: (text) =>
        text.replace(
          'fn supports_model_selection(&self) -> bool {\n        true\n    }',
          'fn supports_model_selection(&self) -> bool {\n        cfg!(feature = "codex")\n    }',
        ),
      pattern: /unrecognized supports_model_selection/,
    },
    {
      name: 'non-literal supports_model_provider override',
      file: 'crates/agents-hub/src/native/shared/codex.rs',
      transform: (text) =>
        text.replace(
          'fn supports_model_provider(&self) -> bool {\n        true\n    }',
          'fn supports_model_provider(&self) -> bool {\n        cfg!(feature = "codex")\n    }',
        ),
      pattern: /unrecognized supports_model_provider/,
    },
    {
      name: 'malformed supports_catalog override on a driver with the default',
      file: 'crates/agents-hub/src/native/shared/claude.rs',
      transform: (text) =>
        text.replace(
          '    fn pure_reasoning_support(&self) -> PureReasoningSupport {\n        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)\n    }\n',
          '    fn pure_reasoning_support(&self) -> PureReasoningSupport {\n        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)\n    }\n\n    fn supports_catalog(&self, source: CatalogSource) -> bool {\n        self.declared().streaming\n    }\n',
        ),
      pattern: /unrecognized supports_catalog/,
    },
    {
      name: 'malformed structured_shot_support override on claude',
      file: 'crates/agents-hub/src/native/shared/claude.rs',
      transform: (text) =>
        text.replace(
          '    fn structured_shot_support(&self) -> StructuredShotSupport {\n        StructuredShotSupport::all(CapabilitySupport::Supported)\n    }',
          '    fn structured_shot_support(&self) -> StructuredShotSupport {\n        self.declared().streaming\n    }',
        ),
      pattern: /unrecognized structured_shot_support/,
    },
  ];
  await Promise.all(
    cases.map(async ({ name, file, transform, pattern }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, file, transform);
        const result = runDrift(root);
        assertFailsOn(result, 'A2');
        assert.match(result.stdout, pattern);
      });
    }),
  );
});

test('A2 fails when supports_model_provider declarations drift from docs', async (t) => {
  const cases = [
    {
      name: 'documented provider list drops a driver',
      file: 'docs/supported-harnesses.md',
      transform: (text) =>
        text.replace(
          'supports_model_provider()` (`codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`)',
          'supports_model_provider()` (`codex`, `dsh`, and `pi-rpc`)',
        ),
      pattern: /supports_model_provider list expected/,
    },
    {
      name: 'driver stops supporting model providers',
      file: 'crates/agents-hub/src/native/shared/pi_rpc.rs',
      transform: (text) =>
        text.replace(
          'fn supports_model_provider(&self) -> bool {\n        true\n    }',
          'fn supports_model_provider(&self) -> bool {\n        false\n    }',
        ),
      pattern: /supports_model_provider list expected/,
    },
    {
      name: 'provider support without model selection',
      file: 'crates/agents-hub/src/native/shared/codex.rs',
      transform: (text) =>
        text.replace(
          'fn supports_model_selection(&self) -> bool {\n        true\n    }',
          'fn supports_model_selection(&self) -> bool {\n        false\n    }',
        ),
      pattern: /supports_model_provider requires supports_model_selection/,
    },
  ];
  await Promise.all(
    cases.map(async ({ name, file, transform, pattern }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, file, transform);
        const result = runDrift(root);
        assertFailsOn(result, 'A2');
        assert.match(result.stdout, pattern);
      });
    }),
  );
});

test('A2 accepts harmless formatting in the default supports_catalog body', (t) => {
  const root = makeFixture(t);
  mutate(root, 'crates/agents-hub/src/native/shared/dsh.rs', (text) =>
    text.replace(
      '    fn supports_catalog(&self, source: CatalogSource) -> bool {\n        let _ = source;\n        false\n    }',
      '    fn supports_catalog(&self, source: CatalogSource) -> bool {\n        let /* unused */ _ =\n            source\n        ;\n        false\n    }',
    ),
  );
  const result = runDrift(root);
  assert.equal(result.status, 0, result.stdout + result.stderr);
});

test('A2 fails when supports_catalog recipes drift from the manifest', async (t) => {
  const cases = [
    {
      name: 'codex accepts a different catalog source',
      file: 'crates/agents-hub/src/native/shared/codex.rs',
      transform: (text) =>
        text.replace(
          'matches!(source, CatalogSource::CodexModelList)',
          'matches!(source, CatalogSource::OmpRpcAvailableModels)',
        ),
      pattern: /not accepted by codex supports_catalog/,
    },
    {
      name: 'acp drops an ACP catalog recipe',
      file: 'crates/agents-hub/src/acp/shared/mod.rs',
      transform: (text) =>
        text.replace(
          'CatalogSource::KimiProviderList | CatalogSource::OpencodeModels',
          'CatalogSource::KimiProviderList',
        ),
      pattern: /not accepted by acp supports_catalog/,
    },
    {
      name: 'dsh accepts a different catalog source',
      file: 'crates/agents-hub/src/native/shared/dsh.rs',
      transform: (text) =>
        text.replace(
          '    fn supports_catalog(&self, source: CatalogSource) -> bool {\n        let _ = source;\n        false\n    }',
          '    fn supports_catalog(&self, source: CatalogSource) -> bool {\n        matches!(source, CatalogSource::CodexModelList)\n    }',
        ),
      pattern: /dsh listModels: expected/,
    },
    {
      name: 'manifest catalog source changes',
      file: 'crates/agents-hub/harnesses.json',
      transform: (text) => {
        const manifest = JSON.parse(text);
        manifest.entries.find((entry) => entry.id === 'codex').catalog.source =
          'dsh_driver_profile';
        return `${JSON.stringify(manifest, null, 2)}\n`;
      },
      pattern: /not accepted by codex supports_catalog/,
    },
  ];
  await Promise.all(
    cases.map(async ({ name, file, transform, pattern }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, file, transform);
        const result = runDrift(root);
        assertFailsOn(result, 'A2');
        assert.match(result.stdout, pattern);
      });
    }),
  );
});

test('A2 treats cli_recipe as driver-independent but rejects an unaccepted driver source', async (t) => {
  const cases = [
    {
      name: 'cli_recipe passes on a driver that accepts no catalog source',
      source: 'cli_recipe',
      recipes: [{ args: ['--list-models'], parser: 'flat_model_lines', provider_kind: 'host_managed' }],
      pattern: null,
    },
    {
      name: 'driver source rejected by the binding driver fails',
      source: 'pi_rpc_available_models',
      recipes: [],
      pattern: /not accepted by pi-rpc supports_catalog/,
    },
  ];
  await Promise.all(
    cases.map(async ({ name, source, recipes, pattern }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, 'crates/agents-hub/harnesses.json', (text) => {
          const manifest = JSON.parse(text);
          const pi = manifest.entries.find((entry) => entry.id === 'pi');
          pi.catalog = { binding: 'agentic', source };
          if (recipes.length > 0) pi.catalog.recipes = recipes;
          return `${JSON.stringify(manifest, null, 2)}\n`;
        });
        mutate(root, 'docs/supported-harnesses.md', (text) =>
          text.replace(
            '(`pi-rpc`) | — |',
            '(`pi-rpc`) | `agentic` → `' + source + '` |',
          ),
        );
        const result = runDrift(root);
        if (pattern) {
          assertFailsOn(result, 'A2');
          assert.match(result.stdout, pattern);
        } else {
          assert.equal(result.status, 0, result.stdout + result.stderr);
        }
      });
    }),
  );
});

test('A2 fails when a manifest binding transport drifts from its driver', (t) => {
  const root = makeFixture(t);
  mutate(root, 'crates/agents-hub/harnesses.json', (text) => {
    const manifest = JSON.parse(text);
    const pi = manifest.entries.find((entry) => entry.id === 'pi');
    pi.bindings[0].transport = { acp: { args: ['--mode', 'acp'] } };
    return `${JSON.stringify(manifest, null, 2)}\n`;
  });
  const result = runDrift(root);
  assertFailsOn(result, 'A2');
  assert.match(result.stdout, /pi-rpc: cannot derive transport from harnesses\.json/);
});

test('A2 fails when the omp headless binding or StructuredShot support drifts', async (t) => {
  const cases = [
    {
      name: 'omp structured_shot binding loses headless transport',
      file: 'crates/agents-hub/harnesses.json',
      transform: (text) => {
        const manifest = JSON.parse(text);
        const omp = manifest.entries.find((entry) => entry.id === 'omp');
        omp.bindings.find((binding) => binding.id === 'structured_shot').transport = {
          rpc: { protocol: 'omp-rpc' },
        };
        return `${JSON.stringify(manifest, null, 2)}\n`;
      },
      pattern: /omp-structured-shot: cannot derive transport/,
    },
    {
      name: 'omp StructuredShot matrix transport drifts',
      file: 'docs/supported-harnesses.md',
      transform: (text) =>
        text.replace(
          '| `omp-structured-shot` | `headless` |',
          '| `omp-structured-shot` | `rpc` |',
        ),
      pattern: /omp-structured-shot Transport/,
    },
    {
      name: 'omp StructuredShot support override drifts',
      file: 'crates/agents-hub/src/native/shared/omp_structured_shot.rs',
      transform: (text) =>
        text.replace(
          'StructuredShotSupport::all(CapabilitySupport::Supported)',
          'StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported)',
        ),
      pattern: /omp-structured-shot supported_profiles includes StructuredShot/,
    },
    {
      name: 'StructuredShot table regains a deadline support column',
      file: 'docs/supported-harnesses.md',
      transform: (text) =>
        text.replace(
          '| Feature | output_schema |\n|---|---|\n',
          '| Feature | output_schema | deadline |\n|---|---|---|\n',
        ),
      pattern: /StructuredShot header mismatch/,
    },
  ];
  await Promise.all(
    cases.map(async ({ name, file, transform, pattern }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, file, transform);
        const result = runDrift(root);
        assertFailsOn(result, 'A2');
        assert.match(result.stdout, pattern);
      });
    }),
  );
});

test('A2 fails when profile metadata, StructuredShot or PureReasoning tables drift', async (t) => {
  const cases = [
    {
      name: 'matrix profile column drift',
      file: 'docs/supported-harnesses.md',
      transform: (text) =>
        text.replace(
          '| `codex` | `native_sdk` | yes | yes | yes | yes | yes | yes | no | yes | yes | yes |',
          '| `codex` | `native_sdk` | yes | yes | yes | yes | yes | yes | no | no | yes | yes |',
        ),
    },
    {
      name: 'PureReasoning profile support table cell drift',
      file: 'docs/supported-harnesses.md',
      transform: (text) =>
        text.replace(
          '| `omp-rpc` | supported | supported |\n',
          '| `omp-rpc` | supported | protocol_unsupported |\n',
        ),
    },
    {
      name: 'supported_profiles override changes matrix columns',
      file: 'crates/agents-hub/src/native/shared/codex.rs',
      transform: (text) =>
        text.replace(
          'vec![SessionProfile::Agentic, SessionProfile::StructuredShot]',
          'vec![SessionProfile::Agentic]',
        ),
    },
    {
      name: 'StructuredShot profile support table cell drift',
      file: 'docs/supported-harnesses.md',
      transform: (text) =>
        text.replace(
          '| `codex` | supported |\n',
          '| `codex` | protocol_unsupported |\n',
        ),
    },
    {
      name: 'supported_profiles includes unsupported PureReasoning',
      file: 'crates/agents-hub/src/native/shared/claude.rs',
      transform: (text) =>
        text.replace(
          'vec![SessionProfile::Agentic, SessionProfile::StructuredShot]',
          'vec![SessionProfile::Agentic, SessionProfile::PureReasoning]',
        ),
    },
    {
      name: 'supported_profiles includes unsupported StructuredShot',
      file: 'crates/agents-hub/src/native/shared/dsh.rs',
      transform: (text) =>
        text.replace(
          'vec![SessionProfile::Agentic]',
          'vec![SessionProfile::Agentic, SessionProfile::StructuredShot]',
        ),
    },
    {
      name: 'structured_shot_support override drift',
      file: 'crates/agents-hub/src/native/shared/codex.rs',
      transform: (text) =>
        text.replace(
          'StructuredShotSupport::all(CapabilitySupport::Supported)',
          'StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported)',
        ),
    },
    {
      name: 'unrecognized supported_profiles override',
      file: 'crates/agents-hub/src/native/shared/claude.rs',
      transform: (text) =>
        text.replace(
          'vec![SessionProfile::Agentic, SessionProfile::StructuredShot]',
          'self.profile_list()',
        ),
    },
    {
      name: 'pure_reasoning_support helper drift',
      file: 'crates/agents-hub/src/native/shared/omp_rpc.rs',
      transform: (text) =>
        text.replace(
          'fn pure_reasoning_support() -> PureReasoningSupport {\n    PureReasoningSupport::all(CapabilitySupport::Supported)\n}',
          'fn pure_reasoning_support() -> PureReasoningSupport {\n    PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)\n}',
        ),
    },
    {
      name: 'unrecognized pure_reasoning_support override',
      file: 'crates/agents-hub/src/native/shared/claude.rs',
      transform: (text) =>
        text.replace(
          '    fn pure_reasoning_support(&self) -> PureReasoningSupport {\n        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)\n    }',
          '    fn pure_reasoning_support(&self) -> PureReasoningSupport {\n        PureReasoningSupport::default()\n    }',
        ),
    },
  ];
  await Promise.all(
    cases.map(async ({ name, file, transform }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, file, transform);
        assertFailsOn(runDrift(root), 'A2');
      });
    }),
  );
});

test('A3 fails when MSRV, features or nsh-core drift', async (t) => {
  const cases = [
    {
      name: 'MSRV',
      file: 'Cargo.toml',
      transform: (text) => text.replace(/rust-version\s*=\s*"[^"]+"/, 'rust-version = "1098.0"'),
    },
    {
      name: 'agents-hub features',
      file: 'crates/agents-hub/Cargo.toml',
      transform: (text) => text.replace('pi-rpc = []\n', ''),
    },
    {
      name: 'nsh-core version',
      file: 'crates/agents-hub-nshm/Cargo.toml',
      transform: (text) => text.replace(/nsh-core\s*=\s*"[^"]+"/, 'nsh-core = "1099.0"'),
    },
  ];
  await Promise.all(
    cases.map(async ({ name, file, transform }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, file, transform);
        assertFailsOn(runDrift(root), 'A3');
      });
    }),
  );
});

test('A3 requires explicit MSRV rows when crate manifests diverge', (t) => {
  const root = makeFixture(t);
  const workspaceMsrv = readFileSync(join(root, 'Cargo.toml'), 'utf8').match(
    /rust-version\s*=\s*"([^"]+)"/,
  )[1];
  mutate(root, 'docs/hosts-and-platforms.md', (text) =>
    text.replace(
      /^\| agents-hub MSRV \(rust-version\) \|.*\n\| agents-hub-nshm MSRV \(rust-version\) \|.*$/m,
      `| MSRV (rust-version) | \`${workspaceMsrv}\` |`,
    ),
  );
  mutate(root, 'crates/agents-hub/Cargo.toml', (text) =>
    text.replace(/rust-version\s*=\s*"[^"]+"/, 'rust-version = "1099.9"'),
  );
  const undocumented = runDrift(root);
  assertFailsOn(undocumented, 'A3');
  assert.match(undocumented.stdout, /per-crate MSRVs differ/);

  mutate(root, 'docs/hosts-and-platforms.md', (text) =>
    text.replace(
      /^\| MSRV \(rust-version\) \| `[^`]+` \|$/m,
      `| agents-hub MSRV (rust-version) | \`1099.9\` |\n| agents-hub-nshm MSRV (rust-version) | \`${workspaceMsrv}\` |`,
    ),
  );
  const documented = runDrift(root);
  assert.equal(documented.status, 0, documented.stdout + documented.stderr);
});

test('A3 requires explicit default-feature rows when crate defaults diverge', (t) => {
  const root = makeFixture(t);
  mutate(root, 'docs/hosts-and-platforms.md', (text) =>
    text.replace(/^\| agents-hub-nshm default features \|.*\n/m, ''),
  );
  mutate(root, 'crates/agents-hub-nshm/Cargo.toml', (text) =>
    text.replace('default = []', 'default = ["acp"]'),
  );
  const undocumented = runDrift(root);
  assertFailsOn(undocumented, 'A3');
  assert.match(undocumented.stdout, /per-crate default features differ/);

  mutate(root, 'docs/hosts-and-platforms.md', (text) =>
    text.replace(
      /^(\| agents-hub default features \| .*)$/m,
      '$1\n| agents-hub-nshm default features | `acp` |',
    ),
  );
  const documented = runDrift(root);
  assert.equal(documented.status, 0, documented.stdout + documented.stderr);
});

test('A3 tracks the NSHM all-drivers default contract', (t) => {
  const root = makeFixture(t);
  mutate(root, 'crates/agents-hub-nshm/Cargo.toml', (text) =>
    text.replace('default = []', 'default = ["all-drivers"]'),
  );
  assertFailsOn(runDrift(root), 'A3');
  mutate(root, 'docs/hosts-and-platforms.md', (text) =>
    text.replace(
      /^\| agents-hub-nshm default features \| `none` \|$/m,
      '| agents-hub-nshm default features | `all-drivers` |',
    ),
  );
  const documented = runDrift(root);
  assert.equal(documented.status, 0, documented.stdout + documented.stderr);

  mutate(root, 'docs/hosts-and-platforms.md', (text) =>
    text.replace(/^(\| agents-hub-nshm features \|.*), `all-drivers` \|$/m, '$1 |'),
  );
  assertFailsOn(runDrift(root), 'A3');
});

test('A2 follows manifest driver features and rejects a missing declared row', async (t) => {
  await t.test('removed driver feature accepts the updated matrix', (subtest) => {
    const root = makeFixture(subtest);
    mutate(root, 'crates/agents-hub/Cargo.toml', (text) =>
      text
        .replace('omp-structured-shot = []\n', '')
        .replace(', "omp-structured-shot"', ''),
    );
    mutate(root, 'docs/hosts-and-platforms.md', (text) =>
      text.replace('`omp-rpc`, `omp-structured-shot`, `pi-rpc`', '`omp-rpc`, `pi-rpc`'),
    );
    mutate(root, 'docs/supported-harnesses.md', (text) =>
      text
        .split('\n')
        .filter((line) => !line.startsWith('| `omp-structured-shot` |'))
        .join('\n')
        .replace(
          'supports_model_provider()` (`codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`)',
          'supports_model_provider()` (`codex`, `dsh`, and `pi-rpc`)',
        ),
    );
    const result = runDrift(root);
    assert.equal(result.status, 0, result.stdout + result.stderr);
  });

  await t.test('missing row for a declared driver fails closed', (subtest) => {
    const root = makeFixture(subtest);
    mutate(root, 'docs/supported-harnesses.md', (text) =>
      text
        .split('\n')
        .filter((line) => !line.startsWith('| `pi-rpc` |'))
        .join('\n'),
    );
    assertFailsOn(runDrift(root), 'A2');
  });
});

test('A4 fails when matrix entries drift from the manifest', async (t) => {
  await t.test('missing entry', (subtest) => {
    const root = makeFixture(subtest);
    mutate(root, 'scripts/real-binary-matrix.json', (text) => {
      const matrix = JSON.parse(text);
      matrix.runtimes = matrix.runtimes.filter((runtime) => runtime.entry !== 'claude');
      return `${JSON.stringify(matrix, null, 2)}\n`;
    });
    assertFailsOn(runDrift(root), 'A4');
  });

  await t.test('command mismatch', (subtest) => {
    const root = makeFixture(subtest);
    mutate(root, 'scripts/real-binary-matrix.json', (text) => {
      const matrix = JSON.parse(text);
      const row = matrix.runtimes.find((runtime) => runtime.entry === 'claude');
      row.command = 'claude-old';
      return `${JSON.stringify(matrix, null, 2)}\n`;
    });
    assertFailsOn(runDrift(root), 'A4');
  });

  await t.test('duplicate entry', (subtest) => {
    const root = makeFixture(subtest);
    mutate(root, 'scripts/real-binary-matrix.json', (text) => {
      const matrix = JSON.parse(text);
      matrix.runtimes.push({ ...matrix.runtimes[0] });
      return `${JSON.stringify(matrix, null, 2)}\n`;
    });
    assertFailsOn(runDrift(root), 'A4');
  });
});

test('A5 fails on broken, forbidden, escaping or crate-relative links', async (t) => {
  const cases = [
    {
      name: 'broken local link',
      file: 'README.md',
      suffix: '\n[missing](docs/missing.md)\n',
      pattern: /broken local link/,
    },
    {
      name: 'forbidden .agents target',
      file: 'README.md',
      suffix: '\n[internal](.agents/specs/thing.md)\n',
      pattern: /forbidden link target/,
    },
    {
      name: 'escaping link',
      file: 'README.md',
      suffix: '\n[outside](../../../outside.md)\n',
      pattern: /link escapes repository root/,
    },
    {
      name: 'relative crate README link',
      file: 'crates/agents-hub/README.md',
      suffix: '\n[quickstart](docs/quickstart-rust.md)\n',
      pattern: /relative Markdown link not allowed in crate README/,
    },
    {
      name: 'relative NSHM crate README link',
      file: 'crates/agents-hub-nshm/README.md',
      suffix: '\n[quickstart](docs/quickstart-nshm.md)\n',
      pattern: /relative Markdown link not allowed in crate README/,
    },
    {
      name: 'broken link in example README',
      file: 'examples/mind-viewer-pure-reasoning/README.md',
      suffix: '\n[missing](missing.md)\n',
      pattern: /broken local link/,
    },
    {
      name: 'forbidden link in example README',
      file: 'examples/mind-viewer-pure-reasoning/README.md',
      suffix: '\n[internal](../../.agents/specs/thing.md)\n',
      pattern: /forbidden link target/,
    },
  ];
  await Promise.all(
    cases.map(async ({ name, file, suffix, pattern }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, file, (text) => `${text}${suffix}`);
        const result = runDrift(root);
        assertFailsOn(result, 'A5');
        assert.match(result.stdout, pattern);
      });
    }),
  );
});

test('A5 parses multiline Markdown links with source line numbers', async (t) => {
  const cases = [
    {
      name: 'broken multiline link',
      replacement: 'quickstart-missing.md',
      pattern: /broken local link/,
    },
    {
      name: 'forbidden multiline link',
      replacement: '../.agents/specs/thing.md',
      pattern: /forbidden link target/,
    },
  ];
  await Promise.all(
    cases.map(async ({ name, replacement, pattern }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        const before = readFileSync(join(root, 'docs/supported-harnesses.md'), 'utf8');
        const line = before.slice(0, before.indexOf('[Native Shell')).split('\n').length;
        mutate(root, 'docs/supported-harnesses.md', (text) =>
          text.replace('quickstart-nshm.md', replacement),
        );
        const result = runDrift(root);
        assertFailsOn(result, 'A5');
        assert.match(result.stdout, pattern);
        assert.match(result.stdout, new RegExp(`docs/supported-harnesses\\.md:${line}: `));
      });
    }),
  );
});

test('A5 ignores inline code spans, longer fences, and accepts parenthesized URLs', (t) => {
  const root = makeFixture(t);
  const existing = 'docs/local(1).md';
  writeFileSync(join(root, existing), '# local\n');
  mutate(root, 'README.md', (text) =>
    [
      text,
      '',
      '`[inline code](docs/missing.md)`',
      '',
      '````md',
      '```',
      '[fenced code](docs/missing.md)',
      '```',
      '````',
      '',
      '[parenthesized](docs/local(1).md)',
      '',
    ].join('\n'),
  );
  const result = runDrift(root);
  assert.equal(result.status, 0, result.stdout + result.stderr);
});

test('A6 rejects the workspace version literal and v-prefixed form in public docs', async (t) => {
  const cases = [
    {
      name: 'root README exact literal',
      file: 'README.md',
      suffix: (version) => `\nRelease ${version}.\n`,
    },
    {
      name: 'root README v-prefixed literal',
      file: 'README.md',
      suffix: (version) => `\nTag v${version}.\n`,
    },
    {
      name: 'crate README exact literal',
      file: 'crates/agents-hub/README.md',
      suffix: (version) => `\nRelease ${version}.\n`,
    },
    {
      name: 'crate README v-prefixed literal',
      file: 'crates/agents-hub/README.md',
      suffix: (version) => `\nTag v${version}.\n`,
    },
    {
      name: 'NSHM crate README exact literal',
      file: 'crates/agents-hub-nshm/README.md',
      suffix: (version) => `\nRelease ${version}.\n`,
    },
    {
      name: 'NSHM crate README v-prefixed literal',
      file: 'crates/agents-hub-nshm/README.md',
      suffix: (version) => `\nTag v${version}.\n`,
    },
    {
      name: 'Workbench README exact literal',
      file: 'apps/workbench/README.md',
      suffix: (version) => `\nRelease ${version}.\n`,
    },
    {
      name: 'Workbench README v-prefixed literal',
      file: 'apps/workbench/README.md',
      suffix: (version) => `\nTag v${version}.\n`,
    },
  ];
  await Promise.all(
    cases.map(async ({ name, file, suffix }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        const version = readFileSync(join(root, 'Cargo.toml'), 'utf8').match(
          /\[workspace\.package\][\s\S]*?^version = "([^"]+)"/m,
        )[1];
        mutate(root, file, (text) => `${text}${suffix(version)}`);
        assertFailsOn(runDrift(root), 'A6');
      });
    }),
  );
});

test('A6 ignores dotted extensions around the workspace version', (t) => {
  const root = makeFixture(t);
  const version = readFileSync(join(root, 'Cargo.toml'), 'utf8').match(
    /\[workspace\.package\][\s\S]*?^version = "([^"]+)"/m,
  )[1];
  mutate(root, 'README.md', (text) => `${text}\nBuild 1.${version}.\nPatch ${version}.1.\n`);
  const result = runDrift(root);
  assert.equal(result.status, 0, result.stdout + result.stderr);
});

test('A6 fails on internal-path or issue-id references in public docs', async (t) => {
  const cases = [
    {
      name: '.agents reference',
      file: 'docs/quickstart-rust.md',
      suffix: '\nInternal notes: .agents/specs/thing.md\n',
    },
    {
      name: '.mstar reference',
      file: 'docs/hosts-and-platforms.md',
      suffix: '\nPlan: .mstar/plans/example.md\n',
    },
    {
      name: 'issue-shaped id',
      file: 'README.md',
      suffix: '\nTracking I-000123.\n',
    },
    {
      name: 'example README issue id',
      file: 'examples/mind-viewer-pure-reasoning/README.md',
      suffix: '\nWaiver I-123456.\n',
    },
  ];
  await Promise.all(
    cases.map(async ({ name, file, suffix }) => {
      await t.test(name, (subtest) => {
        const root = makeFixture(subtest);
        mutate(root, file, (text) => `${text}${suffix}`);
        assertFailsOn(runDrift(root), 'A6');
      });
    }),
  );
});
