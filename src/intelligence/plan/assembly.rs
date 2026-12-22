//! Same-generation Opportunity and Base Plan sources. No detached reports enter assembly.
use super::*;
use crate::analysis::evidence_reporting::{EvidenceCoverageSummary, build_evidence_coverage};
use crate::planning::plan_with_opportunity;
pub(crate) use chain::advisory;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Opportunity,
    BasePlan,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Assessment {
    NotRequested,
    Unavailable(&'static str),
    Available(IntelligenceReport),
}

impl Assessment {
    fn requested(result: Result<IntelligenceReport, &'static str>) -> Self {
        match result {
            Ok(report) => Self::Available(report),
            Err(reason) => Self::Unavailable(reason),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Assessments {
    opportunity: Assessment,
    base_plan: Assessment,
}

impl PlanInput {
    fn generate_with_assessments(
        discovery: &DiscoveryReport,
        issue_number: u64,
        request_opportunity: bool,
    ) -> Result<Self, String> {
        PlanReview::capture(discovery, issue_number, request_opportunity)?
            .input
            .map_err(|(_, error)| error)
    }
}

/// The command owns one generation. Binding failure must leave its ordinary
/// plan available, without a second pass through discovery or planning.
pub(crate) struct PlanReview {
    input: Result<PlanInput, (ContributionPlan, String)>,
    coverage: EvidenceCoverageSummary,
}

impl PlanReview {
    pub(crate) fn generate(discovery: &DiscoveryReport, issue: u64) -> Result<Self, String> {
        Self::capture(discovery, issue, true)
    }

    fn capture(
        discovery: &DiscoveryReport,
        issue_number: u64,
        request_opportunity: bool,
    ) -> Result<Self, String> {
        let (plan, selected) = plan_with_opportunity(discovery, issue_number)?;
        let coverage = build_evidence_coverage(&discovery.analysis.structural_index());
        let mut input = match PlanInput::from_generated(discovery, plan.clone()) {
            Ok(input) => input,
            Err(error) => {
                return Ok(Self {
                    input: Err((plan, error)),
                    coverage,
                });
            }
        };
        let opportunity = if request_opportunity {
            Assessment::requested(opportunity::evaluate(
                &discovery.github_repository,
                selected,
                &discovery.analysis.repository.inventory,
                &coverage,
            ))
        } else {
            Assessment::NotRequested
        };
        input.assessments = Some(Box::new(Assessments {
            opportunity,
            base_plan: Assessment::requested(evaluate(&input)),
        }));
        Ok(Self {
            input: Ok(input),
            coverage,
        })
    }

    pub(crate) fn plan(&self) -> &ContributionPlan {
        match &self.input {
            Ok(input) => &input.plan,
            Err((plan, _)) => plan,
        }
    }

    /// Finish the advisory borrow before passing the same plan to workspace preparation.
    pub(crate) fn into_plan(self) -> ContributionPlan {
        match self.input {
            Ok(input) => input.plan,
            Err((plan, _)) => plan,
        }
    }

    /// Transfer the original owner to the workspace. The separate plan value
    /// is for the existing proposal/session inputs, never for assembly.
    pub(crate) fn into_patch_input(self) -> (ContributionPlan, Option<PlanInput>) {
        match self.input {
            Ok(input) => (input.plan.clone(), Some(input)),
            Err((plan, _)) => (plan, None),
        }
    }

    pub(crate) fn coverage(&self) -> &EvidenceCoverageSummary {
        &self.coverage
    }

    pub(crate) fn base(&self) -> Option<&IntelligenceReport> {
        let input = self.input.as_ref().ok()?;
        match &input.assessments.as_ref()?.base_plan {
            Assessment::Available(report)
                if report.layer == Layer::Plan && report.subject == input.binding.subject =>
            {
                Some(report)
            }
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AssemblyError {
    DuplicateRole(Role),
    IncompatibleContributionContext,
}

fn assemble(
    [(first, a), (second, b)]: [(Role, &PlanInput); 2],
) -> Result<&Assessments, AssemblyError> {
    use AssemblyError::*;
    if first == second {
        return Err(DuplicateRole(first));
    }
    // Both borrows are live. Moving the owner before borrowing preserves the pair.
    if !std::ptr::eq(a, b) || a.generated_plan().is_none() {
        return Err(IncompatibleContributionContext);
    }
    let pair = a
        .assessments
        .as_deref()
        .ok_or(IncompatibleContributionContext)?;
    for (source, layer) in [
        (&pair.opportunity, Layer::Opportunity),
        (&pair.base_plan, Layer::Plan),
    ] {
        if let Assessment::Available(report) = source
            && (report.layer != layer || report.subject != a.binding.subject)
        {
            return Err(IncompatibleContributionContext);
        }
    }
    Ok(pair)
}

#[derive(Debug, PartialEq, Eq)]
struct FindingRef<'a> {
    role: Role,
    id: &'a FindingId,
}

impl Assessments {
    fn findings(&self) -> impl Iterator<Item = (FindingRef<'_>, &ContributionFinding)> {
        [
            (Role::Opportunity, &self.opportunity),
            (Role::BasePlan, &self.base_plan),
        ]
        .into_iter()
        .flat_map(|(role, source)| {
            let findings = match source {
                Assessment::Available(report) => report.findings(),
                _ => &[],
            };
            findings.iter().map(move |finding| {
                (
                    FindingRef {
                        role,
                        id: &finding.id,
                    },
                    finding,
                )
            })
        })
    }
}

#[cfg(test)]
mod tests;

mod chain;
