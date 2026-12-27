# ADR: Layered model discovery and host-managed providers

Status: implemented — a catalog now names the harness it belongs to and says whether each provider is real or account-managed, a refused model listing names one of four catalog tiers with a closed reason, and read-only CLI listing recipes are manifest data that the hub runs itself instead of a closed driver-owned vocabulary

Date: 2026-12-24

Superseded by: the pragmatic catalog-sanitizer relaxation portion of `2026-12-27-v050-orchestration-kernel.md` (gateway path segments, percent-encoded model IDs, and model-ID/description length handling). This record's layered discovery, provider-kind, catalog-tier/reason and single-sanitizer-boundary rules remain in force.

Supersedes: the closed four-recipe `CatalogSource`, the driver-only catalog routing and the "ACP, Claude, PiRpc and DSH return `UNSUPPORTED`" statements of `2026-12-17-runtime-catalog-and-honest-adaptation.md`, and the `{ binding, source }`-only catalog binding with the "catalog routing by host binding only" rule of `2026-12-20-multi-profile-host-bindings.md`. Their transport-identity, profile-binding, adaptation-status and single `ModelCatalog::sanitized` boundary rules remain in force.

## Problem

1. **A catalog did not say whose it was, and a flat list had no honest shape.**
   `ModelCatalog` carried `providers`, `source`, `customizable` and
   `readonly_reason`. Nothing named the harness, and `ProviderInfo { id, models }`
   had one shape for every host. An account-managed CLI such as `cursor-agent`,
   `qodercli` or `agy` prints a flat model list with no upstream provider id, so
   the only way to fit it into the record was a provider whose id is the harness
   id. That makes `harness_id` and `Provider` the same kind of value, and a
   consumer cannot tell a real multi-provider host (`codex`, `omp`, `pi`,
   `opencode`, `kimi`, `dsh`) from a host that manages one account.

2. **One refusal hid five different facts.** `AgentsHub::list_models` returned a
   bare `UNSUPPORTED` — message `capability not supported` — when an entry
   declares no recipe, when no driver serves the recipe's binding, when the
   driver does not accept the source, and when the protocol has no listing at
   all. It said nothing about a protocol that advertises models only inside an
   open session. `Adaptation` exposed `catalog_available: bool` and
   `catalog_source`, which cannot express "default destination only" or "open a
   session and ask it".

3. **The recipe vocabulary was closed and driver-owned.** `CatalogSource` had
   four variants. `catalog::cli`, the only read-only CLI runner, compiled behind
   `#[cfg(feature = "acp")]` and only `AcpDriver` called it, so `kimi` and
   `opencode` lost their catalogs in a build without `acp`, and every new CLI
   needed an enum variant plus driver code. One entry declared at most one
   catalog binding, so a host could not fall back from a driver recipe to a CLI
   listing.

4. **Metadata was dropped at the parse step.** A model reached the consumer as
   `model_id`, `api` and `base_url`. The display name, description, default
   flags, context window, output limit, capabilities, input modalities and
   reasoning efforts that a runtime reports were discarded.

5. **The sanitizer discarded valid models and hid the count.** An unusable
   optional `api` or `base_url` removed the whole model although `model_id` was
   valid, and nothing reported how many entries were removed.
   `safe_catalog_name` rejected `gpt-token` and any lowercase run of 32 or more
   alphanumerics as a provider name while `safe_catalog_model_id` accepted the
   same strings, so a gateway named for what it proxies was refused.

6. **Provider records can carry a credential key.** `kimi provider list --json`
   places `apiKey` and `oauth` keys next to `baseUrl` and `type` in each
   provider entry. With more metadata crossing the boundary, "a parser reads
   named keys and never forwards a record" has to be part of the contract.

`SessionOptions::default_cwd()` was a second public spelling of
`SessionOptions::new(PathBuf::new())` with no production caller.

## Decision

**1. A harness id is never a provider.** `harness_id` identifies the harness
entry a catalog belongs to. `AgentsHub::list_models` copies it from
`VerifiedRuntime::entry_id`, the same value `RuntimeView.entry` carries. It is
never compared with, derived from or substituted for a provider id. A provider
is what the harness itself reports as serving a model. An account-managed flat
list is one provider with `ProviderKind::HostManaged` and the constant id
`ProviderInfo::HOST_MANAGED_ID == "host_managed"`; no other provider takes that
id, and no provider takes the harness id as a stand-in for a missing provider.
`ProviderKind`, not a string comparison, is what consumers branch on.

