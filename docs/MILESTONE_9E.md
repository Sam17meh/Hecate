# Milestone 9E — Regression and release acceptance

## Windows-first acceptance scope

The approved 9E.4 scope adjustment applies only to this release review.
The original specification below remains the record for full three-platform
acceptance. Its planning statuses and three-host gate describe that original
scope. The historical 9E.3 decision remains unchanged.

**Windows source candidate under review**

`79823CF86EEEC190E35F5FC448D1B5D8FD01A26BBFC954F2FFFBC3F926A030DA`

The ID covers 120 frozen files after the accepted F1.1 test-only change.
This documentation supplement sits outside that inventory. It does not
identify a new tested tree. The 9D.5.1 results and superseded 9E.1 identity
do not qualify as validation of this candidate.

### Windows decision criteria

1. Verify all 120 files before and after validation. Carry forward the accepted
   source review with the F1.1 delta, its independent review and the corrected
   candidate's Windows evidence. Preserve the earlier failure record.
2. For this decision only, require the Windows row of the native matrix and
   one independently reviewed Windows evidence set for 9E.3. Keep all other
   checks, warnings, failure rules and independent gates. Record a scoped
   decision against that evidence before closing 9E.4.
3. Require native x64 MSVC, Rust 1.99.1 with matching tools, formatting,
   locked compilation, whitespace and documentation checks, and a serial
   run matching every Windows test by binary and name. The corrected run
   passed 526 of 526 with zero failures or omissions. F1.1 passed. The
   separately accepted elevated O1 run verified reparse-point assertions.
   Count that repeat as coverage evidence only.
