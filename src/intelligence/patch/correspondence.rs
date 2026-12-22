//! Exact, file-level correspondence. Only validation can supply the inputs.
use super::*;
use crate::application::patch_review::ValidatedReview;
use crate::planning::PlanUncertainty;
use plan::intent::{Acceptance, IntentOperation, StatedEdit};
use plan::scope::RecordedScope;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Assessment {
    Direct,
    Planned,
    Indirect,
    KindMismatch,
    OutsideRecordedScope,
    UnableToAssess,
    UnmatchedIntent,
    UntouchedLocation,
    UntouchedCandidate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Review {
    InspectEditAgainstStatement,
    CheckOperationNecessityAtLocation,
    VerifyCandidateRelevance,
    ReconcileOperationKinds,
    ExplainAdditionalPath,
    CheckMissingOrAmbiguousEvidence,
    CheckWhetherEditWasDeferred,
    CheckWhetherLocationRequiredAnEdit,
    CheckWhetherCandidateWasExploratory,
}

impl Assessment {
    pub(in crate::intelligence) fn advice(self) -> (ClaimSupport, Review) {
        use ClaimSupport::*;
        use Review::*;
        match self {
            Self::Direct => (DirectObservation, InspectEditAgainstStatement),
            Self::Planned => (DirectObservation, CheckOperationNecessityAtLocation),
            Self::Indirect => (Inferred, VerifyCandidateRelevance),
            Self::KindMismatch => (DirectObservation, ReconcileOperationKinds),
            Self::OutsideRecordedScope => (DirectObservation, ExplainAdditionalPath),
            Self::UnableToAssess => (Insufficient, CheckMissingOrAmbiguousEvidence),
            Self::UnmatchedIntent => (DirectObservation, CheckWhetherEditWasDeferred),
            Self::UntouchedLocation => (DirectObservation, CheckWhetherLocationRequiredAnEdit),
            Self::UntouchedCandidate => (DirectObservation, CheckWhetherCandidateWasExploratory),
        }
    }
}

// The retained operations include the 8D.1 origin. Value equality is stable across
// runs. Report assembly additionally requires this exact capture and acceptance.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Capture {
    operations: Vec<EvidenceId>,
    acceptance: Option<Acceptance>,
    intent_digest: [u8; 32],
    limitations: Vec<Uncertainty>,
    rows: usize,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Comparison {
    capture: Arc<Capture>,
    lookup: Lookup,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Lookup {
    path: String,
    assessment: Assessment,
    operation_index: Option<usize>,
    edits: Vec<StatedEdit>,
    contextual_edits: Vec<StatedEdit>,
    location_index: Option<usize>,
    candidate_index: Option<usize>,
    scope: RecordedScope,
    uncertainties: Vec<Uncertainty>,
}

impl Comparison {
    pub(in crate::intelligence) fn subject(&self) -> &ContributionSubject {
        self.capture.operations[0].record().subject()
    }

    pub(crate) fn path(&self) -> &str {
        &self.lookup.path
    }
    pub(crate) fn edits(&self) -> &[StatedEdit] {
        &self.lookup.edits
    }
    pub(crate) fn contextual_edits(&self) -> &[StatedEdit] {
        &self.lookup.contextual_edits
    }
    pub(crate) fn location_index(&self) -> Option<usize> {
        self.lookup.location_index
    }
    pub(crate) fn candidate_index(&self) -> Option<usize> {
        self.lookup.candidate_index
    }
    pub(crate) fn scope(&self) -> &RecordedScope {
        &self.lookup.scope
    }
    pub(crate) fn has_intent(&self) -> bool {
        self.capture.acceptance.is_some()
    }

    fn finding(&self, citation: &EvidenceId) -> (ContributionFinding, Recommendation) {
        let mut evidence = match self.lookup.operation_index {
            Some(i) => vec![self.capture.operations[i].clone()],
            // A negative lookup covers the full validated set, including operations
            // that would otherwise be omitted by a display limit.
            None => self.capture.operations.clone(),
        };
        evidence.push(citation.clone());
        evidence.sort_unstable();
        let (support, action) = self.lookup.assessment.advice();
        let id = FindingId {
            claim: Claim::Patch(self.lookup.assessment),
            subject: self.lookup.path.clone(),
        };
        let recommendation = Recommendation {
            action: ReviewAction::Patch(action),
            findings: vec![id.clone()],
        };
        (
            ContributionFinding {
                id,
                support,
                impact: Impact::Unassessed,
                evidence,
                uncertainties: self.lookup.uncertainties.clone(),
            },
            recommendation,
        )
    }
}

// Called by the shared constructor after bounds, ordering and citation checks.
pub(super) fn validate(
    rows: &[(&EvidenceId, &Comparison)],
    evidence: &[EvidenceId],
    findings: &[ContributionFinding],
    recommendations: &[Recommendation],
    limitations: &[Uncertainty],
) -> Result<(), &'static str> {
    let capture = &rows[0].1.capture;
    if rows.len() != capture.rows
        || findings.len() != rows.len()
        || recommendations.len() != rows.len()
        || limitations != capture.limitations
        || evidence.len() != rows.len() + capture.operations.len()
    {
        return Err("incomplete patch correspondence");
    }
    for op in &capture.operations {
        let index = evidence
            .binary_search(op)
            .map_err(|_| "missing captured operation")?;
        if !Arc::ptr_eq(&op.0, &evidence[index].0) {
            return Err("operation belongs to another validation capture");
        }
    }
    for (citation, row) in rows {
        let same_acceptance = match (&capture.acceptance, &row.capture.acceptance) {
            (Some(a), Some(b)) => a.same_instance(b),
            (None, None) => true,
            _ => false,
        };
        if !same_acceptance || !Arc::ptr_eq(capture, &row.capture) {
            return Err("mixed patch comparison captures");
        }
        let (expected, advice) = row.finding(citation);
        let i = findings
            .binary_search_by(|f| f.id.cmp(&expected.id))
            .map_err(|_| "missing comparison")?;
        // Value equality alone cannot distinguish two independent acceptances.
        if findings[i] != expected
            || recommendations.binary_search(&advice).is_err()
            || findings[i]
                .evidence
                .iter()
                .zip(&expected.evidence)
                .any(|(actual, retained)| !Arc::ptr_eq(&actual.0, &retained.0))
        {
            return Err("comparison disagrees with its citations");
        }
    }
    Ok(())
}

fn compatible(kind: OperationKind, edit: IntentOperation) -> bool {
    matches!(
        (kind, edit),
        (OperationKind::Create, IntentOperation::Add)
            | (OperationKind::Replace, IntentOperation::Modify)
    )
}

fn uncertainties(scope: &RecordedScope) -> BTreeSet<Uncertainty> {
    use EvidenceUncertainty as U;
    use PlanUncertainty as P;
    let mut result = BTreeSet::from([Uncertainty::Evidence(U::CausalityUnverified)]);
    plan::scope_uncertainties(scope, &mut result);
    for (source, target) in [
        (P::EvidenceTruncated, U::EvidenceTruncated),
        (
            P::StructuralCapabilityPartial,
            U::StructuralCapabilityPartial,
        ),
        (P::NoIssueLinkEvidence, U::NoIssueLinkEvidence),
        (P::NoSupportingEvidence, U::NoSupportingEvidence),
        (P::IssueTextFieldNotRecorded, U::IssueTextFieldNotRecorded),
    ] {
        if scope.uncertainties.contains(&source) {
            result.insert(Uncertainty::Evidence(target));
        }
    }
    result
}

fn assess(
    kind: OperationKind,
    edits: &[StatedEdit],
    planned: bool,
    candidate: bool,
    scope: &RecordedScope,
    limits: &BTreeSet<Uncertainty>,
    recorded_scope: bool,
) -> Assessment {
    use Assessment::*;
    use EvidenceUncertainty as U;
    if edits.iter().any(|e| compatible(kind, e.operation)) {
        return Direct;
    }
    if edits
        .iter()
        .any(|e| e.operation != IntentOperation::Unspecified)
    {
        return KindMismatch;
    }
    if planned {
        return Planned;
    }
    if limits.iter().any(|limit| {
        matches!(
            limit,
            Uncertainty::LanguageUnverified
                | Uncertainty::LegacyMetadataUnavailable
                | Uncertainty::PathScopeUnavailable
                | Uncertainty::DiscoveryEvidenceTruncated
                | Uncertainty::PlanMapTruncated(_)
                | Uncertainty::Evidence(
                    U::AmbiguousCandidates
                        | U::UnsupportedLanguage
                        | U::ParseFailed
                        | U::NotParsed
                        | U::PartialParse
                        | U::EvidenceTruncated
                        | U::TargetAnalysisUnavailable
                        | U::UnresolvedRelationship
                        | U::InventoryOnly
                        | U::NoSupportingEvidence
                )
        )
    }) {
        return UnableToAssess;
    }
    if !scope.witnesses.is_empty() {
        return Indirect;
    }
    if candidate || !edits.is_empty() || !recorded_scope {
        return UnableToAssess;
    }
    OutsideRecordedScope
}

#[cfg(test)]
thread_local! {
    pub(crate) static EVALUATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn evaluate(review: &ValidatedReview<'_>) -> Result<IntelligenceReport, &'static str> {
    #[cfg(test)]
    EVALUATIONS.set(EVALUATIONS.get() + 1);
    // At most one match and one kind conflict per operation. Even an omission
    // can cite every operation plus its sealed lookup without cutting evidence.
    const {
        assert!(2 * MAX_PATCH_FILES <= MAX_FINDINGS);
        assert!(MAX_PATCH_FILES + MAX_FINDINGS <= MAX_EVIDENCE);
        assert!(MAX_PATCH_FILES < MAX_REFERENCES && MAX_FINDINGS <= MAX_RECOMMENDATIONS);
    }
    let (patch, input, intent) = review.inputs()?;
    let operations = capture(input, patch)?;
    let plan = input.generated_plan().ok_or("generated plan unavailable")?;
    let binding = input.original_binding();
    let edits = intent.map_or(&[][..], |i| i.edits());
    let mut digest = Sha256::new();
    for edit in edits {
        digest.update(edit.identity(binding));
    }
    let mut limits = plan::input_limitations(input)?;
    let mut by_path = BTreeMap::new();
    for (i, id) in operations.iter().enumerate() {
        let Observation::PatchOperation(op) = id.record().observation() else {
            return Err("expected validated operation");
        };
        if by_path.insert(op.path(), (i, op.kind)).is_some() {
            return Err("duplicate validated operation path");
        }
    }
    let mut locations = BTreeMap::new();
    for (i, location) in plan.locations.iter().enumerate() {
        locations.entry(location.file.as_str()).or_insert(i);
    }
    let mut candidates = BTreeMap::new();
    for (i, candidate) in plan.change_justifications.iter().enumerate() {
        if let Some(path) = candidate.path.as_deref() {
            candidates.entry(path).or_insert(i);
        } else {
            limits.insert(Uncertainty::PathScopeUnavailable);
        }
    }
    // Prioritize all operations, then accepted statements, locations and candidates.
    // Only the output is capped. Lookups always use the complete retained inputs.
    let mut seen = BTreeSet::new();
    let paths = by_path
        .keys()
        .copied()
        .chain(edits.iter().map(|edit| edit.path.as_str()))
        .chain(locations.keys().copied())
        .chain(candidates.keys().copied())
        .filter(|path| seen.insert(*path));
    let mut rows = Vec::new();
    let recorded_scope = !locations.is_empty() || !candidates.is_empty() || !edits.is_empty();
    for path in paths {
        if rows.len() == MAX_FINDINGS {
            limits.insert(Uncertainty::ReportOutputTruncated);
            break;
        }
        check_field(path)?;
        let stated: Vec<_> = edits.iter().filter(|e| e.path == path).cloned().collect();
        let location = locations.get(path).copied();
        let candidate = candidates.get(path).copied();
        let (scope, retained) = input.scope_for_path(path);
        let mut issues = uncertainties(&scope);
        if location.is_some() && !retained {
            issues.insert(Uncertainty::CoverageDetailsOmitted);
        } else if retained && scope.parses.is_empty() {
            issues.insert(Uncertainty::PathParseStateUnavailable);
        }
        issues.extend(limits.iter().copied());
        let operation = by_path.get(path).copied();
        let assessment = match operation {
            Some((_, kind)) => assess(
                kind,
                &stated,
                location.is_some(),
                candidate.is_some(),
                &scope,
                &issues,
                recorded_scope,
            ),
            None if !stated.is_empty() => Assessment::UnmatchedIntent,
            None if location.is_some() => Assessment::UntouchedLocation,
            None => Assessment::UntouchedCandidate,
        };
        if assessment == Assessment::UnableToAssess && scope.witnesses.is_empty() {
            issues.insert(Uncertainty::Evidence(
                EvidenceUncertainty::NoSupportingEvidence,
            ));
        }
        // Keep description-only statements in the same sealed lookup, outside kind matching.
        let (explicit, contextual): (Vec<_>, Vec<_>) = stated
            .into_iter()
            .partition(|e| e.operation != IntentOperation::Unspecified);
        let mut assessments = vec![assessment];
        if let Some((_, kind)) = operation {
            if assessment == Assessment::Direct
                && explicit.iter().any(|e| !compatible(kind, e.operation))
            {
                assessments.push(Assessment::KindMismatch);
            }
        }
        for assessment in assessments {
            let cited = explicit
                .iter()
                .filter(|e| match (assessment, operation) {
                    (Assessment::Direct, Some((_, kind))) => compatible(kind, e.operation),
                    (Assessment::KindMismatch, Some((_, kind))) => !compatible(kind, e.operation),
                    _ => true,
                })
                .cloned()
                .collect();
            rows.push(Lookup {
                path: path.to_owned(),
                assessment,
                operation_index: operation.map(|(i, _)| i),
                edits: cited,
                contextual_edits: contextual.clone(),
                location_index: location,
                candidate_index: candidate,
                scope: scope.clone(),
                uncertainties: issues.iter().copied().collect(),
            });
        }
    }
    let limitations: Vec<_> = limits.into_iter().collect();
    let count = rows.len();
    drop(by_path);
    let capture = Arc::new(Capture {
        operations,
        acceptance: intent.map(|i| i.acceptance()),
        intent_digest: digest.finalize().into(),
        limitations: limitations.clone(),
        rows: count,
    });
    let mut evidence = capture.operations.clone();
    let mut findings = Vec::new();
    let mut recommendations = Vec::new();
    for lookup in rows {
        let row = Arc::new(Comparison {
            capture: capture.clone(),
            lookup,
        });
        let id =
            EvidenceRecord::identify(&binding.subject, Observation::PatchComparison(row.clone()))?;
        let (finding, advice) = row.finding(&id);
        evidence.push(id);
        findings.push(finding);
        recommendations.push(advice);
    }
    IntelligenceReport::new(
        Layer::Patch,
        binding.subject.clone(),
        evidence,
        findings,
        recommendations,
        limitations,
    )
}
