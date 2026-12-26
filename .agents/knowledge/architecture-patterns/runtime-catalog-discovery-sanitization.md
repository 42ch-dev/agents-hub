---
module: agents-hub
date: 2026-12-17
last_updated: 2026-12-27
problem_type: architecture_pattern
category: architecture-patterns
severity: high
applies_when:
  - adding or changing runtime provider/model catalog discovery
  - crossing a trust boundary with runtime-reported URLs, provider ids, or model ids
  - testing a runtime catalog read that uses configured profiles or HOME
tags:
  - model-catalog
  - sanitization
  - home-isolation
  - nshm
  - codex
  - omp-rpc
---

# Sanitize runtime-reported catalog values and isolate HOME in tests

## Context

Each harness reports its available Provider and Model catalog differently: Codex app-server reads provider IDs from `modelProvider/list` and pages models through `model/list`, falling back to `config/read` on JSON-RPC `-32601`; omp RPC returns `get_available_models`; `pi 1.10.0` RPC exposes `get_available_models`, which the `pi-rpc` driver consumes through `pi_rpc_available_models` (with `--list-models` `recipes` fallback) to return a customizable catalog; ACP hosts expose `kimi provider list --json` or `opencode models`; DSH exposes a default-destination catalog through `dsh --profile sdk --dump-config` (`dsh_dump_config`, `default_only` tier); and the Claude SDK exposes no headless listing call. Runtime-reported URLs and identifiers can contain query/fragment credentials, userinfo, host-like paths, or key-shaped model IDs, and production reads of configured catalogs need the user's ambient `HOME` while tests must stay isolated.

## Guidance

- Treat every runtime-reported field (`provider.id`, `model_id`, `api`, `base_url`) as untrusted input. Apply a strict allow policy at the adapter and repeat the filter when converting to opaque views:
  - URLs: allow only `http`/`https` with a valid host and valid port; retain a valid gateway path and query instead of dropping them silently (gateway path segments such as `auth`, `token`, `key`, and percent-encoded model path segments such as `gemini%3Astream` are kept); reject userinfo (`@`), fragment (`#`), non-http schemes (`file:`, etc.), backslashes, traversal segments, whitespace/control characters, sensitive query keys (`sig`/`key`/`token`/`secret`/`auth`/`password` etc.), empty or oversized query values, credential prefixes such as `sk-`/`ghp_`/`AKIA`/`eyJ`, and long unbroken alphanumeric runs.
  - Names/IDs: reject blank/whitespace/control/delimiter values, leading/trailing slashes, traversal, `://`, credential prefixes (`sk-`/`sk-proj-`/`ghp_`/`AKIA`/`AIza`/`eyJ`), and long unbroken high-entropy alphanumeric strings; accept model IDs up to 256 bytes and descriptions up to 512 bytes, and do not reject ordinary words such as `auth`/`token`/`key` in path segments by themselves.
  - Preserve ordinary safe values such as namespaced model IDs (`openai/gpt-5`) and versioned endpoints (`/v1`, `/api/v1`).
- Use only headless protocol calls or structured driver data; never PTY/TUI/OSC scraping and never send a prompt or billing request to discover a catalog. When no stable headless interface exists, return honest `UNSUPPORTED`.
- Production catalog reads use the runtime's configured catalog with the ambient `HOME` (no configured-file mutation and no synthetic `models.yml`); `omp-rpc` catalog reads use a private temporary working directory with an offline `--config` overlay, and ACP CLI reads use a temporary working directory. Tests isolate `HOME` per child through a test-only driver wrapper or development crate (never process-global environment mutation) and use fixture peers. A real CLI may create its own runtime cache/log/daemon files under `HOME`; configured files must stay byte-identical.
- Bound pagination (`next_cursor`) with a page cap, repeated-cursor guard, and enclosing timeout; expose only opaque provider/model fields and never carry credentials, keys, headers, or host paths.

## Why This Matters

A catalog is data flowing from a runtime to a UI or other consumer; forwarding it verbatim turns a configured gateway or model ID into a credential/path disclosure path even without a prompt. Isolated per-child HOME plus fixture peers keeps tests deterministic and zero-credential, while allowing production to read the user's real configured catalog.

## When to Apply

- Implementing `Driver::list_models` or a runtime catalog adapter.
- Adding an opaque NSHM/UI view of runtime-reported catalogs.
- Reviewing catalog discovery for security, privacy, or test isolation.

## Examples

### Before

```rust
let catalog = runtime_models.into_iter().map(|entry| ModelInfo {
    model_id: entry.id,
    api: Some(entry.api),
    base_url: Some(entry.base_url),
}).collect();
```

### After

```rust
let catalog = runtime_models
    .into_iter()
    .filter(|entry| {
        safe_catalog_name(&entry.provider)
            && safe_catalog_model_id(&entry.id)
            && safe_catalog_name(&entry.api)
            && safe_catalog_base_url(&entry.base_url)
    })
    .map(|entry| ModelInfo {
        model_id: entry.id,
        api: Some(entry.api),
        base_url: Some(entry.base_url),
    })
    .collect();
```

Consumers cross the single documented boundary `ModelCatalog::sanitized`; the `safe_catalog_*` helpers stay crate-private in the kernel rather than published API.
