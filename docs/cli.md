# `agents-hub` CLI

`agents-hub` is a local binary over the `agents-hub` kernel. It gives
non-Rust workflows a terminal entry point (`doctor`, `harnesses`, `run`) and an
NDJSON JSON-RPC 2.0 daemon (`serve`) over stdio.

The binary ships in the `agents-hub` crate behind the default `cli` feature
(`[[bin]] name = "agents-hub"`, Rust edition 2024, MSRV `1.89`, minimal
dependencies with a hand-rolled argument parser). Install it with:

```sh
cargo install agents-hub
agents-hub doctor
```

Or build it from a repository checkout:

```sh
cargo build -p agents-hub --bin agents-hub
./target/debug/agents-hub --help
```

On Linux, startup calls `agents_hub::enable_child_subreaper()` best-effort so
orphaned harness descendants stay inside the supervised tree; a failure prints
one sanitized warning to stderr and does not stop the command. On other
platforms this is a no-op.

## Exit codes and usage

| Exit code | Meaning |
|---|---|
| `0` | Command completed: diagnosis finished (`doctor`), turn and reclaim succeeded (`run`), or clean shutdown (`serve`). |
| `1` | Sanitized refusal, turn failure, reclaim failure, or output failure. |
| `2` | Usage error: unknown subcommand/flag, missing or invalid value, unsupported profile, unknown `harnesses --agent` filter, or extra argument. |
| `130` | `run` was cancelled by `Ctrl-C`. |

`agents-hub --help` prints usage, `agents-hub --version` prints the binary name
and package version. Errors are one sanitized line on stderr; they never echo
host paths, raw stderr, environment values, secrets, or raw argv tokens.

## `doctor`

```sh
agents-hub doctor [--json] [--probe] [--agent <id>] [--login-shell] [--extra-dir <dir>]
```

`doctor` diagnoses installed harness runtimes. It sends zero prompts, never
reads credentials, and exits `0` for a completed diagnosis even when entries are
missing, untrusted, or probe-failed.

| Flag | Effect |
|---|---|
| `--json` | Print the pretty-printed, sanitized `DoctorReport` JSON instead of the table. |
| `--probe` | Run a prompt-free driver handshake for verified runtimes and record probe latency, host auth, and failure stage. |
| `--agent <id>` | Restrict the report to one manifest entry id, alias, or command. An unmatched filter is an `INVALID_INPUT` refusal (exit `1`). |
| `--login-shell` | Discover runtimes through the user's login shell instead of the default pure-Rust `PATH` scan. |
| `--extra-dir <dir>` | Prepend an explicit directory to the discovery search path (repeatable). |

Default discovery is the pure-Rust `PATH` scan (`DiscoveryOptions::new()`).
Human output is a five-column table:

```text
ENTRY   STATUS     TRUST REASON   FIX HINT     PROBE
codex   verified   -              -            host_auth=ready latency=1586ms
```

`PROBE` is `-` when no probe ran, otherwise `host_auth=<status>
latency=<n>ms` plus ` stage=<stage>` when the probe failed. With `--json`, the
report is `{ "entries": [DoctorEntry...] }` in manifest order. Each entry
carries `entry`, display/install/login metadata, `status`, `trust_failure_reason`,
`fix_hint`, `adaptation`, `profile_bindings`, `host_auth`, `catalog_tier`, and
the optional `probe_profile`, `probe_latency_ms`, `probe_host_auth`,
`probe_failure_stage`, and `probe_refusal` fields. In doctor JSON each entry's `runtime` field is always
`null`; opaque runtime handles belong to `serve`.

## `harnesses`

```sh
agents-hub harnesses [--json] [--agent <id>] [--include-icons]
```

`harnesses` prints static presentation metadata and icons for the built-in
harness catalog. It reads no runtimes or credentials and does not alter
discovery or doctor output. The subcommand requires the `brand-assets` crate
feature; a binary built without it exits `2` with
`usage error: harnesses requires the brand-assets feature`.

