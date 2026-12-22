//! Count every comparison once. Keep the selected reason inside the output budget.
use super::*;
use classification::{Kind, Pair, Question, Relation};

pub(super) const ROLES: usize = 7;
const FINDINGS: usize = ROLES * MAX_FINDINGS;
pub(super) const MAX_PAIRS: usize = FINDINGS * (FINDINGS - 1) / 2;
pub(super) const MAX_RETAINED: usize = 256;

// Chain::sources fixes the slot count. IntelligenceReport::new enforces each list bound.
const _: () = {
    assert!(FINDINGS <= 448);
    assert!(ROLES * MAX_RECOMMENDATIONS <= 448);
    assert!(ROLES * MAX_RECOMMENDATIONS * MAX_REFERENCES <= 28_672);
    assert!(MAX_PAIRS <= 100_128);
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    Conflict,
    Gap,
    Agreement,
    Complementary,
}

fn class(kind: Kind) -> Class {
    match kind {
        Kind::ConflictingRequirements | Kind::ContradictoryEvidence => Class::Conflict,
        Kind::InsufficientEvidence => Class::Gap,
        Kind::Agreement => Class::Agreement,
        Kind::Complementary => Class::Complementary,
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct Coverage {
    pub(crate) possible: usize,
    pub(crate) examined: usize,
    pub(super) unary_examined: usize,
    pub(super) unary_relations: usize,
    pub(crate) no_shared_identity: usize,
    pub(crate) no_relation: usize,
    pub(crate) omitted_conflicts: usize,
    pub(crate) omitted_gaps: usize,
    pub(crate) omitted_agreements: usize,
    pub(crate) omitted_complementary: usize,
}

impl Coverage {
    pub(crate) fn complete(&self) -> bool {
        self.examined == self.possible
    }

    pub(crate) fn omitted(&self) -> usize {
        self.omitted_conflicts
            + self.omitted_gaps
            + self.omitted_agreements
            + self.omitted_complementary
    }

    fn omit(&mut self, kind: Kind) {
        match class(kind) {
            Class::Conflict => self.omitted_conflicts += 1,
            Class::Gap => self.omitted_gaps += 1,
            Class::Agreement => self.omitted_agreements += 1,
            Class::Complementary => self.omitted_complementary += 1,
        }
    }
}

pub(super) struct Analysis<'v> {
    pub(super) view: &'v Synthesis<'v>,
    relations: Vec<Relation<'v>>,
    pub(super) coverage: Coverage,
    selected_conflict: Option<usize>,
    insufficient: bool,
}

impl<'v> Analysis<'v> {
    pub(super) fn relations(&self) -> &[Relation<'v>] {
        &self.relations
    }

    pub(super) fn run(
        view: &'v Synthesis<'v>,
        pairs: usize,
        capacity: usize,
    ) -> Result<Self, AssemblyError> {
        let selected = match view.primary() {
            Ok(Some(advice)) => match advice.citations[..] {
                [i] => Some(i),
                _ => None,
            },
            _ => None,
        };
        Self::scan(view, selected, pairs, capacity)
    }

    #[cfg(test)]
    pub(super) fn for_inspection(
        view: &'v Synthesis<'v>,
        index: usize,
    ) -> Result<Self, AssemblyError> {
        Self::scan(view, Some(index), MAX_PAIRS, MAX_RETAINED)
    }

    fn scan(
        view: &'v Synthesis<'v>,
        selected: Option<usize>,
        pairs: usize,
        capacity: usize,
    ) -> Result<Self, AssemblyError> {
        assert!(pairs <= MAX_PAIRS && (1..=MAX_RETAINED).contains(&capacity));
        let entries = &view.findings;
        let n = entries.len();
        let mut analysis = Self {
            view,
            relations: Vec::new(),
            coverage: Coverage {
                possible: n * n.saturating_sub(1) / 2,
                ..Coverage::default()
            },
            selected_conflict: None,
            insufficient: false,
        };
        let direct = entries
            .iter()
            .filter(|e| e.finding.id.claim == Claim::Patch(Patch::Direct))
            .fold(0, |mask, e| mask | e.specific_operations());
        let target = selected.map(|i| {
            let entry = &entries[i];
            analysis.insufficient = match entry.citation.role {
                Source::PatchCorrespondence => entry.finding.support == ClaimSupport::Insufficient,
                _ => decision::gap(entry.finding),
            };
            (entry.review_question(), &entry.citation)
        });
        // Only a Direct row can conflict with a mismatch. Only the same check
        // family can supply an opposite comparison. Count candidate partners
        // by claim without running identity comparisons outside the budget.
        let partner = match target.map(|(question, _)| question) {
            Some(Question::OperationKind) => Some(Claim::Patch(Patch::Direct)),
            Some(Question::Relationship) => Some(Claim::RelationshipComparison),
            Some(Question::LocalPattern) => Some(Claim::LocalPatternComparison),
            _ => None,
        };
        let mut possible_partners = 0;
        let mut examined_partners = 0;
        for (i, left) in entries.iter().enumerate() {
            if selected != Some(i) && partner == Some(left.finding.id.claim) {
                possible_partners += 1;
            }
            // Unary facts remain available even after the pair budget is exhausted.
            analysis.coverage.unary_examined += 1;
            if let Some(relation) = left.scoped(direct) {
                analysis.coverage.unary_relations += 1;
                analysis.observe(relation, target, capacity);
            }
            for (j, right) in entries.iter().enumerate().skip(i + 1) {
                if analysis.coverage.examined == pairs {
                    break;
                }
                analysis.coverage.examined += 1;
                if (selected == Some(i) && partner == Some(right.finding.id.claim))
                    || (selected == Some(j) && partner == Some(left.finding.id.claim))
                {
                    examined_partners += 1;
                }
                match left.compare(right)? {
                    Pair::NoSharedIdentity => analysis.coverage.no_shared_identity += 1,
                    Pair::NoRelation => analysis.coverage.no_relation += 1,
                    Pair::Related(relation) => analysis.observe(relation, target, capacity),
                }
            }
        }
        analysis.insufficient |= examined_partners < possible_partners;
        Ok(analysis)
    }

    fn observe(
        &mut self,
        relation: Relation<'v>,
        target: Option<(Question, &Citation<'_>)>,
        capacity: usize,
    ) {
        let relevant = target.is_some_and(|(question, citation)| {
            relation.question == question
                && (std::ptr::eq(relation.left, citation)
                    || relation
                        .right
                        .is_some_and(|right| std::ptr::eq(right, citation)))
        });
        if relevant && relation.kind == Kind::InsufficientEvidence {
            self.insufficient = true;
        }
        let pin = relevant && relation.kind.is_conflict() && self.selected_conflict.is_none();
        let rank = class(relation.kind);
        let mut at = self
            .relations
            .partition_point(|old| class(old.kind) <= rank);
        if self.relations.len() == capacity {
            if at == capacity && !pin {
                self.coverage.omit(relation.kind);
                return;
            }
            let displaced = self.relations.pop().unwrap();
            self.coverage.omit(displaced.kind);
            at = at.min(self.relations.len());
        }
        // Conflicts are first and stable within their class. No later insertion
        // can precede or displace the first selected conflict.
        if pin {
            self.selected_conflict = Some(at);
        }
        self.relations.insert(at, relation);
    }

    pub(super) fn outcome(&self) -> Outcome<'_> {
        let Assessment::Available(required) = self.view.required else {
            return Outcome::RequiredAssessmentUnavailable;
        };
        let Some(primary) = self.view.advice.first() else {
            let gap = required.findings().iter().any(decision::gap)
                || required.limitations().iter().any(|limit| {
                    matches!(
                        limit,
                        Uncertainty::ReportOutputTruncated
                            | Uncertainty::Evidence(
                                EvidenceUncertainty::NoSupportingEvidence
                                    | EvidenceUncertainty::EvidenceTruncated
                            )
                    )
                });
            return if gap {
                Outcome::InsufficientEvidence
            } else {
                Outcome::NoRecommendationAvailable
            };
        };
        if let Some(i) = self.selected_conflict {
            Outcome::ContradictoryEvidence(&self.relations[i])
        } else if self.insufficient || primary.citations.len() != 1 {
            Outcome::InsufficientEvidence
        } else {
            Outcome::PrioritizedNextAction
        }
    }
}
