# Milestone 9B — Single-report decision selection

The [private selector](../src/intelligence/decision.rs) implements the single-source boundary in [Milestone 9A](MILESTONE_9A.md). It answers which existing human check deserves attention first for one issue at one workflow stage. The domain evaluator retains responsibility for facts, support and uncertainty.

## Input contract

`evaluate(stage, source)` accepts a stage and exactly one borrowed [IntelligenceReport](../src/intelligence.rs) or an explicit unavailable state. Its outer result separates caller errors from decisions.

| Stage | Required assessment | Question |
|---|---|---|
| Discover | Opportunity | Which disposition or lead needs verification first? |
| Plan | Base Plan | Which part of the plan needs justification? |
| Prepare | Base Plan | What needs review before choosing a workspace? |
| Contribute | Patch correspondence | Which validated change needs review first? |

The caller must supply the original producer output. Admission checks the layer, observable claims and observation types. It rejects identifiable optional Plan assessments, operation-only Patch captures and unsupported action mappings, including those on lower-priority advice. Label verification requires matching explicit label evidence. Recorded Plan candidates require captured scope for justification advice. The report constructor already checks retained references and seals Patch correspondence against its capture.

These checks cannot authenticate the producer. For example, an empty optional Plan assessment can be indistinguishable from an empty base Plan report. A caller must never substitute one for the other. Wrong layer, unsupported source and unsupported advice are input errors. They express no judgment about the contribution.

## Selection

| Order | Existing human check |
|---|---|
| 1 | Reconcile a Patch operation-kind mismatch, preserving any favorable correspondence |
| 2a | Verify an explicit duplicate label |
| 2b | Verify an explicit resolved label |
| 3 | Investigate missing Plan justification, ambiguous declarations, uncertain language, unassessable correspondence or a target-specific evidence gap |
| 4 | Inspect statements, locations, filenames, inferred leads, recorded scope or additional paths |
| 5 | Review unmatched statements, untouched locations or exploratory candidates |

Each recommendation is indivisible. Resolve every cited finding by binary search in its own report. The earliest applicable priority among its findings wins for the whole recommendation. Reject an unsupported mapping even if another citation is valid. Retain all weaker and uncertain citations. Within a priority use existing canonical recommendation order, first by action and then lexicographically by the complete sorted list of local finding IDs. This is a review sequence with no confidence or impact score.

The selector scans the bounded recommendations once and keeps the smallest key. It allocates no selection collections and never reorders the source. The decision borrows the full report when available and any selected recommendation directly from that report. Other checks, support, evidence, uncertainties and limitations remain accessible. A finding ID has meaning only in that report.

## Outcomes and uncertainty

| Outcome | Meaning |
|---|---|
| `RequiredAssessmentUnavailable` | The required evaluation was `NotRequested` or `Failed`. The reason survives and there is no report. |
| `InsufficientEvidence` | Withhold the affected inference. When tier 3 wins, retain its existing diagnostic check. Without a check, retain the report and its reasons. |
| `PrioritizedNextAction` | Return the selected existing recommendation and its review priority. No underlying disposition or correctness verdict follows. |
| `NoRecommendationAvailable` | The assessment is available and offers no check or more specific reason to abstain. This includes an otherwise unrestricted empty report. |

Insufficient support, missing justification, ambiguous candidates, unverified language and unavailable target analysis can make an ordinary investigation diagnostic. Patch uses the producer's explicit correspondence assessment. A partial parse or truncated inventory cannot erase an observed label. A retained mismatch remains reviewable alongside direct correspondence.

When no advice exists, a finding gap, an explicit lack of supporting evidence, report-wide evidence truncation or omitted report output yields `InsufficientEvidence(None)`. The borrowed report retains the original scope of each limitation.

### Unanswered Plan and Prepare questions

The [base Plan evaluator](../src/intelligence/plan.rs) can record a stored candidate without captured scope and offer no check. A complete heuristic row alone yields `NoRecommendationAvailable`. If that candidate's finding carries `EvidenceTruncated`, the omitted evidence could affect justification for that planned path. Abstain even when the map is complete. This check runs only when no recommendation exists. A retained exact path still merits inspection even if other evidence in its row was omitted.

The [planner](../src/planning.rs) limits several different collections. For a retained `PlanCandidateRecorded` without advice, use the following policy.

| Map limit | Unanswered question affected | Effect of this limit alone |
|---|---|---|
| `CandidateLimit` | Could another candidate row justify this planned path? Different keys can refer to the same path. | Abstain |
| `UpstreamStructuralEvidence` | Could omitted discovery evidence include a direct issue reference for this path? | Abstain |
| `TestCandidateLimit` | Were all filename-based test leads retained? | Preserve the limit. It alone does not establish a gap in the planned path's justification. |
| `RelationshipTargetLimit` | Were all relationship targets retained? | Preserve the limit. A separately truncated candidate row still triggers abstention. |

Treat a legacy map limit with unknown reason conservatively like the candidate limit, and a discovery truncation flag like upstream structural truncation. These collection flags alone do not create a planned target when there are no candidate findings. A missing justification lookup already has its own diagnostic check. No limit proves a particular omitted fact exists.

`NoActionRequired` is absent from the result type. No producer positively establishes complete satisfaction of a bounded question with retained evidence and no outstanding action. Empty output, failed assessment, validation success, direct correspondence and absence of detected problems cannot establish satisfaction.

## Safety and acceptance

- Evaluate deterministically in memory with no repository access, parsing, filesystem, process, network, model, time or randomness dependency.
- Preserve existing reports and evaluator behavior. Create no synthetic finding, evidence, recommendation or provenance token.
- Accept one source only. Perform no cross-report comparison, joining, deduplication or contradiction resolution.
- Leave CLI and application behavior unchanged. Selection cannot approve, reject, authorize or apply a patch, waive validation or suppress complete preview and human approval.
- Exercise stage admission, unavailable reasons, empty and diagnostic outcomes, every priority, mixed citations, canonical ties, independent local IDs and unsupported inputs in the module tests.
- Require formatting, locked compilation, the serial locked test suite and whitespace checks to pass before acceptance review.
