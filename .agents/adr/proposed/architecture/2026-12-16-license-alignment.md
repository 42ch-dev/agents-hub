# ADR: License alignment for Apache-2.0 code extracted into agents-hub

Status: proposed — the owner has not confirmed the license; `002-full-extraction` waits for this record to become implemented

Date: 2026-12-16

## Problem

`agents-hub` is published as MIT: `LICENSE` reads `Copyright (c) 2026 42ch.dev`, and the License sections of `README.md` and `README.zh-CN.md` say MIT. The code that `002-full-extraction` brings in is Apache-2.0: `nexus-agent-host` and `nexus-acp-host` in `nexus` (34,866 `.rs` lines), and the `mindcore` reasoning modules that serve as a driver pattern. `herdr-app` is a third-party Apache-2.0 repository used as a rule source. `docs/step0/evidence-matrix.md` records the same licenses.

Without a decision, each extraction pull request decides on its own how Apache-2.0 files live inside an MIT repository. Section 4 of the Apache License 2.0 binds every distribution of a derivative work: a copy of the license, the copyright and attribution notices kept, modified files marked as modified, and the upstream `NOTICE` passed on when one exists. An Apache-2.0 file dropped into the tree with the root `LICENSE` unchanged makes that `LICENSE` state something false for the file, and nothing records which upstream commit a file came from.

Two facts make the choice harder than "MIT is permissive, copy freely":

- `nexus` was GPL-3.0-only until commit `a404d42c0888923634b24e19cb45f26901ae92fd` (2026-06-23) replaced `LICENSE` with Apache-2.0. 54 of the 240 commits on the two target crates predate it, and both crates were created under the GPL license (`e424aaae6` on 2026-04-17, `e19b3d90e` on 2026-05-15). The Apache-2.0 grant on those lines rests on that relicensing.
- The copyright holder is written four ways across the repositories: `42ch.dev` (`agents-hub` `LICENSE`), `42 Creative Hub` (`nexus` `LICENSE`), `42ch-dev` (the `repository` and `authors` fields of `nexus` and `mindcore`), and `BT.Wood(Tang Bo Hao)` (`mstar-factory` `LICENSE`). The `LICENSE` appendices of `mindcore` and `herdr-app` still read `Copyright [yyyy] [name of copyright owner]`.

## Proposal

Publish `agents-hub` under Apache-2.0.

- `LICENSE` carries the Apache License 2.0 text, with `Copyright 2026 42ch.dev` in its appendix.
- The License sections of `README.md` and `README.zh-CN.md` name Apache-2.0.
- The `license` key of every manifest is `Apache-2.0` (`Cargo.toml` `[workspace.package]`; members inherit it through `license.workspace = true`).

This is the license `nexus` and `mindcore` already carry, so extracted files keep theirs and no extracted code is relicensed.

Extracted files follow four rules, whatever the source:

1. An unmodified file is copied as is. Its source (`repository`, `commit`, `path`) is recorded in `NOTICE`. That record carries the upstream copyright statement, because none of `nexus`, `mindcore` or `herdr-app` puts a license header in its source files.
2. A modified file starts with `SPDX-License-Identifier: Apache-2.0` and a `Modified from <repository> at <commit>: <path>` line (Section 4(b)).
3. `NOTICE` at the repository root holds one `Copyright` line per upstream whose text is in the tree, in the upstream's own wording. `nexus`, `mindcore` and `herdr-app` ship no `NOTICE` file, so Section 4(d) asks for nothing beyond this record.
4. `herdr-app` is re-implemented from the rule it demonstrates and not copied, unless the owner approves the copy in the extraction pull request; an approved copy follows rules 1 to 3 with `herdr-app contributors` as the attribution. MIT-licensed `mstar-factory` code is copied with its MIT notice kept.

The decision takes effect when the owner confirms it in a pull request. That confirmation promotes this record to `implemented/` and is the trigger for starting `002-full-extraction`.

