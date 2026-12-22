//! Borrowed, stage-specific view of one admitted chain.
use super::*;
use crate::intelligence::decision::{self, Priority};
use consistency::{
    LocalPatternCheck, LocalPatternObservation, RelationshipCheck, RelationshipObservation,
};
use patch::correspondence::Assessment as Patch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Plan,
    Prepare,
    Contribute,
}

impl Stage {
    fn required(self) -> Source {
        match self {
            Self::Plan | Self::Prepare => Source::Pair(Role::BasePlan),
            Self::Contribute => Source::PatchCorrespondence,
        }
    }
}

struct Synthesis<'a> {
    chain: &'a Chain<'a>,
    stage: Stage,
    required: &'a Assessment,
    findings: Vec<Entry<'a>>,
    advice: Vec<AdviceRef<'a>>,
}

#[derive(Debug, PartialEq, Eq)]
struct RequiredAssessmentUnavailable;

// The selected question only. Its conflict borrows one of the retained records.
pub(crate) enum Outcome<'v> {
    RequiredAssessmentUnavailable,
    // 9A abstains for either cause. The relation distinguishes incompatible
    // requirements from opposite factual answers and carries their citations.
    ContradictoryEvidence(&'v classification::Relation<'v>),
    InsufficientEvidence,
    PrioritizedNextAction,
    NoRecommendationAvailable,
}

struct AdviceGroup<'v, 'a> {
    first: &'v AdviceRef<'a>,
    // Only Opportunity and Base Plan can ask the same exact issue-reference question.
    companion: Option<&'v AdviceRef<'a>>,
}

impl<'a> Synthesis<'a> {
    // Keep optional advice inspectable even when the stage cannot select from it.
    fn eligible_advice(&self) -> Result<&[AdviceRef<'a>], RequiredAssessmentUnavailable> {
        match self.required {
            Assessment::Available(_) => Ok(&self.advice),
            Assessment::NotRequested | Assessment::Unavailable(_) => {
                Err(RequiredAssessmentUnavailable)
            }
        }
    }

    fn primary(&self) -> Result<Option<&AdviceRef<'a>>, RequiredAssessmentUnavailable> {
        Ok(self.eligible_advice()?.first())
    }

    fn analyze(&self) -> Result<bounds::Analysis<'_>, AssemblyError> {
        bounds::Analysis::run(self, bounds::MAX_PAIRS, bounds::MAX_RETAINED)
    }

    fn groups(&self) -> Result<Vec<AdviceGroup<'_, 'a>>, RequiredAssessmentUnavailable> {
        let mut groups: Vec<AdviceGroup<'_, 'a>> = Vec::new();
        let mut references = std::collections::BTreeMap::new();
        for advice in self.eligible_advice()? {
            // Never split a multi-question recommendation or group by shared path alone.
            if let [index] = advice.citations[..]
                && advice.recommendation.action == ReviewAction::InspectReferencedLocation
                && matches!(
                    self.findings[index].finding.id.claim,
                    Claim::PathNamed | Claim::PlanPathReferenceRecorded
                )
                && let Some(Ok(reference)) = self.findings[index].keys.reference
            {
                // Each producer emits at most one such finding per path in this chain.
                let group = *references.entry(reference).or_insert(groups.len());
                if let Some(existing) = groups.get_mut(group)
                    && existing.first.source != advice.source
                    && existing.companion.is_none()
                {
                    existing.companion = Some(advice);
                    continue;
                }
            }
            groups.push(AdviceGroup {
                first: advice,
                companion: None,
            });
        }
        Ok(groups)
    }
}

