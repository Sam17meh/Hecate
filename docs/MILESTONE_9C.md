# Milestone 9C.1 — Opportunity and Base Plan assembly

This slice establishes the compatibility boundary in [9A](MILESTONE_9A.md). The [9B selector](MILESTONE_9B.md) continues to answer a single-report question. Assembly makes no combined recommendation.

## Ownership

The [application](../src/application.rs) obtains a repository checkout, analysis, issues and ranked opportunities in a `DiscoveryReport`. The issue fetch and checkout are separate operations. The existing `investigate_with_plan_input` drops discovery after generating the plan and coverage. A later issue fetch cannot recover that pass.

The private [assembly module](../src/intelligence/plan/assembly.rs) provides an opt-in generation path before discovery is dropped. No workflow calls it in 9C.1.

```text
&DiscoveryReport + issue number
  -> plan_with_opportunity -> one plan + exact borrowed selected member
  -> PlanInput::from_generated -> original binding and bounded ReviewContext
  -> Opportunity (if requested) + Base Plan (always requested)
  -> PlanInput owns one boxed Assessments with two fixed slots
  -> move owner as needed, then borrow both roles
  -> assemble -> &Assessments or AssemblyError
```

- [Planning](../src/planning.rs) selects the first matching opportunity once for building the plan and supplying the Opportunity evaluator. The existing plan-only API discards the borrowed member. Missing membership fails generation. The separate issues list cannot override the selection.
- `PlanInput::generate_with_assessments(&DiscoveryReport, u64, bool) -> Result<Self, String>` reuses [generated input validation](../src/intelligence/plan.rs). It checks selected issue metadata including labels, binds the subject to the encoded plan digest and captures scope and discovery truncation. The [Opportunity evaluator](../src/intelligence/opportunity.rs) receives the selected member, repository, inventory and coverage built from that analysis. Base Plan evaluates that generated input. Each producer preserves its own coverage and omission semantics.
- The pair owns the evaluator outputs. No references point back into the owner. No discovery archive, entire issue list or live index needs to survive. [Workspace preparation](../src/workspace.rs) already moves the whole input through `create_with_input`. Moves before borrowing preserve the pair. There is no persistent association, attachment by path or post-hoc setter.
- Ordinary generated and stored inputs have no pair. Stored bytes with an original binding still support standalone review. They cannot recover the same-pass capture. No CLI, workspace flow, plan encoding or 9B behavior changes.

## Compatibility and failure

`assemble([(Role, &PlanInput); 2]) -> Result<&Assessments, AssemblyError>` checks for duplicate roles, then requires the same live generated owner by reference identity and its captured pair. Each available report must have the expected layer and the owner's exact contribution subject (repository URL, revision, issue number, update timestamp and length-delimited title/body digest). Either role order returns the same borrowed pair.

Duplicate roles return `DuplicateRole`. A missing capture, separate owner, wrong layer or subject mismatch returns `IncompatibleContributionContext` before any combined use. Neither standalone report is invalidated. Equal subjects omit labels and inventory. Equal plan bytes or even equal reports cannot identify a generation. Detached reports are inadmissible. This trusts the supplied discovery snapshot and the private construction path. It cannot authenticate how a caller populated a discovery fixture or guarantee an atomic remote snapshot.

| Slot state | Meaning |
|---|---|
| NotRequested | The optional Opportunity evaluation was skipped. |
| Unavailable | A requested evaluator failed. Its static error is retained. |
| Available | The complete original report, including empty or limited results. |

A failed optional evaluation leaves Base Plan accessible. Failure to generate or bind the input returns an error before a pair exists. No state establishes satisfaction, permission or patch correctness.

`Assessments::findings` borrows findings in Opportunity then Base Plan order. Each `FindingRef` pairs its role with the original local ID within this assembly. Resolve citations only in that source. Both reports retain their own recommendations, evidence, support, uncertainty and limitations. Each keeps the existing limits of 256 evidence entries, 64 findings and 64 recommendations. Assembly performs no I/O, sorting or allocation. Existing planning can still read project documentation during generation.

## Verification and boundaries

[Regression tests](../src/intelligence/plan/assembly/tests.rs) exercise selected membership, same-number alternatives, lost discovery ownership, source permutation, independent equal generations, changed snapshot fields and labels, stored and standalone inputs, duplicate roles, layer and subject checks, optional failure versus empty output, truncation and borrowed citation identity. The producers have disjoint claims today. The namespace check uses the same real local ID under both roles without inventing a producer claim.

No flattened report, serialized token, score, conflict handling, grouping, intent or Patch assembly, CLI integration or authorization changes are part of this slice.