4. Require all thirteen [mandatory rows](#mandatory-acceptance-matrix)
   for Windows. Preserve the resource limits, original ownership, abstention,
   complete diff, interactive full-hash approval, single-use authorization,
   application verification and guarded rollback. Record gaps, risks and
   independent disposition. Missing mandatory proof still blocks closure.

### Deferred validation and distribution

Native Linux x64 and Apple silicon macOS validation move to a future
milestone. Neither has a support or compatibility claim. Both rows remain
open for full cross-platform acceptance under the original criteria.
CI configuration cannot close them. Require evidence for the same identified
candidate or renew affected gates if the candidate changes.

Windows source readiness is pending independent sign-off. Hosted package
verification and clean-machine testing remain separate distribution gates.
No minimum Windows version, published binary, tag or release follows from
this decision. See the [Windows guide](../WINDOWS.md).

## Original three-platform specification

**Proposed specification for review. Execution pending.** Decide whether one
identified Milestone 9 candidate preserves the accepted behavior on Windows,
Linux and macOS. Record a separate distribution decision. This document
authorizes no implementation, publication, tag or release.

## Candidate and evidence

Start from the independently reviewed 9D.5.1 project inventory. Its 119-file
`after.txt` has SHA-256
`72FBEBE9A0AD8A862490548187ED268866DEB04B96C9931108B9D6F6E9477C41`.
The review ZIP has SHA-256
`69BBE2881DA5F771A70F43EEE5AFBFE8BB93330D922AE8C0E8F03E99F2BB5C96`.
The accepted Windows evidence records 526 successes. It predates this plan.

1. Compare every original path and byte hash against that inventory. The
   expected planning delta is this document alone. Explain and independently
   approve any other delta before testing. Preserve all uncommitted work.
2. Freeze the candidate including this document, fixtures, manifests, lockfile,
   scripts and workflows. Record relative paths, sizes, SHA-256, relevant file
   modes and the inventory digest. Exclude build products, distribution output,
   version-control metadata and external evidence. Record commit and tree IDs
   if published under separate authorization. An ID alone cannot attest to
   uncommitted files.
3. Verify the same source bytes on each host before and after the run.
   Investigate missing files, line-ending conversion, substitution or drift.
   Keep logs and manifests outside the candidate. Identify the actual tested
   revision for CI, including any generated merge revision.

## Native validation matrix

Use Rust 1.99.1 stable with its matching Cargo and rustfmt for the proposed
reproducible acceptance run. This matches the reviewed Windows compiler and
the [Windows package configuration](../.github/workflows/windows-package.yml).
It establishes no minimum Rust version. Use native runners and host-default
targets. Record the actual OS version, architecture, runner image, compiler
host, active toolchain, linker, Git version and relevant filesystem constraints.

| Required host | Proposed native target | Prerequisites and risks | Evidence at planning |
|---|---|---|---|
| Windows x64 | `x86_64-pc-windows-msvc` | MSVC tools and Windows SDK. Review ordinal paths, reparse points, hard links, file locks and the profile canonicalization warning. | Archived 9D.5.1 pass. Candidate confirmation pending. |
| Linux x64 | `x86_64-unknown-linux-gnu` | Native GNU/Linux with C/C++ build tools. Check Unix links, permissions, hostile filenames and subprocess cleanup. | Pending |
| macOS Apple silicon | `aarch64-apple-darwin` | Native Apple Clang and SDK. Check temporary-directory ancestry, filesystem case behavior and verified Git custody. | Pending |

A native Intel Mac (`x86_64-apple-darwin`) can satisfy the macOS row if
identified in the checkpoint record. Claim only the architecture exercised.
Cross-compilation, emulation and another host's results cannot fill a row.
Before counting a run, verify and record that the active `rustc`, Cargo and
rustfmt all belong to the selected Rust 1.99.1 toolchain. Any alternative
toolchain requires an explicitly documented acceptance exception. Verify all
three tools against the approved alternative in that case.

Run from the verified root on each host in a future authorized validation
session. Use a writable isolated temporary directory, fixture-compatible Git
and local mocks. Require no live GitHub or model credentials. Run HECATE's
own tests only.

```text
rustc -Vv
cargo -V
rustfmt --version
cargo fmt --check
cargo check --locked
cargo test --locked -- --test-threads=1
```

Capture each command, exit status, stdout, stderr and duration. Check changed
lines for trailing whitespace and conflict markers. Verify local Markdown
links and anchors in README, AGENTS and the documentation set against the
candidate, including this file. Record counts and unresolved targets. The
previous 103 links and 10 anchors are historical counts.

| Suite | Windows reference | Linux and macOS expectation |
|---|---:|---|
| Binary unit tests | 512 | All applicable tests, reconcile platform guards by name |
| Contribute CLI | 7 | 7 |
| Menu CLI | 2 | 2 |
| Planning CLI | 3 | 3 |
| Terminal output | 2 | 3 including the [Unix hostile-path test](../tests/terminal_output.rs) |
| Total | 526 | Native unit count plus 15 integration tests |

Reconcile harness summaries with successful test names per binary. Require
zero failures, no filters and no unexplained ignored, missing or renamed tests.
Account for each platform difference with its source guard, including platform
modules. Investigate early returns that skip an applicable safety assertion.
Preserve failed-run logs and explain each retry. Review every warning for
impact on coverage or safety. A timeout or missing prerequisite leaves the
row pending. Classifying a failure as environmental requires recorded
supporting evidence and independent review. A successful retry alone cannot
establish the original cause. Affected mandatory rows remain pending until
all required checks pass with zero failures on the identified candidate in
an accepted native environment.

The [existing CI matrix](../.github/workflows/ci.yml) tracks stable Rust and
uses the default scheduler. Capture its results separately when available.
A green default run alone does not establish the serial gate. No workflow
change or remote trigger is required by this plan.

## Mandatory acceptance matrix

For each row attach the candidate ID, source symbol or invariant, exact test
names and log locations, applicable hosts, reviewer and pass, fail or pending
decision. Use existing tests and source inspection together. Trace the ten
[9A scenarios](MILESTONE_9A.md) to these rows, including the positive path,
duplicate and resolved issues, ambiguity, unsupported scope and no advice.
Document producer-unreachable combinations with the enforcing invariant.

| ID | Required observation | Evidence to inspect |
|---|---|---|
| W1 Discover | Original rank, top ten and coverage survive. One Opportunity evaluation per displayed issue feeds standalone 9B and detail. No Chain or cross-issue citation. | [CLI](../src/cli.rs) `discover_shares_one_evaluation_per_displayed_issue`, empty and unavailable cases |
| W2 Plan | One selected discovery member and generated PlanInput retain original review context, Base Plan, coverage and unchanged schema-v1 bytes. Advisory failure leaves ordinary output. | [Plan tests](../src/intelligence/plan/tests.rs), [assembly tests](../src/intelligence/plan/assembly/tests.rs), PlanReview and CLI fallback |
| W3 Prepare | Same owner and Base Plan, Prepare stage. Advisory and preview precede explicit workspace consent. Refusal creates nothing. Plan and Prepare exclude Patch. | [CLI](../src/cli.rs) `plan_and_prepare_show_intelligence_while_contribute_suppresses_full_display`, [workspace](../src/workspace.rs) |
| W4 Contribute | File and generated proposals retain the exact WorkspaceResult, PlanInput, optional accepted intent, ValidatedReview and ValidatedPatch. Contribute requires Patch Correspondence. Evaluate once and reuse the same assessment for synthesis and detail. Assembly failure discloses limits and reuses available detail without retry. | [Review tests](../src/contribution_cli/tests/patch_review.rs) including both proposal modes and standalone failure, [adapter](../src/intelligence/plan/assembly/chain/synthesis/advisory.rs) |
| P1 Ownership | Reject duplicate roles, different snapshot or selected issue, equal-looking independent generations, stored substitutions, foreign acceptance, review, operation or citations. Resolve both sides within the issuing assembly and original report. Display ordinals never authenticate identity. | [Assembly](../src/intelligence/plan/assembly.rs), [chain tests](../src/intelligence/plan/assembly/chain/tests.rs), [9C](MILESTONE_9C.md) |
| P2 Availability | Separate NotRequested, Unavailable and Available, including empty and incomplete. Missing required assessment yields RequiredAssessmentUnavailable. Optional failures limit dependent conclusions only. Keep producer uncertainty and evidence truncation distinct. | Chain and review tests, [9D fallback and supplemental states](MILESTONE_9D.md). CLI does not request Relationships, LocalPatterns or Cargo. No fabricated empty Cargo or failed foreign Intent. |
| D1 Advice | Preserve producer action, support, target and all citations. Cargo supplies no advice. Reconciliation precedes duplicate then resolved verification, scoped gaps, investigation and exploration. Check stage-primary, role, action and full ID tie order under permutation. Group only the accepted same-reference singleton inspections. | [9B selector](../src/intelligence/decision.rs), [synthesis tests](../src/intelligence/plan/assembly/chain/synthesis/tests.rs) |
| D2 Outcomes | Preserve both conflicting requirements. Separate agreement, complementary observations, contradictions and gaps by typed question. Priority cannot resolve a conflict. Preserve unrelated advice and insufficient multi-citation outcomes. Distinguish no recommendation from insufficient evidence, including [9B Plan truncation](MILESTONE_9B.md). No clearance or independent-proof claim. | [Classifier](../src/intelligence/plan/assembly/chain/synthesis/classification.rs), synthesis and producer tests. Duplicate canonical checks currently prevent opposite definitive answers for one such check. |
| R1 Resources | Verify input, traversal, retention and presentation accounting below. Compare canonical results under reordered inputs. No evidence acquisition or external operations in selection or synthesis. | [Bounded analysis](../src/intelligence/plan/assembly/chain/synthesis/bounds.rs), synthesis `bounded_*` tests |
| R2 Rendering | Trace original role-local citations and both grouped sources. Complete units or explicit omission. No control injection, split escape, partial recommendation or silent loss of selected conflicts. | [Advisory](../src/cli/advisory.rs), CLI `detail_*` regressions, [terminal escaping](../src/terminal/escape.rs), review tests |
| S1 Consent | Both modes validate before review. Advisory precedes complete diff and interactive full-hash approval. Wrong hash, pasted input, noninteractive approval, substitution and changed targets fail closed. No advisory outcome grants consent. | [Validation](../src/agent/patch_validation.rs), [approval](../src/agent/patch_approval.rs), [Contribute](../src/contribution_cli.rs) |
| S2 Application | Inspect one-use approval consumption, staging, verification before mutation, result checks, guarded reverse rollback and preserved recovery artifacts. No automatic application, shell tool, repository test execution or publication. | [Application](../src/agent/patch_application.rs), [security limits](SECURITY.md), [runtime](AGENT_RUNTIME.md) |
| L1 Documentation | Reconcile command examples, ownership, fallback, safety, support claims and limits with actual source and recorded host results. | [README](../README.md), [architecture](ARCHITECTURE.md), [roadmap](ROADMAP.md), [Windows guidance](../WINDOWS.md) and 9A–9E |

### Resource checks for R1 and R2

- **R1.** Verify the existing report-construction limits in
  [Milestone 9A](MILESTONE_9A.md), lines 11–14. The maxima are 256 evidence
  entries per report, 64 references per list, 32 uncertainties per list and
  4,096 bytes per validated field.
- Seven roles, at most 64 findings and 64 recommendations per role, 448 of
  each overall, 28,672 references, 100,128 unordered pairs, 256 retained
  relationships including the selected conflict and one primary check.
- Count examined pairs before matching. Separate unary checks, no shared
  identity, no relation, unexamined pairs and omissions. Retain both conflict
  kinds equally first, then gaps, agreement and complementary observations.
  Verify canonical order, selected-conflict displacement and exact omission
  counts. Continue after retention fills.
- With reduced test budgets preserve established selected conflicts, otherwise
  abstain when unexamined partners could affect the selected question. Keep
  no-primary outcomes. Do not require production exhaustion to demonstrate this.
- Verify 900 characters per Discover summary, 3,000 per other summary within
  12,000-character intelligence sections, 12,000 for Discover detail, six
  displayed relationships per full advisory and 180 escaped characters per
  untrusted field including markers. Check six Discover findings, three evidence
  items each and twelve suggestions. Separate display omissions from retention,
  processing and producer limits. The complete patch preview is independent.

## Risks and release limits

| Risk | Required disposition |
|---|---|
| Runner drift, Git or temporary-path incompatibility, flaky provider timeout | Preserve diagnostics and compare hosts. Never weaken custody or substitute a retry for investigation. |
| Misleading certainty or identity | Block on detached joins, lost evidence, hidden limitations or approval language. Matching bytes alone cannot prove owner identity. |
| Platform filesystem differences | Review symlink, reparse, hard-link, case and executable identity coverage. Preserve documented workspace race limits and non-atomic multi-file recovery limits. |
| Distribution overclaim | Native test success covers the observed source and target only. Record hosted package verification and clean-machine testing separately. Do not infer binary support, minimum OS compatibility or crash atomicity. |
| Evidence disclosure | Keep credentials, live proposal content and sensitive paths out of shared evidence. Record redactions and retain verifiable source identities. |

## Independent checkpoints and closure

**Stop after each checkpoint.** Work may advance only after an independent
reviewer records acceptance. Each record must identify the candidate, deliverables,
supporting evidence, unresolved findings, reviewer and decision. A pending or
rejected checkpoint blocks progression. Acceptance with non-blocking
observations permits progression only when the record documents each
observation and none invalidates a mandatory requirement. Even after acceptance,
implementation or execution of the next checkpoint requires separate authorization.

The minimum evidence for each checkpoint is listed below.

1. **9E.1 — Candidate review.** Provide the candidate manifest, baseline
   comparison, native platform selection and expected test inventory.
   Approve the scope and resolve any unexpected delta first.
2. **9E.2 — Regression review.** Provide the completed source and regression
   assessment for W1–S2, mapping each row to existing tests and any coverage gaps.
   Review resource arithmetic and ownership independently. Escalate a concrete
   defect or missing mandatory proof for separate correction authorization.
3. **9E.3 — Native evidence review.** Provide three native validation evidence
   sets with serial run logs and reconciled platform results. Have an
   independent reviewer reconcile names, platform guards, warnings, failures,
   candidate identity and applicable matrix evidence. A changed candidate
   needs renewed evidence for the affected gates.
4. **9E.4 — Readiness decision.** Provide the completed acceptance matrix,
   L1 documentation assessment, disposition of each risk and final independent
   decision. Review proposed release notes covering advisory workflows,
   provenance limits, unavailable evidence,
   human consent, tested targets and known gaps. Archive the matrix, manifests,
   command logs, checksums, exceptions and signed-off review decision.

**Close Milestone 9 only when** all mandatory rows and native gates pass on
the identified candidate, evidence is independently reproducible, documentation
checks pass and no unresolved safety, provenance or acceptance blocker remains.
Missing proof means pending. A demonstrated regression blocks acceptance.
Record distribution readiness separately, including outstanding packaging
gates. Closure grants no permission to publish, create a tag or run a release.

**Optional only.** Exact notice-threshold fixtures, optimization of escaped
field allocation, README wording polish, extra architectures and performance
benchmarks do not gate closure. Revisit only with separate approval or new
evidence of a defect. No redesign of accepted 9A–9D policies, new acquisition,
rules, serialization, dependencies, authorization changes or CI edits belong
to this specification.