impl Source {
    fn supports(self, action: ReviewAction, finding: &ContributionFinding) -> bool {
        use Claim::*;
        use ClaimSupport::{DirectObservation as Direct, Inferred, Insufficient};
        use EvidenceUncertainty as U;
        use ReviewAction::*;
        let id = &finding.id;
        let has = |u| finding.uncertainties.contains(&Uncertainty::Evidence(u));
        let mut evidence = finding.evidence.iter().map(|e| e.record().observation());
        // Intent subjects encode the whole bound edit. Keys::read verifies that
        // identity before we use its original path for path-valued observations.
        let stated_path = || {
            evidence.clone().find_map(|o| match o {
                Observation::StatedEdit { edit, .. } => Some(&edit.path),
                _ => None,
            })
        };
        match (self, id.claim, finding.support, action) {
            (Self::Pair(Role::Opportunity), LabelRecorded, Direct, VerifyCanonicalIssue | VerifyReportedFix) => {
                let expected = if action == VerifyCanonicalIssue { "duplicate" } else { "resolved" };
                id.subject.eq_ignore_ascii_case(expected)
                    && evidence.any(|o| matches!(o, Observation::IssueLabel { label } if label == &id.subject))
            }
            (Self::Pair(Role::Opportunity), CandidateRelevance, Inferred, action) => {
                matches!(
                    (has(U::AmbiguousCandidates), action),
                    (true, InvestigateWhichDeclarationIsRelevant)
                        | (false, InspectReferencedLocation)
                ) && evidence.clone().any(|o| matches!(o,
                    Observation::IssueNamesIdentifier { identifier } if identifier == &id.subject))
                    && evidence.any(|o| matches!(o,
                        Observation::Declaration { identifier, .. } if identifier == &id.subject))
            }
            (Self::Pair(Role::Opportunity), PathNamed, Direct, InspectReferencedLocation) => {
                evidence.any(|o| matches!(o, Observation::ExactPathReference { path, .. } if path == &id.subject))
            }
            (Self::Pair(Role::Opportunity), FilenameLead, Inferred, InspectFilenameMatch) => {
                has(U::HeuristicEvidence)
                    && evidence.any(|o| matches!(o, Observation::FilenameTokenOverlap { path, .. }
                        if path == &id.subject))
            }
            (Self::Pair(Role::Opportunity), LanguageAttribution, Direct, CheckLanguageUsage) => {
                // Opportunity groups inventory records by path. Each flag needs
                // its own detection, even when both occur on one finding.
                let mut ambiguous = false;
                let mut unverified = false;
                for observation in evidence {
                    if let Observation::PathInventory { path, detection } = observation
                        && path == &id.subject
                    {
                        ambiguous |= matches!(detection, LanguageDetection::Ambiguous(_));
                        unverified |= matches!(detection, LanguageDetection::Unverified(_));
                    }
                }
                (ambiguous || unverified)
                    && ambiguous == has(U::AmbiguousCandidates)
                    && unverified == finding.uncertainties.contains(&Uncertainty::LanguageUnverified)
            }
            (Self::Pair(Role::BasePlan), PlanJustificationUnavailable, Direct, InvestigatePlanJustification) => {
                evidence.any(|o| matches!(o, Observation::PlanJustificationLookup { path, .. } if path == &id.subject))
            }
            (Self::Pair(Role::BasePlan), PlanPathReferenceRecorded, Direct, InspectReferencedLocation) => {
                evidence.any(|o| matches!(o, Observation::PlanCandidate { path, citation: PlanCitation::ExactPathReference { .. }, .. } if path == &id.subject))
            }
            (Self::Pair(Role::BasePlan), PlanScopeLead, Inferred, InvestigatePlanJustification)
            | (Self::Pair(Role::BasePlan), PlanCandidateRecorded, Direct, InvestigatePlanJustification) => {
                evidence.any(|o| matches!(o, Observation::RecordedPlanScope { path, scope, .. }
                    if path == &id.subject && scope.witnesses.is_empty() == (id.claim == PlanCandidateRecorded)))
            }
            (Self::Intent, IntentPathCorrespondence, Direct, InvestigatePlanJustification) => {
                let path = stated_path();
                evidence.any(|o| matches!(o, Observation::PlanCandidate {
                    path: candidate, citation: PlanCitation::ExactPathReference { .. }, ..
                } if Some(candidate) == path))
            }
            (Self::Intent, IntentAlignmentToInvestigate, Inferred, InvestigatePlanJustification) => {
                let path = stated_path();
                !has(U::NoIssueLinkEvidence) && evidence.any(|o| matches!(o,
                    Observation::RecordedPlanScope { path: target, scope, .. }
                    | Observation::ArtifactScope { path: target, scope, .. }
                    if Some(target) == path && !scope.witnesses.is_empty()
                        && !scope.witnesses.contains_key(&scope::ScopeBasis::IssuePath)))
            }
            (Self::Intent, IntentAlignmentToInvestigate, Insufficient, InvestigatePlanJustification) => {
                let path = stated_path();
                has(U::NoIssueLinkEvidence)
                    && evidence.clone().any(|o| matches!(o, Observation::PlanLocationLookup {
                        path: target, ..
                    } if Some(target) == path))
                    && evidence.all(|o| match o {
                        Observation::RecordedPlanScope { path: target, scope, .. }
                        | Observation::ArtifactScope { path: target, scope, .. } =>
                            Some(target) == path && scope.witnesses.is_empty(),
                        Observation::PlanCandidate { .. } => false,
                        _ => true,
                    })
            }
            (Self::Relationships, RelationshipComparison, Direct, InspectReferencedLocation) => {
                use consistency::LookupOutcome::*;
                evidence.any(|o| matches!(o, Observation::RelationshipReview {
                    observation: RelationshipObservation::Lookup { outcome: MatchingObservations | NoMatchingRelationship, .. }, ..
                }))
            }
            (Self::LocalPatterns, LocalPatternComparison, Direct, InspectReferencedLocation) => {
                use consistency::LocalPatternOutcome::*;
                evidence.any(|o| matches!(o, Observation::LocalPatternReview {
                    observation: LocalPatternObservation::Comparison { outcome: MatchesLocalExamples | DiffersFromLocalExamples, .. }, ..
                }))
            }
            (Self::PatchCorrespondence, Claim::Patch(assessment), support, ReviewAction::Patch(review)) => {
                assessment.advice() == (support, review)
            }
            // Cargo and observation-only claims supply no advice.
            _ => false,
        }
    }