## Milestone 9C.2 — Exact Plan, intent and Patch assembly

The private [chain](../src/intelligence/plan/assembly/chain.rs) extends the accepted pair with fixed slots for Intent, Relationships, LocalPatterns, Cargo and PatchCorrespondence. The 9C.1 pair remains the owner of its two assessments. The chain owns the five supplemental assessment results and borrows the live input, pair, optional accepted intent and optional review. Consumers borrow the sources in that order, starting with Opportunity and Base Plan. There is no detached report import.

### Before assembly

1. `PlanInput::generate_with_review_context` runs the 9C.1 opt-in constructor and retains the bounded [consistency projection](../src/intelligence/plan/consistency.rs) from that same discovery operation. This happens during generation, before the original discovery is dropped. The existing workflow still uses its standalone constructor.
2. When preparing a workspace, `create_with_input` moves the generated input into [WorkspaceResult](../src/workspace.rs). Bind intent after the move. [bind_intent](../src/intelligence/plan/intent.rs) validates and canonicalizes the statements and creates a distinct opaque acceptance. Independent acceptances of identical statements remain separate.
3. Bind relationship and local pattern checks against that input and intent. Capture [Cargo checks](../src/intelligence/plan/cargo.rs) separately using the existing verified capture boundary. Only the resulting bound checks or the fact that a request failed enter assembly. A failed request is never a way to supply a report.
4. [ValidatedReview::validate](../src/application/patch_review.rs) retains the original validated patch with the prepared input and optional accepted intent. Its validator and the subsequent approval and application flow stay outside the chain. The chain neither validates a proposal nor owns a patch.

### Admission and availability

`Chain::capture` first calls the existing pair admission function, including the duplicate-role, generated-owner, layer and subject checks. Both role orders identify one live input. Stored and standalone inputs remain excluded. The original binding stays on this input. Matching digests cannot authenticate another owner.

- A supplied intent must borrow that exact input. Its report comes from `evaluate_intent`. Omission leaves Intent unrequested. A bound optional check without its intent is incompatible.
- Each optional slot independently accepts no request, a failed request with a static reason, or one borrowed bound check set. These map to `NotRequested`, `Unavailable`, or evaluation by the corresponding producer. A different bound intent is incompatible, even for empty checks. The existing evaluators retain input, context and evidence validation. An evaluator failure yields `Unavailable` for that slot. A successful empty report or a report describing an unavailable lookup remains `Available`. Cargo requires at least one question. A missing Git snapshot can still produce supported diagnostics about unavailable evidence.
- A supplied validation consists of a review and the expected patch borrow. `review.inputs()` must succeed. The patch and input must be the same live objects as those returned by the review. Both intent references must be absent or both must identify the same instance and opaque acceptance. [Patch correspondence](../src/intelligence/patch/correspondence.rs) runs directly on that review, reusing operation capture and sealed citation validation. An unprovable review or failed correspondence prevents assembly. Omitting the review leaves PatchCorrespondence unrequested.
- Every available supplemental report must match the expected layer and original subject. Incompatible context withholds the assembly without invalidating independent sources or changing authorization. Optional unavailability leaves other sources intact.

### Citation scope and limits

The pair-local key `(Role, FindingId)` is meaningful only inside its original pair. A chain citation additionally borrows its issuing chain and the original local ID. `resolve` checks the live chain, selects the exact role, searches its canonical findings and verifies the ID reference. Independently assembled equal results cannot exchange citations, even when both borrow the same pair. No address is persisted or used for ordering.

There are at most seven original reports. Each retains its existing bounds, evidence, findings, uncertainty, limits and recommendations. Capture evaluates in memory from retained inputs. Reading sources and resolving citations do not rerun evaluators. No Git, filesystem, network, provider, parser or Cargo invocation occurs in assembly. Ordinary planning, external evidence capture and patch validation remain separate operations.

[Regression tests](../src/intelligence/plan/assembly/chain/tests.rs) cover independent generations and acceptances, optional states, empty checks, retained Cargo evidence after fixture teardown, exact validation identity, real workspace transfer, role order, citation isolation and seven simultaneous available slots. The original 9C.1 tests remain unchanged.

9C.3 retains responsibility for conflicts, grouping and combined priority. 9D retains CLI integration. No satisfaction outcome, score, approval, rejection, application or serialization changes are introduced.

## Bounded synthesis

### 9C.3a–9C.3b — Sources and relationships

The private [synthesis view](../src/intelligence/plan/assembly/chain/synthesis.rs) takes one admitted chain. Plan and Prepare require Base Plan and exclude Patch Correspondence. Contribute requires Patch Correspondence and permits all other admitted roles. Discover remains with [9B](MILESTONE_9B.md). Missing required work yields `RequiredAssessmentUnavailable`. The chain retains the difference between unrequested work, failed assessment, available empty output and available findings with limitations. Optional failures affect only dependent conclusions.

