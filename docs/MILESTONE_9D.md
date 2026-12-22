# Milestone 9D — Advisory CLI decision integration

The four workflows share the presentation contract below.
[9A](MILESTONE_9A.md) defines the questions and safety
boundary, [9B](MILESTONE_9B.md) selects within one report and
[9C](MILESTONE_9C.md#bounded-synthesis) owns compatible cross-report decisions.
See the [architecture](ARCHITECTURE.md) and [roadmap](ROADMAP.md) for the
existing workflow and approval contracts.

## Objective and ownership

Show which existing human check deserves attention first, its original evidence,
unresolved questions and the limits of the assessment. Preserve the detailed
intelligence sections. The application retains the original owners. Intelligence
admits sources and determines outcomes, groups, ordering and relationships.
Presentation borrows those results, formats them and accounts for display limits.
Keep integration crate-private. For borrowed Chain analyses use scoped access
while the Chain, synthesis and analysis are alive. Call `analyze()` once and
read outcome, retained relationships and coverage from that same result.

| Workflow | Required assessment | Operation | Placement |
|---|---|---|---|
| Discover | Opportunity for this issue | 9B Discover | Within each displayed issue before Opportunity Intelligence |
| Plan | Base Plan | 9C Plan | After justification, before Plan Intelligence |
| Prepare | Base Plan | 9C Prepare | During plan display before workspace confirmation |
| Contribute | Patch Correspondence | 9C Contribute | After validation and before the complete preview |

## Availability and completeness

Keep six dimensions independent. An **Available** report may simultaneously
have incomplete coverage, uncertain findings and truncated evidence.

1. Acquisition is `NotRequested` for work never selected, `Unavailable` for
   requested work without a usable assessment, or `Available` for a valid report,
   including one with no findings or recommendations. Preserve the reason for
   required absence. In 9B a failed request uses `Unavailable::Failed`.
2. Producer coverage and uncertainty describe the scope and support of the
   original observations. Preserve positive observations within that scope.
3. Producer truncation records omitted evidence or output at its original
   finding or report boundary. Never infer absence from omitted material.
4. Synthesis processing completeness compares examined and possible pairs.
   Disclose incomplete analysis. Keep unary accounting separate. Distinguish
   unestablished identity from shared identity without an applicable relation.
5. Relationship retention omissions count established records discarded or
   displaced by class. Unexamined pairs never contribute to these counts.
6. CLI omissions count information withheld from the display after evaluation.
   Display limits cannot alter an outcome or a source report.

Only disclose applicable dimensions. Discover performs no pair analysis.
List unrequested roles together in fixed source order where useful. An optional
failure limits dependent conclusions only. Keep original detail on advisory
failure wherever the original report remains usable. Disclose incompatible
context or input-contract failure separately from an evaluator outcome. Never
retry a join with independently recreated reports or expose raw error text.

## Presentation contract

Show one selected outcome and at most one original primary check per evaluation.
Keep a diagnostic check visible with insufficient evidence when supplied.

| Outcome | Meaning for the selected question |
|---|---|
| PrioritizedNextAction | Review this first |
| InsufficientEvidence | Withhold the inference and show any diagnostic check |
| ContradictoryEvidence | Unresolved, with the original conflict classification |
| NoRecommendationAvailable | No applicable recommendation was produced |
| RequiredAssessmentUnavailable | Required assessment missing or unusable |

Show the original action, support, source citations and evidence, then the
selected conflict, other retained relations, relevant limits and omissions.
Reconciliation is an investigation. Preserve other conflicts independently of
priority. Distinguish conflicting requirements from opposite supported answers
to one question. Agreement may share an origin and provides no independent
verification. Complementary observations remain separate. Explain insufficiency
only for the affected question. Preserve both citations for binary relations
and the original citation for unary relations.

### Citation identity

Labels such as `Opportunity/F2` are deterministic presentation references local
to one assembly, or one displayed report in Discover. Derive the ordinal from
membership in the original source report after resolving the cited finding.
For Chain results retain the existing owner, role, membership and original-ID
identity checks. Labels never replace these checks or serve as lookup tokens.
Internal FindingId values, presentation ordinals, display-order indices,
sorted Patch finding numbers, preview operation numbers and zero-based Plan
indices have distinct meanings. Keep the original numbering in the details.
Use self-contained evidence or an explicit mapping to visible details.
Show every cited finding of a recommendation together or disclose omission
of the whole unit. Preserve both sources of grouped advice.

### Limits and terminal safety

Keep the original input and processing bounds of seven roles, 448 findings,
448 recommendations, 28,672 references, 100,128 comparisons, 256 retained
relationships and one primary check. Display at most six relationships per
full advisory. Reserve space for warnings, selected conflict disclosure and
omission notices. If the selected conflict cannot fit, explicitly say so.

Limit Discover summaries to 900 characters per displayed issue. Keep the
existing ten issues, six detailed findings, three displayed evidence items per
finding and twelve detailed suggestions. Limit Plan, Prepare and Contribute
summaries to 3,000 characters within the respective 12,000-character intelligence
section budgets. Bound untrusted fields to 180 characters, visibly mark
shortening, escape terminal controls with the existing terminal helpers and
account for expansion. Never split a citation unit or an escape sequence.
Preserve the separate complete patch preview.

## Implementation and regression checkpoints

### 9D.1 — Discover

Use the existing ranked loop in `src/cli.rs`. Evaluate each displayed
opportunity once with its original repository, inventory and coverage. Borrow
that same result for the fixed Discover selector in `src/intelligence/decision.rs`
through a narrow internal export in `src/intelligence.rs` and for the existing
details. Format the advisory in `src/cli/advisory.rs`. No Chain or cross-issue
comparison. Preserve ranking, matches, coverage, neutral empty output,
unavailable detail and issue-selection instructions.

Test label priority, ambiguous or diagnostic actions, empty and failed reports,
original membership, complete citation sets, hostile terminal text, clipping,
repeatability and the existing top-ten and evidence-linked detail behavior.

### 9D.2 — Plan and same-discovery ownership

Depends on 9D.1. Connect `src/application.rs`, `src/intelligence/plan.rs` and
`src/intelligence/plan/assembly.rs` to the same-generation assessment path.
Generate the plan once, retaining the selected Opportunity, original binding,
review context, Base Plan and display coverage before releasing discovery.
Preserve the ordinary plan if advisory capture fails. In `assembly/chain.rs`
and `chain/synthesis.rs` provide scoped access via a synthesis advisory child
module. Pass the retained owner through `src/cli/dispatch.rs` to the Plan
display in `src/cli.rs` and the shared advisory formatter. Exclude Patch.

Test byte-identical plans, original membership, rejected stored or independent
inputs, optional failure, grouped advice and original Base Plan detail.

### 9D.3 — Prepare

Depends on 9D.2. Borrow the same input in the full-plan path in `src/cli.rs`
with the Prepare stage. Release display borrows before workspace confirmation.
Test cancellation without creation, unchanged preview and continued suppression
of full plan display during Contribute. Advisory output implies no consent.

### 9D.4 — Contribute

Depends on 9D.2 and 9D.3. Preserve the exact assessment-bearing input through
`WorkspaceResult` and the existing single validation into `ValidatedReview`.
Use the original patch, input and accepted intent identities. Neither proposal
path currently supplies accepted intent. Disclose that limitation and unrequested
checks. Preserve existing callers with a correctly bound intent.

**Produce or retain the original correspondence assessment exactly once.**
The controlled capture in `assembly/chain.rs` and its scoped synthesis adapter
must reuse that exact assessment for synthesis and for detailed rendering in
`src/contribution_cli/patch_review.rs`. Neither renderer invokes the evaluator.
If assembly fails, standalone detail may use only the already-produced original
assessment. Without it, disclose unavailability. Never reconstruct, retry or
accept detached correspondence, including from matching hashes.

Test both proposal paths, single evaluation, missing intent, assembly failure,
unrelated conflicts, both original conflict sides, display overflow, complete
diff and approval order. Preserve validation → advisory → complete escaped
preview → interactive full-hash confirmation → one-use application and
verification, including existing failure and rollback handling.

### 9D.5 — Integration regression and documentation

Depends on all four workflows. Verify deterministic output, role-local ID
collisions, complete or omitted multi-citation units, independent processing,
retention and display limits, safe terminal output and unchanged authorization.
Use existing CLI, assembly and contribution fixtures. Update architecture and
command documentation only for implemented behavior. Roadmap changes require
separate approval. Cross-platform release acceptance belongs to 9E.

At each checkpoint run focused tests, formatting and locked compilation checks
and inspect the diff including untracked files. Run the full locked serial
suite and check documentation links and anchors before integrated acceptance.

#### Integration evidence and limits

The Discover regression checks ranked output and evaluation count for eleven
issues. Plan and Prepare share the selected evidence and retain distinct
confirmation behavior. Both Contribute proposal paths exercise the same review
and approval boundary. Tests check correspondence object identity, evaluation
count, standalone fallback and rejection before application.

When the original review inputs are available but combined presentation fails,
the fallback distinguishes absent intent from supplied intent whose assessment
status is unknown. Missing original inputs receive a separate disclosure.
The CLI never requests Relationships, LocalPatterns or Cargo. Regression tests
use admitted in-memory chains to exercise these supplemental states without
changing CLI acquisition.

An empty accepted edit list or empty relationship or pattern checks can yield
available reports with zero findings. Cargo capture requires at least one check
and emits declaration and lockfile findings. Missing Cargo evidence can yield
insufficient findings in an available report. A foreign intent fails admission
and cannot stand in for a failed Intent evaluation.

Rendering tests use reduced processing and retention budgets to distinguish
incomplete analysis from retention loss and display clipping. They also check
stable conflict ordering, source-local citation labels, complete grouped
checks and shortening at an escaped control character. These limits never
shorten the separate validated patch preview.

## Exclusions

No new ranking, evidence, acquisition, recommendation rules, scoring, conflict
resolution, persistent identities, serialization, dependencies, flags or commands.
No automatic intent acceptance, relationship, pattern or Cargo checks, model
calls, shell commands, tests, commits, pushes or pull requests. No changes to
Inspect, plan bytes, workspace consent or patch authorization. No outcome
establishes correctness, clearance or `NoActionRequired`.
