#!/usr/bin/env node
/**
 * Add a release version section to `CHANGELOG.md` from git-cliff, without
 * rebuilding the file.
 *
 * CLI: node tooling/release/render-changelog.mjs <X.Y.Z>
 *
 * git-cliff renders only the new section (`--unreleased`); the committed file's
 * past version sections — curated prose included — are kept verbatim. The curated
 * `## [Unreleased]` body moves into the new section, and the emptied `[Unreleased]`
 * section is dropped.
 *
 * @module tooling/release/render-changelog
 */

import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseVersion, repoRoot } from "./next-version.mjs";

const CHANGELOG = "CHANGELOG.md";
const SECTION_HEADING = /^## \[/m;

/** Marks a version section with no user-visible change. */
export const PLACEHOLDER = "_No user-visible changes._";

/**
 * @param {string} markdown
 * @returns {{ preamble: string; sections: string[] }} `preamble` is everything
 *   before the first `## [` heading; each section starts at its heading.
 */
export function splitSections(markdown) {
  const first = markdown.search(SECTION_HEADING);
  if (first === -1) {
    return { preamble: markdown.replace(/\s*$/, ""), sections: [] };
  }
  return {
    preamble: markdown.slice(0, first).replace(/\s*$/, ""),
    sections: markdown
      .slice(first)
      .split(/^(?=## \[)/m)
      .map((section) => section.replace(/\s*$/, ""))
      .filter((section) => section.length > 0),
  };
}

/**
 * @param {string} section
 * @returns {string | null} The bracketed label of a `## [...]` heading.
 */
export function sectionLabel(section) {
  return /^## \[([^\]]*)\]/.exec(section)?.[1] ?? null;
}

/**
 * Body of the `## [Unreleased]` section, trimmed, or null when absent or empty.
 *
 * @param {string} changelog
 * @returns {string | null}
 */
export function unreleasedBody(changelog) {
  const { sections } = splitSections(changelog);
  const unreleased = sections.find((section) => sectionLabel(section) === "Unreleased");
  if (!unreleased) {
    return null;
  }
  const body = unreleased.replace(/^## \[Unreleased\][^\n]*\n?/, "").trim();
  return body.length > 0 ? body : null;
}

/**
 * Split a git-cliff render into its file header and its section block.
 *
 * @param {string} output
 * @returns {{ header: string; section: string | null }}
 */
export function cliffParts(output) {
  const first = output.search(SECTION_HEADING);
  if (first === -1) {
    return { header: output.trim(), section: null };
  }
  return {
    header: output.slice(0, first).replace(/\s*$/, ""),
    section: output.slice(first).replace(/\s*$/, ""),
  };
}

/**
 * Heading line of a section, or null.
 *
 * @param {string | null} section
 * @returns {string | null}
 */
function headingLine(section) {
  return /^## \[[^\]]*\][^\n]*/.exec(section ?? "")?.[0] ?? null;
}

/**
 * Body of a section, trimmed, without its heading line.
 *
 * @param {string | null} section
 * @returns {string}
 */
function sectionBody(section) {
  return (section ?? "").replace(/^## \[[^\]]*\][^\n]*\n?/, "").trim();
}

/**
 * Whether a section carries authored content rather than being empty or only
 * the generated placeholder.
 *
 * @param {string | null} section
 * @returns {boolean}
 */
function hasAuthoredBody(section) {
  const body = sectionBody(section);
  return body.length > 0 && body !== PLACEHOLDER;
}

/**
 * Fold curated parts into one body, dropping a part already contained in the
 * accumulated text.
 *
 * @param {(string | null | undefined)[]} parts
 * @returns {string}
 */
function combineCurated(parts) {
  return parts
    .map((part) => part?.trim() ?? "")
    .filter((part) => part.length > 0)
    .reduce((combined, part) => {
      if (combined.includes(part)) return combined;
      if (part.includes(combined)) return part;
      return combined.length > 0 ? `${combined}\n\n${part}` : part;
    }, "");
}

/**
 * `### <heading>` groups of a body, in order.
 *
 * @param {string} body
 * @returns {{ heading: string; body: string }[]}
 */
function splitGroups(body) {
  return body
    .split(/^(?=### )/m)
    .map((part) => part.trim())
    .filter((part) => part.startsWith("### "))
    .map((part) => {
      const [heading, ...rest] = part.split("\n");
      return { heading: heading.trim(), body: rest.join("\n").trim() };
    });
}

/**
 * Bullet entries of a group body; content without bullets is one entry.
 *
 * @param {string} body
 * @returns {string[]}
 */
function groupEntries(body) {
  return body
    .split(/\n(?=- )/)
    .map((part) => part.trim())
    .filter((part) => part.length > 0);
}

/**
 * Join group entries tightly (`\n`) between consecutive bullet items and with a
 * blank line (`\n\n`) around non-bullet prose.
 *
 * @param {string[]} entries
 * @returns {string}
 */
function joinEntries(entries) {
  let out = "";
  for (let index = 0; index < entries.length; index += 1) {
    if (index > 0) {
      const sep =
        entries[index - 1].startsWith("- ") && entries[index].startsWith("- ") ? "\n" : "\n\n";
      out += sep;
    }
    out += entries[index];
  }
  return out;
}

/**
 * Merge generated entries into the curated body: an entry already present in the
 * same group — compared as the complete trimmed text, so one bullet never
 * suppresses another that merely shares a prefix — is not repeated, duplicate
 * generated entries and empty generated groups are dropped, a new entry joins
 * its own group tightly instead of opening a second heading or adding blank
 * lines between bullets, and a group the curated body lacks is appended.
 *
 * @param {string} curated
 * @param {string} generated
 * @returns {string}
 */
function mergeGenerated(curated, generated) {
  const groups = splitGroups(generated);
  if (groups.length === 0) {
    const text = generated.trim();
    if (text.length === 0) {
      return curated.replace(/\n{3,}/g, "\n\n");
    }
    const plain = new Set(
      curated
        .split(/\n{2,}/)
        .map((part) => part.trim())
        .filter((part) => part.length > 0),
    );
    if (plain.has(text)) {
      return curated.replace(/\n{3,}/g, "\n\n");
    }
    return (curated.length > 0 ? `${curated}\n\n${text}` : text).replace(/\n{3,}/g, "\n\n");
  }
  const known = new Map(
    splitGroups(curated).map(({ heading, body }) => {
      const entries = groupEntries(body);
      return [
        heading,
        {
          entries: new Set(entries),
          lastIsBullet: entries.length > 0 && entries[entries.length - 1].startsWith("- "),
        },
      ];
    }),
  );
  let merged = curated;
  for (const { heading, body } of groups) {
    const state = known.get(heading);
    const fresh = [];
    const seen = new Set();
    for (const entry of groupEntries(body)) {
      if (state?.entries.has(entry) || seen.has(entry)) {
        continue;
      }
      seen.add(entry);
      fresh.push(entry);
    }
    if (fresh.length === 0) {
      continue;
    }
    const lines = merged.split("\n");
    const start = lines.indexOf(heading);
    const formatted = joinEntries(fresh);
    if (start === -1) {
      merged =
        merged.length > 0
          ? `${merged}\n\n${heading}\n\n${formatted}`
          : `${heading}\n\n${formatted}`;
      known.set(heading, {
        entries: new Set(fresh),
        lastIsBullet: fresh[fresh.length - 1].startsWith("- "),
      });
      continue;
    }
    let insert = lines.findIndex((line, index) => index > start && line.startsWith("### "));
    if (insert === -1) {
      insert = lines.length;
    }
    while (insert > start + 1 && lines[insert - 1].trim() === "") {
      insert -= 1;
    }
    const tight = insert > start + 1 && Boolean(state?.lastIsBullet) && fresh[0].startsWith("- ");
    const insertedLines = tight ? formatted.split("\n") : ["", ...formatted.split("\n")];
    lines.splice(insert, 0, ...insertedLines);
    merged = lines.join("\n");
    for (const entry of fresh) {
      state?.entries.add(entry);
    }
    if (state) {
      state.lastIsBullet = fresh[fresh.length - 1].startsWith("- ");
    }
  }
  return merged.replace(/\n{3,}/g, "\n\n");
}

/**
 * Place the curated body directly under a section's heading, before the
 * generated groups. A missing — or rendered but empty — section carries the
 * placeholder when there is no curated body.
 *
 * `keep` is an existing section for this version: its heading (date included)
 * and body are preserved, so edits made on the release pull request survive a
 * re-render. `core` is the prepared stable section a prerelease copies from
 * when its own section does not exist yet; the core section itself is untouched.
 * Pure.
 *
 * @param {string | null} section Section text starting at its `## [` heading.
 * @param {string} version
 * @param {{ body?: string | null; date: string; keep?: string | null; core?: string | null }} options
 *   `date` is YYYY-MM-DD; `body` is the curated `[Unreleased]` block.
 * @returns {string}
 */
export function withCuratedBody(section, version, { body, date, keep = null, core = null }) {
  // An existing authored section is the release's note: keep it as the base
  // and never merge generated entries into it, but still fold curated content.
  if (hasAuthoredBody(keep)) {
    const combined = combineCurated([sectionBody(keep), body, sectionBody(core)]);
    return `${headingLine(keep)}\n\n${combined}\n`;
  }
  const curated = combineCurated([body, sectionBody(core)]);
  const below = mergeGenerated(curated, sectionBody(section));
  const generated = sectionLabel(section ?? "") === version ? headingLine(section) : null;
  const heading = headingLine(keep) ?? generated ?? `## [${version}] - ${date}`;
  return `${heading}\n\n${below || PLACEHOLDER}\n`;
}

/**
 * Prepend the new version section to the committed file and drop the
 * `[Unreleased]` section (and, unless `preserve` keeps it, any section for the
 * same version). Every other section survives untouched. Pure.
 *
 * @param {string} existing Committed `CHANGELOG.md` ("" when there is none).
 * @param {string} version
 * @param {{ section?: string | null; body?: string | null; date: string; header?: string; core?: string | null; preserve?: boolean }} options
 *   `section` is the git-cliff render; `header` supplies the preamble when the
 *   committed file has none; `core` is the prepared stable version a prerelease
 *   copies its notes from; `preserve` keeps an existing section for `version`.
 * @returns {string}
 */
export function renderRelease(existing, version, { section, body, date, header, core = null, preserve = false }) {
  const { preamble, sections } = splitSections(existing);
  const kept = sections.filter((entry) => {
    const label = sectionLabel(entry);
    return label !== "Unreleased" && label !== version;
  });
  const find = (label) =>
    label === null ? null : (sections.find((entry) => sectionLabel(entry) === label) ?? null);
  const next = withCuratedBody(section ?? null, version, {
    body,
    date,
    keep: preserve ? find(version) : null,
    core: find(core),
  });
  const head = preamble.length > 0 ? preamble : (header?.trim() ?? "");
  const parts = [...(head.length > 0 ? [head] : []), next, ...kept].map((part) =>
    part.replace(/\s*$/, ""),
  );
  return `${parts.join("\n\n")}\n`;
}

/**
 * @returns {string} UTC date as YYYY-MM-DD.
 */
export function todayUtc() {
  return new Date().toISOString().slice(0, 10);
}

/**
 * @param {string[]} argv
 */
function main(argv) {
  const usage =
    "Usage: node tooling/release/render-changelog.mjs <X.Y.Z[-pre]> [--core <X.Y.Z>] [--preserve]";
  let version = null;
  let core = null;
  let preserve = false;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--preserve") {
      preserve = true;
    } else if (arg === "--core" && index + 1 < argv.length) {
      core = argv[index + 1];
      index += 1;
    } else if (arg.startsWith("-") || version !== null) {
      console.error(usage);
      process.exitCode = 1;
      return;
    } else {
      version = arg;
    }
  }
  const parsed = parseVersion(version ?? "");
  if (!parsed) {
    console.error(`render-changelog: invalid SemVer "${version ?? ""}"`);
    process.exitCode = 1;
    return;
  }
  // The copy source is the stable core a prerelease announces, and nothing else:
  // a stable target has no prepared section to inherit from.
  const ownCore = `${parsed.major}.${parsed.minor}.${parsed.patch}`;
  if (core !== null) {
    const parsedCore = parseVersion(core);
    if (!parsedCore || parsedCore.prerelease !== null || core !== ownCore) {
      console.error(
        `render-changelog: --core must be the stable core ${ownCore} of ${version}`,
      );
      process.exitCode = 1;
      return;
    }
  }

  const root = repoRoot();
  const changelogPath = join(root, CHANGELOG);
  let existing = "";
  try {
    existing = readFileSync(changelogPath, "utf8");
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  // A declared copy source must exist: rendering without it would silently drop
  // the prepared notes the cut is supposed to carry.
  if (
    core !== null &&
    !splitSections(existing).sections.some((entry) => sectionLabel(entry) === core)
  ) {
    console.error(
      `render-changelog: --core ${core} has no prepared "## [${core}]" section in ${CHANGELOG}`,
    );
    process.exitCode = 1;
    return;
  }
  const curated = unreleasedBody(existing);
  const existingSection = splitSections(existing).sections.find(
    (entry) => sectionLabel(entry) === version,
  );
  const preserved =
    preserve && existingSection !== undefined && hasAuthoredBody(existingSection);

  // Failure paths set exitCode and return so the scratch dir still goes away.
  const scratch = preserved ? null : mkdtempSync(join(tmpdir(), "agents-hub-cliff-"));
  const renderPath = scratch === null ? null : join(scratch, "section.md");
  try {
    let header = null;
    let section = null;
    if (!preserved) {
      const cliff = spawnSync(
        "git-cliff",
        ["--tag", `v${version}`, "--unreleased", "-o", renderPath],
        { cwd: root, encoding: "utf8", stdio: ["ignore", "inherit", "inherit"] },
      );
      if (cliff.error) {
        console.error(`render-changelog: git-cliff failed: ${cliff.error.message}`);
        process.exitCode = 1;
        return;
      }
      if (cliff.status !== 0) {
        console.error(`render-changelog: git-cliff exited ${cliff.status}`);
        process.exitCode = cliff.status ?? 1;
        return;
      }
      ({ header, section } = cliffParts(readFileSync(renderPath, "utf8")));
    }
    writeFileSync(
      changelogPath,
      renderRelease(existing, version, {
        section,
        body: curated,
        date: todayUtc(),
        header,
        core,
        preserve,
      }),
      "utf8",
    );
  } finally {
    if (scratch !== null) rmSync(scratch, { recursive: true, force: true });
  }

  console.log(
    preserved
      ? `Preserved existing ${CHANGELOG} section for v${version}.`
      : `Rendered ${CHANGELOG} for v${version}${curated ? " with the curated Unreleased body" : ""}` +
          `${core ? ` from the prepared ${core} section` : ""}.`,
  );
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main(process.argv.slice(2));
}