## Alternatives considered

Three options were weighed: dual-license, unify to Apache-2.0, and keep MIT with per-file attribution. The second is the proposal above. The other two lost as follows.

**Dual-license `agents-hub` as `MIT OR Apache-2.0`.** Downstream could keep MIT and still combine with Apache-2.0 code, and Rust tooling reads the expression. It loses because the `MIT` half cannot cover code from `herdr-app`, which only its contributors may relicense, so file-level exceptions return. It loses also because `nexus` and `mindcore` files would be relicensed into the expression, which makes the `nexus` relicensing chain a condition of the extracted code and not only of `agents-hub`'s own. Every consumer then has to be told what `OR` means, for a choice no consumer has asked for.

**Keep MIT, attribute extracted files file by file.** `LICENSE` stays as it is, each extracted file carries `SPDX-License-Identifier: Apache-2.0`, and a `LICENSES/Apache-2.0.txt` next to `NOTICE` holds the upstream text. It loses because the root `LICENSE` then describes only part of the tree, the manifests need `MIT AND Apache-2.0`, and every edit of an extracted file has to keep its header correct. Once the `nexus` crates are in, most of the kernel is Apache-2.0 while the repository says MIT.

## Acceptance criteria

1. The owner confirms the proposal in a pull request, and confirms three copyright facts with it:
   - `42ch.dev`, `42 Creative Hub` and `42ch-dev` name one holder that may relicense `agents-hub`.
   - The `nexus` relicensing in `a404d42c0888923634b24e19cb45f26901ae92fd` covers the full history of `crates/nexus-agent-host` and `crates/nexus-acp-host`.
   - Commits authored under agent identities (`mstar-agent` on the target crates) belong to the same holder.
2. `LICENSE` is the Apache License 2.0 text with `Copyright 2026 42ch.dev` in its appendix, and `git grep -n -w MIT -- LICENSE README.md README.zh-CN.md` prints nothing.
3. `git grep -n -E '^ *"?license"?\s*=' -- '*.toml' '*.json'` prints only `Apache-2.0` or `license.workspace = true`.
4. `NOTICE` exists at the repository root. Every extraction pull request adds its `repository`, `commit` and `path` lines before merge.
5. This record sits in `implemented/architecture/` with a `Decision` section, and `mstar lint --profile mstar --type adr .agents/adr` passes.
6. The first task of `002-full-extraction` checks criteria 2 to 5 before any file is copied.

## Risks

- **License change for existing consumers.** Versions already published stay MIT; later versions are Apache-2.0, which adds notice-keeping and modification-marking duties on redistribution. `mindcore` (Apache-2.0) and `mstar-factory` (MIT) are unaffected. A GPLv2-only consumer could not upgrade, and none is known.
- **The `nexus` relicensing.** If the holder could not relicense the lines written before 2026-06-23, the extracted `nexus` code is not available under Apache-2.0 under any of the three options. The history supports the grant: every author of the 240 commits on the two target crates writes from `hk@btang.cn` or `tech@btang.cn`, except `dependabot[bot]` dependency bumps and one `mstar-agent` commit after the relicensing. The one author outside those identities in the whole repository, `TiefseeMatch`, committed after the relicensing and only under `.github/workflows` and `apps/nexus42`. Criterion 1 turns that reading into a written confirmation.
- **Holder names differ.** `NOTICE` keeps each upstream's wording as written; criterion 1 settles which name `agents-hub` itself uses.
- **`herdr-app` copied by accident.** Rule 4 leaves copying to an owner-approved pull request, where rules 1 to 3 apply.
- **A proposal that stays proposed.** Until the owner confirms, `002-full-extraction` does not start. The confirmation is asked for together with the Killing Experiment result, so one owner decision opens both.
- **Not legal advice.** This record reads license texts and git history; the owner may want counsel before signing criterion 1.