**2. Catalog records.** The three records stay `#[non_exhaustive]`. Every added
field has a default, a `with_*` builder and `#[serde(default)]`, and every
existing constructor keeps its signature. Existing fields keep their order and
new fields are appended.

```rust
#[non_exhaustive] pub enum ProviderKind { Real, HostManaged } // "real" | "host_managed", Default = Real

#[non_exhaustive]
pub struct ProviderInfo {
    pub id: String,
    pub models: Vec<ModelInfo>,
    pub kind: ProviderKind,          // default Real
    pub display_name: Option<String>,
    pub provider_type: Option<String>,
    pub base_url: Option<String>,
    pub is_default: bool,            // default false
    pub can_edit: bool,              // default false
}

#[non_exhaustive]
pub struct ModelInfo {
    pub model_id: String,
    pub api: Option<String>,
    pub base_url: Option<String>,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub is_default: bool,            // default false
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub capabilities: Vec<String>,
    pub input_modalities: Vec<String>,
    pub reasoning_efforts: Vec<String>,
    pub default_reasoning_effort: Option<String>,
    pub service_tiers: Vec<String>,
    pub upgrade: Option<String>,
}

#[non_exhaustive]
pub struct ModelCatalog {
    pub providers: Vec<ProviderInfo>,
    pub source: CatalogSource,
    pub customizable: bool,
    pub readonly_reason: Option<String>,
    pub harness_id: String,          // default "", overwritten by AgentsHub::list_models
    pub default_provider: Option<String>,
    pub default_model: Option<String>,
    pub dropped_count: usize,        // default 0
}
```

Constructors: `ProviderInfo::new(id, models)` yields a `Real` provider and
`ProviderInfo::host_managed(models)` the account-managed one. `ModelInfo::new(model_id, api, base_url)`,
`ModelCatalog::new(providers, source, customizable, readonly_reason)`,
`ModelCatalog::readonly(source, providers, reason)` and
`ModelCatalog::customizable(source, providers)` are unchanged. The `ModelCatalog`
constructors set `can_edit` on every provider to the catalog's `customizable`
value; a `HostManaged` provider always stays `can_edit == false` and
`is_default == false`. Builders follow the `with_*` convention: `with_kind`,
`with_display_name`, `with_provider_type`, `with_base_url`, `with_is_default`,
`with_can_edit` on `ProviderInfo`; `with_display_name`, `with_description`,
`with_is_default`, `with_context_window`, `with_max_output_tokens`,
`with_capabilities`, `with_input_modalities`, `with_reasoning_efforts`,
`with_default_reasoning_effort`, `with_service_tiers`, `with_upgrade` on
`ModelInfo`; `with_harness_id`, `with_default_provider`, `with_default_model`,
`with_dropped_count` on `ModelCatalog`.

`default_provider` and `default_model` name the runtime's default destination.
A driver marks defaults with `is_default`; the sanitizer completes the two
catalog fields from those flags (section 7). `service_tiers` and `upgrade` carry
the codex service-tier list and upgrade target beside the general fields.

`readonly_reason` gains `HOST_MANAGED_DESTINATION = "host_managed_destination"`
beside `RUNTIME_MANAGED_DESTINATION`.

The NSHM views mirror every field in camelCase (`Option<T>` is an optional
`T | null`) and keep their constructor signatures:

| View | Added property | Type |
|---|---|---|
| `ProviderView` | `kind` | `ProviderKind` |
| | `displayName`, `providerType`, `baseUrl` | `string \| null` |
| | `isDefault`, `canEdit` | `boolean` |
| `ModelView` | `displayName`, `description` | `string \| null` |
| | `isDefault` | `boolean` |
| | `contextWindow`, `maxOutputTokens` | `number \| null` |
| | `capabilities`, `inputModalities`, `reasoningEfforts`, `serviceTiers` | `string[]` |
| | `defaultReasoningEffort`, `upgrade` | `string \| null` |
| `ModelCatalogView` | `harnessId` | `string` |
| | `defaultProvider`, `defaultModel` | `string \| null` |
| | `droppedCount` | `number` |
| `AdaptationView` | `catalogTier` | `CatalogTier` |
| | `catalogReason` | `CatalogReason \| null` |

`ProviderKind`, `CatalogTier` and `CatalogReason` are exported NSHM enums in the
style of `HostAuthStatus`: `#[non_exhaustive]`, snake_case values, an unknown
upstream variant mapping to `Real`, `Unavailable` and `NoRecipe` respectively.

**3. Four catalog tiers.** Two closed enums in `contracts.rs` describe what a
host can list, and `Adaptation` carries them without spawning anything:

