//! Read-only, file-level observations about one validated plan artifact.
use super::*;
mod assembly;
pub(crate) use assembly::{GuidedOpportunity, PlanReview, advisory};
pub(crate) mod cargo;
pub(crate) mod consistency;
pub(crate) mod intent;
pub(crate) mod scope;
use crate::application::DiscoveryReport;
use crate::planning::{
    ChangeEvidence, ContributionPlan, IssueReferenceKind, PlanTruncationReason,
    plan_discovered_issue,
};
use crate::workspace::{decode_plan, encode_plan};
use std::collections::BTreeSet;

/// Retain this pair at generation time. Schema v1 cannot reconstruct it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct OriginalPlanBinding {
    pub(super) subject: ContributionSubject,
    pub(super) digest: [u8; 32],
}

impl OriginalPlanBinding {
    /// For a producer that retained the digest and subject together at creation.
    /// This is trusted provenance supplied by that producer. A schema-v1 artifact
    /// and a subsequent issue fetch do not supply this record.
    pub fn from_original_record(digest: [u8; 32], subject: ContributionSubject) -> Self {
        Self { digest, subject }
    }
}

pub struct PlanInput {
    plan: ContributionPlan,
    binding: OriginalPlanBinding,
    review: Option<scope::ReviewContext>,
    consistency: Option<consistency::ConsistencyContext>,
    assessments: Option<Box<assembly::Assessments>>,
}

impl PlanInput {
    pub(super) fn scope_for_path(&self, path: &str) -> (scope::RecordedScope, bool) {
        match self
            .review
            .as_ref()
            .and_then(|review| review.paths.get(path))
        {
            Some(scope) => (scope.clone(), true),
            None => (scope::RecordedScope::artifact(path, &self.plan), false),
        }
    }

    pub(crate) fn generated_plan(&self) -> Option<&ContributionPlan> {
        self.review.as_ref().map(|_| &self.plan)
    }

    /// Retain original-pass relationship observations without additional repository IO.
    pub(crate) fn generate_with_relationships(
        report: &DiscoveryReport,
        issue_number: u64,
    ) -> Result<Self, String> {
        let mut input = Self::generate(report, issue_number)?;
        input.consistency = Some(consistency::ConsistencyContext::capture(
            report,
            &input.binding,
        ));
        Ok(input)
    }
    pub fn generate(report: &DiscoveryReport, issue_number: u64) -> Result<Self, String> {
        let (_, input) = Self::generate_with_plan(report, issue_number)?;
        input
    }

    pub(crate) fn generate_with_plan(
        report: &DiscoveryReport,
        issue_number: u64,
    ) -> Result<(ContributionPlan, Result<Self, String>), String> {
        let plan = plan_discovered_issue(report, issue_number)?;
        let input = Self::from_generated(report, plan.clone());
        Ok((plan, input))
    }

    fn from_generated(report: &DiscoveryReport, plan: ContributionPlan) -> Result<Self, String> {
        let issue_number = plan.issue_number;
        // Planning selects the first opportunity with this number from this same snapshot.
        let opportunity = report
            .opportunities
            .iter()
            .find(|o| o.issue.number == issue_number)
            .ok_or("original issue snapshot unavailable")?;
        Self::bind_member(report, opportunity, plan)
    }

    fn bind_member(
        report: &DiscoveryReport,
        opportunity: &ContributionOpportunity,
        plan: ContributionPlan,
    ) -> Result<Self, String> {
        if !report
            .opportunities
            .iter()
            .any(|member| std::ptr::eq(member, opportunity))
            || plan.issue_number != opportunity.issue.number
            || plan.repository_url != report.github_repository.url
            || plan.issue_title != opportunity.issue.title
            || plan.updated_at != opportunity.issue.updated_at
            || plan.issue_url != opportunity.issue.url
            || plan.labels != opportunity.issue.labels
        {
            return Err("generated plan does not match the selected discovery snapshot".into());
        }
        let subject = ContributionSubject::new(&report.github_repository, &opportunity.issue)?;
        let digest = Sha256::digest(encode_plan(&plan)?).into();
        let binding = OriginalPlanBinding::from_original_record(digest, subject);
        let review = scope::ReviewContext::capture(
            &plan,
            report,
            &binding,
            opportunity.structural_evidence_truncated,
        );
        Ok(Self {
            plan,
            binding,
            review: Some(review),
            consistency: None,
            assessments: None,
        })
    }

