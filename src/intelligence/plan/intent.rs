//! Advisory review of statements explicitly supplied for one originating plan.
use super::*;
use crate::planning::PlanUncertainty;
use scope::{RecordedScope, ScopeBasis};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum IntentOperation {
    Add,
    Modify,
    Delete,
    Unspecified,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct StatedEdit {
    pub path: String,
    pub operation: IntentOperation,
    pub description: Option<String>,
}

impl StatedEdit {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        let path = &self.path;
        check_field(path)?;
        let bytes = path.as_bytes();
        if path.contains(['\\', '\0'])
            || (bytes[0].is_ascii_alphabetic() && bytes.get(1) == Some(&b':'))
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err("expected an exact slash-separated repository-relative path");
        }
        match self.description.as_deref() {
            Some(s) if s.len() > 512 || s.trim().is_empty() => Err("invalid intent description"),
            None if self.operation == IntentOperation::Unspecified => {
                Err("unspecified operation requires a description")
            }
            _ => Ok(()),
        }
    }

    pub(in crate::intelligence) fn identity(&self, binding: &OriginalPlanBinding) -> String {
        let subject = &binding.subject;
        let mut hash = Sha256::new();
        hash.update(b"hecate:stated-edit:v1");
        hash.update(binding.digest);
        hash.update(subject.issue_number.to_be_bytes());
        hash.update(subject.issue_text_sha256);
        hash.update([self.operation as u8, u8::from(self.description.is_some())]);
        for s in [
            &subject.repository[..],
            &subject.revision,
            &subject.updated_at,
            &self.path,
            self.description.as_deref().unwrap_or(""),
        ] {
            hash.update((s.len() as u64).to_be_bytes());
            hash.update(s.as_bytes());
        }
        format!("{:x}", hash.finalize())
    }
}

// Value comparisons stay deterministic. Only the private allocation identifies acceptance.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::intelligence) struct Acceptance(Arc<()>);

impl Acceptance {
    pub(in crate::intelligence) fn same_instance(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The borrow keeps the original input and its review context alive and immutable.
pub(crate) struct BoundChangeIntent<'a> {
    origin: &'a PlanInput,
    edits: Vec<StatedEdit>,
    acceptance: Acceptance,
}

impl<'a> BoundChangeIntent<'a> {
    pub(crate) fn origin(&self) -> &'a PlanInput {
        self.origin
    }
    pub(in crate::intelligence) fn edits(&self) -> &[StatedEdit] {
        &self.edits
    }
    pub(in crate::intelligence) fn acceptance(&self) -> Acceptance {
        self.acceptance.clone()
    }
}

impl PlanInput {
    pub(crate) fn bind_intent(
        &self,
        edits: &[StatedEdit],
    ) -> Result<BoundChangeIntent<'_>, &'static str> {
        input_limitations(self)?;
        if edits.len() > MAX_FINDINGS {
            return Err("too many stated edits");
        }
        for edit in edits {
            edit.validate()?;
        }
        let mut edits = edits.to_vec();
        canonicalize(&mut edits, MAX_FINDINGS)?;
        Ok(BoundChangeIntent {
            origin: self,
            edits,
            acceptance: Acceptance(Arc::new(())),
        })
    }
}

