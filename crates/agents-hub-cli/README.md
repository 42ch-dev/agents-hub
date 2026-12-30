# agents-hub-cli

<p>
  <a href="https://crates.io/crates/agents-hub-cli"><img alt="crates.io" src="https://img.shields.io/crates/v/agents-hub-cli?label=crates.io&amp;color=7c3aed"></a>
  <a href="https://github.com/42ch-dev/agents-hub/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/42ch-dev/agents-hub/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md#version-and-feature-facts"><img alt="MSRV" src="https://img.shields.io/crates/msrv/agents-hub-cli?label=MSRV&amp;color=475569"></a>
  <a href="https://github.com/42ch-dev/agents-hub/blob/main/LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-047857"></a>
</p>

`agents-hub` is the standalone local CLI for the `agents-hub` kernel. It gives
terminal and non-Rust workflows a prompt-free diagnosis (`doctor`), a bounded
single-turn runner (`run`), and an NDJSON JSON-RPC 2.0 daemon (`serve`) over
stdio. Rust edition 2024, MSRV `1.89`.

## Install

```sh
cargo install agents-hub-cli
agents-hub --version
```

## Quickstart

Run a prompt-free diagnosis of installed harness runtimes. `doctor` sends zero
prompts and never reads credentials:

```sh
agents-hub doctor
```

Run one bounded `agentic` turn against an installed harness by id or alias, or
against any ACP stdio program:

```sh
agents-hub run --agent codex "Reply with OK"
agents-hub run --acp /path/to/acp-program "Reply with OK"
```

`run` streams text live, supports `--permission interactive` (`[y/N]` approvals
on stderr), cancels cooperatively on `Ctrl-C`, and always closes the session and
prints a `ReclaimProof`. Use `agents-hub --help`, `agents-hub doctor --help`,
and `agents-hub run --help` for all flags and exit codes.

## Serve

`agents-hub serve` exposes the same kernel as a line-delimited JSON-RPC 2.0
daemon on stdin/stdout, with runtime discovery, session lifecycle, streaming
`session/frame` notifications, bidirectional `session/approval_request`, and
shutdown reclaim on stdin EOF or `SIGINT`/`SIGTERM`:

```json
{"jsonrpc":"2.0","id":1,"method":"hub/discover","params":{}}
```

## Security and redaction

- No host paths, raw stderr, environment values, prompts, argv, tokens, or
  secrets are written to CLI stdout/stderr or `serve` stdio; refusals carry only
  a sanitized refusal code and message plus optional diagnostic fields.
- The standalone CLI redacts the process home directory, host and temp paths,
  values of sensitive environment variables (keys containing `TOKEN`, `SECRET`,
  `KEY`, `PASSWORD`, `PASS`, `AUTH`, `CREDENTIAL`, or `COOKIE`), and common
  secret patterns before writing stdio, including values split across streamed
  deltas.
- The kernel handles zero provider credentials. Driver children inherit the
  caller process environment unchanged, and harnesses authenticate from their
  own stored login or inherited environment.
- Permission defaults to `deny-all`; `allow-all` and `interactive` require a
  declared `permission_policy`, and interactive approvals fail closed on a
  missing, malformed, timed-out, or cancelled response.

## Documentation

- [CLI reference](https://github.com/42ch-dev/agents-hub/blob/main/docs/cli.md)
- [Stdio clients](https://github.com/42ch-dev/agents-hub/blob/main/examples/stdio-clients/README.md)
- [Concepts and security](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md)
- [Hosts and platforms](https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md)
- [Repository README](https://github.com/42ch-dev/agents-hub/blob/main/README.md)

## License

Apache-2.0 — see [LICENSE](https://github.com/42ch-dev/agents-hub/blob/main/LICENSE) and [NOTICE](https://github.com/42ch-dev/agents-hub/blob/main/NOTICE).