| Flag | Effect |
|---|---|
| `--json` | Print a pretty-printed JSON array of `HarnessPresentation` objects instead of the table. |
| `--agent <id>` | Restrict output to one entry by manifest id, alias, or command (case-insensitive). An unmatched filter exits `2` with `usage error: unknown agent`. |
| `--include-icons` | With `--json`, add an `icon` object to each entry. Ignored in table output. |

Human output is a six-column table:

```text
ID      DISPLAY NAME      SHORT NAME  VENDOR     ICON KIND  TRANSPORTS
dsh     DeepSeek Harness  DSH         DeepSeek   official   native_sdk,acp
muse    Muse Code         Muse        Meta       official   acp
```

`TRANSPORTS` joins transport kinds with `,` in manifest binding order, and
`ICON KIND` is `official` or `fallback`. With `--json`, entries appear in
manifest order and each object carries `id`, `display_name`, `short_name`,
`vendor`, `aliases`, `homepage`, `login_hint`, `install_hint`, `transports`,
`profiles`, `accent_color` (`{light, dark}`), `icon_kind` (`official` or
`fallback`), and `has_official_icon`. Presentation objects never include raw
SVG. `--include-icons` adds an `icon` object:

| Field | Value |
|---|---|
| `kind` | `official` or `fallback`. |
| `view_box` | SVG viewBox, e.g. `0 0 24 24`. |
| `paths` | `[{d, fill_rule, stroke, stroke_width}]`; `fill_rule` is `nonzero` or `evenodd`, `stroke` is a boolean, and `stroke_width` is a number or `null`; empty for fallbacks. |
| `svg` | Exact bundled SVG asset text for official icons; empty string for fallbacks. |
| `initials` | One- or two-character monogram for fallback icons, otherwise `null`. |

`prime-agent` is the built-in fallback entry with initials `PA`. Rust callers
can use `agents_hub::brand::icon_or_fallback` to derive the same 24x24 monogram
shape from a display name or id for custom agents.

## `run`

```sh
agents-hub run [options] <prompt>
```

`run` auto-discovers or selects a runtime, opens one `agentic` session, streams
one bounded turn, prints the turn text, cancels cooperatively on `Ctrl-C`, and
always closes the session and prints a `ReclaimProof` (on success, turn error,
cancel, and approval failure).