pub(crate) fn evaluate_intent(
    input: &PlanInput,
    intent: &BoundChangeIntent<'_>,
) -> Result<IntelligenceReport, &'static str> {
    if !std::ptr::eq(intent.origin, input) {
        return Err("intent belongs to another plan input");
    }
    let mut limitations = input_limitations(input)?;
    let binding = &input.binding;
    let digest = binding.digest;
    let plan = &input.plan;
    let identify = |observation| EvidenceRecord::identify(&binding.subject, observation);
    let mut evidence = BTreeSet::new();
    let mut findings = Vec::new();
    let mut recommendations = Vec::new();
    // Two mandatory and at most two supplemental records per edit fit even at saturation.
    const {
        assert!(4 * MAX_FINDINGS <= MAX_EVIDENCE && MAX_FINDINGS <= MAX_RECOMMENDATIONS);
    }
    for edit in &intent.edits {
        let path = &edit.path;
        let location = plan.locations.iter().position(|l| &l.file == path);
        let mut citations = vec![
            identify(Observation::StatedEdit {
                plan_sha256: digest,
                edit: edit.clone(),
            })?,
            identify(Observation::PlanLocationLookup {
                plan_sha256: digest,
                path: path.clone(),
                first_location_index: location,
            })?,
        ];
        let retained = input
            .review
            .as_ref()
            .and_then(|review| review.paths.get(path));
        let fallback;
        let scope = if let Some(scope) = retained {
            scope
        } else {
            fallback = RecordedScope::artifact(path, plan);
            &fallback
        };
        let mut uncertainties = BTreeSet::from([Uncertainty::Evidence(
            EvidenceUncertainty::CausalityUnverified,
        )]);
        scope_uncertainties(scope, &mut uncertainties);
        if retained.is_none() {
            uncertainties.insert(if input.review.is_none() {
                Uncertainty::OriginalReviewContextUnavailable
            } else if location.is_some() {
                Uncertainty::CoverageDetailsOmitted
            } else {
                Uncertainty::PathScopeUnavailable
            });
        }
        if scope
            .uncertainties
            .contains(&PlanUncertainty::EvidenceTruncated)
        {
            uncertainties.insert(Uncertainty::Evidence(
                EvidenceUncertainty::EvidenceTruncated,
            ));
        }
        let rows = plan
            .change_justifications
            .iter()
            .filter(|row| row.path.as_ref() == Some(path));
        if rows.clone().map(|row| row.evidence.len()).sum::<usize>() > scope.witnesses.len() {
            limitations.insert(Uncertainty::ReportOutputTruncated);
        }
        if retained.is_some() {
            citations.push(identify(Observation::RecordedPlanScope {
                plan_sha256: digest,
                path: path.clone(),
                scope: scope.clone(),
            })?);
            if scope.parses.is_empty() {
                uncertainties.insert(Uncertainty::PathParseStateUnavailable);
            }
        } else if rows.count() > 0 {
            citations.push(identify(Observation::ArtifactScope {
                plan_sha256: digest,
                path: path.clone(),
                scope: scope.clone(),
            })?);
        }
        let direct = scope.witnesses.get(&ScopeBasis::IssuePath);
        if let Some(&(candidate_index, evidence_index)) = direct {
            let row = &plan.change_justifications[candidate_index];
            let ChangeEvidence::IssueReference {
                reference: IssueReferenceKind::ExactPath,
                detail,
            } = &row.evidence[evidence_index]
            else {
                return Err("inconsistent exact-path witness");
            };
            citations.push(identify(Observation::PlanCandidate {
                plan_sha256: digest,
                path: path.clone(),
                candidate_index,
                citation: PlanCitation::ExactPathReference {
                    evidence_index,
                    reference: detail.clone(),
                },
                evidence_truncated: row.evidence_truncated,
            })?);
            uncertainties.insert(Uncertainty::Evidence(
                EvidenceUncertainty::IssueTextFieldNotRecorded,
            ));
        }
        let (claim, support) = if direct.is_some() {
            (
                Claim::IntentPathCorrespondence,
                ClaimSupport::DirectObservation,
            )
        } else if scope.witnesses.is_empty() {
            uncertainties.insert(Uncertainty::Evidence(
                EvidenceUncertainty::NoIssueLinkEvidence,
            ));
            (
                Claim::IntentAlignmentToInvestigate,
                ClaimSupport::Insufficient,
            )
        } else {
            (Claim::IntentAlignmentToInvestigate, ClaimSupport::Inferred)
        };
        let id = FindingId {
            claim,
            subject: edit.identity(binding),
        };
        recommendations.push(Recommendation {
            action: ReviewAction::InvestigatePlanJustification,
            findings: vec![id.clone()],
        });
        evidence.extend(citations.iter().cloned());
        findings.push(ContributionFinding {
            id,
            evidence: citations,
            uncertainties: uncertainties.into_iter().collect(),
            impact: Impact::Unassessed,
            support,
        });
    }
    IntelligenceReport::new(
        Layer::Plan,
        binding.subject.clone(),
        evidence.into_iter().collect(),
        findings,
        recommendations,
        limitations.into_iter().collect(),
    )
}

#[cfg(test)]
mod tests;