```rust
#[non_exhaustive] pub enum CatalogTier    { Catalog, DefaultOnly, SessionAdvertised, Unavailable }
#[non_exhaustive] pub enum CatalogReason  { NoRecipe, DriverNotRegistered, SourceUnsupported, RuntimeUnverified, ProtocolHasNoListing }
```

Both are `Copy`, serialize in snake_case, expose `ALL` and `as_str()`, and
re-export from the crate root. `Adaptation` gains `catalog_tier: CatalogTier`
and `catalog_reason: Option<CatalogReason>`. `Adaptation::new` keeps its seven
parameters and derives `catalog_tier` from `catalog_available`;
`with_catalog_tier(tier, reason)` sets both. `catalog_available` stays equal to
`catalog_tier == Catalog`, and `catalog_source` is `Some(source)` exactly when
the tier is `Catalog` or `DefaultOnly`. `Adaptation::new` clears `catalog_source`
when `!catalog_available`, and `with_catalog_tier` clears it when the new tier
is neither `Catalog` nor `DefaultOnly`.

`Driver` gains two default methods that state a protocol fact the manifest
cannot: `advertises_session_models(&self) -> bool` (sessions publish a model
list after open or resume) and `protocol_has_no_listing(&self) -> bool` (the
protocol has no listing, headless or in-session). Both default to `false`.

`classify` resolves the tier in first-match order:

| # | Condition | `catalog_tier` | `catalog_reason` |
|---|---|---|---|
| 1 | the entry is not `Discovered::Verified` | `Unavailable` | `RuntimeUnverified` |
| 2 | a `CatalogBinding` is declared with a CLI source (`KimiProviderList`, `OpencodeModels`, `CliRecipe`) | `Catalog` | `None` |
| 3 | a binding is declared with a driver source and the serving driver accepts it, or `recipes` is non-empty | `Catalog`, or `DefaultOnly` when the accepted source is `DshDumpConfig` | `None` |
| 4 | a binding is declared with a driver source, `recipes` is empty and no driver serves its binding | `Unavailable` | `DriverNotRegistered` |
| 5 | a binding is declared with a driver source, `recipes` is empty and the driver rejects the source | `Unavailable` | `SourceUnsupported` |
| 6 | no binding is declared and a registered driver of the entry advertises session models | `SessionAdvertised` | `NoRecipe` |
| 7 | no binding is declared and a registered driver of the entry has no listing | `Unavailable` | `ProtocolHasNoListing` |
| 8 | anything else | `Unavailable` | `NoRecipe` |

A `list_models` refusal for a host without a readable catalog keeps the code
`UNSUPPORTED` and uses one constant message shape:
`model catalog is <catalog_tier> (<catalog_reason>)`, with both values from
`as_str()` — for example `model catalog is session_advertised (no_recipe)`.
The message names the tier and the reason and nothing else: no path, argv,
stderr, environment value or credential. `runtime_unverified` appears only on
`Adaptation`, because `list_models` needs a handle that only a verified runtime
holds. Every other `list_models` failure keeps the refusal code and the
sanitized message its driver or the runner already produces.

**4. One routing and sanitizing boundary.** `AgentsHub::list_models(runtime)`
keeps its `Result<ModelCatalog, Refused>` signature and resolves in this order:

1. An unregistered handle returns `UNKNOWN_RUNTIME`.
2. No `catalog_binding()` returns the tier refusal from rows 6–8.
3. A CLI source runs the manifest recipes through the hub (section 5) without
   consulting a driver. The binding's driver is irrelevant to a CLI recipe, so
   one recipe serves every binding of the entry.
4. A driver source resolves the driver of `catalog.binding`'s transport. A
   registered driver that accepts the source supplies the catalog through
   `Driver::list_models`. A missing driver, a driver that rejects the source, or
   an `Unsupported` refusal from the driver falls through to `recipes` when the
   binding declares any, and otherwise returns the tier refusal from rows 4–5.
   Any other driver refusal (`HOST_AUTH_UNAVAILABLE`, `TIMEOUT`,
   `PROTOCOL_ERROR`, `PROBE_FAILED`, reclaim failures) is returned as it is and
   never falls back: an unavailable login or a broken protocol is not a reason to
   spawn a second process.
5. The returned catalog gets `harness_id = entry_id`, then `sanitized()`.

`ModelCatalog.source` names what actually produced the catalog: the declared
source, or `CliRecipe` when a fallback recipe answered. `ModelCatalog::sanitized()`
is the single sanitize authority: drivers sanitize their catalogs at their own
boundary through it (including the built-in CLI recipes), so a direct
`Driver::list_models` call returns a truthful `dropped_count`. `AgentsHub::list_models`
sets `harness_id` and calls `sanitized()` again; sanitization is idempotent and
preserves an existing count.

