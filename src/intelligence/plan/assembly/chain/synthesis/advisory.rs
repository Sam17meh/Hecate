//! Scoped presentation. Neither the chain nor a detached report is an input.
use super::*;
pub(crate) use super::{
    Outcome,
    classification::{Kind, Question},
};
pub(crate) use crate::intelligence::plan::assembly::chain::Source;
pub(crate) use crate::intelligence::plan::assembly::{Assessment, Role};

pub(crate) struct PlanAdvisory<'a>(&'a bounds::Analysis<'a>);

#[cfg(test)]
pub(super) fn render_analysis(analysis: &bounds::Analysis<'_>) -> String {
    crate::cli::advisory::summary(PlanAdvisory(analysis))
}

#[cfg(test)]
pub(in crate::intelligence::plan::assembly::chain) fn render_contribution(
    chain: &Chain<'_>,
) -> String {
    let view = synthesize(Stage::Contribute, chain).unwrap();
    render_analysis(&view.analyze().unwrap())
}

pub(crate) struct Cited<'a> {
    pub(crate) role: Source,
    pub(crate) ordinal: usize,
    pub(crate) finding: &'a ContributionFinding,
}

impl PlanReview {
    pub(crate) fn with_advisory<T>(&self, render: impl FnOnce(PlanAdvisory<'_>) -> T) -> Option<T> {
        self.with_stage(Stage::Plan, render)
    }

    pub(crate) fn with_prepare_advisory<T>(
        &self,
        render: impl FnOnce(PlanAdvisory<'_>) -> T,
    ) -> Option<T> {
        self.with_stage(Stage::Prepare, render)
    }

    fn with_stage<T>(&self, stage: Stage, render: impl FnOnce(PlanAdvisory<'_>) -> T) -> Option<T> {
        let input = self.input.as_ref().ok()?;
        let chain = Chain::capture(
            [(Role::Opportunity, input), (Role::BasePlan, input)],
            None,
            Checks::default(),
            None,
        )
        .ok()?;
        let view = synthesize(stage, &chain).ok()?;
        let analysis = view.analyze().ok()?;
        Some(render(PlanAdvisory(&analysis)))
    }
}

impl ValidatedReview<'_> {
    /// Both renderers borrow one result for the duration of this call.
    pub(crate) fn with_contribution_advisory<T>(
        &self,
        render: impl FnOnce(Option<PlanAdvisory<'_>>, Option<&IntelligenceReport>) -> T,
    ) -> T {
        let Ok((patch, input, intent)) = self.inputs() else {
            return render(None, None);
        };
        let chain = match Chain::capture_with_detail(
            [(Role::Opportunity, input), (Role::BasePlan, input)],
            intent,
            Checks::default(),
            Some((self, patch)),
        ) {
            Ok(chain) => chain,
            Err((_, standalone)) => return render(None, standalone.as_deref()),
        };
        let Assessment::Available(report) = &chain.correspondence else {
            return render(None, None);
        };
        let view = synthesize(Stage::Contribute, &chain).ok();
        let analysis = view.as_ref().and_then(|view| view.analyze().ok());
        render(analysis.as_ref().map(PlanAdvisory), Some(report))
    }
}

impl<'a> PlanAdvisory<'a> {
    pub(crate) fn is_prepare(&self) -> bool {
        self.0.view.stage == Stage::Prepare
    }

    pub(crate) fn is_contribute(&self) -> bool {
        self.0.view.stage == Stage::Contribute
    }

    pub(crate) fn sources(&self) -> [(Source, &'a Assessment); bounds::ROLES] {
        self.0.view.chain.sources()
    }

    pub(crate) fn outcome(&self) -> Outcome<'a> {
        self.0.outcome()
    }

    pub(crate) fn source(&self, role: Role) -> &'a Assessment {
        let pair = self.0.view.chain.pair;
        match role {
            Role::Opportunity => &pair.opportunity,
            Role::BasePlan => &pair.base_plan,
        }
    }

    pub(crate) fn coverage(&self) -> &'a bounds::Coverage {
        &self.0.coverage
    }

    fn resolve(&self, citation: &Citation<'_>) -> Option<Cited<'a>> {
        let finding = self.0.view.chain.resolve(citation)?;
        let role = citation.role;
        let (_, Assessment::Available(report)) =
            self.sources().into_iter().find(|(r, _)| *r == role)?
        else {
            return None;
        };
        let index = report
            .findings()
            .binary_search_by(|f| f.id.cmp(&finding.id))
            .ok()?;
        Some(Cited {
            role,
            ordinal: index + 1,
            finding,
        })
    }

    // The first synthesis group already carries the selected recommendation.
    // Include the companion's original citations without selecting another action.
    pub(crate) fn primary(&self) -> Option<(&'a Recommendation, Vec<Cited<'a>>)> {
        let view = self.0.view;
        let groups = view.groups().ok()?;
        let group = groups.first()?;
        let citations = std::iter::once(group.first)
            .chain(group.companion)
            .flat_map(|a| &a.citations)
            .map(|&i| self.resolve(&view.findings[i].citation))
            .collect::<Option<Vec<_>>>()?;
        Some((group.first.recommendation, citations))
    }

    pub(crate) fn relations(&self) -> &'a [classification::Relation<'a>] {
        self.0.relations()
    }

    pub(crate) fn relation(
        &self,
        r: &classification::Relation<'_>,
    ) -> Option<(Kind, Question, Cited<'a>, Option<Cited<'a>>)> {
        let right = match r.right {
            Some(c) => Some(self.resolve(c)?),
            None => None,
        };
        Some((r.kind, r.question, self.resolve(r.left)?, right))
    }
}
