//! Relationships describe bounded observations and keep the original chain citations.
use super::*;
use consistency::{LocalPatternOutcome, LookupOutcome};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Consistent observations may share their origin. This establishes neither
    /// independent support nor correctness or justification.
    Agreement,
    Complementary,
    ConflictingRequirements,
    /// Defensive only: current producers emit one answer per canonical check
    /// and partition each operation's statements into disjoint sets.
    ContradictoryEvidence,
    InsufficientEvidence,
}

impl Kind {
    pub(super) fn is_conflict(self) -> bool {
        matches!(
            self,
            Self::ContradictoryEvidence | Self::ConflictingRequirements
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Question {
    IssueReference,
    PlanCandidate,
    PlanLocation,
    AcceptedEdit,
    OperationKind,
    Relationship,
    LocalPattern,
    CargoQuestion,
    // The cited producer claim itself, including its exact target.
    Finding,
}

pub(crate) struct Relation<'a> {
    pub(super) kind: Kind,
    pub(super) question: Question,
    pub(super) left: &'a Citation<'a>,
    pub(super) right: Option<&'a Citation<'a>>,
}

pub(super) enum Pair<'a> {
    NoSharedIdentity,
    NoRelation,
    Related(Relation<'a>),
}

impl Entry<'_> {
    pub(super) fn scoped(&self, direct: u32) -> Option<Relation<'_>> {
        use Kind::*;
        let f = self.finding;
        let (kind, question) = if f.id.claim == Claim::Patch(Patch::KindMismatch) {
            // Mixed requirements are emitted once with the companion Direct citation.
            if self.specific_operations() & direct != 0 {
                return None;
            }
            (ConflictingRequirements, Question::OperationKind)
        } else if self.keys.reference == Some(Err(())) {
            // The retained observation survives even when reference equivalence is unknown.
            (InsufficientEvidence, Question::IssueReference)
        } else if f.support == ClaimSupport::Insufficient
            || matches!(
                f.id.claim,
                Claim::PlanJustificationUnavailable | Claim::LanguageAttribution
            )
            || (f.id.claim == Claim::CandidateRelevance
                && f.uncertainties.contains(&Uncertainty::Evidence(
                    EvidenceUncertainty::AmbiguousCandidates,
                )))
        {
            (InsufficientEvidence, Question::Finding)
        } else {
            return None;
        };
        Some(Relation {
            kind,
            question,
            left: &self.citation,
            right: None,
        })
    }

    pub(super) fn compare<'a>(&'a self, other: &'a Self) -> Result<Pair<'a>, AssemblyError> {
        use Kind::*;
        let shared = self.shared(other)?;
        if shared == Shared::default() {
            return Ok(Pair::NoSharedIdentity);
        }
        let claims = (self.finding.id.claim, other.finding.id.claim);
        let (kind, question) = if shared.operation
            && matches!(
                claims,
                (
                    Claim::Patch(Patch::Direct),
                    Claim::Patch(Patch::KindMismatch)
                ) | (
                    Claim::Patch(Patch::KindMismatch),
                    Claim::Patch(Patch::Direct)
                )
            ) {
            // Sealed correspondence partitions edits by compatible(kind, operation).
            // Direct and KindMismatch on one operation always cite distinct edits.
            (ConflictingRequirements, Question::OperationKind)
        } else if shared.relationship_check {
            (
                compare_lookup(self.keys.lookup, other.keys.lookup),
                Question::Relationship,
            )
        } else if shared.pattern_check {
            (
                compare_pattern(self.keys.comparison, other.keys.comparison),
                Question::LocalPattern,
            )
        } else if shared.cargo_question {
            // Manifest and lockfile observations answer different parts of the same question.
            (Complementary, Question::CargoQuestion)
        } else if self.citation.role == other.citation.role {
            return Ok(Pair::NoRelation);
        } else if shared.issue_reference {
            (Agreement, Question::IssueReference)
        } else if shared.accepted_edit
            && (self.citation.role == Source::Intent || other.citation.role == Source::Intent)
        {
            // A matching statement does not establish justification for the change.
            let kind = if matches!(
                claims,
                (Claim::Patch(Patch::Direct), _) | (_, Claim::Patch(Patch::Direct))
            ) {
                Agreement
            } else {
                Complementary
            };
            (kind, Question::AcceptedEdit)
        } else if shared.location {
            (Complementary, Question::PlanLocation)
        } else if shared.candidate {
            (Complementary, Question::PlanCandidate)
        } else {
            return Ok(Pair::NoRelation);
        };
        Ok(Pair::Related(Relation {
            kind,
            question,
            left: &self.citation,
            right: Some(&other.citation),
        }))
    }
}

// Entry::shared requires the same chain and accepted edit. Check and answer
// records clone the question, so equality uses the entire typed value (kind
// and target, or pattern including context), never the check's address.
// Both contradiction branches are defensive. Producers reject duplicate typed
// checks and emit one finding per check, so admitted chains cannot contain
// opposite answers to the same question. Preserve this invariant or revisit
// classification before allowing multiple answers per question.
fn compare_lookup(a: Option<LookupOutcome>, b: Option<LookupOutcome>) -> Kind {
    use LookupOutcome::*;
    match (a, b) {
        (Some(MatchingObservations), Some(NoMatchingRelationship))
        | (Some(NoMatchingRelationship), Some(MatchingObservations)) => Kind::ContradictoryEvidence,
        (Some(MatchingObservations), Some(MatchingObservations))
        | (Some(NoMatchingRelationship), Some(NoMatchingRelationship)) => Kind::Agreement,
        _ => Kind::InsufficientEvidence,
    }
}

fn compare_pattern(a: Option<LocalPatternOutcome>, b: Option<LocalPatternOutcome>) -> Kind {
    use LocalPatternOutcome::*;
    match (a, b) {
        (Some(MatchesLocalExamples), Some(DiffersFromLocalExamples))
        | (Some(DiffersFromLocalExamples), Some(MatchesLocalExamples)) => {
            Kind::ContradictoryEvidence
        }
        (Some(MatchesLocalExamples), Some(MatchesLocalExamples))
        | (Some(DiffersFromLocalExamples), Some(DiffersFromLocalExamples)) => Kind::Agreement,
        _ => Kind::InsufficientEvidence,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A canonical check set cannot emit two answers for one check.
    #[test]
    fn only_opposite_definite_answers_contradict_for_an_identical_check() {
        use LocalPatternOutcome::*;
        use LookupOutcome::*;
        for (yes, no) in [
            (MatchingObservations, NoMatchingRelationship),
            (NoMatchingRelationship, MatchingObservations),
        ] {
            let opposite = compare_lookup(Some(yes), Some(no));
            assert_eq!(opposite, Kind::ContradictoryEvidence);
            assert!(opposite.is_conflict());
            assert_eq!(compare_lookup(Some(yes), Some(yes)), Kind::Agreement);
            assert_eq!(
                compare_lookup(Some(yes), Some(FactsOmitted)),
                Kind::InsufficientEvidence
            );
        }
        for (yes, no) in [
            (MatchesLocalExamples, DiffersFromLocalExamples),
            (DiffersFromLocalExamples, MatchesLocalExamples),
        ] {
            let opposite = compare_pattern(Some(yes), Some(no));
            assert_eq!(opposite, Kind::ContradictoryEvidence);
            assert!(opposite.is_conflict());
            assert_eq!(compare_pattern(Some(yes), Some(yes)), Kind::Agreement);
            assert_eq!(
                compare_pattern(Some(yes), Some(ConflictingExamples)),
                Kind::InsufficientEvidence
            );
        }
    }
}
