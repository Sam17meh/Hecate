//! Own only the supplemental producer outputs. All identity witnesses stay borrowed.
use super::*;
use crate::agent::patch::ValidatedPatch;
use crate::application::patch_review::ValidatedReview;
use AssemblyError::IncompatibleContributionContext as Mismatch;
use intent::BoundChangeIntent;

impl PlanInput {
    fn generate_with_review_context(
        discovery: &DiscoveryReport,
        issue: u64,
        opportunity: bool,
    ) -> Result<Self, String> {
        let mut input = Self::generate_with_assessments(discovery, issue, opportunity)?;
        input.consistency = Some(consistency::ConsistencyContext::capture(
            discovery,
            &input.binding,
        ));
        Ok(input)
    }
}

type Request<T> = Option<Result<T, &'static str>>;

#[derive(Default)]
struct Checks<'a> {
    relationships: Request<&'a consistency::BoundConsistencyChecks<'a, 'a>>,
    patterns: Request<&'a consistency::BoundLocalPatternChecks<'a, 'a>>,
    cargo: Request<&'a cargo::BoundCargoChecks<'a, 'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Pair(Role),
    Intent,
    Relationships,
    LocalPatterns,
    Cargo,
    PatchCorrespondence,
}

struct Chain<'a> {
    input: &'a PlanInput,
    pair: &'a Assessments,
    intent: Option<&'a BoundChangeIntent<'a>>,
    review: Option<&'a ValidatedReview<'a>>,
    intent_report: Assessment,
    relationships: Assessment,
    patterns: Assessment,
    cargo: Assessment,
    correspondence: Assessment,
}