    pub fn original_binding(&self) -> &OriginalPlanBinding {
        &self.binding
    }

    pub fn from_stored(
        bytes: &[u8],
        original: Option<&OriginalPlanBinding>,
    ) -> Result<Self, String> {
        let original = original.ok_or("original plan snapshot unavailable")?;
        let plan = decode_plan(bytes)?;
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        if digest != original.digest
            || plan.repository_url != original.subject.repository
            || plan.issue_number != original.subject.issue_number
            || plan.updated_at != original.subject.updated_at
        {
            return Err("plan does not match original artifact binding".into());
        }
        Ok(Self {
            plan,
            binding: original.clone(),
            review: None,
            consistency: None,
            assessments: None,
        })
    }
}

pub(super) fn input_limitations(input: &PlanInput) -> Result<BTreeSet<Uncertainty>, &'static str> {
    let plan = &input.plan;
    let mut limitations = BTreeSet::new();
    match &input.review {
        Some(review) if review.binding != input.binding => {
            return Err("review context belongs to a different plan or snapshot");
        }
        Some(review) if review.discovery_truncated => {
            limitations.insert(Uncertainty::DiscoveryEvidenceTruncated);
        }
        None => {
            limitations.insert(Uncertainty::OriginalReviewContextUnavailable);
        }
        _ => {}
    }
    let legacy = plan.change_justification_format.is_none();
    if legacy {
        limitations.insert(Uncertainty::LegacyMetadataUnavailable);
    }
    if let Some(reasons) = &plan.change_justifications_truncation_reasons {
        limitations.extend(
            reasons
                .iter()
                .map(|r| Uncertainty::PlanMapTruncated(Some(*r))),
        );
    } else if plan.change_justifications_truncated {
        limitations.insert(Uncertainty::PlanMapTruncated(None));
    }
    Ok(limitations)
}