| Flag | Default | Effect |
|---|---|---|
| `--agent <id>` | auto-discovery | Select a verified runtime by manifest id/alias, or the id for a `--acp` program. |
| `--acp <program>` | — | Register and run a custom ACP stdio program (bare name on `PATH` or trusted absolute file). |
| `--acp-arg <arg>` | — | Pass one argument to `--acp` (repeatable; requires `--acp`). |
| `--profile <profile>` | `agentic` | Only `agentic` is accepted; see [turn scope](#turn-scope). |
| `--permission <mode>` | `deny-all` | `deny-all`, `default`, `interactive`, or `allow-all`. |
| `--model <id>` | runtime default | Exact model id (`ModelSelection::new`). |
| `--effort <level>` | runtime default | Exact reasoning effort level. |
| `--timeout-ms <ms>` | no deadline | Positive per-turn timeout in milliseconds. |
| `--json` | off | Emit NDJSON events instead of human output. |
| `--cwd <dir>` | current directory | Working directory for the session. |

A single non-empty `<prompt>` is required; use `--` before a prompt that starts
with `-`. Duplicate options, missing values, `--timeout-ms 0`, and unknown flags
exit `2`. `pure_reasoning` and `structured_shot` are rejected with exit `2` and
`usage error: run supports only --profile agentic`.

Runtime resolution:

- `--acp <program>` registers `AcpAgentSpec::new(id, program).with_argv(...)`
  where `id` is `--agent` when supplied and otherwise `"acp"`.
- `--agent <id>` resolves a verified runtime with
  `find_runtime_with_options(id, DiscoveryOptions::new())`; a missing or
  unverified runtime is a sanitized refusal and exit `1`.
- With neither flag, discovery picks the first verified runtime (manifest order)
  that supports `agentic`. `run` does not enable login-shell discovery or extra
  directories; pass an explicit `--agent`/`--acp` or use `serve` discovery
  options when needed.

`--permission interactive` installs an `ApprovalHandler` that prints a sanitized
`approval required (<kind>) <redacted title> [y/N]: ` prompt on stderr and reads
one line from stdin. `y`/`yes` (case-insensitive) returns `AllowOnce`; anything
else returns `DenyOnce`, and EOF or a read error fails closed with `DenyOnce`.
The other permission modes are static kernel modes; `allow-all` and `interactive`
require declared `permission_policy` support or session open fails with
`UNSUPPORTED`.

`Ctrl-C` sends a cooperative cancel and waits at most two seconds for the turn
to settle. A second `Ctrl-C` breaks the wait immediately. The session is always
closed and reclaimed, and the command exits `130` with a sanitized `cancelled`
error on stderr. Cancellation before session open also closes the hub, prints
the reclaim proof, and exits `130`.

Human output:

- Model text deltas stream to stdout (redacted); a trailing newline is added
  when the turn ends.
- `[thought]`, `[tool]`, `[status]`, `[plan]`, `[usage]`, and `outcome:` lines
  go to stderr.
- The final reclaim line goes to stdout:
  `reclaim: class=<class> reason=<reason> leader=<leader> tree=<tree> abort=<abort> cleanup=<cleanup>`.

`--json` writes one redacted JSON object per line to stdout:

| `type` | Shape |
|---|---|
| `frame` | A `TurnFrame` object with an added `"type":"frame"` and `"kind"` (`text`, `thought`, `tool_call`, `tool_call_update`, `status`, `plan`, or `usage`). Frames carry no `seq`. |
| `outcome` | `{"type":"outcome","status":"ok","stop":"<stop>","usage":<usage|null>}`, `{"type":"outcome","status":"cancelled","stop":"cancelled","usage":<usage|null>}`, or `{"type":"outcome","status":"error","error":{"code":"...","message":"...","stage"?: "...","exitCode"?: n,"protocolCode"?: n}}`. |
| `reclaim` | `{"type":"reclaim","class":"...","reason":"...","leader":"...","tree":"...","abort":"...","cleanup":"..."}`. |

`stop` is a plain string: `end_turn`, `max_turns`, or `cancelled`. `usage`
contains `input_tokens`, `output_tokens`, and `cache_read_tokens`,
`cache_write_tokens`, `reasoning_tokens`, `cost_usd`, `context_window_used`, and
`context_window_size` (absent optional values serialize as `null`).

## `serve`

```sh
agents-hub serve
```

`serve` is a line-delimited JSON (NDJSON) JSON-RPC 2.0 daemon on stdin/stdout.
One JSON message per line; `serve` accepts no options. Stdout carries protocol
messages only; stderr carries sanitized diagnostics and shutdown errors.

### Framing and concurrency

- Requests are `{"jsonrpc":"2.0","id":<string|number|null>,"method":"...","params":{...}}`.
  Method params must be an object; send `{}` when a method has no fields.
- Responses are `{"jsonrpc":"2.0","id":...,"result":...}` or
  `{"jsonrpc":"2.0","id":...,"error":{"code":...,"message":...,"data"?:...}}`.
- Server notifications have no `id`; server requests to the client use
  `session/approval_request` and are matched by the client's response `id`.
- Client notifications (requests without `id`) are ignored.
- Input is read continuously while requests run, so `session/cancel`,
  `session/steer`, and approval responses are processed mid-turn. Stdout writes
  are serialized and flushed per message.
- Runtime ids (`rt-1`, `rt-2`, ...) and session ids (`sess-1`, `sess-2`, ...)
  are server-minted opaque ids. Raw handles, paths, pids, and host metadata are
  never exposed.

### Methods

| Method | Params | Result |
|---|---|---|
| `hub/discover` | `{loginShell?: bool, extraDirs?: string[]}` | `{runtimes: [{handle, entry}], entries: [EntryView...], notInstalled: [id], probeFailed: [id], untrusted: [id]}` |
| `hub/doctor` | `{probe?: bool, entry?: string, loginShell?: bool, extraDirs?: string[]}` | `{entries: [DoctorEntry...]}` with `runtime` replaced by an opaque runtime id or `null` |
| `hub/findRuntime` | `{entry: string, loginShell?: bool, extraDirs?: string[]}` | `{handle, entry}` or `null` |
| `hub/registerAcpAgent` | `{id: string, program: string, argv?: string[], clientInfo?: {name: string, version: string}}` | `{handle, entry}` (entry echoes `id`) |
| `hub/listModels` | `{runtime: string}` | Sanitized model catalog view |
| `hub/inspectProfile` | `{runtime: string, profile: string}` | Sanitized `ProfileBindingView` |
| `hub/probeFor` | `{runtime: string, profile: string}` | Sanitized probe view with `runtime: {handle, entry}` |
| `session/open` | `{runtime: string, ...}`; see below | `{sessionId, runtime, profile, permission, capabilities}` |
| `session/turn` | `{session: string, prompt: string, ...}`; see below | `{stop, usage}` after `session/frame` notifications |
| `session/steer` | `{session: string, prompt: string}` | `{}` (or `-32000` `UNSUPPORTED` when the driver lacks steering) |
| `session/cancel` | `{session: string}` | `{}` |
| `session/setModel` | `{session: string, model?: string, modelId?: string, provider?: string, reasoningEffort?: string, serviceTier?: string}` | `{}` |
| `session/advertisedModels` | `{session: string}` | `[ModelView...]` |
| `session/currentModel` | `{session: string}` | `ModelView` or `null` |
| `session/close` | `{session: string}` | `{reclaim: ReclaimView}` |
| `hub/closeAll` | ignored (send `{}`) | `{reclaim: ReclaimView}` |

#### Discovery and runtime methods

- `hub/discover` returns verified runtimes as `{handle, entry}` pairs, all
  entries, and the entry-id buckets `notInstalled`, `probeFailed`, and
  `untrusted`. Each entry view carries `entry`, `displayName`, `homepage`,
  `loginHint`, `installHint`, `status`, `runtime` (opaque id or `null`),
  `trustFailureReason`, `hostAuth`, `catalogTier`, `adaptation`, and
  `profileBindings`.
- `hub/doctor` accepts `probe`, `entry`, `loginShell`, and `extraDirs` and
  returns the same sanitized `DoctorEntry` objects as `agents-hub doctor --json`,
  with any verified runtime replaced by an opaque runtime id.
- `hub/findRuntime` returns `null` when the entry is unknown, not installed,
  probe-failed, or untrusted; it resolves manifest entries only (custom ACP
  agents are returned by `hub/registerAcpAgent`).
- `hub/registerAcpAgent` validates and trust-verifies `program` (bare name on
  `PATH` or trusted absolute file), registers a custom ACP runtime with one
  `agentic` binding and no catalog, and interns it as an opaque runtime id.
- `hub/listModels` returns the sanitized catalog:
  `{providers: [{id, models: [ModelView...], kind, displayName, providerType,
  baseUrl, isDefault, canEdit}], source, customizable, readonlyReason,
  harnessId, defaultProvider, defaultModel, droppedCount}`. `ModelView` carries
  `modelId`, `provider`, `api`, `baseUrl`, `displayName`, `description`,
  `isDefault`, `contextWindow`, `maxOutputTokens`, `capabilities`,
  `inputModalities`, `reasoningEfforts`, `defaultReasoningEffort`,
  `serviceTiers`, and `upgrade`. A runtime without a catalog returns `-32000`
  `UNSUPPORTED`.
- `hub/inspectProfile` returns one sanitized binding row: `binding`, `profile`,
  `status`, `reason`, `driver`, `capabilities` (`streaming`, `cancel`,
  `permissionPolicy`, `mcpInjection`, `resume` booleans), `support` (the same
  five keys as support-level strings), the `supports*` flags
  (`supportsModelSelection`, `supportsModelProvider`,
  `supportsReasoningEffort`, `supportsServiceTier`, `supportsMultimodal`,
  `supportsSteering`, `supportsSandboxPolicy`, `supportsInstructions`,
  `supportsMaxTurns`, `supportsSessionEnv`, `supportsSetModel`,
  `supportsInteractiveApproval`), `pureReasoningSupport` (`zeroToolSeal`,
  `destinationAttestation`), `structuredShotSupport` (`outputSchema`), and
  `hostAuth`.
- `hub/probeFor` returns `{runtime: {handle, entry}, driver, profile,
  negotiated, support, supportedProfiles, pureReasoningSupport,
  structuredShotSupport, hostAuth, handshakeMs}`.

#### `session/open`

Params:

| Field | Type | Notes |
|---|---|---|
| `runtime` | string | Required opaque id from discovery or registration. |
| `profile` | string | Optional; `agentic` only (default `agentic`). |
| `permission` | string | Optional; `deny-all` (default), `default`, `interactive`, or `allow-all`. Also accepts `deny_all`/`denyAll`, `allow_all`/`allowAll`. |
| `model` | string or object | Optional exact model string, or `{modelId, provider?, reasoningEffort?, serviceTier?}`. |
| `effort` | string | Optional reasoning effort override. |
| `timeoutMs` | integer | Optional positive per-turn deadline. |
| `approvalTimeoutMs` | integer | Optional positive approval timeout; default `300000`. |
| `cwd` | string | Optional session working directory. |
| `binding` | string | Optional explicit binding id on multi-binding hosts. |

Result: `{sessionId, runtime, profile, permission, capabilities}` where
`permission` is always the kernel kebab-case literal (`deny-all`, `default`,
`interactive`, `allow-all`). A non-`agentic` profile is rejected before opening
with `-32000` `UNSUPPORTED`; a malformed profile or permission is `-32602`.

#### `session/turn`

Params: required `session` and `prompt`; optional `profile` (must be `agentic`)
and `attachments` (array of content blocks). Attachment blocks use the kernel
`ContentBlock` shapes: `{type:"text", text}`,
`{type:"image_base64", mediaType|media_type, data}`,
`{type:"image_path", path}`, and
`{type:"file_ref", path, mimeType|mime_type?}`; the prompt is sent as the
leading text block. Non-null `instructions`,
`outputSchema`, and `consent` are rejected with `-32602` (`unsupported turn
parameter`). A non-`agentic` `profile` returns `-32000` `UNSUPPORTED`; a
non-string profile returns `-32602` (`invalid profile`). Starting a second turn
while one is active returns `-32602` (`session already has an active turn`).

While the turn runs, the server emits `session/frame` notifications:

```json
{"jsonrpc":"2.0","method":"session/frame","params":{"sessionId":"sess-1","frame":{"kind":"text","delta":"OK"}}}
```

Frame shapes (no `seq` field):

| `kind` | Fields |
|---|---|
| `text` | `delta` |
| `thought` | `delta` |
| `tool_call` | `id`, `name`, `input` |
| `tool_call_update` | `id`, `output`, and `status`, `is_error`, `exit_code`, `diff` (nullable) |
| `status` | `message` |
| `plan` | `text` |
| `usage` | `usage: {input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens, cost_usd, context_window_used, context_window_size}` (absent optional values serialize as `null`) |

The turn response is `{stop, usage}` where `stop` is a plain string (`end_turn`,
`max_turns`, or `cancelled`) and `usage` is the same usage object or `null`
when the harness reported no usage.
Turn failures return `-32000` with sanitized refusal data.

#### `session/setModel`, models, steering, and close

- `session/setModel` requires a non-empty `model` or `modelId` (otherwise
  `-32602` `missing model`) and accepts optional `provider`, `reasoningEffort`,
  and `serviceTier`. It returns `{}`.
- `session/advertisedModels` returns `[ModelView...]` and
  `session/currentModel` returns a `ModelView` or `null`.
- `session/steer` forwards a mid-turn prompt and returns `{}`; drivers without
  steering return `-32000` `UNSUPPORTED`.
- `session/cancel` fails any pending approvals for the session, requests
  cooperative cancellation, and returns `{}`. It is processed while a turn is
  still running.
- `session/close` fails any pending approvals for the session, closes it,
  removes it from the session table, and returns `{reclaim: ReclaimView}`.
  Calling a session method after close or with an unknown id returns `-32602`
  (`unknown session`).
- `hub/closeAll` fails all pending approvals, closes every session, clears the
  table, and returns `{reclaim: ReclaimView}`.

`ReclaimView` fields: `reason` (`cancelled`, `timeout`, `shutdown`),
`leaderExit` (`not_observed`, `exited`, `gone`), `treeExit` (`gone`,
`zombies_only`, `alive`, `unverified`), `survivors` (integer), `abort`
(`not_requested`, `requested`), `cleanup` (`done`, `failed`, `not_needed`),
`escalatedToKill` (boolean), and `class` (`reclaimed`, `cancelled`, `timeout`,
`descendants_alive`, `unverified`).

### Bidirectional approvals

When a session opens with `permission: "interactive"`, the server sends a
JSON-RPC request to the client:

```json
{
  "jsonrpc": "2.0",
  "id": "approval-1",
  "method": "session/approval_request",
  "params": {
    "sessionId": "sess-1",
    "request": {
      "id": "call-1",
      "kind": "tool_call",
      "title": "...",
      "detail": null,
      "options": [
        {"id": "allow", "label": "Allow once", "decision": "allow_once"},
        {"id": "reject", "label": "Deny", "decision": "deny_once"}
      ]
    }
  }
}
```

`request` keeps the kernel `ApprovalRequest` shape: `id`, `kind`
(`tool_call`, `command_execution`, `file_change`, `permissions`, `user_input`,
`other`), redacted `title`, optional `detail`, and `options[]` whose `decision`
values are plain kernel snake_case strings such as `allow_once` and `deny_once`.
Titles, details, tool input/output, and sensitive values are redacted before
the request is written.

The client responds by echoing the request `id` with a `result` containing
either a kernel decision string (for example `"allow_once"`, `"deny_once"`,
`"allow_always"`, `"deny_always"`, `"cancel"`) or the NSHM tagged form
(`{"kind":"allow_once"}`, `{"kind":"user_input","text":"..."}`). Fail-closed
rules:

| Outcome | Decision |
|---|---|
| Valid allow/deny decision | That decision |
| Malformed or unrecognized `result` | `deny_once` |
| JSON-RPC `error` response, timeout (`approvalTimeoutMs`), stdin EOF, shutdown, session/hub close, or failed request write | `cancel` |

A missing, late, or failed client response never allows a request.

### Errors and sanitization

| Code | Message | Meaning |
|---|---|---|
| `-32700` | `parse error` | The line was not valid JSON (or not valid UTF-8), answered with `id: null`. |
| `-32600` | `invalid request` | Not a JSON-RPC 2.0 request, non-string method, invalid `id` type, or malformed envelope. |
| `-32601` | `method not found` | Unknown method. |
| `-32602` | fixed description | Missing or malformed params (for example `missing runtime`, `missing session`, `invalid profile`, `invalid permission mode`, `invalid attachments`, `missing model`, `unknown session`, `unsupported turn parameter`, `session already has an active turn`). |
| `-32603` | `internal error` | Internal failure with no raw detail. |
| `-32000` | sanitized refusal text | Kernel refusal, e.g. `capability not supported`, with `data`. |

The `-32000` error `data` object carries only stable diagnostic fields:
`refusal` (the `SCREAMING_SNAKE_CASE` refusal code), optional `stage`,
optional `exitCode`, optional `protocolCode`, and `promptDispatched` (boolean).
It never carries host paths, raw stderr, peer text, environment values, tokens,
or secrets. For example:

```json
{
  "jsonrpc": "2.0",
  "id": 4,
  "error": {
    "code": -32000,
    "message": "capability not supported",
    "data": {"refusal": "UNSUPPORTED", "promptDispatched": false}
  }
}
```

### Shutdown and reclaim

On stdin EOF, `SIGINT`, or `SIGTERM`, `serve`:

1. suppresses further normal protocol output and fails all pending approvals
   with `cancel`;
2. aborts in-flight RPC tasks (dropping any pending session open also drops its
   process tree);
3. calls `hub.close_all()` and clears the session table;
4. writes a final `hub/closed` notification, even after normal traffic is
   suppressed: `{"jsonrpc":"2.0","method":"hub/closed","params":{"reclaim":<ReclaimView>}}`,
   or `{"reclaim":null,"error":<refusalData>}` if close failed;
5. exits `0` when reclaim classifies as `reclaimed`, `cancelled`, or `timeout`,
   and `1` when descendants survived, reclaim is unverified, or close failed.

`hub/closed` is the last line written. No child processes are left behind on a
clean reclaim.

### Turn scope

`run` and `serve` execute `agentic` turns only. `pure_reasoning` and
`structured_shot` are not exposed through the CLI: `run --profile` rejects them
with exit `2`, and `session/open` rejects them with `-32000` `UNSUPPORTED`.
Those profiles remain available through the Rust SDK and the Native Shell
(`agents-hub-nshm`) boundary. In `serve`, `session/turn` also rejects the
non-agentic turn fields `instructions`, `outputSchema`, and `consent` with
`-32602`.

## Security and sanitization

- No host paths, raw stderr, environment values, prompts, argv, tokens, or
  secrets are written to CLI stdout/stderr or `serve` stdio. Refusals carry only
  the refusal code/message plus optional `stage`, `exitCode`,
  `protocolCode`, and `promptDispatched`.
- **Redaction layer.** `run` (human and `--json`) and every `serve` stdout
  payload (including `session/frame`, `session/approval_request`, errors, and
  `hub/closed`) pass through one redactor. Streamed text and thought deltas
  keep a bounded per-stream carry buffer and in-progress secret state so a
  path, secret, sensitive env value, or PEM private-key block split across
  deltas stays redacted before it is written; long tokens/paths and PEM bodies
  are suppressed through their terminator/end marker instead of being flushed,
  and pending carry is flushed at turn end, before non-text frames, on session
  close, and on shutdown. It replaces the process `HOME`
  prefix with `<home>`, host and temp paths (`/Users`, `/home`, `/private`,
  `/tmp`, `/var/folders`, `/var/tmp`, `C:\Users`, plus `TMPDIR`/`TEMP`/`TMP`)
  with `<path>`, and values of environment variables whose uppercased key
  contains `TOKEN`, `SECRET`, `KEY`, `PASSWORD`, `PASS`, `AUTH`, `CREDENTIAL`,
  or `COOKIE` with `<redacted>`. It also replaces common secret patterns
  (`sk-...`, `ghp_`/`gho_`/`ghu_`/`ghs_`/`ghr_`, `xox?-...`, `AKIA...`,
  `Bearer ...`, PEM private-key blocks) with `<redacted>`. JSON string values,
  object keys, and numeric scalars are redacted by the same pass.
- `run --permission interactive` and `serve` with `permission: "interactive"`
  fail closed on timeout, error, EOF, cancel, turn end, and shutdown, and never
  allow a request without a valid client decision.
- The kernel handles zero provider credentials. Driver children inherit the
  caller process environment unchanged; hosts authenticate from their own
  stored login or inherited environment.
- `serve` is a local stdio protocol with no network listener. Treat the parent
  process pipes and the caller environment as the trust boundary.

## Node.js and Python clients

`examples/stdio-clients/` contains zero-dependency clients for `agents-hub
serve`:

- `client.mjs` — Node.js 24 client.
- `client.py` — Python 3 standard-library client.
- `mock-acp` — minimal ACP stdio test double that replies `OK`.
- `smoke.sh` — builds `agents-hub` when `AGENTS_HUB_BIN` is unset and runs both
  clients end to end.

```sh
bash examples/stdio-clients/smoke.sh
```

Each client spawns `agents-hub serve`, calls `hub/registerAcpAgent` with
`mock-acp`, opens a `deny-all` `agentic` session, streams one `"Reply with OK"`
turn while collecting `session/frame` text, closes the session, asserts a
`reclaimed` `ReclaimProof`, closes stdin, and asserts the final `hub/closed`
reclaim before exiting `0`. They print the streamed text and `reclaim:
reclaimed`. Set `AGENTS_HUB_BIN` to point at a built binary and `MOCK_ACP` to
override the mock path; `RUSTUP_TOOLCHAIN` is passed through to `cargo` when
`smoke.sh` builds the binary.

See [examples/stdio-clients/README.md](../examples/stdio-clients/README.md) for
the short usage note.