Every finding retains its chain-local citation. Typed keys use the retained issue reference, candidate or location index and path, canonical accepted edit, full relationship or local pattern check, retained Cargo question or sealed operation identity. Multiple distinct location targets cannot identify one location. A negative lookup may cite every operation for coverage without identifying any specific operation.

The [classifier](../src/intelligence/plan/assembly/chain/synthesis/classification.rs) preserves both sides of a pair. Agreement may share an evidence origin and establishes no independent verification. Complementary observations answer different parts of a review. Direct and mismatched statements about one operation create conflicting requirements. A mismatch without a direct companion retains its own sealed comparison. Opposite definitive answers to the same typed check would be contradictory evidence. Current check producers reject duplicate questions. Incomplete evidence can establish a scoped gap.

### 9C.3c.1–9C.3c.3 — Existing advice and selected question

Admission resolves each recommendation ID within its source and verifies every action against the original claim, support and observations. Cargo supplies no advice. The [9A precedence](MILESTONE_9A.md) orders reconciliation, duplicate then resolved verification, evidence gaps, investigation and exploratory checks. The earliest applicable tier covers the indivisible recommendation. Stable ties prefer the stage-primary role, then chain source order, canonical action and the complete ordered ID list. Only singleton Opportunity and Base Plan inspections of the same unambiguous issue reference can share a group. Both original recommendations remain available.

Presentation selects at most one check. A relation affects its outcome only for the same citation and typed review question. An ambiguous shared target leaves the original local check available. Multiple citations without a proven single question yield `InsufficientEvidence` while preserving the whole recommendation. A selected conflict yields `ContradictoryEvidence` with its original classification and citations. Reconciliation cannot resolve it. A relevant gap withholds the inference. Otherwise the selected check is a `PrioritizedNextAction`. With no primary, the required report's findings and relevant limits distinguish insufficient evidence from `NoRecommendationAvailable`. No outcome grants clearance.

### 9C.3c.4 — Processing and retention

`Synthesis::analyze` returns a [borrowed analysis](../src/intelligence/plan/assembly/chain/synthesis/bounds.rs). Read its outcome, retained relations and coverage from the same result. No relationship traversal is repeated to obtain the outcome. Source reports, advice and their complete citations remain in the view even when relationship detail is omitted.

| Budget | Production maximum |
|---|---:|
| Source findings | 7 × 64 = 448 |
| Source recommendations | 7 × 64 = 448 |
| Recommendation references | 448 × 64 = 28,672 |
| Unordered pair comparisons | 448 × 447 / 2 = 100,128 |
| Retained relationships including the selected conflict | 256 |
| Primary checks | 1 |

The fixed roles and report constructors enforce the input bounds. Each finding receives a unary check. For each left finding, visit later findings in canonical order. Count a pair before checking identity. `no_shared_identity` counts pairs with no established shared key, including different and unprovably equivalent targets. `no_relation` counts pairs with a shared key but no applicable classification. Neither count proves absence of a real-world relationship. Unary examinations and emitted unary relationships have separate counters.

Retain conflicts of either kind equally first, then insufficient evidence, agreement and complementary observations. Preserve traversal order within each class. When full, a higher class displaces the latest lowest-class record. The first selected conflict must remain retained even if it arrives after 256 other conflicts. In that case it replaces the last retained conflict. Its outcome references the retained slot. Count each discarded or displaced record once in its own omission category. Continue examining pairs after saturation.

Processing is complete exactly when examined pairs equal possible pairs. Omitted detail is the sum of the four omission counters. Unexamined pairs never enter those counters. Producer coverage and source truncation remain on their own reports. A complete pass can omit detail, and an incomplete pass can have zero omissions.

After pair exhaustion, finish unary checks. Preserve any established selected conflict. Otherwise abstain when an unexamined candidate partner could affect the selected question. Candidate partners are Direct rows for operation reconciliation and checks in the same family for relationship or local pattern comparisons. This conservative check does not establish identity. Unrelated checks and existing no-primary outcomes survive. Current production input limits permit every pair to be examined. [Boundary tests](../src/intelligence/plan/assembly/chain/synthesis/tests.rs) use reduced internal budgets for exhaustion and conflict overflow, and real producer reports for the 256-record boundary.

This remains private, deterministic, in memory and advisory. CLI integration belongs to 9D and cross-platform release acceptance to 9E. There is no acquisition, revalidation, approval or application during synthesis.
