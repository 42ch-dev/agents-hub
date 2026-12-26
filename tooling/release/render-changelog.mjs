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

import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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
 * Whether the non-empty lines of `needle` appear consecutively in `haystack`.
 *
 * @param {string} haystack
 * @param {string} needle
 * @returns {boolean}
 */
function containsLines(haystack, needle) {
  const lines = haystack
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  const target = needle
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  if (target.length === 0) {
    return true;
  }
  for (let start = 0; start + target.length <= lines.length; start += 1) {
    if (target.every((line, index) => lines[start + index] === line)) {
      return true;
    }
  }
  return false;
}

/**
 * Fold curated parts into one body, dropping a part whose complete lines are
 * already present in the accumulated text. Line-level containment avoids
 * dropping a distinct entry that merely shares a text prefix.
 *
 * @param {(string | null | undefined)[]} parts
 * @returns {string}
 */
function combineCurated(parts) {
  return parts
    .map((part) => part?.trim() ?? "")
    .filter((part) => part.length > 0)
    .reduce((combined, part) => {
      if (containsLines(combined, part)) return combined;
      if (containsLines(part, combined)) return part;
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
 * A `###` group body split into its preamble text and `####` subsections.
 *
 * @param {string} body
 * @returns {{ preamble: string; subsections: { heading: string; body: string }[] }}
 */
function splitSubsections(body) {
  let preamble = "";
  const subsections = [];
  for (const part of (body ?? "").split(/^(?=#### )/m)) {
    const text = part.trim();
    if (text.length === 0) {
      continue;
    }
    if (text.startsWith("#### ")) {
      const [heading, ...rest] = text.split("\n");
      subsections.push({ heading: heading.trim(), body: rest.join("\n").trim() });
    } else {
      preamble = preamble.length > 0 ? `${preamble}\n\n${text}` : text;
    }
  }
  return { preamble, subsections };
}

/**
 * Entries of a generated block that are neither already present nor repeated.
 *
 * @param {string} body
 * @param {Set<string>} known
 * @returns {string[]}
 */
function freshEntries(body, known) {
  const fresh = [];
  for (const entry of groupEntries(body)) {
    if (known.has(entry)) {
      continue;
    }
    known.add(entry);
    fresh.push(entry);
  }
  return fresh;
}

/**
 * Insert fresh entries at the end of a section region, keeping bullets tight.
 * Mutates `lines` and returns it.
 *
 * @param {string[]} lines
 * @param {number} headingIndex
 * @param {number} regionEnd
 * @param {string[]} fresh
 * @returns {string[]}
 */
function insertEntries(lines, headingIndex, regionEnd, fresh) {
  let insert = regionEnd;
  while (insert > headingIndex + 1 && lines[insert - 1].trim() === "") {
    insert -= 1;
  }
  const existing = groupEntries(lines.slice(headingIndex + 1, insert).join("\n").trim());
  const lastIsBullet =
    existing.length > 0 && existing[existing.length - 1].startsWith("- ");
  const formatted = joinEntries(fresh);
  const tight = insert > headingIndex + 1 && lastIsBullet && fresh[0].startsWith("- ");
  const insertedLines = tight ? formatted.split("\n") : ["", ...formatted.split("\n")];
  lines.splice(insert, 0, ...insertedLines);
  return lines;
}

/**
 * Merge generated entries into the curated body: leading top-level prose before
 * the first `### ` group is kept (deduplicated) above the merged groups, an entry
 * already present in the same group or `####` subsection — compared as the
 * complete trimmed text, so one bullet never suppresses another that merely
 * shares a prefix — is not repeated, duplicate generated entries and empty
 * generated groups are dropped, a new entry joins its matching subsection (or
 * its own group tightly) instead of opening a second heading or adding blank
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
  const firstGroup = generated.search(/^### /m);
  const leading = firstGroup === -1 ? "" : generated.slice(0, firstGroup).trim();
  let merged = leading.length > 0 ? combineCurated([leading, curated]) : curated;
  for (const { heading, body } of groups) {
    const { preamble, subsections } = splitSubsections(body);
    let lines = merged.split("\n");
    const groupStart = lines.indexOf(heading);
    if (groupStart === -1) {
      // A generated top-level group never borrows a same-named `####`
      // subsection from another group; append it as its own section.
      const rendered = [];
      const preambleFresh = freshEntries(preamble, new Set());
      if (preambleFresh.length > 0) {
        rendered.push(joinEntries(preambleFresh));
      }
      for (const subsection of subsections) {
        const fresh = freshEntries(subsection.body, new Set());
        if (fresh.length > 0) {
          rendered.push(`${subsection.heading}\n\n${joinEntries(fresh)}`);
        }
      }
      if (rendered.length > 0) {
        const block = `${heading}\n\n${rendered.join("\n\n")}`;
        merged = merged.length > 0 ? `${merged}\n\n${block}` : block;
      }
      continue;
    }
    const groupEnd = () => {
      const next = lines.findIndex(
        (line, index) => index > groupStart && line.startsWith("### "),
      );
      return next === -1 ? lines.length : next;
    };
    const firstSubsection = () => {
      const end = groupEnd();
      const next = lines.findIndex(
        (line, index) => index > groupStart && index < end && line.startsWith("#### "),
      );
      return next === -1 ? end : next;
    };
    if (preamble.length > 0) {
      const end = firstSubsection();
      const known = new Set(groupEntries(lines.slice(groupStart + 1, end).join("\n").trim()));
      const fresh = freshEntries(preamble, known);
      if (fresh.length > 0) {
        lines = insertEntries(lines, groupStart, end, fresh);
      }
    }
    for (const subsection of subsections) {
      const currentEnd = groupEnd();
      const start = lines.findIndex(
        (line, index) =>
          index > groupStart && index < currentEnd && line === subsection.heading,
      );
      if (start !== -1) {
        const next = lines.findIndex(
          (line, index) =>
            index > start &&
            index < currentEnd &&
            (line.startsWith("#### ") || line.startsWith("### ")),
        );
        const end = next === -1 ? currentEnd : next;
        const known = new Set(groupEntries(lines.slice(start + 1, end).join("\n").trim()));
        const fresh = freshEntries(subsection.body, known);
        if (fresh.length > 0) {
          lines = insertEntries(lines, start, end, fresh);
        }
        continue;
      }
      const fresh = freshEntries(subsection.body, new Set());
      if (fresh.length === 0) {
        continue;
      }
      const end = groupEnd();
      const before = lines.slice(0, end);
      while (before.length > 0 && before[before.length - 1].trim() === "") {
        before.pop();
      }
      const after = lines.slice(end);
      const block = ["", subsection.heading, "", ...joinEntries(fresh).split("\n")];
      if (after.length > 0) {
        block.push("");
      }
      lines = [...before, ...block, ...after];
    }
    merged = lines.join("\n");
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
 * same version). Every other section survives untouched. A stable version with
 * no `core` copy also folds the same-core prerelease sections into its body,
 * oldest first, keeping those historical prerelease sections below. Pure.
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
  const keep = preserve ? find(version) : null;
  const parsed = parseVersion(version);
  let curated = body;
  if (parsed?.prerelease === null && core === null && !hasAuthoredBody(keep)) {
    const prereleases = sections
      .filter((entry) => {
        const label = sectionLabel(entry);
        const parsedLabel = label === null ? null : parseVersion(label);
        return (
          parsedLabel !== null &&
          parsedLabel.prerelease !== null &&
          parsedLabel.major === parsed.major &&
          parsedLabel.minor === parsed.minor &&
          parsedLabel.patch === parsed.patch &&
          hasAuthoredBody(entry)
        );
      })
      .reverse();
    if (prereleases.length > 0) {
      let folded = sectionBody(prereleases[0]);
      for (const entry of prereleases.slice(1)) {
        folded = mergeGenerated(folded, sectionBody(entry));
      }
      curated = body ? mergeGenerated(body, folded) : folded;
    }
  }
  const next = withCuratedBody(section ?? null, version, {
    body: curated,
    date,
    keep,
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
      const cliffEnv = { ...process.env };
      if (existsSync(join(root, "tooling/release/pr-links.mjs"))) {
        cliffEnv.AGENTS_HUB_PR_LINKS = "1";
      }
      const cliff = spawnSync(
        "git-cliff",
        ["--tag", `v${version}`, "--unreleased", "-o", renderPath],
        { cwd: root, env: cliffEnv, encoding: "utf8", stdio: ["ignore", "inherit", "inherit"] },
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
