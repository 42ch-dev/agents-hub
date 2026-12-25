#!/usr/bin/env node
/**
 * Resolve `/pull/N` links for rendered changelog entries whose squash commit
 * subject lacked a `(#N)` suffix.
 *
 * git-cliff emits an HTML marker with the commit id after each unlinked entry
 * when `AGENTS_HUB_PR_LINKS=1`; this postprocessor resolves the associated PR
 * through GitHub's `commits/{sha}/pulls` API and replaces the marker with the
 * link, or removes it when no PR is associated. Without markers the text is
 * passed through untouched, so fixture renders stay offline. With
 * `AGENTS_HUB_PR_LINKS_STRICT=1` a missing token or failed lookup exits non-zero
 * instead of omitting links silently.
 *
 * @module tooling/release/pr-links
 */

import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const MARKER_RE = /<!-- pr-link:([0-9a-f]{40}) -->/g;
const TIMEOUT_MS = 15_000;
const CMD_TIMEOUT_MS = 5_000;

function runCommand(command, args) {
  const result = spawnSync(command, args, {
    encoding: "utf8",
    timeout: CMD_TIMEOUT_MS,
    stdio: ["ignore", "pipe", "ignore"],
  });
  if (result.error || result.status !== 0) {
    return "";
  }
  return result.stdout || "";
}

/**
 * Decode a bearer token from a git credential `extraheader` value.
 *
 * @param {string} header
 * @returns {string | null}
 */
export function decodeExtraheaderToken(header) {
  const match = /authorization:\s*basic\s+(\S+)/i.exec(String(header ?? ""));
  if (!match) {
    return null;
  }
  const decoded = Buffer.from(match[1], "base64").toString("utf8").trim();
  const token = /^x-access-token(?::\s*|\s+)(.+)$/i.exec(decoded);
  return token ? token[1].trim() || null : null;
}

/**
 * Resolve a GitHub token: env vars, `gh auth token`, then git extraheader.
 *
 * @param {{ env?: NodeJS.ProcessEnv; run?: (command: string, args: string[]) => string }} [options]
 * @returns {string | null}
 */
export function resolveToken({ env = process.env, run = runCommand } = {}) {
  const direct = (env.GITHUB_TOKEN || "").trim() || (env.GH_TOKEN || "").trim();
  if (direct) {
    return direct;
  }
  const ghToken = run("gh", ["auth", "token"]).trim();
  if (ghToken) {
    return ghToken;
  }
  for (const args of [
    ["config", "--get-all", "http.https://github.com/.extraheader"],
    ["config", "--get-regexp", "^http\\.https://github\\.com/.*extraheader"],
  ]) {
    for (const line of run("git", args).split("\n")) {
      const token = decodeExtraheaderToken(line);
      if (token) {
        return token;
      }
    }
  }
  return null;
}

/**
 * Parse an `owner/repo` slug from a GitHub remote URL.
 *
 * @param {string} url
 * @returns {string | null}
 */
export function parseGitHubRepo(url) {
  const match = /(?:github\.com[:/])([^/]+)\/([^/]+?)(?:\.git)?$/i.exec(url.trim());
  return match ? `${match[1]}/${match[2]}` : null;
}

/**
 * Resolve the repository slug from `GITHUB_REPOSITORY` or `origin`.
 *
 * @returns {string | null}
 */
export function resolveRepo() {
  const fromEnv = process.env.GITHUB_REPOSITORY;
  if (fromEnv && /^[^/]+\/[^/]+$/.test(fromEnv)) {
    return fromEnv;
  }
  const remote = spawnSync("git", ["remote", "get-url", "origin"], { encoding: "utf8" });
  if (remote.status !== 0) {
    return null;
  }
  return parseGitHubRepo(remote.stdout);
}

/**
 * Look up the PR associated with a commit through the GitHub API.
 *
 * @param {{ apiBase?: string; repo: string; sha: string; token?: string | null; strict?: boolean; fetchImpl?: typeof fetch }} options
 * @returns {Promise<number | null>}
 */