    // Both consistency producers also emit inspection advice for unanswered
    // checks. Preserve that diagnostic without admitting it as a direct result.
    fn supports_incomplete_check(
        self,
        action: ReviewAction,
        finding: &ContributionFinding,
    ) -> bool {
        use consistency::{LocalPatternOutcome::*, LookupOutcome::*};
        if action != ReviewAction::InspectReferencedLocation
            || finding.support != ClaimSupport::Insufficient
        {
            return false;
        }
        finding.evidence.iter().any(|e| {
            matches!(
                (self, finding.id.claim, e.record().observation()),
                (
                    Self::Relationships,
                    Claim::RelationshipComparison,
                    Observation::RelationshipReview {
                        observation: RelationshipObservation::Lookup {
                            outcome: ContextUnavailable
                                | PathNotRetained
                                | FactsOmitted
                                | AnalysisUnavailable,
                            ..
                        },
                        ..
                    }
                ) | (
                    Self::LocalPatterns,
                    Claim::LocalPatternComparison,
                    Observation::LocalPatternReview {
                        observation: LocalPatternObservation::Comparison {
                            outcome: Unavailable | InsufficientExamples | ConflictingExamples,
                            ..
                        },
                        ..
                    }
                )
            )
        })
    }
}

struct AdviceRef<'a> {
    source: Source,
    priority: Priority,
    recommendation: &'a Recommendation,
    // Positions in this view's findings, in complete canonical citation order.
    citations: Vec<usize>,
}

struct Entry<'a> {
    citation: Citation<'a>,
    finding: &'a ContributionFinding,
    keys: Keys<'a>,
}