**5. Declarative CLI recipes.** `CatalogBinding` gains one field and `manifest.rs`
gains two types:

```rust
#[non_exhaustive]
pub struct CatalogBinding {
    pub binding: String,
    pub source: CatalogSource,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipes: Vec<CliRecipe>,
}

#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub struct CliRecipe {
    pub args: Vec<String>,                    // appended to the verified executable
    pub parser: CatalogParser,
    #[serde(default)] pub provider_kind: ProviderKind,                 // default Real
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth_error_markers: Vec<String>,      // empty: stderr stays unread
}

#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CatalogParser { JsonProviderModels, LinesSlash, FlatModelLines, TsvModelDisplay, DashModelDisplay, PiListModels }
```

`CatalogBinding::new(binding, source)` is unchanged and `with_recipes(recipes)`
is the builder. `CliRecipe` and `CatalogParser` are re-exported from the crate
root beside `CatalogBinding`. `VerifiedCatalogBinding` copies `recipes` when
`VerifiedRuntime::verify` runs, so `verify`, discovery and `Entry::over` keep
their signatures and an override replaces a catalog as a whole, recipes included.

`recipes` is an ordered list tried in order; the first recipe that returns
at least one provider wins, an empty provider list falls through to the next
recipe, and when every recipe fails the last refusal is returned (or a
`PROTOCOL_ERROR` when every recipe returned an empty provider list). Its
meaning depends on the source:

| `source` | `recipes` empty | `recipes` non-empty |
|---|---|---|
| `kimi_provider_list`, `opencode_models` | the built-in recipe of that source | rejected |
| `cli_recipe` | rejected | the recipes |
| `codex_model_list`, `omp_rpc_available_models`, `pi_rpc_available_models`, `dsh_dump_config` | driver only | fallback when the driver path is unsupported |

The built-in recipes of `kimi_provider_list` (`provider list --json`, parser
`json_provider_models`) and `opencode_models` (`models`, parser `lines_slash`)
remain the single source of those two recipes; the built-in manifest does not
repeat them.

`Manifest::validate` rejects, with `ManifestError::InvalidCatalogRecipe { entry, reason }`:
a `cli_recipe` source without recipes; recipes beside `kimi_provider_list` or
`opencode_models`; an empty `args` or an arg that is empty, longer than 128
bytes or contains a control character; a marker that is empty, longer than 64
bytes or contains a control character; `flat_model_lines`, `tsv_model_display`
or `dash_model_display` with a `provider_kind` other than `HostManaged`, because
their output names no provider; and `json_provider_models`, `lines_slash` or
`pi_list_models` with a `provider_kind` other than `Real`. The second pair makes
"never fake a provider" a manifest rule. The manifest schema version stays `2`
because every addition is optional.

The built-in `harnesses.json` declares the three `cli_recipe` hosts (the
unchanged `display_name`, `command`, `aliases` and `bindings` of each entry are
omitted):

```json
{ "id": "cursor-agent", "catalog": { "binding": "agentic", "source": "cli_recipe", "recipes": [
  { "args": ["models"], "parser": "dash_model_display", "provider_kind": "host_managed",
    "auth_error_markers": ["not logged in", "not authenticated", "authentication required"] } ] } }
{ "id": "qodercli", "catalog": { "binding": "agentic", "source": "cli_recipe", "recipes": [
  { "args": ["--list-models"], "parser": "flat_model_lines", "provider_kind": "host_managed",
    "auth_error_markers": ["not logged in", "not authenticated", "authentication required"] } ] } }
{ "id": "agy", "catalog": { "binding": "agentic", "source": "cli_recipe", "recipes": [
  { "args": ["models"], "parser": "tsv_model_display", "provider_kind": "host_managed",
    "auth_error_markers": ["not logged in", "not authenticated", "authentication required"] } ] } }
```

The `pi` (`pi_rpc_available_models` with `--list-models` `pi_list_models` `recipes`
fallback) and `dsh` (`dsh_dump_config`) catalog entries are declared in the
built-in `harnesses.json`: `PiRpcDriver` and `DshDriver` accept their sources
through `supports_catalog` and serve `list_models`.

The `auth_error_markers` values on the three `host_managed` recipes are a
provisional set: none of the three CLIs was observed failing to sign in; the
built-in `kimi` and `opencode` recipes use the standard marker set
unconditionally. The three `host_managed` recipes are read-only
and produce `ModelCatalog::readonly(CatalogSource::CliRecipe, providers, readonly_reason::HOST_MANAGED_DESTINATION)`;
`Real` recipes produce `ModelCatalog::customizable`. `kilo`, `kiro-cli` and
`goose` declare no recipe until their real output is verified; the schema
accepts one without a code change.