export async function lookupPullRequest({
  apiBase = "https://api.github.com",
  repo,
  sha,
  token = null,
  strict = false,
  fetchImpl = fetch,
}) {
  const response = await fetchImpl(
    `${apiBase.replace(/\/$/, "")}/repos/${repo}/commits/${sha}/pulls`,
    {
      headers: {
        Accept: "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28",
        "User-Agent": "agents-hub-release-tooling",
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
      },
      signal: AbortSignal.timeout(TIMEOUT_MS),
    },
  );
  if ((response.status === 404 || response.status === 422) && !strict) {
    return null;
  }
  if (!response.ok) {
    const error = new Error(`HTTP ${response.status}`);
    error.status = response.status;
    throw error;
  }
  const pulls = await response.json();
  if (!Array.isArray(pulls)) {
    return null;
  }
  const candidates = pulls.filter((entry) => Number.isInteger(entry?.number));
  const pull =
    candidates.find((entry) => entry.merge_commit_sha === sha) ??
    candidates.find((entry) => Boolean(entry.merged_at)) ??
    candidates[0];
  return pull ? pull.number : null;
}

/**
 * Replace `<!-- pr-link:SHA -->` markers with `([#N](.../pull/N))` links.
 * Markers without an associated PR are removed.
 *
 * @param {string} text
 * @param {{ repo: string; lookup: (sha: string) => Promise<number | { number?: number } | null>; strict?: boolean }} options
 * @returns {Promise<string>}
 */
export async function applyPrLinks(text, { repo, lookup, strict = false }) {
  if (!text.includes("<!-- pr-link:")) {
    return text;
  }
  const cache = new Map();
  let result = "";
  let last = 0;
  for (const match of text.matchAll(MARKER_RE)) {
    result += text.slice(last, match.index);
    const sha = match[1];
    if (!cache.has(sha)) {
      let resolved = null;
      try {
        resolved = await lookup(sha);
      } catch (error) {
        const status = Number.isInteger(error?.status)
          ? `HTTP ${error.status}`
          : error?.name === "TimeoutError" || error?.name === "AbortError"
            ? "timeout"
            : "lookup error";
        const message = `pr-links: PR lookup for ${sha} failed (${status})`;
        if (strict) {
          throw new Error(message);
        }
        console.error(`${message}; omitting link`);
      }
      cache.set(sha, resolved);
    }
    const resolved = cache.get(sha);
    const number =
      typeof resolved === "object" && resolved !== null ? resolved.number : resolved;
    if (Number.isInteger(number)) {
      result += ` ([#${number}](https://github.com/${repo}/pull/${number}))`;
    }
    last = match.index + match[0].length;
  }
  result += text.slice(last);
  return result;
}

async function main() {
  const text = readFileSync(0, "utf8");
  if (!text.includes("<!-- pr-link:")) {
    process.stdout.write(text);
    return;
  }
  const strict = process.env.AGENTS_HUB_PR_LINKS_STRICT === "1";
  const repo = resolveRepo();
  const token = repo ? resolveToken() : null;
  const apiBase = process.env.GITHUB_API_URL || "https://api.github.com";
  if (strict && (!repo || !token)) {
    console.error(
      `pr-links: strict mode requires a repository and token (${repo ? "no token" : "no repository"})`,
    );
    process.exitCode = 1;
    return;
  }
  const skip = (sha) => {
    console.error(
      `pr-links: PR lookup for ${sha} skipped (${repo ? "no token" : "no repository"}); omitting link`,
    );
    return null;
  };
  let linked;
  try {
    linked = await applyPrLinks(text, {
      repo: repo || "",
      lookup:
        repo && token
          ? (sha) => lookupPullRequest({ apiBase, repo, sha, token, strict })
          : async (sha) => skip(sha),
      strict,
    });
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
    return;
  }
  process.stdout.write(linked);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main();
}
