# Milestone 9A — Decision architecture and characterization

Review draft against [1d41565](https://github.com/Sam17meh/Hecate/commit/1d41565d4643169e5eafe4372a069fc97e862058). Source ranges below refer to that tree unless marked new. Paths beginning with `intelligence/` are relative to `src/`. This document records current behavior first, then proposes policy for review. No decision policy runs in 9A.

**Recommendation.** Keep the domain evaluators responsible for what the evidence establishes. Add a small, pure selector in 9B to answer one question per contribution and stage — which existing human check deserves attention first? Preserve the detailed reports. Defer combining reports until the application can demonstrate their shared origin.

## 1. Current behavior

### Contracts, identity and integrity

- [src/intelligence.rs](../src/intelligence.rs) lines 20–63, `check_field` and `ContributionSubject::new`. Checked fields must be nonblank and at most 4,096 bytes. Equality includes repository URL, commit, issue number, update timestamp and SHA-256 over separately length-prefixed title and body. Labels, issue URL, inventory, plan and patch are outside that identity.
- Lines 66–335, `Observation`, `EvidenceId`, `EvidenceRecord::{identify,from_discovery}`. Evidence retains its subject and typed observation. Discovery requires the cited basis to occur in the source record. Construction checks applicable fields, normalizes candidate languages, validates typed observations and checks embedded subjects for patch and Cargo records. Value equality alone cannot authenticate a capture.
- Lines 338–439, `Layer`, `Claim`, `FindingId`, `ContributionFinding`, `ReviewAction`, `Recommendation`, `IntelligenceReport`. Finding identity is (claim, subject string) **within one report**. Subjects may denote identifiers, paths, labels, edit identities or check IDs. Support describes the claim. A direct observation of a missing row does not establish an unjustified change. Producers currently emit `Impact::Unassessed`. Neither localized nor cross-file impact is inferred.
- Lines 441–549, `canonicalize` and `IntelligenceReport::new`. Maximum 256 evidence entries, 64 findings, 64 recommendations, 64 references per list, 32 uncertainties per list. Reject oversized inputs, foreign evidence, duplicate entries or finding IDs, missing or empty citation chains and dangling references. Findings require evidence. Recommendations require findings. The converse is optional. Findings sort by ID, recommendations by derived action order then sorted finding IDs. Canonicalization rejects exact duplicates rather than merging their justifications. Immutable accessors expose retained slices.
- Lines 477–526 and `intelligence/plan/cargo.rs:87–164`, `same_acceptance` and `validate_finding`, additionally check Cargo citations, question, binding and assessment. `intelligence/patch.rs:89–142`, `check_origins`, excludes generic evidence from patch reports, requires operations and requires sealed comparisons for patch advice. `intelligence/patch/correspondence.rs:142–192`, `validate`, checks complete rows, operations, findings, advice, limits and exact capture, acceptance and citation identity. Generic report validation alone does not certify arbitrary action-to-claim pairings or a common origin across reports.

### Opportunity rules

[src/intelligence/opportunity.rs](../src/intelligence/opportunity.rs) lines 24–133, `Leads::add`, `analysis_limits`, `project_entry`, lines 135–189, `finding_action`, and lines 191–319, `evaluate`. Each action cites its own finding. D means `DirectObservation`, I means `Inferred`, U means `Insufficient`.

| Claim | Trigger and support | Existing ReviewAction |
|---|---|---|
| IdentifierNamed | Exact identifier mentioned, D | None for the mention alone |
| CandidateRelevance | Exact identifier lead, I | InvestigateWhichDeclarationIsRelevant for ambiguous assessment or distinct language/declaration identities, otherwise InspectReferencedLocation |
| PathNamed | Exact path reference, D | InspectReferencedLocation |
| FilenameLead | Filename token overlap, I | InspectFilenameMatch |
| LanguageAttribution | Ambiguous or unverified inventory language on a cited path, D | CheckLanguageUsage |
| LabelRecorded | Exact case-insensitive duplicate or resolved label, D | VerifyCanonicalIssue or VerifyReportedFix respectively |

Explicit import and relationship bases alone emit no Opportunity claim here. Labels retain spelling and prompt verification. Issue prose alone does not trigger disposition advice. Exact-path token extraction requires a slash (`src/discovery.rs:195–235`, `collect_structural_evidence`). Canonical prefixes bound leads and citations. An over-budget evidence chain is skipped as a whole. Empty evidence yields `NoSupportingEvidence`. Coverage and truncation survive separately.

### Plan rules

[src/intelligence/plan.rs](../src/intelligence/plan.rs) lines 140–338, `input_limitations` and `evaluate`. Retain unique planned paths in lexical order, reserving citation capacity for later paths. Look up retained candidate rows by exact path. The first applicable branch wins.

| Claim | Trigger and support | Existing ReviewAction |
|---|---|---|
| PlanJustificationUnavailable | No retained citation, D about the lookup. Distinguish legacy metadata, candidate truncation and missing retained row | InvestigatePlanJustification |
| PlanPathReferenceRecorded | Retained exact path citation, D | InspectReferencedLocation |
| PlanScopeLead | No exact citation, captured scope has witnesses, I | InvestigatePlanJustification |
| PlanCandidateRecorded | Remaining recorded row, D | InvestigatePlanJustification if scope was captured, otherwise none |

Other Plan reports are opt-in. They do not run as part of the base evaluation. File references in this table are under `src/intelligence/plan/`.

| Claim | Existing rule and advice | Source |
|---|---|---|
| IntentPathCorrespondence | Issue-path witness, D. InvestigatePlanJustification | `intent.rs:115–267`, `evaluate_intent` |
| IntentAlignmentToInvestigate | Other witnesses, I. No witnesses, U. Both suggest InvestigatePlanJustification | `intent.rs:203–258`, same function |
| RelationshipComparison | Matching observations or a complete retained-model miss, D. Missing context, missing path, omitted facts or unavailable analysis, U. Always InspectReferencedLocation | `consistency.rs:918–1121`, `evaluate_consistency` |
| LocalPatternComparison | Matches or differs from local examples, D. Conflicting examples, insufficient examples or unavailable comparison, U. Always InspectReferencedLocation | `consistency.rs:1174–1396`, `evaluate_local_patterns` |
| CargoDeclaration, CargoLockfile | Successful scoped facts, D. Check issue or unchecked lock, U. Separate findings, no recommendations, including for verified absence | `cargo.rs:120–133,444–518`, `CargoObservation::assessment`, `evaluate_cargo` |

### Patch rules

[src/intelligence/patch/correspondence.rs](../src/intelligence/patch/correspondence.rs) lines 10–50, `Assessment::advice`, 110–140, `Comparison::finding`, 194–278, `compatible` and `assess`, 280–436, `evaluate`. Each row is `Claim::Patch(Assessment)` with `ReviewAction::Patch(Review)`.

| Assessment | Trigger and support | Review |
|---|---|---|
| Direct | Create/Add or Replace/Modify at the same path, D | InspectEditAgainstStatement |
| KindMismatch | Explicit incompatible operation, D. Also emitted alongside Direct for mixed explicit intent | ReconcileOperationKinds |
| Planned | No decisive explicit kind, path in plan locations, D | CheckOperationNecessityAtLocation |
| UnableToAssess | Relevant gaps or ambiguity before indirect lookup, or residual candidate, statement or absent recorded scope without adequate witnesses, U | CheckMissingOrAmbiguousEvidence |
| Indirect | Sufficient retained scope witness after stronger checks, I | VerifyCandidateRelevance |
| OutsideRecordedScope | Remaining operation with recorded scope and adequate lookup, D within that scope | ExplainAdditionalPath |
| UnmatchedIntent | No operation, stated edit present, D | CheckWhetherEditWasDeferred |
| UntouchedLocation | No operation or statement, planned location present, D | CheckWhetherLocationRequiredAnEdit |
| UntouchedCandidate | Remaining candidate without operation, D | CheckWhetherCandidateWasExploratory |

Description-only statements do not match explicit kinds. Retention considers operations first, then accepted statements, locations and candidates, once per path. Negative lookups cite the full validated operation set. Output limits can omit later rows. No untouched path proves a missing required edit.

### Presentation and uncertainty

- `src/discovery.rs:99–141,1030–1105`, `discover_opportunities` and `rank_opportunity`, order issues by descending heuristic score, descending relevance, then ascending issue number. This is separate from report order. `src/cli.rs:2260–2300,2437–2464,2475–2518,2608–2669`, `print_discovery` and `opportunity_intelligence_lines`, show up to ten opportunities, six findings each, three citations per finding and twelve suggestions with visible supporting findings.
- `src/cli/dispatch.rs:64–104`, `src/application.rs:217–257` and `src/cli.rs:673–719,925–1058,1101–1136,1242–1285`, `investigate_with_plan_intelligence`, `prepare_workspace_with_proposal`, `print_plan`, `plan_intelligence_text`. Plan and Prepare display base review. Six findings, three citations each, twelve suggestions. Stable citation sorts put recorded scope first, then exact references, then others. Suggestions require visible findings. Omission notices distinguish output limits.
- `src/cli.rs:706–719,818–916`, `contribute`, retains generated input instead of displaying full plan review. Both sources pass no accepted intent. `src/contribution_cli/patch_review.rs:10–20,78–118,189–235`, `field` and `render`, disclose absent intent or unavailable review, prioritize kind conflicts, then other operation rows, then unmatched and untouched paths. Complete finding blocks precede optional descriptions. Fields take 180 characters before the omission marker. A 12,000-character section budget reserves space for omitted findings, conflicts and descriptions.
- `src/intelligence.rs:373–411` and `src/analysis/evidence_reporting.rs:77–95`, `Uncertainty` and `EvidenceUncertainty`, separate report limitations from finding-specific gaps. Preserve heuristic linkage, unverified causality, missing issue linkage or text attribution, ambiguous declarations or diagnostics, language and parser capability, inventory, exclusions, missing or unresolved targets, test relevance, unavailable scope, legacy metadata and original-context loss. Distinguish omitted discovery facts, truncated plan maps, report saturation and CLI clipping. Existing abstention is local through absent advice, insufficient support, unavailable assessment, limitations or evaluator error. There is no unified outcome.

## 2. Proposed decision semantics

### Stage boundaries

| Stage | Responsibility | Boundary |
|---|---|---|
| 9A | Characterize existing producers, reports and renderers | No selector or new runtime state |
| 9B | Deterministic selection or abstention for a single report | At most one report. No joins, cross-layer compatibility claims, cross-report deduplication or contradiction resolution |
| 9C | Provenance-safe cross-report synthesis and contradiction resolution | Establish compatibility first. Preserve disagreements and abstain on unresolved questions. Never override a producer's assessment |
| 9D | Advisory CLI integration | Render existing decisions and citations without changing authorization |
| 9E | Regression and release acceptance | Verify behavior and safety across supported platforms |

### Scope and availability

Select one human check for **one issue at one stage**. Never compare issues in this selector. The application determines stage and supplies already evaluated sources. A required source below is required only to answer the advisory question. Its absence cannot change command success, workspace policy or patch approval.

| Stage | Question | Single source for 9B | Additional context only in 9C if bound |
|---|---|---|---|
| Discover | Which issue lead or disposition should I verify first? | Opportunity for the displayed issue | None |
| Plan | What most needs justification in this plan? | Base Plan | Same-discovery Opportunity, explicitly requested Plan checks |
| Prepare | What remains to review before choosing a workspace? | Base Plan | Same as Plan. Never infer workspace suitability or consent |
| Contribute | Which validated change needs review first? | Patch correspondence | Same-generation Plan and Opportunity, accepted intent and explicitly bound checks |

In 9B the caller supplies the stage and one source state. A missing required report leads to abstention. The selector cannot infer why a report is absent from an empty collection. In 9C use fixed source roles for Opportunity, base Plan, intent, relationships, local patterns, Cargo and Patch. Each role has at most one report per evaluation. Future multiple check sets require separate explicit identities. Do not silently overwrite or concatenate them.

- **Not requested** means optional work was never selected. Skip it without inferring a result. **Unavailable** means requested but no usable report was produced. Keep a bounded, typed reason. A missing required role always means unavailable, even if never requested.
- **Available** includes a valid report with zero findings, zero actions or scoped limitations. Preserve those distinctions. An optional failure limits only dependent conclusions. Missing accepted intent prevents intent comparison and still permits plan-location review. If the question specifically requires an optional assessment, treat it as required for that question only.
- **Incomplete** means a known coverage gap. **Truncated** means known omission at a particular boundary. Retain positive observations within their scope. Withhold conclusions requiring completeness there. Never turn failed, missing, unsupported, omitted or hidden evidence into proof of absence. Only the producer can establish a scoped negative. Display clipping does not change evaluation.

### Compatibility before prioritization (9C only)

1. Admit only outputs from known evaluator calls in the same application operation. Check source role, layer and exact `ContributionSubject`. Even a valid report cannot prove how it was obtained. Labels are outside the subject. Require the same selected discovery input, including labels and coverage, for Opportunity joins. Equal paths, digest strings, issue numbers or matching report values alone cannot establish compatibility.
2. `intelligence/plan.rs:15–168`, `PlanInput::{from_generated,from_stored}` and `input_limitations`, bind the original subject and digest of encoded plan bytes. Generation checks URL, issue metadata and labels. `intelligence/plan/scope.rs:143–174`, `ReviewContext::capture`, retains bounded same-pass scope. Stored bytes require the original binding and cannot recover that capture. Allow artifact-only review within its limits. Do not join reconstructed or separately generated context as original.
3. `intelligence/plan/intent.rs:69–123`, `bind_intent` and `evaluate_intent`, bind a canonical edit set to one input and acceptance. `consistency.rs:918–934,1174–1190` checks exact origin, intent and optional retained context. `cargo.rs:290–316,444–474` binds questions and facts to the input and intent. Keep the same accepted instance for related checks. Equal edit contents cannot substitute.
4. `src/application/patch_review.rs:20–52`, `ValidatedReview::{validate,inputs}`, and `intelligence/patch.rs:45–87`, `capture`, require the original generated plan for correspondence, validated operations, matching repository, checkout revision, issue and plan digest. Use that review's input and acceptance. Never reassemble a patch report or infer intent from proposal text.
5. Use (source role, report-local `FindingId`) within the single accepted context. Resolve every citation through that report's own retained evidence. Never key by path, claim alone, display number or layer alone. Verify provenance before deduplication. Refuse synthesis for a supplied mismatched or unprovable join, even if optional. Separately valid reports remain individually viewable.

### Conflict and duplicate policy (9C only)

A conflict requires incompatible propositions about the same bound question and target. Different suggested checks can coexist. A direct match and a mismatch for different statements are both true observations, with an unresolved conflict in intended operations. Preserve both. An untouched candidate and a planned change elsewhere do not conflict. Incomplete coverage alone is not contradictory evidence.

Collapse exact repeats within a source by action and complete canonical finding references. Across roles group only identical action, equivalent typed target and same question with proven common provenance. For example, two exact-path inspection requests can share a display group when both ask to inspect the same issue reference. Never group an identifier, a check ID and a path by string equality. Retain every contributing source reference and limitation. If equivalence is unknown, keep separate. Repetition cannot promote support.

### Priority within one report (9B) and across compatible reports (9C)

In 9B select only advice already backed by findings in the supplied report. For example, when a producer emits both Direct and KindMismatch, surface its reconciliation check first and retain both citations. This orders two checks without deciding which statement is correct. Do not derive a new contradiction, resolve one or claim agreement with another report.

Proposed precedence among applicable supported checks, from first to last:

1. Reconcile a concrete conflict on the reviewed change. Preserve favorable evidence alongside it.
2. Verify a duplicate label, then a resolved label, before ordinary code investigation. Neither label proves disposition.
3. Resolve ambiguity or missing evidence directly affecting the current target, including unassessable correspondence or missing plan justification.
4. Explain additional scope, investigate inferred leads and inspect recorded locations or statements. At Contribute prefer the actual operation over background context at equal priority.
5. Review unmatched statements, untouched locations and exploratory candidates.

In 9B break ties by action in its existing derived order, then the complete sorted list of report-local finding IDs. In 9C apply the same priority tiers, prefer the stage-primary role within a tier, then use the fixed source order from the availability section before the same local tie breakers. Priority is a review sequence, never confidence, impact or a correctness verdict. A direct observation may establish a problem to investigate. Insufficient support may justify a request to check evidence. Never promote either into a semantic conclusion.

### Outcome and abstention

Apply the applicable rules in table order for the selected question. Only 9C can return incompatible contribution context or resolve contradictions across reports. In 9B skip both the incompatibility and contradiction rows. A producer-reported conflict can still carry a supported review action. Preserve secondary limitations and competing citations. A reason can coexist with a cited diagnostic check, without asserting a substantive verdict.

| Outcome | Required condition | Response |
|---|---|---|
| Incompatible contribution context | Supplied roles, snapshots, bindings or captures cannot be joined | Abstain from all combined advice. Identify conflicting roles without mixing evidence |
| Required assessment unavailable | Compatible inputs but required evaluation absent or failed | Name the missing assessment. Do not substitute an optional report |
| Contradictory evidence | Available evidence establishes incompatible answers or conflicting requirements on the same question | Withhold a single substantive answer. Cite both sides and surface an existing reconciliation check if present |
| Insufficient evidence | Question depends on incomplete or ambiguous facts, or the producer reports no supporting evidence | Withhold that inference. Show an existing investigation check if supported |
| Prioritized next action | At least one applicable supported review action remains | Name the first check, give its evidence chain and disclose other checks and material limits |
| No action required | Reserved and unreachable until a producer explicitly establishes satisfaction of the bounded question | Never emit from any current 8A–8D report |
| No recommendation available | Valid reports yield no applicable action and no more specific reason above | Report that no suggestion was produced. No endorsement implied |

Apply insufficiency and, in 9C, conflicts to the affected question only. For example, partial parsing cannot erase an observed duplicate label. When unrelated questions remain actionable, select among their checks and diagnostic checks by the precedence above. An abstention without a cited check supplies a reason only. Do not manufacture a `Recommendation` with zero findings.

### NoActionRequired is unreachable

Only a **positive, producer-established satisfaction result for a bounded question** could enable `NoActionRequired`. The producer contract must identify the exact question and scope, cite retained evidence, establish complete coverage for that question and affirm that no outstanding action remains within it. No such contract exists. Keep this outcome unreachable in every stage until one is explicitly reviewed and introduced. Even then it could only apply to that question and could never authorize a patch.

Never infer satisfaction from empty findings, empty recommendations, missing or unavailable reports, successful patch validation, or direct patch-to-plan correspondence alone. Combining these conditions cannot establish satisfaction either. A complete negative lookup establishes only its stated absence. It does not discharge a review obligation.

## 3. Smallest proposed architecture and safety boundary

A private `src/intelligence/decision.rs` is appropriate **starting in 9B**. As a child of `intelligence` it can read private report layer and subject fields without adding public accessors. One module and local tests suffice initially.

- Start with a pure operation conceptually named `evaluate(stage, source) -> decision`. Use an existing workflow stage representation if one fits. Keep absence explicit with an optional evaluation result. Distinguish unrequested, failed and borrowed report. A private outcome and a borrowed selection of existing recommendations with their source and reasons are sufficient. Keep the user's question implicit in the stage until another question is actually needed.
- In 9C extend to fixed borrowed source slots assembled by the generating application flow. Do not accept a free-standing collection of unrelated reports. The application retains the original input, acceptance and validation relationships while constructing compatible sources. Where those links cannot be demonstrated, withhold the join. Do not introduce synthetic evidence, a second finding hierarchy or serialized identity tokens.
- Reuse `ContributionSubject`, `IntelligenceReport`, `ContributionFinding`, `FindingId`, `EvidenceId`, `Recommendation`, `ReviewAction`, `ClaimSupport` and `Uncertainty`. Reference source reports for explanations. In 9C process at most seven fixed roles under existing per-report limits. Select one primary check, preserve access to all source chains and report omitted secondary detail. Do not flatten several reports into a new capped `IntelligenceReport`.
- Evaluation is deterministic, bounded, read-only and in memory. No time, randomness, filesystem, Git, network, subprocess, model or repository execution. No new scores, configuration language, plugin system, dependencies, persistent format, ranking changes or domain reclassification.
- `src/contribution_cli.rs:128–186`, `validate_approve_apply` and `print_review_context`, must retain validation → advisory review → complete preview → interactive full-hash confirmation → one-use application. See `src/agent/patch_validation.rs:257–308`, `PatchValidator::validate`, `src/agent/patch_approval.rs:146–285`, `approve_interactively` and `approve_with_confirmation`, and `src/agent/patch_application.rs:112–139`, `apply_approved_patch`. No decision grants, blocks or consumes authorization, bypasses a failure, suppresses the diff or applies a change. Do not pass validators, approval capabilities, application handles or execution callbacks into synthesis.

## 4. Characterization scenarios

Existing test lines refer to `1d41565`. The 9A column uses working-tree lines. Paths are relative to `src/intelligence/` unless prefixed with `src/`. “None” in the gap column means the current producer behavior is covered. The 9B and 9C columns are future tests, not acceptance claims for 9A.

| # and scenario | Existing coverage | New or extended in 9A | 9B single-report test | 9C cross-report test | Remaining 9A gap |
|---|---|---|---|---|---|
| 1. Strong path, justified plan, corresponding patch | `tests.rs:485` exact path, `plan/tests.rs:104` citation, `patch/tests/review.rs:111` operation kinds | `patch/tests/review.rs:616` checks common subject, distinct claims and Planned without accepted intent | Select the operation check without promoting Planned to Direct | Preserve each report’s citation chain, never infer accepted intent from agreement | None for path correspondence. Fixture limit below |
| 2. Attractive lead plus duplicate or resolved label | `tests.rs:685` explicit labels only | `tests.rs:769` label and path advice coexist, reversed labels preserve output and changed labels preserve subject equality | Verify duplicate then resolved before routine inspection | Reject joining independently sourced labels on subject equality alone | None |
| 3. Ambiguous declarations | `tests.rs:32–160` ambiguous identifier, `plan/tests.rs:510` competing declarations | None needed | Prioritize disambiguation without naming a winner | Preserve ambiguity when a plan selects a candidate | None |
| 4. Unsupported plan scope | `tests.rs:380` justification check, `plan/tests.rs:187,287,336` missing, legacy and truncated rows, `plan/intent/tests.rs:42` membership | None needed | Select investigation or abstain on the unsupported inference | Keep the missing justification visible despite a matching operation | None |
| 5. Explicit operation conflict | `patch/tests/review.rs:111` wrong kind, `src/contribution_cli/tests/patch_review.rs:53` preview and approval survive conflict | `patch/tests/review.rs:172–185` checks the reconciliation action and its finding | Rank existing reconciliation advice first without resolving the conflict | Resolve only within compatible scope or abstain with competing citations | None |
| 6. Compatible and conflicting advice | `patch/tests/review.rs:139–198` Direct and KindMismatch coexist under permutation, `tests.rs:295` report integrity | `patch/tests/review.rs:172–185` checks both distinct actions against their own findings | Preserve both and test deterministic local tie order | Distinguish contradictory requirements from coexisting checks. Group proven equivalents only | None |
| 7. Optional Plan evaluation missing | `plan/tests.rs:104` stored-only context, `plan/consistency/tests.rs:925,1117` unavailable lookup versus empty checks, `src/cli.rs:239` display choices, `src/contribution_cli/tests/patch_review.rs:197` absent intent | Case 1 also demonstrates Planned without accepted intent | Test missing or failed required input versus an available empty report | Test unrequested optional work versus requested failure and a returned report containing an unavailable lookup | Request history is absent from current reports. It cannot be asserted until the caller supplies it |
| 8. Repository, report or display truncation | `tests.rs:724` bounded Opportunity, `patch/tests/review.rs:412,536` missing scope and saturation, `src/contribution_cli/tests/patch_review.rs:220,229` incomplete evidence and display limits | None needed | Withhold exhaustive negatives while preserving supported checks | Keep limits source-specific when combining results | None |
| 9. Incompatible origins and local ID collisions | `plan/tests.rs:158,487` binding, `plan/consistency/tests.rs:1086,1101` substitution, `plan/cargo/tests.rs:218` acceptance, `patch/tests.rs:116` snapshot, `patch/tests/review.rs:436,463` foreign captures | `patch/tests/review.rs:486–498` equal subjects, recommendation lists and local IDs cite different evidence for two validated patches | Resolve each ID only in its own supplied report | Reject duplicate roles or incompatible captures before grouping. Exercise identical IDs in distinct roles | None for the existing collision. A role-aware join does not exist yet |
| 10. No actionable recommendation | `tests.rs:352,685` empty advice, `src/cli.rs:452` neutral rendering | `tests.rs:692–694` empty result retains NoSupportingEvidence. `plan/cargo/tests.rs:476` verified facts yield no advice | Distinguish insufficient evidence, unavailable input and no recommendation. Assert NoActionRequired is unreachable | Combining silent reports cannot create clearance or remove uncertainty | No satisfaction producer exists. A positive outcome test would invent behavior |

The current APIs expose local findings, limitations and evaluator errors. They do not produce a decision, classify the caller’s request history or resolve contradictions between reports. A test that simulates those policies with a test-only selector would characterize the simulation. The missing decision tests belong to the stages listed above.

The cross-layer test reuses `plan/tests.rs:8–37` and `patch/tests/review.rs:69–90`. The test helper `src/workspace.rs:1598–1611`, `patch_fixture`, assigns a temporary Git revision and uses an isolated checkout. Discovery uses the static ambiguous-identifier fixture. The test characterizes retained path correspondence only. It cannot establish semantic correctness, checkout equivalence or a safe create operation for the actual analyzed project.

## 5. Review gate and sequence

Proposed 9A acceptance criteria:

- Trace all six Opportunity claims, ten Plan claims, nine Patch assessments and sixteen concrete actions to producers, including silent branches and retention versus presentation order.
- Document stage boundaries, source roles, precedence, duplicate handling, abstention and the exact provenance needed before joining. Keep NoActionRequired unreachable pending a positive producer contract.
- Map all ten scenarios to baseline coverage, 9A assertions, remaining gaps and separate 9B and 9C tests. Keep CLI characterization, ranking, plan bytes, provenance and approval tests passing.
- Restrict changes to this document and tests. Check formatting, locked compilation, the locked suite, links and the complete diff. Record which platforms were actually exercised. Validate the changed tests on all supported CI hosts when publishing is authorized.
- Obtain design review before implementing any selector. No roadmap update is implied.

Recommended implementation order after review:

1. **9B** — Deterministic single-report selection and explicit abstention. Test every action, limits, local tie order, unsupported conclusions and missing inputs. Exclude cross-layer compatibility and contradiction resolution. Keep the CLI unchanged.
2. **9C** — Provenance-safe cross-report synthesis and contradiction resolution. Assemble bound source roles in the application. Start with Opportunity plus Plan, then Plan plus Patch. Add optional checks only where the originating input survives. Test incompatible captures, collisions, contradictions, permutations and omission boundaries.
3. **9D** — Integrate bounded advisory CLI output one workflow at a time. Keep original detail, visible citation chains, escaped text, omissions, issue order, plan bytes and both proposal paths. Verify the complete preview and approval remain independent.
4. **9E** — Regression and release acceptance. Run the full scenario and security regression suite on Windows, Linux and macOS. Audit resource limits and provenance. Review documentation and release readiness separately.

### Inspection references

The inventory and matrix identify the source and test files inspected. Additional context came from [architecture](ARCHITECTURE.md#contribution-intelligence-contracts), [security](SECURITY.md#write-and-execution-boundaries), [roadmap](ROADMAP.md#milestone-status-and-future-work) and `src/planning.rs:791–863`, `validate_plan_evidence`, which rejects an exact structural assessment lacking matching parse, capability or issue basis. These are source references, not proposed edits.

Files inspected for these rules and scenarios (targeted sections, including test helpers)

```text
docs/ARCHITECTURE.md
docs/SECURITY.md
docs/ROADMAP.md
src/intelligence.rs
src/analysis/evidence_reporting.rs
src/discovery.rs
src/planning.rs
src/intelligence/opportunity.rs
src/intelligence/plan.rs
src/intelligence/patch.rs
src/intelligence/plan/scope.rs
src/intelligence/plan/intent.rs
src/intelligence/plan/consistency.rs
src/intelligence/plan/cargo.rs
src/intelligence/patch/correspondence.rs
src/application.rs
src/application/patch_review.rs
src/workspace.rs
src/cli/dispatch.rs
src/cli.rs
src/contribution_cli.rs
src/contribution_cli/patch_review.rs
src/agent/patch_validation.rs
src/agent/patch_approval.rs
src/agent/patch_application.rs
src/intelligence/tests.rs
src/intelligence/plan/tests.rs
src/intelligence/plan/intent/tests.rs
src/intelligence/plan/consistency/tests.rs
src/intelligence/plan/cargo/tests.rs
src/intelligence/patch/tests.rs
src/intelligence/patch/tests/review.rs
src/contribution_cli/tests/patch_review.rs
```