Each parser turns bounded stdout into providers. Structurally malformed content
— content with no recognizable header or shape — is `PROTOCOL_ERROR`, while
structurally recognizable entries rejected by the safety filters may yield an
empty provider list that the recipe runner treats as fall-through (pinned for
unsafe-only opencode output in the `catalog/cli.rs` tests).

| Parser | Input shape | Providers |
|---|---|---|
| `json_provider_models` | JSON object with `providers` and `models` maps | one `Real` provider per `models[*].provider` |
| `lines_slash` | one `provider/model` or `provider/vendor/model` per line | one `Real` provider per first segment; `model_id` is the whole line |
| `flat_model_lines` | one model id per non-blank line | one `HostManaged` provider; no display name, no default |
| `tsv_model_display` | `<id><TAB><display name>` per line | one `HostManaged` provider; `display_name` is the rest of the line |
| `dash_model_display` | `<id> - <display name> [(current, default)]` per line, plus a free-text heading line | one `HostManaged` provider; a marker group counts only when every comma-separated word is `current` or `default`; `current` and `default` each set `is_default` |
| `pi_list_models` | a column-aligned table whose header starts `provider  model  context  max-out  thinking  images` | one `Real` provider per provider column value; `context` → `context_window` and `max-out` → `max_output_tokens` as printed (`200K` is `200000`); `thinking` `yes` adds `reasoning` to `capabilities`; `images` `yes` adds `image` to `input_modalities` |

`json_provider_models` reads named keys only. From a provider entry it reads
`baseUrl` (`base_url`) and `type` (`provider_type`); from a model entry it reads
`provider`, `model` (`model_id`), `displayName`, `maxContextSize`
(`context_window`), `capabilities`, `supportEfforts` (`reasoning_efforts`) and
`defaultEffort` (`default_reasoning_effort`). It never reads `apiKey`, `oauth`
or any other key, and never copies a record through. `parse_kimi` and
`parse_opencode` stay as the `json_provider_models` and `lines_slash` entry
points with the same signatures, and `list_kimi` and `list_opencode` stay as the
hub's entry points for the two built-in recipes.

`catalog::cli` compiles unconditionally: `catalog/mod.rs` drops
`#[cfg(feature = "acp")]` from the module and the feature conditions on
`CatalogCwd` and its imports. The runner keeps its bounds and reclaim contract:
a fresh private `CatalogCwd` working directory, the inherited caller
environment with no `env_clear()` and no allowlist, `stdin` null, a 30 s
deadline (`AGENTS_HUB_CATALOG_CLI_BUDGET_MS` injects a shorter test budget), a
2 s wait after reclaim, at most 4 MiB of stdout, a `ReclaimProof` on
every exit path, and a failed proof taking precedence while keeping the primary
refusal as its cause. The 4 MiB stdout cap applies to every recipe; the
4096-line cap is parser-specific for the line-oriented parsers, and
`json_provider_models` has only the byte cap.

stderr is read when a recipe declares `auth_error_markers`, and then piped and
drained to at most 64 KiB. The built-in `kimi` and `opencode` recipes always
supply the standard marker set (`not logged in`, `not authenticated`,
`authentication required`), so their stderr auth check is unconditional; other
recipes read stderr only when they declare markers. It exists only to classify
one failure: when the process exits unsuccessfully and the lowercased tail
contains any marker as a substring, the refusal is `HOST_AUTH_UNAVAILABLE` with
the constant message `catalog host authentication is unavailable` and
`source: None`. The tail is never stored, logged or copied into a `Refused`,
and the classification changes only that refusal: it does not write
`HostAuthStatus`, which stays orthogonal to catalog support.

**6. Session-advertised models.** `Session` gains two default methods for
protocols that publish models only after a session exists:

```rust
async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> { Ok(Vec::new()) }
async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> { Ok(None) }
```

The defaults are the honest answer for a protocol with no in-session listing.
`hub::BoundedSession` forwards both to the session it wraps. Returned models
pass the same model-level sanitizer as a catalog (`sanitize_model`): an unsafe
`model_id` is dropped and unsafe optional fields are cleared. The NSHM `Session` class exposes
`advertisedModels(): Promise<ModelView[]>` and
`currentModel(): Promise<ModelView | null>` with the disposal check of its other
methods.