pub fn evaluate(input: &PlanInput) -> Result<IntelligenceReport, &'static str> {
    let plan = &input.plan;
    let OriginalPlanBinding { subject, digest } = &input.binding;
    let legacy = plan.change_justification_format.is_none();
    let mut limitations = input_limitations(input)?;

    let mut paths = BTreeSet::new();
    for location in &plan.locations {
        check_field(&location.file)?;
        paths.insert(location.file.as_str());
        if paths.len() > MAX_FINDINGS {
            paths.pop_last();
            limitations.insert(Uncertainty::ReportOutputTruncated);
        }
    }
    let mut evidence = Vec::new();
    let mut findings = Vec::new();
    let mut recommendations = Vec::new();
    let mut remaining = paths.len();
    for path in paths {
        remaining -= 1;
        // Reserve at least one citation per remaining location.
        let scope = input
            .review
            .as_ref()
            .and_then(|review| review.paths.get(path));
        let slots = if scope.is_some() { 2 } else { 1 };
        let capacity =
            MAX_REFERENCES.min(MAX_EVIDENCE - evidence.len() - remaining * slots) - (slots - 1);
        let mut citations = Vec::new();
        let mut uncertainties = BTreeSet::new();
        let mut has_exact = false;
        for (candidate_index, row) in plan
            .change_justifications
            .iter()
            .enumerate()
            .filter(|(_, row)| row.path.as_deref() == Some(path))
        {
            let mut record = |citation: PlanCitation| -> Result<(), &'static str> {
                if citations.len() == capacity {
                    limitations.insert(Uncertainty::ReportOutputTruncated);
                    return Ok(());
                }
                has_exact |= matches!(citation, PlanCitation::ExactPathReference { .. });
                citations.push(EvidenceRecord::identify(
                    subject,
                    Observation::PlanCandidate {
                        plan_sha256: *digest,
                        path: path.to_owned(),
                        candidate_index,
                        citation,
                        evidence_truncated: row.evidence_truncated,
                    },
                )?);
                if row.evidence_truncated {
                    uncertainties.insert(Uncertainty::Evidence(
                        EvidenceUncertainty::EvidenceTruncated,
                    ));
                }
                Ok(())
            };
            let mut found_exact = false;
            for (evidence_index, item) in row.evidence.iter().enumerate() {
                if let ChangeEvidence::IssueReference {
                    reference: IssueReferenceKind::ExactPath,
                    detail,
                } = item
                {
                    record(PlanCitation::ExactPathReference {
                        evidence_index,
                        reference: detail.clone(),
                    })?;
                    found_exact = true;
                }
            }
            if !found_exact {
                record(PlanCitation::CandidateRow)?;
            }
        }
        let (claim, action) = if citations.is_empty() {
            let outcome = if legacy {
                uncertainties.insert(Uncertainty::LegacyMetadataUnavailable);
                PlanLookupOutcome::LegacyMetadataUnavailable
            } else if limitations.contains(&Uncertainty::PlanMapTruncated(Some(
                PlanTruncationReason::CandidateLimit,
            ))) {
                PlanLookupOutcome::CandidatesTruncated
            } else {
                PlanLookupOutcome::MissingFromRetainedCandidates
            };
            citations.push(EvidenceRecord::identify(
                subject,
                Observation::PlanJustificationLookup {
                    plan_sha256: *digest,
                    path: path.to_owned(),
                    outcome,
                },
            )?);
            (
                Claim::PlanJustificationUnavailable,
                Some(ReviewAction::InvestigatePlanJustification),
            )
        } else if has_exact {
            uncertainties.insert(Uncertainty::Evidence(
                EvidenceUncertainty::IssueTextFieldNotRecorded,
            ));
            (
                Claim::PlanPathReferenceRecorded,
                Some(ReviewAction::InspectReferencedLocation),
            )
        } else if scope.is_some_and(|s| !s.witnesses.is_empty()) {
            uncertainties.insert(Uncertainty::Evidence(
                EvidenceUncertainty::CausalityUnverified,
            ));
            (
                Claim::PlanScopeLead,
                Some(ReviewAction::InvestigatePlanJustification),
            )
        } else {
            (Claim::PlanCandidateRecorded, None)
        };
        let mut action = action;
        if let Some(scope) = scope {
            scope_uncertainties(scope, &mut uncertainties);
            citations.push(EvidenceRecord::identify(
                subject,
                Observation::RecordedPlanScope {
                    path: path.to_owned(),
                    plan_sha256: *digest,
                    scope: scope.clone(),
                },
            )?);
            if action.is_none() {
                action = Some(ReviewAction::InvestigatePlanJustification);
            }
        }
        let id = FindingId {
            claim,
            subject: path.to_owned(),
        };
        if let Some(action) = action {
            recommendations.push(Recommendation {
                action,
                findings: vec![id.clone()],
            });
        }
        evidence.extend(citations.iter().cloned());
        findings.push(ContributionFinding {
            id,
            evidence: citations,
            impact: Impact::Unassessed,
            support: if claim == Claim::PlanScopeLead {
                ClaimSupport::Inferred
            } else {
                ClaimSupport::DirectObservation
            },
            uncertainties: uncertainties.into_iter().collect(),
        });
    }
    IntelligenceReport::new(
        Layer::Plan,
        subject.clone(),
        evidence,
        findings,
        recommendations,
        limitations.into_iter().collect(),
    )
}

pub(super) fn scope_uncertainties(
    scope: &scope::RecordedScope,
    uncertainties: &mut BTreeSet<Uncertainty>,
) {
    use crate::planning::PlanUncertainty as P;
    use EvidenceUncertainty as U;
    for (recorded, uncertainty) in [
        (P::AmbiguousCandidates, U::AmbiguousCandidates),
        (P::UnsupportedLanguage, U::UnsupportedLanguage),
        (P::PartialParse, U::PartialParse),
        (P::ParseFailed, U::ParseFailed),
        (P::NotParsed, U::NotParsed),
        (P::UnresolvedRelationship, U::UnresolvedRelationship),
        (P::TargetAnalysisUnavailable, U::TargetAnalysisUnavailable),
        (P::TestRelevanceUnverified, U::TestRelevanceUnverified),
        (P::HeuristicEvidence, U::HeuristicEvidence),
        (P::InventoryOnly, U::InventoryOnly),
    ] {
        if scope.uncertainties.contains(&recorded) {
            uncertainties.insert(Uncertainty::Evidence(uncertainty));
        }
    }
    for (_, status) in &scope.parses {
        let uncertainty = match status {
            ParseStatus::Complete => continue,
            ParseStatus::Failed => U::ParseFailed,
            ParseStatus::Partial => U::PartialParse,
            ParseStatus::NotParsed => U::NotParsed,
        };
        uncertainties.insert(Uncertainty::Evidence(uncertainty));
    }
    if matches!(scope.language, Some(LanguageDetection::Unverified(_))) {
        uncertainties.insert(Uncertainty::LanguageUnverified);
    }
}

#[cfg(test)]
pub(crate) mod tests;
