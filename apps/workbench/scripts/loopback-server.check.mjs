import { spawn } from "node:child_process";
import { connect as connectTcp, createServer as createTcpServer } from "node:net";

const scriptPath = new URL("./loopback-server.ts", import.meta.url).pathname;
const results = [];

function record(name, ok, detail = "") {
  results.push({ name, ok });
  console.log(`${ok ? "PASS" : "FAIL"} ${name}${detail ? ` — ${detail}` : ""}`);
}

function startServer(env) {
  const child = spawn(process.execPath, [scriptPath], {
    env: { ...process.env, ...env },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stdout = "";
  let stderr = "";
  child.stdout.on("data", (chunk) => {
    stdout += chunk;
  });
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });
  return { child, output: () => ({ stdout, stderr }) };
}

function waitForReady(proc, timeoutMs = 4000) {
  return new Promise((resolve, reject) => {
    const started = Date.now();
    const poll = () => {
      const match = /LOOPBACK_READY (\S+) model=/.exec(proc.output().stdout);
      if (match) {
        resolve(match[1]);
        return;
      }
      if (proc.child.exitCode !== null) {
        reject(new Error(`exited ${proc.child.exitCode}: ${proc.output().stderr.trim()}`));
        return;
      }
      if (Date.now() - started > timeoutMs) {
        reject(new Error(`timeout: ${proc.output().stderr.trim()}`));
        return;
      }
      setTimeout(poll, 20);
    };
    poll();
  });
}

function waitForExit(proc, timeoutMs) {
  return new Promise((resolve) => {
    if (proc.child.exitCode !== null) {
      resolve({ exited: true, code: proc.child.exitCode });
      return;
    }
    const timer = setTimeout(() => resolve({ exited: false, code: null }), timeoutMs);
    proc.child.once("exit", (code) => {
      clearTimeout(timer);
      resolve({ exited: true, code });
    });
  });
}

function stop(proc) {
  if (proc.child.exitCode === null) proc.child.kill("SIGKILL");
}

async function freePort() {
  return new Promise((resolve, reject) => {
    const server = createTcpServer();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      const port = typeof address === "object" && address ? address.port : 0;
      server.close(() => resolve(port));
    });
  });
}

// 1. PORT=0 reports the real bound port, serves /health, and survives malformed/oversized bodies.
{
  const proc = startServer({ PORT: "0" });
  try {
    let base = "";
    try {
      base = await waitForReady(proc);
    } catch (error) {
      record("PORT=0 reports real bound port", false, String(error));
    }
    if (base) {
      const boundPort = Number(new URL(base).port);
      record("PORT=0 reports real bound port", boundPort > 0, `LOOPBACK_READY ${base}`);
      if (boundPort > 0) {
        const health = await fetch(`http://127.0.0.1:${boundPort}/health`).then((r) => r.json());
        record(
          "health reports the real bound port",
          health.ok === true && health.baseUrl === `http://127.0.0.1:${boundPort}/v1`,
          JSON.stringify(health),
        );
        const malformed = await fetch(`http://127.0.0.1:${boundPort}/v1/chat/completions`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: "{not-json",
        });
        record("malformed body answers 400", malformed.status === 400, `status=${malformed.status}`);
        const oversized = await fetch(`http://127.0.0.1:${boundPort}/v1/chat/completions`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ input: "a".repeat(1_100_000) }),
        });
        const oversizedBody = await oversized.text();
        record("oversized body answers 400", oversized.status === 400, `status=${oversized.status}`);
        record(
          "oversized body error names the 1 MiB limit",
          oversizedBody.includes("request body exceeds 1 MiB"),
          oversizedBody.slice(0, 160),
        );
        const after = await fetch(`http://127.0.0.1:${boundPort}/health`).then((r) => r.json());
        record("server survives rejected bodies", after.ok === true);
        const stderr = proc.output().stderr.toLowerCase();
        record(
          "no unhandled rejection on rejected bodies",
          !stderr.includes("unhandled") && !stderr.includes("unhandledrejection"),
          proc.output().stderr.trim(),
        );
      }
    }
  } finally {
    stop(proc);
    await waitForExit(proc, 500);
  }
}

// 2. Invalid PORT values are rejected before binding.
for (const value of ["abc", "", "   ", "70000", "1.5"]) {
  const proc = startServer({ PORT: value });
  try {
    let ready = false;
    try {
      await waitForReady(proc, 1200);
      ready = true;
    } catch {
      ready = false;
    }
    if (ready) {
      record(`invalid PORT=${JSON.stringify(value)} is rejected`, false, "server started");
    } else {
      const exited = await waitForExit(proc, 1200);
      record(
        `invalid PORT=${JSON.stringify(value)} is rejected`,
        exited.exited && exited.code !== 0,
        exited.exited ? `exit=${exited.code}` : "still running",
      );
    }
  } finally {
    stop(proc);
    await waitForExit(proc, 500);
  }
}

// 3. Shutdown closes active connections instead of waiting for them.
{
  const port = await freePort();
  const proc = startServer({ PORT: String(port) });
  let socket;
  try {
    await waitForReady(proc);
    socket = await new Promise((resolve, reject) => {
      const client = connectTcp(port, "127.0.0.1", () => {
        client.write(
          "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 100\r\n\r\n{\"a\":",
        );
        resolve(client);
      });
      client.on("error", reject);
    });
    await new Promise((resolve) => setTimeout(resolve, 150));
    proc.child.kill("SIGTERM");
    const exited = await waitForExit(proc, 1500);
    record(
      "SIGTERM closes active connections and exits",
      exited.exited && exited.code === 0,
      exited.exited ? `exit=${exited.code}` : "still alive",
    );
  } finally {
    socket?.destroy();
    stop(proc);
    await waitForExit(proc, 500);
  }
}

const failed = results.filter((result) => !result.ok);
console.log(`loopback-server checks: ${results.length - failed.length}/${results.length} passed`);
process.exitCode = failed.length > 0 ? 1 : 0;