**7. Sanitizer.** `sanitize_catalog` is still the single boundary and keeps its
signature. It now treats an entry and its optional fields differently:

| Value | Result |
|---|---|
| provider `id` failing `safe_catalog_name` | the provider and its models are removed; each counts |
| `model_id` failing `safe_catalog_model_id` | the model is removed; it counts |
| optional `api` or `base_url` failing its check | the field becomes `None`; the model stays and nothing counts |
| `display_name` or `description` failing `safe_catalog_text` | the field becomes `None` |
| an element of `capabilities`, `input_modalities`, `reasoning_efforts`, `service_tiers`, or `provider_type`, `default_reasoning_effort`, `upgrade` failing `safe_catalog_name` | that element or field is dropped |
| a provider with `kind == HostManaged` whose `id` is not `host_managed`, or a `Real` provider whose `id` is `host_managed` | the provider and its models are removed; each counts |
| a provider left with no models | the provider is removed; it counts |

`dropped_count` accumulates removed providers and models and never names them.
`safe_catalog_text` is a crate-private check for free text: non-empty, at most
512 bytes, no control or Unicode format character, no `://`, no userinfo, no
host-path pattern, no credential label, word or prefix, and no high-entropy
alphanumeric run; each whitespace token, trimmed of surrounding punctuation,
must also avoid userinfo and credential prefixes. Slashes embedded in ordinary
text such as `GPT-4o/mini`, `Claude 3.5 / Sonnet`, `中文/英文` or `openai/gpt-5`
are allowed. It rejects `\`, `$HOME/`/`${HOME}/`, `..` path segments (`../`,
`/../`, trailing `/..`), tokens starting with `/`, `~/`, `../` or `./`, drive
letters (`C:`, `C:/`), and a slash that starts a path-like segment at the start
of the string, after whitespace or `~`, or after a non-alphanumeric character
other than `.`, `_`, `-`, `/` or `:`.

At the end of a pass the sanitizer completes and repairs the defaults: a
`default_provider` or `default_model` that names a removed entry becomes `None`;
a missing `default_provider` becomes the first `Real` provider with
`is_default`, and a missing `default_model` becomes the first model with
`is_default`. A `HostManaged` provider never supplies `default_provider`.

`safe_catalog_name` and `safe_catalog_authority` now use one credential rule,
the one `safe_catalog_model_id` already used: a credential prefix
(`sk-proj-`, `sk-ant-`, or any `sk-` form whose segment is at least 20 bytes;
`ghp_`, `AKIA`, `ASIA`, `AIza`, `ya29.`, `eyJ`, Slack and GitHub token
prefixes),
a credential word or pair (`apikey`, `accesstoken`, `api key`, `access token`,
`auth key`, `secret`, `password`, `credential`, `bearer`, `authorization`), a
compact form that is exactly `token`, `auth` or `key` (`to-ken`, `pass.word`,
`be-arer` included), or a high-entropy run — 48 or more alphanumerics of any
case, or 32 or more that mix upper case, lower case and digits. A word that is
part of a longer name (`gpt-token`, `auth0-model`, `keygen`,
`my-auth-gateway`) and a lowercase-only run of 32–47 alphanumerics pass.
`safe_catalog_model_id` uses the same non-strict credential rule plus its
userinfo and `/` segment checks (each segment, and each `:`/`@` part inside it,
must pass `catalog_credential_like`), not `catalog_strict_credential_like`:
`gpt-token` passes as a model id. The path and query rules of
`safe_catalog_base_url` keep `catalog_strict_credential_like` (path segments
apply the credential prefix and strict credential-word checks, query values
apply `catalog_strict_credential_like`): an authority or path segment equal to
`token`, `auth` or `key`, userinfo, a credential-shaped query value and the
sensitive query keys (`sig`, `key`, `apikey`, `token`, `accesstoken`,
`authtoken`, `secret`, `auth`, `authorization`, `password`, `passwd`,
`credential`, `credentials`) are still refused.

**8. Source vocabulary.** `CatalogSource` keeps its four variants and literals
and gains three:

```rust
PiRpcAvailableModels, // "pi_rpc_available_models"
DshDumpConfig,        // "dsh_dump_config"
CliRecipe,            // "cli_recipe"
```

`is_cli(&self) -> bool` is true for `KimiProviderList`, `OpencodeModels` and
`CliRecipe`. `tier(&self) -> CatalogTier` returns `DefaultOnly` for
`DshDumpConfig` and `Catalog` for every other variant. `DshDumpConfig` yields
the `agent-default-model` `(provider, model)` pair of the host's dumped
configuration as one `Real` provider with one `is_default` model. Drivers accept
the two new driver sources through `supports_catalog` as before; until a driver
accepts one, its host classifies as `Unavailable` / `SourceUnsupported`.

**9. Compatibility.** This change ships as a minor release whose number the
workspace `Cargo.toml` owns; no manifest version is bumped here. Nothing else
in the public surface breaks, and one item is removed on purpose.

Kept compatible:

- Every existing constructor signature, and every old JSON and manifest input.
  A `ModelInfo`, `ProviderInfo` or `ModelCatalog` without the new fields, a
  `CatalogBinding` without `recipes`, and the four existing `CatalogSource`
  literals deserialize exactly as before.
- `CatalogSource`, `CatalogTier`, `CatalogReason`, `ProviderKind`,
  `CatalogParser` and `ManifestError` are `#[non_exhaustive]`, so new variants
  and the new `InvalidCatalogRecipe` variant are additive.