fn optional<T>(
    request: Request<T>,
    intent: Option<&BoundChangeIntent<'_>>,
    evaluate: impl FnOnce(T, &BoundChangeIntent<'_>) -> Result<Assessment, AssemblyError>,
) -> Result<Assessment, AssemblyError> {
    match request {
        None => Ok(Assessment::NotRequested),
        Some(Err(reason)) => Ok(Assessment::Unavailable(reason)),
        Some(Ok(bound)) => evaluate(bound, intent.ok_or(Mismatch)?),
    }
}

impl<'a> Chain<'a> {
    fn capture(
        roles: [(Role, &'a PlanInput); 2],
        intent: Option<&'a BoundChangeIntent<'a>>,
        checks: Checks<'_>,
        validation: Option<(&'a ValidatedReview<'a>, &ValidatedPatch)>,
    ) -> Result<Self, AssemblyError> {
        Self::capture_with_detail(roles, intent, checks, validation).map_err(|(error, _)| error)
    }

    // Only the validated review can produce correspondence. Keep it available
    // for standalone display even when its other sources cannot be joined.
    fn capture_with_detail(
        roles: [(Role, &'a PlanInput); 2],
        intent: Option<&'a BoundChangeIntent<'a>>,
        checks: Checks<'_>,
        validation: Option<(&'a ValidatedReview<'a>, &ValidatedPatch)>,
    ) -> Result<Self, (AssemblyError, Option<Box<IntelligenceReport>>)> {
        let context = Self::capture_context(roles, intent, checks, validation);
        let Some((review, _)) = validation else {
            return context.map_err(|error| (error, None));
        };
        let report = patch::correspondence::evaluate(review).map_err(|_| (Mismatch, None))?;
        match context {
            Ok(mut chain)
                if report.layer == Layer::Patch
                    && report.subject == chain.input.binding.subject =>
            {
                chain.correspondence = Assessment::Available(report);
                Ok(chain)
            }
            Ok(_) => Err((Mismatch, None)),
            Err(error) => Err((error, Some(Box::new(report)))),
        }
    }

    fn capture_context(
        roles: [(Role, &'a PlanInput); 2],
        intent: Option<&'a BoundChangeIntent<'a>>,
        checks: Checks<'_>,
        validation: Option<(&'a ValidatedReview<'a>, &ValidatedPatch)>,
    ) -> Result<Self, AssemblyError> {
        let pair = assemble(roles)?;
        let input = roles[0].1;
        if intent.is_some_and(|i| !std::ptr::eq(i.origin(), input)) {
            return Err(Mismatch);
        }
        let review = if let Some((review, expected)) = validation {
            let (patch, owner, accepted) = review.inputs().map_err(|_| Mismatch)?;
            let same_intent = match (intent, accepted) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    std::ptr::eq(a, b) && a.acceptance().same_instance(&b.acceptance())
                }
                _ => false,
            };
            if !std::ptr::eq(patch, expected) || !std::ptr::eq(input, owner) || !same_intent {
                return Err(Mismatch);
            }
            Some(review)
        } else {
            None
        };

        let intent_report = intent.map_or(Assessment::NotRequested, |i| {
            Assessment::requested(intent::evaluate_intent(input, i))
        });
        let relationships = optional(checks.relationships, intent, |bound, i| {
            if !bound.accepts(i) {
                return Err(Mismatch);
            }
            Ok(Assessment::requested(consistency::evaluate_consistency(
                input, i, bound,
            )))
        })?;
        let patterns = optional(checks.patterns, intent, |bound, i| {
            if !bound.accepts(i) {
                return Err(Mismatch);
            }
            Ok(Assessment::requested(consistency::evaluate_local_patterns(
                input, i, bound,
            )))
        })?;
        let cargo = optional(checks.cargo, intent, |bound, i| {
            if !bound.accepts(i) {
                return Err(Mismatch);
            }
            Ok(Assessment::requested(cargo::evaluate_cargo(
                input, i, bound,
            )))
        })?;
        let chain = Self {
            input,
            pair,
            intent,
            review,
            intent_report,
            relationships,
            patterns,
            cargo,
            correspondence: Assessment::NotRequested,
        };
        for (role, source) in chain.sources() {
            let layer = match role {
                Source::Pair(_) => continue, // Already admitted by assemble.
                Source::PatchCorrespondence => Layer::Patch,
                _ => Layer::Plan,
            };
            if let Assessment::Available(report) = source
                && (report.layer != layer || report.subject != input.binding.subject)
            {
                return Err(Mismatch);
            }
        }
        Ok(chain)
    }

    fn sources(&self) -> [(Source, &Assessment); 7] {
        use Source::*;
        [
            (Pair(Role::Opportunity), &self.pair.opportunity),
            (Pair(Role::BasePlan), &self.pair.base_plan),
            (Intent, &self.intent_report),
            (Relationships, &self.relationships),
            (LocalPatterns, &self.patterns),
            (Cargo, &self.cargo),
            (PatchCorrespondence, &self.correspondence),
        ]
    }

    fn findings(&self) -> impl Iterator<Item = Citation<'_>> {
        self.sources().into_iter().flat_map(move |(role, source)| {
            let findings = match source {
                Assessment::Available(report) => report.findings(),
                _ => &[],
            };
            findings.iter().map(move |finding| Citation {
                owner: self,
                role,
                id: &finding.id,
            })
        })
    }

    fn resolve(&self, citation: &Citation<'_>) -> Option<&ContributionFinding> {
        if !std::ptr::eq(self, citation.owner) {
            return None;
        }
        let (_, Assessment::Available(report)) = self
            .sources()
            .into_iter()
            .find(|(r, _)| *r == citation.role)?
        else {
            return None;
        };
        let index = report
            .findings()
            .binary_search_by(|f| f.id.cmp(citation.id))
            .ok()?;
        let finding = &report.findings()[index];
        std::ptr::eq(&finding.id, citation.id).then_some(finding)
    }
}

// A role and local ID alone cannot identify an independent assembly.
struct Citation<'a> {
    owner: &'a Chain<'a>,
    role: Source,
    id: &'a FindingId,
}

#[cfg(test)]
mod tests;

mod synthesis;
pub(crate) use synthesis::advisory;