fn synthesize<'a>(stage: Stage, chain: &'a Chain<'a>) -> Result<Synthesis<'a>, AssemblyError> {
    let mut findings = Vec::new();
    let mut advice = Vec::new();
    let mut required = None;
    let sources: [(_, _); bounds::ROLES] = chain.sources();
    for (role, source) in sources {
        if role == stage.required() {
            required = Some(source);
        }
        if role == Source::PatchCorrespondence && stage != Stage::Contribute {
            continue;
        }
        let Assessment::Available(report) = source else {
            continue;
        };
        let start = findings.len();
        for finding in report.findings() {
            let citation = Citation {
                owner: chain,
                role,
                id: &finding.id,
            };
            findings.push(Entry {
                keys: Keys::read(chain, finding)?,
                citation,
                finding,
            });
        }
        for recommendation in report.recommendations() {
            // Recommendations contain value copies. Only the original finding owns a citable ID.
            let mut citations = Vec::with_capacity(recommendation.findings.len());
            let mut priority = Priority::Untouched;
            for id in &recommendation.findings {
                let index = report
                    .findings()
                    .binary_search_by(|f| f.id.cmp(id))
                    .map_err(|_| Mismatch)?;
                // A recommendation is indivisible. Validate every original member.
                let finding = &report.findings()[index];
                if !role.supports(recommendation.action, finding)
                    && !role.supports_incomplete_check(recommendation.action, finding)
                {
                    return Err(Mismatch);
                }
                let rank = match role {
                    Source::Intent | Source::Relationships | Source::LocalPatterns => {
                        if decision::gap(finding) {
                            Priority::EvidenceGap
                        } else {
                            Priority::Investigation
                        }
                    }
                    _ => {
                        decision::priority(recommendation.action, finding).map_err(|_| Mismatch)?
                    }
                };
                priority = priority.min(rank);
                citations.push(start + index);
            }
            advice.push(AdviceRef {
                source: role,
                priority,
                recommendation,
                citations,
            });
        }
    }
    // Stable ties retain Chain::sources order and each report's canonical
    // Recommendation order (action, then complete sorted finding IDs).
    advice.sort_by_key(|a| (a.priority, a.source != stage.required()));
    Ok(Synthesis {
        chain,
        stage,
        required: required.ok_or(Mismatch)?,
        findings,
        advice,
    })
}