- `Driver` and `Session` gain default methods only, `Adaptation::new` and
  `CatalogBinding::new` keep their parameters, and `VerifiedRuntime::verify`
  keeps its four.
- `list_models` keeps its signature and its `UNSUPPORTED` code; only the
  message of a catalog-less host changes. NSHM view constructors keep their
  signatures; the added properties are additive for JavaScript callers.

Intentional breaking changes:

- `SessionOptions::default_cwd()` is removed. `Default for SessionOptions`
  calls `Self::new(PathBuf::new())`; callers construct the same value with
  `SessionOptions::default()`.

Observable changes that break no API: a catalog-less `list_models` message now
carries the tier and reason; `catalog_source` is `Some` for a `DefaultOnly`
host; `cursor-agent`, `qodercli` and `agy` declare hub-executed `cli_recipe`
catalogs and classify as `Catalog` with no reason even without a driver;
`dsh` binds `dsh_dump_config` (`default_only` tier, `catalog_source = Some("dsh_dump_config")`)
and `pi` binds `pi_rpc_available_models` (`catalog` tier, with `--list-models`
`pi_list_models` `recipes` fallback), and both bound drivers accept their
sources; a model with an unusable optional
field stays in the catalog; `safe_catalog_name` and `safe_catalog_authority`
accept more names; the NSHM exact view shapes gain properties. When a host
supplies `ExtraRuntime.catalog_source`, NSHM reports `catalogAvailable == true`,
`catalogTier == "catalog"` and `catalogReason == null` beside that label.

Manifest recipe validation (`Manifest::validate`, run by `Manifest::parse`)
rejects non-empty `recipes` on `kimi_provider_list` and `opencode_models`
(`<source> does not accept declarative recipes`) and an empty `cli_recipe`
(`cli_recipe requires at least one recipe`); declarative fallback `recipes` on
driver sources such as `pi` remain permitted. Driver decisions (which source a
driver accepts, session advertising, `DshDumpConfig`, and the codex, kimi,
omp-rpc and ACP mappings) and the session-advertised tier are delivered and
active. On `probe()`, `dsh` reports `Unobserved` (as do `acp`, `claude`, `pi-rpc`
and `omp-structured-shot`), `omp-rpc` reports `Ready`, and `codex` reads
`account/read` to report `Ready` (account present), `Unavailable` on
`HOST_AUTH_UNAVAILABLE`, or `Unobserved`, with HTTP `401`/`403` and `unauthorized`
mapped to `HOST_AUTH_UNAVAILABLE`.

Standing constraints, all unchanged: `native/**` and `acp/**` receive only the
edits needed to compile against the new records — crate-internal struct
literals become constructor calls — and driver ownership of source acceptance,
session advertising, `DshDumpConfig`, and the codex, kimi, omp-rpc and ACP
mappings stays in the drivers. No PTY,
TUI or OSC capture; no prompt and no billed call; no credential read; no static
model table; no `env_clear()` and no environment allowlist; every catalog child
keeps its `ReclaimProof` and deadline; discovery stays a probe and never runs a
catalog recipe; `crates/agents-hub-dev` stays unpublished.

## Alternatives considered

**One `CatalogSource` variant per CLI (`CursorAgentModels`, `QodercliListModels`,
`AgyModels`).** It keeps `catalogSource` specific per host and needs no recipe
schema. It loses because it is the closed vocabulary again: every CLI, including
`kilo`, `kiro-cli` and `goose` once verified, costs an enum variant, a driver
branch and a release, and the command and parser live in code where a manifest
reader cannot see them. `CliRecipe` plus manifest data costs one generic
`catalogSource` literal.

