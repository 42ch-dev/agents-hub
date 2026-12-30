# Stdio clients

Zero-dependency clients that drive `agents-hub serve` over NDJSON JSON-RPC 2.0.

- `client.mjs` — Node.js client (Node 24).
- `client.py` — Python 3 stdlib client.
- `mock-acp` — minimal ACP stdio test double that replies `OK`.
- `smoke.sh` — builds `agents-hub` when `AGENTS_HUB_BIN` is unset and runs both clients.

## Usage

```sh
bash examples/stdio-clients/smoke.sh
```

Both clients register `mock-acp`, open a `deny-all` agentic session, stream one
`"Reply with OK"` turn, assert the streamed text contains `OK`, close the
session, and assert a clean `reclaimed` proof. On success each prints the text
and `reclaim: reclaimed`.

Environment:

- `AGENTS_HUB_BIN` — path to the `agents-hub` binary (defaults to `target/debug/agents-hub`).
- `MOCK_ACP` — path to the mock ACP program (defaults to the sibling `mock-acp`).
- `RUSTUP_TOOLCHAIN` — passed through to `cargo` when `smoke.sh` builds the binary.
