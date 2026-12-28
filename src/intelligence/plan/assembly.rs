//! Same-generation Opportunity and Base Plan sources. No detached reports enter assembly.
use super::*;
use crate::analysis::evidence_reporting::EvidenceCoverageSummary;
use crate::planning::{opportunity_index, plan_for_member};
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
    fn opportunity(discovery: &DiscoveryReport, member: &ContributionOpportunity) -> Self {
        Self::requested(opportunity::evaluate(
            &discovery.github_repository,
            member,
            &discovery.analysis.repository.inventory,
            &discovery.coverage,
        ))
    }

    fn requested(result: Result<IntelligenceReport, &'static str>) -> Self {
        match result {
            Ok(report) => Self::Available(report),
            Err(reason) => Self::Unavailable(reason),
        }
    }
}

/// The immutable borrow keeps the selected position and its evidence together.
/// Only this producer can supply the assessment to a guided review.
pub(crate) struct GuidedOpportunity<'a> {
    discovery: &'a DiscoveryReport,
    index: usize,
    pending: Assessment,
    review: Option<Box<PlanReview>>,
}

impl<'a> GuidedOpportunity<'a> {
    pub(crate) fn displayed(
        discovery: &'a DiscoveryReport,
        limit: usize,
    ) -> impl Iterator<Item = Self> {
        discovery
            .opportunities
            .iter()
            .take(limit)
            .enumerate()
            .map(move |(index, member)| Self {
                discovery,
                index,
                pending: Assessment::opportunity(discovery, member),
                review: None,
            })
    }

    pub(crate) fn member(&self) -> &'a ContributionOpportunity {
        &self.discovery.opportunities[self.index]
    }

    pub(crate) fn assessment(&self) -> Result<&IntelligenceReport, &'static str> {
        let source = self
            .review
            .as_ref()
            .and_then(|review| review.input.as_ref().ok())
            .and_then(|input| input.assessments.as_ref())
            .map_or(&self.pending, |pair| &pair.opportunity);
        match source {
            Assessment::Available(report) => Ok(report),
            Assessment::Unavailable(reason) => Err(reason),
            Assessment::NotRequested => unreachable!("guided discovery always requests assessment"),
        }
    }

    pub(crate) fn review(&mut self) -> &PlanReview {
        if self.review.is_none() {
            self.review = Some(Box::new(PlanReview::bind(self, false)));
        }
        self.review.as_deref().unwrap()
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
    coverage: Arc<EvidenceCoverageSummary>,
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
        let mut selection = GuidedOpportunity {
            discovery,
            index: opportunity_index(discovery, issue_number)?,
            pending: Assessment::NotRequested,
            review: None,
        };
        Ok(Self::bind(&mut selection, request_opportunity))
    }

    fn bind(selection: &mut GuidedOpportunity<'_>, evaluate_opportunity: bool) -> Self {
        let discovery = selection.discovery;
        let (plan, selected) = plan_for_member(discovery, selection.index);
        let coverage = Arc::clone(&discovery.coverage);
        let mut input = match PlanInput::bind_member(discovery, selected, plan.clone()) {
            Ok(input) => input,
            Err(error) => {
                return Self {
                    input: Err((plan, error)),
                    coverage,
                };
            }
        };
        // Move only after binding succeeds. Failed binding still leaves Explain usable.
        let opportunity = if evaluate_opportunity {
            Assessment::opportunity(discovery, selected)
        } else {
            std::mem::replace(&mut selection.pending, Assessment::NotRequested)
        };
        input.assessments = Some(Box::new(Assessments {
            opportunity,
            base_plan: Assessment::requested(evaluate(&input)),
        }));
        Self {
            input: Ok(input),
            coverage,
        }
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