**Report a flat account-managed list as a provider named after the harness.**
It needs no new enum and keeps every catalog multi-provider shaped. It loses
because it is a fabricated provider: a consumer cannot tell it from a real one,
`ModelSelection.provider` would carry a harness id, and the Owner ruled that
`harness_id` is only ever a harness identifier.

**Keep CLI execution inside `AcpDriver` and only drop the feature gate.**
It is the smallest diff and keeps one catalog path. It loses because the runner
would still need the `acp` driver registered to list `kimi` or `opencode`
models, `supports_catalog` would keep meaning two different things, and a
headless-only host with a listing command would still need driver code.

**A free-text reason in the refusal message.** It needs no enums and can say
exactly what happened. It loses because a consumer cannot branch on prose, the
Workbench would parse sentences, and prose invites paths and child output. The
closed pair plus one constant message shape gives a branchable value and a
fixed, auditable string.

**Replace `catalog` with an array and raise the manifest version.** It is the
cleanest JSON for ordered recipes. It loses because every existing manifest and
override, every `VerifiedRuntime::verify` caller and the discovery call site
change for a field that most entries never use, and `deny_unknown_fields` would
make an old binary reject the built-in manifest. `recipes` inside the existing
binding reads identically and is optional.

**Keep `SessionOptions::default_cwd()` behind `#[deprecated]`.** It costs
nothing downstream. It loses because a deprecated second spelling of an existing
constructor stays in the docs and in semver output forever; the minor release is
allowed to remove it and the replacement is one call.

**Synchronous `advertised_models` / `current_model` without `Result`.** They
are the shortest signatures and suffice for ACP `config_options`, which is in
memory after `session/new`. They lose because a driver that must read the list
over its protocol after a resume cannot fit, and a protocol failure would have
to become an empty list — the same silent answer as "nothing advertised".

**Read a harness's own model store file (`models-store.json`, provider config).**
It avoids a child process per listing. It loses because it reads host files the
kernel does not own, couples the kernel to undocumented private formats, and
sits next to credential files. The CLI and RPC listings let the harness read its
own configuration.

**List catalogs during discovery so `Adaptation` is always exact.** It removes
the static tier. It loses because discovery would start a listing process per
installed host, against the rule that `discover()` stays a lightweight probe;
the tier is therefore a statement about declared recipes and registered drivers,
and `list_models` reports what actually happened.

## Consequences

- **Two honest provider kinds.** A consumer branches on `ProviderKind`. A
  `host_managed` catalog has one read-only provider, no `default_provider` and
  at most a `default_model`; a `Real` catalog keeps real provider ids from the
  host. The manifest and the sanitizer both refuse a provider that fakes the
  other kind.
- **Refusals explain themselves without leaking.** `catalogTier` and
  `catalogReason` are programmatic values on every adaptation row, and a
  catalog-less `list_models` says which tier applies. The cost is eight
  literals to keep stable and mirrored in NSHM, the kernel spec and the
  Workbench copy.
- **A `cli_recipe` `catalogSource` is generic.** The literal does not say which
  command answered; the manifest does. A host that needs a specific label keeps
  a named source.
- **Recipe shapes are evidence, markers are not.** The output shape of each
  parser row is taken from one read-only run of each CLI and from the `pi`
  list command's own source; unit tests pin those shapes, and a CLI that changes
  its output turns into `PROTOCOL_ERROR`, never into fabricated models. The
  `host_managed` recipes' `auth_error_markers` lists are provisional until a
  signed-out run records the real text, and a marker that matches an unrelated
  failure only changes a refusal code; the built-in `kimi` and `opencode`
  recipes use the standard marker set unconditionally.
- **A wider name filter with the same red lines.** Prefix, userinfo, credential
  query and path refusals are unchanged and stay under test; the behavior change
  is limited to compound names and lowercase runs of 32–47 alphanumerics.
- **More to mirror.** Every added field is a required NSHM property under
  `#[prop(exact)]`, so type-export and boundary tests change with each one, and
  the kernel spec, READMEs and Workbench fakes follow in their own change.
- **Driver integration delivered.** `dsh` is bound to `dsh_dump_config`
  (`default_only` tier) and `pi` to `pi_rpc_available_models` with `--list-models`
  `pi_list_models` `recipes` fallback; `DshDriver` and `PiRpcDriver` accept their
  sources via `supports_catalog`. Driver source decisions and the
  session-advertised tier (`advertises_session_models()`) are implemented, so
  unbound hosts advertising session models classify as `session_advertised` /
  `no_recipe` rather than `unavailable`.
- **One removed function.** A caller of `SessionOptions::default_cwd()` must
  switch to `SessionOptions::default()`.
