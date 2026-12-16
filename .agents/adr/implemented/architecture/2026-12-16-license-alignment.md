# ADR: License alignment for Apache-2.0 code extracted into agents-hub

Status: implemented — owner confirmed Apache-2.0 alignment on 2026-12-16

Date: 2026-12-16

## Problem

`agents-hub` must distribute `nexus-agent-host` and `nexus-acp-host` from `nexus`, reasoning modules from `mindcore`, and any approved code from `herdr-app` under Apache-2.0. Keeping the repository under MIT would leave its root license inconsistent with those files and would not record which upstream commit each extracted file came from.

Apache License 2.0 section 4 requires redistributors to provide the license, retain copyright and attribution notices, mark modified files, and pass on an upstream `NOTICE` when one exists. Copying Apache-2.0 files without those obligations makes the repository's license and provenance inaccurate.

The `nexus` target crates were created under GPL-3.0-only and were relicensed in commit `a404d42c0888923634b24e19cb45f26901ae92fd`. The holder names in the participating repositories also differ: `42ch.dev`, `42 Creative Hub`, `42ch-dev`, and `BT.Wood(Tang Bo Hao)` in `mstar-factory`. Extraction therefore depends on an explicit project-wide license decision and written confirmation of the holder facts, not on treating every permissive-license notice as equivalent.

## Decision

`agents-hub` is licensed under Apache-2.0. The root `LICENSE` contains the Apache License 2.0 text with `Copyright 2026 42ch.dev` in its appendix. Both README License sections name Apache-2.0. The workspace manifest declares `license = "Apache-2.0"`, and members inherit it through `license.workspace = true`.

Every extraction into the tree follows four rules:

1. An unmodified upstream file is copied as-is. Root `NOTICE` records its `repository`, exact `commit`, and original `path`, preserving the upstream copyright wording.
2. A modified file begins with `SPDX-License-Identifier: Apache-2.0` and `Modified from <repository> at <commit>: <path>`.
3. Root `NOTICE` contains one `Copyright` line per upstream represented in the tree, in that upstream's own wording. Any required text from an upstream `NOTICE` is retained as well. Each extraction pull request appends its `repository`, exact `commit`, original `path`, and `copyright` records before merge; modified-file records also name the destination path.
4. `herdr-app` is used as a rule reference and is not copied unless the owner approves the copy in the extraction pull request. Approved copies follow rules 1 through 3 with `herdr-app contributors` attribution. MIT-licensed `mstar-factory` code retains its MIT notice.

The owner confirmed these copyright facts on 2026-12-16:

- `42ch.dev`, `42 Creative Hub`, and `42ch-dev` identify one holder entitled to relicense `agents-hub`.
- The `nexus` relicensing commit `a404d42c0888923634b24e19cb45f26901ae92fd` covers the full history of `crates/nexus-agent-host` and `crates/nexus-acp-host`.
- Commits authored under the `mstar-agent` identity on the target crates belong to that same holder.

These confirmations are recorded as owner-provided facts, not independent legal conclusions. Raw license and history evidence stays in gitignored `.mstar/` iteration evidence rather than a tracked process document.

## Alternatives considered

**Dual-license `agents-hub` as `MIT OR Apache-2.0`.** This would let downstream consumers retain MIT while combining the tree with Apache-2.0 code, and Rust tooling supports license expressions. It loses because the MIT half cannot authorize `herdr-app` code, so file-level exceptions would still be needed. It would also apply the combined expression to extracted files, making the `nexus` relicensing chain part of the project's own licensing expression and requiring consumers to interpret `OR` without a demonstrated need.

**Keep MIT and attribute each extracted Apache-2.0 file individually.** The root `LICENSE` would remain MIT, extracted files would carry `SPDX-License-Identifier: Apache-2.0`, and a separate Apache-2.0 license text would sit beside `NOTICE`. This loses because the root license would describe only part of the tree, manifests would need a combined expression, and each edit would have to preserve per-file provenance. With the `nexus` crates extracted, most of the kernel would be Apache-2.0 while the repository continued to identify itself as MIT.

## Consequences

- **License change.** Versions already published remain under MIT. Later versions are distributed under Apache-2.0, adding license-copy, notice-retention, and modification-marking obligations on redistribution. `mindcore` remains Apache-2.0 and `mstar-factory` remains MIT.
- **Relicensing dependence.** Apache-2.0 extraction from the two `nexus` crates depends on the owner-confirmed scope of commit `a404d42c0888923634b24e19cb45f26901ae92fd`. If that confirmation proves incorrect, those extracted lines must not be distributed under Apache-2.0 regardless of the project's own license.
- **Holder attribution.** `NOTICE` preserves each upstream's wording. The owner's single-holder confirmation fixes `42ch.dev` as this repository's own attribution without rewriting upstream notices.
- **Provenance maintenance.** Every extraction pull request adds complete `NOTICE` records before merge. Review rejects any extracted file without a matching record and any modified file missing the required SPDX and modification headers.
- **Copy boundary.** `herdr-app` copying requires explicit owner approval in the extraction pull request. Without that approval, implementation follows the demonstrated rule instead of copying source.
- **Compatibility cost.** Consumers that require a GPLv2-only license cannot adopt later versions under Apache-2.0; no such consumer is known. Earlier MIT releases remain available under their original terms.
- **Legal review.** This record applies license texts and records owner-confirmed facts. It does not provide legal advice or replace legal review where an owner considers it necessary.