#[derive(Default)]
struct Keys<'a> {
    // None means no exact reference. Err means ambiguous or truncated identity.
    reference: Option<Result<(&'a str, &'a str), ()>>,
    candidates: Vec<(usize, &'a str)>,
    witnesses: Vec<(usize, usize)>,
    location: Option<Result<(usize, &'a str), ()>>,
    edits: u64,
    relationship: Option<&'a RelationshipCheck>,
    lookup: Option<consistency::LookupOutcome>,
    pattern: Option<&'a LocalPatternCheck>,
    comparison: Option<consistency::LocalPatternOutcome>,
    cargo: Option<&'a cargo::Question>,
    operations: u32,
}

impl<'a> Keys<'a> {
    fn location(&mut self, index: usize, path: &'a str) {
        let target = Ok((index, path));
        // Once distinct targets occur, no later observation can restore uniqueness.
        self.location = Some(if self.location.is_some_and(|old| old != target) {
            Err(())
        } else {
            target
        });
    }

    fn reference(&mut self, path: &'a str, text: &'a str, truncated: bool) {
        let key = (path, text);
        self.reference = Some(
            if truncated || self.reference.is_some_and(|old| old != Ok(key)) {
                Err(())
            } else {
                Ok(key)
            },
        );
    }

    fn read(chain: &Chain<'_>, finding: &'a ContributionFinding) -> Result<Self, AssemblyError> {
        const {
            // PlanInput::bind_intent caps the canonical edit list at MAX_FINDINGS.
            assert!(MAX_FINDINGS <= u64::BITS as usize);
            assert!(crate::agent::patch_validation::MAX_PATCH_FILES <= u32::BITS as usize);
        }
        let accepted = |edit| {
            let index = chain
                .intent
                .ok_or(Mismatch)?
                .edits()
                .binary_search(edit)
                .map_err(|_| Mismatch)?;
            Ok::<_, AssemblyError>(1u64 << index)
        };
        let mut keys = Self::default();
        let mut stated = None;
        let mut lookup_check = None;
        let mut comparison_check = None;
        for evidence in &finding.evidence {
            match evidence.record().observation() {
                Observation::ExactPathReference {
                    path, reference, ..
                } => keys.reference(path, reference, false),
                Observation::PlanCandidate {
                    path,
                    candidate_index,
                    citation,
                    evidence_truncated,
                    ..
                } => {
                    keys.candidates.push((*candidate_index, path));
                    if let PlanCitation::ExactPathReference {
                        reference,
                        evidence_index,
                    } = citation
                    {
                        keys.reference(path, reference, *evidence_truncated);
                        keys.witnesses.push((*candidate_index, *evidence_index));
                    }
                }
                Observation::PlanLocationLookup {
                    path,
                    first_location_index: Some(index),
                    ..
                } => {
                    keys.location(*index, path);
                }
                Observation::StatedEdit { edit, .. } => {
                    keys.edits |= accepted(edit)?;
                    if stated.replace(edit).is_some() {
                        return Err(Mismatch);
                    }
                }
                Observation::RelationshipReview {
                    observation: RelationshipObservation::Check(check),
                    ..
                } => {
                    keys.edits |= accepted(&check.edit)?;
                    if keys.relationship.replace(check).is_some() {
                        return Err(Mismatch);
                    }
                }
                Observation::RelationshipReview {
                    observation: RelationshipObservation::Lookup { check, outcome, .. },
                    ..
                } => {
                    if lookup_check.replace(check).is_some() {
                        return Err(Mismatch);
                    }
                    keys.lookup = Some(*outcome);
                }
                Observation::LocalPatternReview {
                    observation: LocalPatternObservation::Check(check),
                    ..
                } => {
                    keys.edits |= accepted(&check.edit)?;
                    if keys.pattern.replace(check).is_some() {
                        return Err(Mismatch);
                    }
                }
                Observation::LocalPatternReview {
                    observation: LocalPatternObservation::Comparison { check, outcome, .. },
                    ..
                } => {
                    if comparison_check.replace(check).is_some() {
                        return Err(Mismatch);
                    }
                    keys.comparison = Some(*outcome);
                }
                Observation::CargoReview(observation) => keys.cargo = Some(observation.question()),
                Observation::PatchComparison(row) => {
                    if let Some(index) = row.location_index() {
                        keys.location(index, row.path());
                    }
                    if let Some(index) = row.candidate_index() {
                        keys.candidates.push((index, row.path()));
                    }
                    for edit in row.edits() {
                        keys.edits |= accepted(edit)?;
                    }
                }
                Observation::PatchOperation(op) => {
                    let Assessment::Available(report) = &chain.correspondence else {
                        return Err(Mismatch);
                    };
                    // Every mask uses this sealed report's canonical operation order, never citation order.
                    let index = report
                        .evidence()
                        .iter()
                        .filter_map(|id| match id.record().observation() {
                            Observation::PatchOperation(retained) => Some(retained),
                            _ => None,
                        })
                        .position(|retained| Arc::ptr_eq(retained, op))
                        .ok_or(Mismatch)?;
                    keys.operations |= 1u32 << index;
                }
                _ => {}
            }
        }
        // Check both typed observations and the producer's local subject before
        // either direct or diagnostic advice can use the finding.
        let binding = &chain.input.binding;
        let subject = &finding.id.subject;
        let valid = match finding.id.claim {
            Claim::IntentPathCorrespondence | Claim::IntentAlignmentToInvestigate => {
                stated.is_some_and(|edit| edit.identity(binding) == *subject)
            }
            Claim::RelationshipComparison => keys.relationship.is_some_and(|check| {
                Some(check) == lookup_check
                    && Some(&check.edit) == stated
                    && check.finding_subject(binding) == *subject
            }),
            Claim::LocalPatternComparison => keys.pattern.is_some_and(|check| {
                Some(check) == comparison_check
                    && Some(&check.edit) == stated
                    && check.finding_subject(binding) == *subject
            }),
            _ => true,
        };
        if !valid {
            return Err(Mismatch);
        }
        keys.candidates.sort_unstable();
        keys.candidates.dedup();
        keys.witnesses.sort_unstable();
        Ok(keys)
    }
}

// These are shared typed identities only. Agreement and conflict require separate rules.
#[derive(Debug, Default, PartialEq, Eq)]
struct Shared {
    issue_reference: bool,
    candidate: bool,
    witness: bool,
    location: bool,
    accepted_edit: bool,
    relationship_check: bool,
    pattern_check: bool,
    cargo_question: bool,
    operation: bool,
}

fn intersects<T: Ord>(a: &[T], b: &[T]) -> bool {
    let (small, large) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    small.iter().any(|key| large.binary_search(key).is_ok())
}

impl Entry<'_> {
    // Source::supports already binds the action to its claim. Without a unique
    // shared target, only the original finding's local check is established.
    fn review_question(&self) -> classification::Question {
        use classification::Question::*;
        match self.finding.id.claim {
            Claim::PathNamed | Claim::PlanPathReferenceRecorded
                if matches!(self.keys.reference, Some(Ok(_))) =>
            {
                IssueReference
            }
            Claim::RelationshipComparison => Relationship,
            Claim::LocalPatternComparison => LocalPattern,
            Claim::IntentPathCorrespondence
            | Claim::IntentAlignmentToInvestigate
            | Claim::Patch(Patch::Direct | Patch::UnmatchedIntent)
                if self.keys.edits.count_ones() == 1 =>
            {
                AcceptedEdit
            }
            Claim::Patch(Patch::KindMismatch) if self.specific_operations().count_ones() == 1 => {
                OperationKind
            }
            Claim::Patch(Patch::Planned | Patch::UntouchedLocation)
                if matches!(self.keys.location, Some(Ok(_))) =>
            {
                PlanLocation
            }
            Claim::Patch(Patch::Indirect | Patch::UntouchedCandidate)
                if self.keys.candidates.len() == 1 =>
            {
                PlanCandidate
            }
            _ => Finding,
        }
    }

    fn specific_operations(&self) -> u32 {
        // Negative lookups cite the full set as coverage, even for a single operation.
        match self.finding.id.claim {
            Claim::Patch(
                Patch::Direct
                | Patch::KindMismatch
                | Patch::Planned
                | Patch::Indirect
                | Patch::OutsideRecordedScope
                | Patch::UnableToAssess,
            ) => self.keys.operations,
            _ => 0,
        }
    }

    fn shared(&self, other: &Self) -> Result<Shared, AssemblyError> {
        if !std::ptr::eq(self.citation.owner, other.citation.owner) {
            return Err(Mismatch);
        }
        let (a, b) = (&self.keys, &other.keys);
        let accepted_edit = a.edits & b.edits != 0;
        Ok(Shared {
            issue_reference: matches!(a.reference, Some(Ok(_))) && a.reference == b.reference,
            candidate: intersects(&a.candidates, &b.candidates),
            witness: intersects(&a.witnesses, &b.witnesses),
            location: matches!(a.location, Some(Ok(_))) && a.location == b.location,
            accepted_edit,
            relationship_check: accepted_edit
                && a.relationship.is_some()
                && a.relationship == b.relationship,
            pattern_check: accepted_edit && a.pattern.is_some() && a.pattern == b.pattern,
            cargo_question: a
                .cargo
                .zip(b.cargo)
                .is_some_and(|(x, y)| std::ptr::eq(x, y)),
            operation: self.specific_operations() & other.specific_operations() != 0,
        })
    }
}

pub(crate) mod advisory;
mod bounds;
mod classification;

#[cfg(test)]
mod tests;
