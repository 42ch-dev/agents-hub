#!/usr/bin/env node
// Zero-dependency Node.js client for `agents-hub serve`.
import { spawn } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const bin = process.env.AGENTS_HUB_BIN || path.resolve(here, "../../target/debug/agents-hub");
const mockAcp = process.env.MOCK_ACP || path.join(here, "mock-acp");

const proc = spawn(bin, ["serve"], { stdio: ["pipe", "pipe", "inherit"] });

let buffer = "";
let nextId = 0;
let frameSession = null;
let text = "";
let closedReclaim = null;
const pending = new Map();

proc.stdout.setEncoding("utf8");
proc.stdout.on("data", (chunk) => {
  buffer += chunk;
  let index;
  while ((index = buffer.indexOf("\n")) !== -1) {
    const line = buffer.slice(0, index).trim();
    buffer = buffer.slice(index + 1);
    if (!line) continue;
    const message = JSON.parse(line);
    if (message.id !== undefined && !message.method && pending.has(message.id)) {
      const { resolve, reject } = pending.get(message.id);
      pending.delete(message.id);
      if (message.error) reject(new Error(`${message.error.code}: ${message.error.message}`));
      else resolve(message.result);
    } else if (message.method === "session/frame") {
      const { sessionId, frame } = message.params;
      if (sessionId === frameSession && frame.kind === "text") text += frame.delta;
    } else if (message.method === "hub/closed") {
      closedReclaim = message.params.reclaim;
    } else if (message.method && message.id !== undefined) {
      // Fail closed on any unexpected server-to-client request.
      send({ jsonrpc: "2.0", id: message.id, error: { code: -32601, message: "not supported" } });
    }
  }
});

function send(message) {
  proc.stdin.write(JSON.stringify(message) + "\n");
}

function call(method, params) {
  const id = ++nextId;
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    send({ jsonrpc: "2.0", id, method, params });
  });
}

function fail(message) {
  process.stderr.write(`client.mjs: ${message}\n`);
  proc.kill();
  process.exit(1);
}

try {
  const registered = await call("hub/registerAcpAgent", { id: "mock", program: mockAcp });
  const opened = await call("session/open", {
    runtime: registered.handle,
    profile: "agentic",
    permission: "deny-all",
  });
  frameSession = opened.sessionId;
  const turn = await call("session/turn", { session: frameSession, prompt: "Reply with OK" });
  if (turn.stop !== "end_turn") fail(`unexpected stop reason: ${JSON.stringify(turn.stop)}`);
  if (!text.includes("OK")) fail(`streamed text missing OK: ${JSON.stringify(text)}`);
  const closed = await call("session/close", { session: frameSession });
  const reclaim = closed.reclaim;
  if (reclaim?.class !== "reclaimed") fail(`unclean reclaim: ${JSON.stringify(reclaim)}`);
  const closedProc = new Promise((resolve) => proc.once("close", resolve));
  proc.stdin.end();
  const code = await closedProc;
  if (code !== 0) fail(`agents-hub serve exited with ${code}`);
  if (closedReclaim?.class !== "reclaimed") {
    fail(`unclean shutdown reclaim: ${JSON.stringify(closedReclaim)}`);
  }
  console.log(text);
  console.log(`reclaim: ${reclaim.class}`);
} catch (error) {
  fail(error.message);
}
