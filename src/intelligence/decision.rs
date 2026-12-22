//! One advisory question. The caller must supply the original producer's report.
use super::*;
use patch::correspondence::Review;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Discover,
    Plan,
    Prepare,
    Contribute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unavailable {
    NotRequested,
    Failed,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InputError {
    WrongLayer,
    UnsupportedSource,
    UnsupportedAdvice,
}

// Declaration order is review precedence. Recommendation::Ord breaks ties.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Priority {
    OperationConflict,
    Duplicate,
    Resolved,
    EvidenceGap,
    Investigation,
    Untouched,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome<'a> {
    RequiredAssessmentUnavailable(Unavailable),
    InsufficientEvidence(Option<&'a Recommendation>),
    PrioritizedNextAction(Priority, &'a Recommendation),
    NoRecommendationAvailable,
}

#[derive(Debug, PartialEq, Eq)]
struct Decision<'a> {
    stage: Stage,
    report: Option<&'a IntelligenceReport>,
    outcome: Outcome<'a>,
}

pub(super) fn gap(f: &ContributionFinding) -> bool {
    use EvidenceUncertainty::*;
    f.support == ClaimSupport::Insufficient
        || f.id.claim == Claim::PlanJustificationUnavailable
        || f.uncertainties.iter().any(|u| {
            matches!(
                u,
                Uncertainty::LanguageUnverified
                    | Uncertainty::Evidence(
                        AmbiguousCandidates | NoSupportingEvidence | TargetAnalysisUnavailable
                    )
            )
        })
}

// Reject observable role mismatches, including optional Plan assessments without advice.
// Equal shapes (in particular empty reports) cannot authenticate producer identity.
fn admit(stage: Stage, report: &IntelligenceReport) -> Result<(), InputError> {
    use Claim::*;
    use Observation::*;
    let layer = match stage {
        Stage::Discover => Layer::Opportunity,
        Stage::Plan | Stage::Prepare => Layer::Plan,
        Stage::Contribute => Layer::Patch,
    };
    if layer != report.layer {
        return Err(InputError::WrongLayer);
    }
    let valid = match layer {
        Layer::Opportunity => {
            report.findings().iter().all(|f| {
                f.evidence
                    .iter()
                    .all(|id| match (f.id.claim, id.record().observation()) {
                        (LabelRecorded, IssueLabel { label }) => {
                            label == &f.id.subject
                                && (label.eq_ignore_ascii_case("duplicate")
                                    || label.eq_ignore_ascii_case("resolved"))
                        }
                        (IdentifierNamed | CandidateRelevance, IssueNamesIdentifier { .. })
                        | (CandidateRelevance, Declaration { .. })
                        | (PathNamed, ExactPathReference { .. })
                        | (PathNamed | LanguageAttribution, PathInventory { .. })
                        | (FilenameLead, FilenameTokenOverlap { .. }) => true,
                        _ => false,
                    })
            }) && report.evidence().iter().all(|e| {
                matches!(
                    e.record().observation(),
                    ExactPathReference { .. }
                        | PathInventory { .. }
                        | IssueLabel { .. }
                        | IssueNamesIdentifier { .. }
                        | Declaration { .. }
                        | FilenameTokenOverlap { .. }
                )
            })
        }
        Layer::Plan => {
            report.findings().iter().all(|f| {
                f.evidence.iter().all(|id| {
                    matches!(
                        (f.id.claim, id.record().observation()),
                        (
                            PlanJustificationUnavailable,
                            PlanJustificationLookup { .. } | RecordedPlanScope { .. }
                        ) | (
                            PlanCandidateRecorded | PlanScopeLead | PlanPathReferenceRecorded,
                            PlanCandidate { .. } | RecordedPlanScope { .. }
                        )
                    )
                })
            }) && report.evidence().iter().all(|e| {
                matches!(
                    e.record().observation(),
                    PlanJustificationLookup { .. }
                        | PlanCandidate { .. }
                        | RecordedPlanScope { .. }
                )
            })
        }
        // check_origins seals all correspondence findings and advice. Operations alone lack them.
        Layer::Patch => !report.findings().is_empty(),
    };
    valid.then_some(()).ok_or(InputError::UnsupportedSource)
}

pub(super) fn priority(
    action: ReviewAction,
    f: &ContributionFinding,
) -> Result<Priority, InputError> {
    use Claim::*;
    use Priority::*;
    use ReviewAction::*;
    let ambiguous = f.uncertainties.contains(&Uncertainty::Evidence(
        EvidenceUncertainty::AmbiguousCandidates,
    ));
    let ordinary = if gap(f) { EvidenceGap } else { Investigation };
    Ok(match (action, f.id.claim) {
        (VerifyCanonicalIssue, LabelRecorded) if f.id.subject.eq_ignore_ascii_case("duplicate") => {
            Duplicate
        }
        (VerifyReportedFix, LabelRecorded) if f.id.subject.eq_ignore_ascii_case("resolved") => {
            Resolved
        }
        (InvestigateWhichDeclarationIsRelevant, CandidateRelevance) if ambiguous => EvidenceGap,
        (CheckLanguageUsage, LanguageAttribution) => EvidenceGap,
        (InspectReferencedLocation, CandidateRelevance) if !ambiguous => ordinary,
        (InspectReferencedLocation, PathNamed | PlanPathReferenceRecorded)
        | (InspectFilenameMatch, FilenameLead)
        | (InvestigatePlanJustification, PlanScopeLead | PlanJustificationUnavailable) => ordinary,
        (InvestigatePlanJustification, PlanCandidateRecorded)
            if f.evidence.iter().any(|id| {
                matches!(
                    id.record().observation(),
                    Observation::RecordedPlanScope { .. }
                )
            }) =>
        {
            ordinary
        }
        (ReviewAction::Patch(review), Claim::Patch(_)) => match review {
            Review::ReconcileOperationKinds => OperationConflict,
            Review::CheckMissingOrAmbiguousEvidence => EvidenceGap,
            Review::InspectEditAgainstStatement
            | Review::CheckOperationNecessityAtLocation
            | Review::VerifyCandidateRelevance
            | Review::ExplainAdditionalPath => Investigation,
            Review::CheckWhetherEditWasDeferred
            | Review::CheckWhetherLocationRequiredAnEdit
            | Review::CheckWhetherCandidateWasExploratory => Untouched,
        },
        _ => return Err(InputError::UnsupportedAdvice),
    })
}

// Only an unanswered question depends on what was omitted. Never rerank a retained check.
fn unanswered_gap(report: &IntelligenceReport) -> bool {
    use crate::planning::PlanTruncationReason::{CandidateLimit, UpstreamStructuralEvidence};
    use EvidenceUncertainty::{EvidenceTruncated, NoSupportingEvidence};
    use Uncertainty::*;
    let mut candidate = false;
    for f in report.findings() {
        if gap(f) {
            return true;
        }
        if f.id.claim == Claim::PlanCandidateRecorded {
            if f.uncertainties.contains(&Evidence(EvidenceTruncated)) {
                return true;
            }
            candidate = true;
        }
    }
    report.limitations().iter().any(|limit| match limit {
        Evidence(NoSupportingEvidence | EvidenceTruncated) | ReportOutputTruncated => true,
        // These limits can hide another row or exact reference for the same planned path.
        DiscoveryEvidenceTruncated
        | PlanMapTruncated(None | Some(CandidateLimit | UpstreamStructuralEvidence)) => candidate,
        _ => false,
    })
}

/// Discover always requests the displayed opportunity. Keep producer errors private.
pub(crate) fn discover<'a>(
    source: Result<&'a IntelligenceReport, &str>,
) -> Result<Outcome<'a>, InputError> {
    evaluate(Stage::Discover, source.map_err(|_| Unavailable::Failed)).map(|d| d.outcome)
}

