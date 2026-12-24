#!/usr/bin/env node
/**
 * Resolve `/pull/N` links for rendered changelog entries whose squash commit
 * subject lacked a `(#N)` suffix.
 *
 * git-cliff emits an HTML marker with the commit id after each unlinked entry
 * when `AGENTS_HUB_PR_LINKS=1`; this postprocessor resolves the associated PR
 * through GitHub's `commits/{sha}/pulls` API and replaces the marker with the
 * link, or removes it when no PR is associated. Without markers the text is
 * passed through untouched, so fixture renders stay offline.
 *
 * @module tooling/release/pr-links
 */

import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const MARKER_RE = /<!-- pr-link:([0-9a-f]{40}) -->/g;
const TIMEOUT_MS = 15_000;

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
 * @param {{ apiBase?: string; repo: string; sha: string; token?: string | null; fetchImpl?: typeof fetch }} options
 * @returns {Promise<number | null>}
 */
export async function lookupPullRequest({
  apiBase = "https://api.github.com",
  repo,
  sha,
  token = null,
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
  if (response.status === 404 || response.status === 422) {
    return null;
  }
  if (!response.ok) {
    throw new Error(`GitHub PR lookup for ${sha} failed with HTTP ${response.status}`);
  }
  const pulls = await response.json();
  if (!Array.isArray(pulls)) {
    return null;
  }
  const pull = pulls.find((entry) => Number.isInteger(entry?.number));
  return pull ? pull.number : null;
}

/**
 * Replace `<!-- pr-link:SHA -->` markers with `([#N](.../pull/N))` links.
 * Markers without an associated PR are removed.
 *
 * @param {string} text
 * @param {{ repo: string; lookup: (sha: string) => Promise<number | { number?: number } | null> }} options
 * @returns {Promise<string>}
 */
export async function applyPrLinks(text, { repo, lookup }) {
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
      cache.set(sha, await lookup(sha));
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
  const repo = resolveRepo();
  if (!repo) {
    console.error("pr-links: cannot determine a GitHub owner/repo for PR lookup");
    process.exitCode = 1;
    return;
  }
  const token = process.env.GITHUB_TOKEN || process.env.GH_TOKEN || null;
  const apiBase = process.env.GITHUB_API_URL || "https://api.github.com";
  try {
    const linked = await applyPrLinks(text, {
      repo,
      lookup: (sha) => lookupPullRequest({ apiBase, repo, sha, token }),
    });
    process.stdout.write(linked);
  } catch (error) {
    console.error(`pr-links: ${error.message}`);
    process.exitCode = 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main();
}