fn evaluate(
    stage: Stage,
    source: Result<&IntelligenceReport, Unavailable>,
) -> Result<Decision<'_>, InputError> {
    use Outcome::*;
    let report = match source {
        Err(reason) => {
            return Ok(Decision {
                stage,
                report: None,
                outcome: RequiredAssessmentUnavailable(reason),
            });
        }
        Ok(report) => report,
    };
    admit(stage, report)?;
    let mut best = None;
    for advice in report.recommendations() {
        // Every citation contributes to one indivisible recommendation. Check even losing advice.
        let mut rank = Priority::Untouched;
        for id in &advice.findings {
            let i = report
                .findings()
                .binary_search_by(|f| f.id.cmp(id))
                .map_err(|_| InputError::UnsupportedAdvice)?;
            rank = rank.min(priority(advice.action, &report.findings()[i])?);
        }
        let key = (rank, advice);
        if best.is_none_or(|previous| key < previous) {
            best = Some(key);
        }
    }
    let outcome = match best {
        Some((Priority::EvidenceGap, advice)) => InsufficientEvidence(Some(advice)),
        Some((rank, advice)) => PrioritizedNextAction(rank, advice),
        None if unanswered_gap(report) => InsufficientEvidence(None),
        None => NoRecommendationAvailable,
    };
    Ok(Decision {
        stage,
        report: Some(report),
        outcome,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{issue, repository};
    use super::*;
    use crate::analysis::evidence_reporting::build_evidence_coverage;
    use crate::planning::{
        ContributionPlan, MAX_CHANGE_JUSTIFICATIONS, PlanTruncationReason, PlanUncertainty,
    };
    use Outcome::*;
    use Priority::*;
    use ReviewAction::*;
    use Stage::*;
    use StructuralEvidenceBasisKind::{
        ExactIdentifierReference, ExactPathReference, FileNameTokenOverlap,
    };

    fn subject(number: u64) -> ContributionSubject {
        ContributionSubject::new(&repository(), &issue(number, "Review")).unwrap()
    }

    #[test]
    fn absence_empty_and_no_support_are_distinct() {
        for reason in [Unavailable::NotRequested, Unavailable::Failed] {
            let d = evaluate(Plan, Err(reason)).unwrap();
            assert_eq!(d.outcome, RequiredAssessmentUnavailable(reason));
            assert!(d.report.is_none());
        }
        for (limits, expected) in [
            (vec![], NoRecommendationAvailable),
            (
                vec![Uncertainty::ReportOutputTruncated],
                InsufficientEvidence(None),
            ),
            (
                vec![Uncertainty::Evidence(
                    EvidenceUncertainty::NoSupportingEvidence,
                )],
                InsufficientEvidence(None),
            ),
        ] {
            let report =
                IntelligenceReport::new(Layer::Plan, subject(1), vec![], vec![], vec![], limits)
                    .unwrap();
            for stage in [Plan, Prepare] {
                let d = evaluate(stage, Ok(&report)).unwrap();
                assert_eq!(d.stage, stage);
                assert_eq!(d.outcome, expected);
                assert!(std::ptr::eq(d.report.unwrap(), &report));
            }
            assert_eq!(evaluate(Discover, Ok(&report)), Err(InputError::WrongLayer));
        }
    }

    #[test]
    fn observations_alone_neither_discharge_review_nor_establish_a_label() {
        let subject = subject(1);
        let id = EvidenceRecord::identify(
            &subject,
            Observation::IssueNamesIdentifier {
                identifier: "duplicate".into(),
            },
        )
        .unwrap();
        for claim in [Claim::IdentifierNamed, Claim::LabelRecorded] {
            let finding = ContributionFinding {
                id: FindingId {
                    claim,
                    subject: "duplicate".into(),
                },
                support: ClaimSupport::DirectObservation,
                impact: Impact::Unassessed,
                evidence: vec![id.clone()],
                uncertainties: vec![],
            };
            let report = IntelligenceReport::new(
                Layer::Opportunity,
                subject.clone(),
                vec![id.clone()],
                vec![finding],
                vec![],
                vec![],
            )
            .unwrap();
            let result = evaluate(Discover, Ok(&report));
            if claim == Claim::IdentifierNamed {
                assert_eq!(result.unwrap().outcome, NoRecommendationAvailable);
            } else {
                assert_eq!(result, Err(InputError::UnsupportedSource));
            }
        }
    }

    #[test]
    fn disposition_precedes_ambiguity_despite_incomplete_coverage() {
        let mut discovery = plan::tests::discovery();
        let analysis = &discovery.analysis;
        let coverage = build_evidence_coverage(&analysis.structural_index());
        let op = &mut discovery.opportunities[0];
        op.structural_evidence_truncated = true;
        for (labels, expected) in [
            (vec![], InvestigateWhichDeclarationIsRelevant),
            (vec!["resolved"], VerifyReportedFix),
            (vec!["resolved", "DUPLICATE"], VerifyCanonicalIssue),
        ] {
            op.issue.labels = labels.into_iter().map(String::from).collect();
            let report =
                opportunity::evaluate(&repository(), op, &analysis.repository.inventory, &coverage)
                    .unwrap();
            let d = evaluate(Discover, Ok(&report)).unwrap();
            let selected = match d.outcome {
                InsufficientEvidence(Some(r))
                    if expected == InvestigateWhichDeclarationIsRelevant =>
                {
                    r
                }
                PrioritizedNextAction(Duplicate | Resolved, r) => r,
                _ => panic!("{:?}", d.outcome),
            };
            assert_eq!(selected.action, expected);
            assert!(report.limitations().contains(&Uncertainty::Evidence(
                EvidenceUncertainty::EvidenceTruncated
            )));
            assert!(report.recommendations().len() > 1);
        }
    }

    #[test]
    fn base_plan_only_and_missing_justification_is_diagnostic() {
        use plan::intent::{IntentOperation, StatedEdit};
        let input = plan::PlanInput::generate(&plan::tests::discovery(), 1).unwrap();
        let intent = input
            .bind_intent(&[StatedEdit {
                path: "src/lib.rs".into(),
                operation: IntentOperation::Modify,
                description: None,
            }])
            .unwrap();
        let optional = plan::intent::evaluate_intent(&input, &intent).unwrap();
        assert_eq!(
            evaluate(Plan, Ok(&optional)),
            Err(InputError::UnsupportedSource)
        );
        let base = plan::evaluate(&input).unwrap();
        let mut plan = input.generated_plan().unwrap().clone();
        plan.change_justifications.clear();
        let missing = plan::evaluate(&plan::tests::stored(&plan, &base.subject)).unwrap();
        for stage in [Plan, Prepare] {
            evaluate(stage, Ok(&base)).unwrap();
            let InsufficientEvidence(Some(r)) = evaluate(stage, Ok(&missing)).unwrap().outcome
            else {
                panic!()
            };
            assert_eq!(r.action, InvestigatePlanJustification);
            assert_eq!(r.findings[0].claim, Claim::PlanJustificationUnavailable);
        }
    }

    fn opportunity_report(
        kinds: &[StructuralEvidenceBasisKind],
        ambiguous_language: bool,
    ) -> IntelligenceReport {
        let mut discovery = plan::tests::discovery();
        let mut coverage = build_evidence_coverage(&discovery.analysis.structural_index());
        coverage.inventory_truncated = true;
        coverage.details_truncated = true;
        coverage.repository_exclusions_without_language = 1;
        let inventory = &mut discovery.analysis.repository.inventory;
        if ambiguous_language {
            let mut file = inventory.files[0].clone();
            file.path = "a.rs".into();
            file.language = LanguageDetection::Ambiguous(vec![LanguageId::C, LanguageId::Cpp]);
            inventory.files.push(file);
        }
        let op = &mut discovery.opportunities[0];
        let mut declaration = op
            .structural_evidence
            .iter()
            .find(|e| {
                e.declaration_id.is_some()
                    && e.basis.iter().any(|b| b.kind == ExactIdentifierReference)
            })
            .unwrap()
            .clone();
        declaration.assessment = StructuralEvidenceAssessment::ExactReference;
        declaration.ambiguous_candidates.clear();
        declaration
            .basis
            .retain(|b| b.kind == ExactIdentifierReference);
        op.structural_evidence = kinds
            .iter()
            .map(|&kind| {
                if kind == ExactIdentifierReference {
                    return declaration.clone();
                }
                let exact = kind == ExactPathReference;
                StructuralEvidence {
                    file: Some(if exact { "z.rs" } else { "a.rs" }.into()),
                    basis: vec![StructuralEvidenceBasis {
                        kind,
                        detail: if exact { "z.rs" } else { "a" }.into(),
                    }],
                    declaration_id: None,
                    symbol_id: None,
                    source_range: None,
                    assessment: if exact {
                        StructuralEvidenceAssessment::ExactReference
                    } else {
                        StructuralEvidenceAssessment::Heuristic
                    },
                    ..declaration.clone()
                }
            })
            .collect();
        opportunity::evaluate(&repository(), op, inventory, &coverage).unwrap()
    }

    #[test]
    fn unsupported_citation_rejects_the_whole_check_in_either_canonical_position() {
        let report = opportunity_report(
            &[
                ExactIdentifierReference,
                ExactPathReference,
                FileNameTokenOverlap,
            ],
            false,
        );
        let id = |claim| {
            report
                .findings()
                .iter()
                .find(|f| f.id.claim == claim)
                .unwrap()
                .id
                .clone()
        };
        for invalid in [Claim::IdentifierNamed, Claim::FilenameLead] {
            let advice = Recommendation {
                action: InspectReferencedLocation,
                findings: vec![id(Claim::PathNamed), id(invalid)],
            };
            let mixed = IntelligenceReport::new(
                report.layer,
                report.subject.clone(),
                report.evidence.clone(),
                report.findings.clone(),
                vec![advice],
                report.limitations.clone(),
            )
            .unwrap();
            admit(Discover, &mixed).unwrap();
            assert_eq!(
                evaluate(Discover, Ok(&mixed)),
                Err(InputError::UnsupportedAdvice)
            );
        }
    }

    #[test]
    fn equal_priority_uses_action_order_before_path_spelling() {
        for kinds in [
            [ExactPathReference, FileNameTokenOverlap],
            [FileNameTokenOverlap, ExactPathReference],
        ] {
            let report = opportunity_report(&kinds, false);
            let [path, filename] = report.recommendations() else {
                panic!()
            };
            assert_eq!(path.action, InspectReferencedLocation);
            assert_eq!(path.findings[0].subject, "z.rs");
            assert_eq!(filename.action, InspectFilenameMatch);
            assert_eq!(filename.findings[0].subject, "a.rs");
            assert_eq!(
                evaluate(Discover, Ok(&report)).unwrap().outcome,
                PrioritizedNextAction(Investigation, path)
            );
        }
    }

    #[test]
    fn opportunity_mappings_keep_coverage_limits_separate_from_target_ambiguity() {
        for (kind, ambiguous, claim, action) in [
            (
                ExactIdentifierReference,
                false,
                Claim::CandidateRelevance,
                InspectReferencedLocation,
            ),
            (
                FileNameTokenOverlap,
                false,
                Claim::FilenameLead,
                InspectFilenameMatch,
            ),
            (
                FileNameTokenOverlap,
                true,
                Claim::LanguageAttribution,
                CheckLanguageUsage,
            ),
        ] {
            let report = opportunity_report(&[kind], ambiguous);
            let d = evaluate(Discover, Ok(&report)).unwrap();
            let r = match d.outcome {
                InsufficientEvidence(Some(r)) if ambiguous => r,
                PrioritizedNextAction(Investigation, r) if !ambiguous => r,
                _ => panic!("{:?}", d.outcome),
            };
            assert_eq!(r.action, action);
            assert_eq!(r.findings[0].claim, claim);
            for limit in [
                Uncertainty::InventoryIncomplete,
                Uncertainty::CoverageDetailsOmitted,
                Uncertainty::RepositoryExclusions,
            ] {
                assert!(d.report.unwrap().limitations().contains(&limit));
            }
        }
    }

    fn single_candidate(witness: bool) -> (ContributionPlan, IntelligenceReport) {
        let mut discovery = plan::tests::discovery();
        let op = &mut discovery.opportunities[0];
        op.structural_evidence.clear();
        op.matches.truncate(1);
        op.matches[0].file = "review.rs".into();
        op.matches[0].evidence = if witness {
            vec!["possible lead".into()]
        } else {
            vec![]
        };
        let (plan, input) = plan::PlanInput::generate_with_plan(&discovery, 1).unwrap();
        assert_eq!(plan.change_justifications.len(), 1);
        (plan, plan::evaluate(&input.unwrap()).unwrap())
    }

    #[test]
    fn stored_candidate_truncation_is_local_to_the_unanswered_question() {
        let (mut plan, generated) = single_candidate(true);
        for truncated in [false, true] {
            let row = &mut plan.change_justifications[0];
            row.evidence_truncated = truncated;
            if truncated {
                row.uncertainties.push(PlanUncertainty::EvidenceTruncated);
            }
            let report = plan::evaluate(&plan::tests::stored(&plan, &generated.subject)).unwrap();
            assert_eq!(
                report.limitations(),
                &[Uncertainty::OriginalReviewContextUnavailable]
            );
            assert!(report.recommendations().is_empty());
            for stage in [Plan, Prepare] {
                let d = evaluate(stage, Ok(&report)).unwrap();
                assert_eq!(
                    d.outcome,
                    if truncated {
                        InsufficientEvidence(None)
                    } else {
                        NoRecommendationAvailable
                    }
                );
                let source = d.report.unwrap();
                assert!(std::ptr::eq(source, &report));
                let f = &source.findings()[0];
                assert_eq!(f.id.claim, Claim::PlanCandidateRecorded);
                assert_eq!(
                    f.uncertainties.contains(&Uncertainty::Evidence(
                        EvidenceUncertainty::EvidenceTruncated
                    )),
                    truncated
                );
                assert_eq!(f.evidence, source.evidence());
                assert!(matches!(f.evidence[0].record().observation(),
                    Observation::PlanCandidate { evidence_truncated, .. } if *evidence_truncated == truncated));
            }
        }
    }

    #[test]
    fn plan_limits_distinguish_missing_justification_from_secondary_leads() {
        use PlanTruncationReason::*;
        let (base, generated) = single_candidate(true);
        for (reason, blocks) in [
            (CandidateLimit, true),
            (UpstreamStructuralEvidence, true),
            (TestCandidateLimit, false),
            (RelationshipTargetLimit, false),
        ] {
            let mut plan = base.clone();
            plan.change_justifications_truncated = true;
            plan.change_justifications_truncation_reasons = Some(vec![reason]);
            if reason == CandidateLimit {
                plan.change_justifications.extend(
                    (1..MAX_CHANGE_JUSTIFICATIONS)
                        .map(|i| plan::tests::exact(&format!("extra-{i}.rs"))),
                );
            }
            let review = |p: &ContributionPlan| {
                plan::evaluate(&plan::tests::stored(p, &generated.subject)).unwrap()
            };
            let report = review(&plan);
            assert!(
                report
                    .limitations()
                    .contains(&Uncertainty::PlanMapTruncated(Some(reason)))
            );
            assert_eq!(
                evaluate(Plan, Ok(&report)).unwrap().outcome,
                if blocks {
                    InsufficientEvidence(None)
                } else {
                    NoRecommendationAvailable
                },
                "{reason:?}"
            );

            // Even a locally truncated row retains an independently citable exact path.
            let mut exact = plan::tests::exact("review.rs");
            exact.evidence_truncated = true;
            exact.uncertainties.push(PlanUncertainty::EvidenceTruncated);
            plan.change_justifications[0] = exact;
            let report = review(&plan);
            let PrioritizedNextAction(Investigation, r) =
                evaluate(Plan, Ok(&report)).unwrap().outcome
            else {
                panic!("{reason:?}")
            };
            assert_eq!(r.action, InspectReferencedLocation);
            assert_eq!(r.findings[0].claim, Claim::PlanPathReferenceRecorded);

            plan.locations.clear();
            assert_eq!(
                evaluate(Plan, Ok(&review(&plan))).unwrap().outcome,
                NoRecommendationAvailable
            );
        }
    }

    #[test]
    fn captured_scope_selects_investigation_with_or_without_witnesses() {
        for (witness, claim) in [
            (true, Claim::PlanScopeLead),
            (false, Claim::PlanCandidateRecorded),
        ] {
            let (_, report) = single_candidate(witness);
            for stage in [Plan, Prepare] {
                let PrioritizedNextAction(Investigation, r) =
                    evaluate(stage, Ok(&report)).unwrap().outcome
                else {
                    panic!()
                };
                assert_eq!(r.action, InvestigatePlanJustification);
                assert_eq!(r.findings[0].claim, claim);
            }
        }
    }

    // Two checks share their first ID. The second ID must break the tie.
    fn paths(number: u64, reverse: bool, ambiguous: bool, invalid: bool) -> IntelligenceReport {
        let subject = subject(number);
        let mut findings = vec![];
        let mut evidence = vec![];
        for path in ["a", "b", "c"] {
            let id = EvidenceRecord::identify(
                &subject,
                Observation::ExactPathReference {
                    reference: path.into(),
                    path: path.into(),
                    candidate_language: None,
                    parse_status: None,
                },
            )
            .unwrap();
            evidence.push(id.clone());
            findings.push(ContributionFinding {
                id: FindingId {
                    claim: Claim::PathNamed,
                    subject: path.into(),
                },
                support: ClaimSupport::DirectObservation,
                impact: Impact::Unassessed,
                evidence: vec![id],
                uncertainties: if ambiguous && path == "c" {
                    vec![Uncertainty::Evidence(
                        EvidenceUncertainty::AmbiguousCandidates,
                    )]
                } else {
                    vec![]
                },
            });
        }
        let mut advice = vec![];
        for i in [1, 2] {
            advice.push(Recommendation {
                action: if invalid && i == 2 {
                    VerifyReportedFix
                } else {
                    InspectReferencedLocation
                },
                findings: vec![findings[i].id.clone(), findings[0].id.clone()],
            });
        }
        if reverse {
            advice.reverse();
            findings.reverse();
            evidence.reverse();
        }
        IntelligenceReport::new(
            Layer::Opportunity,
            subject,
            evidence,
            findings,
            advice,
            vec![Uncertainty::RepositoryParseIncomplete],
        )
        .unwrap()
    }

    #[test]
    fn complete_local_ids_break_ties_and_mixed_advice_keeps_all_citations() {
        for reverse in [false, true] {
            for number in [1, 2] {
                for ambiguous in [false, true] {
                    let report = paths(number, reverse, ambiguous, false);
                    let d = evaluate(Discover, Ok(&report)).unwrap();
                    let selected = match d.outcome {
                        PrioritizedNextAction(Investigation, r) if !ambiguous => r,
                        InsufficientEvidence(Some(r)) if ambiguous => r,
                        _ => panic!(),
                    };
                    assert!(std::ptr::eq(
                        selected,
                        &report.recommendations()[usize::from(ambiguous)]
                    ));
                    let source = d.report.unwrap();
                    assert!(std::ptr::eq(source, &report));
                    assert_eq!(selected.findings.len(), 2);
                    assert_eq!(selected.findings[0].subject, "a");
                    assert_eq!(
                        selected.findings[1].subject,
                        if ambiguous { "c" } else { "b" }
                    );
                    for id in &selected.findings {
                        let f = source.findings().iter().find(|f| f.id == *id).unwrap();
                        assert_eq!(f.evidence[0].record().subject(), &subject(number));
                    }
                }
            }
        }
        assert_eq!(
            evaluate(Discover, Ok(&paths(1, false, false, true))),
            Err(InputError::UnsupportedAdvice)
        );
    }

    #[test]
    fn patch_requires_correspondence_and_prioritizes_reconciliation_over_direct_and_untouched() {
        use crate::agent::{
            patch::{FilePatch, PatchOperation, PatchProposal},
            session::{ContributionContext, ContributionPlanReference, PlanReviewStatus},
        };
        use crate::{application::patch_review::ValidatedReview, workspace};
        use plan::intent::{IntentOperation::*, StatedEdit};
        let (root, prepared) = workspace::tests::patch_fixture(&mut plan::tests::discovery());
        let input = prepared.patch_input().unwrap();
        let plan = input.generated_plan().unwrap();
        let context = ContributionContext {
            repository_url: plan.repository_url.clone(),
            issue_number: plan.issue_number,
            issue_title: plan.issue_title.clone(),
            plan: ContributionPlanReference {
                artifact_id: ".hecate/plan-v1.json".into(),
                repository_url: plan.repository_url.clone(),
                issue_number: plan.issue_number,
                schema_version: workspace::PLAN_SCHEMA_VERSION,
                review_status: PlanReviewStatus::Approved,
            },
        };
        let proposal = PatchProposal::new(vec![FilePatch {
            path: "new.md".into(),
            operation: PatchOperation::Create {
                content: "new".into(),
            },
        }]);
        for operations in [vec![Add], vec![Add, Delete], vec![Unspecified]] {
            let edits: Vec<_> = operations
                .iter()
                .map(|&operation| StatedEdit {
                    path: "new.md".into(),
                    operation,
                    description: (operation == Unspecified).then(|| "review".into()),
                })
                .collect();
            let intent = input.bind_intent(&edits).unwrap();
            let (_, review) =
                ValidatedReview::validate(&prepared, &context, &proposal, Some(&intent)).unwrap();
            let ops = patch::capture(input, review.inputs().unwrap().0).unwrap();
            let capture = IntelligenceReport::new(
                Layer::Patch,
                ops[0].record().subject().clone(),
                ops,
                vec![],
                vec![],
                vec![],
            )
            .unwrap();
            assert_eq!(
                evaluate(Contribute, Ok(&capture)),
                Err(InputError::UnsupportedSource)
            );
            let report = patch::correspondence::evaluate(&review).unwrap();
            let d = evaluate(Contribute, Ok(&report)).unwrap();
            let selected = match d.outcome {
                PrioritizedNextAction(OperationConflict, r) if operations.contains(&Delete) => r,
                InsufficientEvidence(Some(r)) if operations.contains(&Unspecified) => r,
                PrioritizedNextAction(Investigation, r) if operations == [Add] => r,
                _ => panic!("{:?}", d.outcome),
            };
            let expected = if operations.contains(&Delete) {
                Review::ReconcileOperationKinds
            } else if operations.contains(&Unspecified) {
                Review::CheckMissingOrAmbiguousEvidence
            } else {
                Review::InspectEditAgainstStatement
            };
            assert_eq!(selected.action, Patch(expected));
            assert!(report.recommendations().iter().any(|r| {
                let f = report
                    .findings()
                    .iter()
                    .find(|f| f.id == r.findings[0])
                    .unwrap();
                priority(r.action, f) == Ok(Untouched)
            }));
        }
        drop(prepared);
        std::fs::remove_dir_all(root).unwrap();
    }
}
