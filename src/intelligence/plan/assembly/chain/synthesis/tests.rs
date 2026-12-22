use super::*;
use crate::agent::{
    patch::{FilePatch, PatchOperation, PatchProposal},
    session::{ContributionContext, ContributionPlanReference, PlanReviewStatus},
};
use crate::analysis::structural::RelationshipKind;
use crate::application::verified_git;
use crate::intelligence::plan::tests::discovery;
use crate::workspace;
use bounds::Analysis;
use classification::{Kind, Question};
use intent::{IntentOperation, StatedEdit};

fn roles(input: &PlanInput) -> [(Role, &PlanInput); 2] {
    [(Role::Opportunity, input), (Role::BasePlan, input)]
}

fn edit(path: &str, operation: IntentOperation) -> StatedEdit {
    StatedEdit {
        path: path.into(),
        operation,
        description: None,
    }
}

fn entry<'a>(view: &'a Synthesis<'_>, claim: Claim) -> &'a Entry<'a> {
    view.findings
        .iter()
        .find(|f| f.citation.id.claim == claim)
        .unwrap()
}

// Probe the mapping alone. No modified finding is put into a report or chain.
fn assert_support_is_specific(role: Source, action: ReviewAction, finding: &ContributionFinding) {
    use ClaimSupport::*;
    for support in [DirectObservation, Inferred, Insufficient] {
        let mut probe = finding.clone();
        probe.support = support;
        let diagnostic = matches!(role, Source::Relationships | Source::LocalPatterns)
            && finding.support == Insufficient;
        assert_eq!(
            role.supports(action, &probe),
            support == finding.support && !diagnostic
        );
        assert_eq!(
            role.supports_incomplete_check(action, &probe),
            support == finding.support && diagnostic
        );
    }
}

#[test]
fn bounded_empty_singleton_and_no_shared_target() {
    let mut d = discovery();
    d.opportunities[0].matches.clear();
    let input = PlanInput::generate_with_assessments(&d, 1, false).unwrap();
    let edits = [
        edit("a.md", IntentOperation::Add),
        edit("b.md", IntentOperation::Add),
    ];
    for count in 0..=2 {
        let intent = input.bind_intent(&edits[..count]).unwrap();
        let chain = Chain::capture(roles(&input), Some(&intent), Checks::default(), None).unwrap();
        let view = synthesize(Stage::Plan, &chain).unwrap();
        let result = view.analyze().unwrap();
        assert_eq!(result.coverage.unary_examined, count);
        assert_eq!(result.coverage.unary_relations, count);
        assert_eq!(result.coverage.examined, usize::from(count == 2));
        assert_eq!(result.coverage.no_shared_identity, result.coverage.examined);
        assert!(result.coverage.complete());
        assert_eq!(result.coverage.omitted(), 0);
        assert_eq!(result.relations().len(), count);
        if count == 0 {
            assert!(matches!(
                result.outcome(),
                Outcome::NoRecommendationAvailable
            ));
        }
    }
}

#[test]
fn bounded_real_reports_reach_capacity_before_omitting_complementary_detail() {
    let mut d = discovery();
    let op = &mut d.opportunities[0];
    op.matches.retain(|m| m.file == "src/lib.rs");
    op.structural_evidence.retain(|row| {
        row.basis
            .iter()
            .any(|b| b.kind == StructuralEvidenceBasisKind::ExactPathReference)
    });
    let input = PlanInput::generate_with_assessments(&d, 1, true).unwrap();
    let mut edits: Vec<_> = (0..64)
        .map(|i| StatedEdit {
            description: Some(format!("statement {i}")),
            ..edit("src/lib.rs", IntentOperation::Modify)
        })
        .collect();
    for extra in [1, 0] {
        // Each exact statement agrees with two sources. One unrelated edit
        // replaces those two agreements with a single finding-scoped gap.
        if extra == 0 {
            edits[63] = edit("elsewhere.md", IntentOperation::Add);
        }
        let intent = input.bind_intent(&edits).unwrap();
        let checks: Vec<_> = edits[..32]
            .iter()
            .map(|edit| RelationshipCheck {
                edit: edit.clone(),
                kind: RelationshipKind::ModuleDependency,
                target_path: "src/other.rs".into(),
            })
            .collect();
        let patterns: Vec<_> = edits[..32]
            .iter()
            .map(|edit| LocalPatternCheck {
                edit: edit.clone(),
                pattern: consistency::LocalPattern::RustImportForm {
                    module_context: vec![],
                    proposed: consistency::RustImportForm::Crate,
                },
            })
            .collect();
        let relationships = input.bind_consistency_checks(&intent, &checks).unwrap();
        let patterns = input.bind_local_pattern_checks(&intent, &patterns).unwrap();
        let chain = Chain::capture(
            roles(&input),
            Some(&intent),
            Checks {
                relationships: Some(Ok(&relationships)),
                patterns: Some(Ok(&patterns)),
                cargo: None,
            },
            None,
        )
        .unwrap();
        let view = synthesize(Stage::Plan, &chain).unwrap();
        let result = view.analyze().unwrap();
        assert_eq!(result.relations().len(), 256);
        assert_eq!(result.coverage.omitted_complementary, extra);
        assert_eq!(result.coverage.omitted(), extra);
        let text = advisory::render_analysis(&result);
        assert!(
            text.contains("Display omitted 250 retained relationship(s)."),
            "{text}"
        );
        assert_eq!(text.contains("Retention omissions:"), extra == 1);
        assert!(!text.contains("Incomplete analysis:"));
        assert!(text.chars().count() <= 3_000);
        assert!(result.coverage.complete());
        assert!(result.coverage.no_relation > 0);
        assert_eq!(
            result.coverage.examined + result.coverage.unary_relations,
            result.coverage.no_shared_identity + result.coverage.no_relation + 256 + extra
        );
        let rank = |kind| match kind {
            Kind::InsufficientEvidence => 0,
            Kind::Agreement => 1,
            Kind::Complementary => 2,
            _ => panic!("unexpected conflict"),
        };
        assert!(
            result
                .relations()
                .windows(2)
                .all(|p| rank(p[0].kind) <= rank(p[1].kind))
        );
        for entry in &view.findings {
            assert!(std::ptr::eq(
                chain.resolve(&entry.citation).unwrap(),
                entry.finding
            ));
        }
        let reduced = Analysis::run(&view, bounds::MAX_PAIRS, 1).unwrap();
        assert_eq!(reduced.relations()[0].kind, Kind::InsufficientEvidence);
        assert_eq!(reduced.coverage.omitted(), 255 + extra);
        assert!(reduced.coverage.omitted_agreements > 0 && reduced.coverage.omitted_gaps > 0);
    }
}

#[test]
fn bounded_pair_exhaustion_preserves_unary_facts_and_established_conflicts() {
    let edits = [
        edit("a.md", IntentOperation::Add),
        edit("a.md", IntentOperation::Delete),
        edit("b.md", IntentOperation::Delete),
    ];
    with_operations(&["a.md", "b.md"], &edits, |chain| {
        let view = synthesize(Stage::Contribute, &chain).unwrap();
        let full = view.analyze().unwrap();
        let Outcome::ContradictoryEvidence(reason) = full.outcome() else {
            panic!()
        };
        let index = |side| {
            view.findings
                .iter()
                .position(|e| std::ptr::eq(&e.citation, side))
                .unwrap()
        };
        let i = index(reason.left);
        let j = index(reason.right.unwrap());
        let n = view.findings.len();
        let before = i * (2 * n - i - 1) / 2 + j - i - 1;
        let partial = Analysis::run(&view, before, bounds::MAX_RETAINED).unwrap();
        assert_eq!(partial.coverage.examined, before);
        assert!(!partial.coverage.complete());
        assert_eq!(partial.coverage.omitted(), 0);
        assert_eq!(partial.coverage.unary_examined, n);
        assert!(matches!(partial.outcome(), Outcome::InsufficientEvidence));
        assert!(
            partial
                .relations()
                .iter()
                .any(|r| r.kind.is_conflict() && r.left.id.subject == "b.md")
        );
        let after = Analysis::run(&view, before + 1, 1).unwrap();
        assert!(!after.coverage.complete());
        assert_eq!(after.coverage.examined, before + 1);
        assert_eq!(after.coverage.omitted_conflicts, 1);
        let text = advisory::render_analysis(&after);
        assert!(text.contains("Unresolved conflict"));
        assert!(text.contains(&format!(
            "Incomplete analysis: {} of {} pairs examined.",
            before + 1,
            after.coverage.possible
        )));
        assert!(text.contains("Retention omissions: 1 conflicts"));
        assert!(!text.contains("Display omitted"));
        let Outcome::ContradictoryEvidence(selected) = after.outcome() else {
            panic!()
        };
        assert!(std::ptr::eq(selected, &after.relations()[0]));
        assert!(std::ptr::eq(selected.left, reason.left));
        assert!(std::ptr::eq(selected.right.unwrap(), reason.right.unwrap()));
    });
}

#[test]
fn bounded_late_selected_conflict_displaces_an_earlier_conflict_in_either_order() {
    let edits = [
        edit("a.md", IntentOperation::Delete),
        edit("b.md", IntentOperation::Add),
        edit("b.md", IntentOperation::Delete),
    ];
    for paths in [["a.md", "b.md"], ["b.md", "a.md"]] {
        with_operations(&paths, &edits, |chain| {
            let view = synthesize(Stage::Contribute, &chain).unwrap();
            let full = view.analyze().unwrap();
            let conflicts: Vec<_> = full
                .relations()
                .iter()
                .filter(|r| r.kind.is_conflict())
                .map(|r| r.left.id.subject.as_str())
                .collect();
            assert_eq!(conflicts, ["b.md", "a.md"]);
            let text = advisory::render_analysis(&full);
            let mut lines = text
                .lines()
                .filter(|line| line.contains("Conflicting requirements"));
            assert!(lines.next().unwrap().contains("a.md"));
            assert!(lines.next().unwrap().contains("b.md"));
            let result = Analysis::run(&view, bounds::MAX_PAIRS, 1).unwrap();
            let Outcome::ContradictoryEvidence(reason) = result.outcome() else {
                panic!()
            };
            assert_eq!(reason.left.id.subject, "a.md");
            assert!(std::ptr::eq(reason, &result.relations()[0]));
            assert_eq!(result.coverage.omitted_conflicts, 1);
            assert_eq!(result.coverage.omitted() + 1, full.relations().len());
            assert_eq!(result.coverage.examined, full.coverage.examined);
            assert!(result.coverage.complete());
        });
    }
}

#[test]
fn stage_sources_and_advice_borrow_original_report_members() {
    let input = PlanInput::generate_with_assessments(&discovery(), 1, true).unwrap();
    let chain = Chain::capture(
        roles(&input),
        None,
        Checks {
            relationships: Some(Err("unavailable")),
            ..Checks::default()
        },
        None,
    )
    .unwrap();
    let other = Chain::capture(roles(&input), None, Checks::default(), None).unwrap();
    let independent = synthesize(Stage::Plan, &other).unwrap();
    for stage in [Stage::Plan, Stage::Prepare, Stage::Contribute] {
        let view = synthesize(stage, &chain).unwrap();
        assert_eq!(view.stage, stage);
        assert!(std::ptr::eq(view.chain, &chain));
        assert_eq!(
            view.chain.relationships,
            Assessment::Unavailable("unavailable")
        );
        if stage == Stage::Contribute {
            assert_eq!(*view.required, Assessment::NotRequested);
            let partial = Analysis::run(&view, 0, 1).unwrap();
            assert!(!partial.coverage.complete());
            assert!(matches!(
                partial.outcome(),
                Outcome::RequiredAssessmentUnavailable
            ));
            assert!(matches!(
                view.analyze().unwrap().outcome(),
                Outcome::RequiredAssessmentUnavailable
            ));
            assert!(matches!(view.primary(), Err(RequiredAssessmentUnavailable)));
            assert!(matches!(
                view.eligible_advice(),
                Err(RequiredAssessmentUnavailable)
            ));
        } else {
            assert_eq!(other.relationships, Assessment::NotRequested);
            for result in [&view, &independent] {
                assert!(matches!(
                    result.analyze().unwrap().outcome(),
                    Outcome::InsufficientEvidence
                ));
                assert_eq!(
                    result.primary().unwrap().unwrap().priority,
                    Priority::EvidenceGap
                );
            }
            assert!(std::ptr::eq(view.required, &chain.pair.base_plan));
            assert!(matches!(view.required, Assessment::Available(_)));
            assert!(std::ptr::eq(
                view.eligible_advice().unwrap(),
                view.advice.as_slice()
            ));
        }
        assert!(!view.advice.is_empty());
        for advice in &view.advice {
            let (_, Assessment::Available(report)) = chain
                .sources()
                .into_iter()
                .find(|(role, _)| *role == advice.source)
                .unwrap()
            else {
                panic!()
            };
            assert!(
                report
                    .recommendations()
                    .iter()
                    .any(|r| std::ptr::eq(r, advice.recommendation))
            );
            assert_eq!(advice.citations.len(), advice.recommendation.findings.len());
            for (&index, id) in advice.citations.iter().zip(&advice.recommendation.findings) {
                let member = &view.findings[index];
                assert_eq!(member.citation.role, advice.source);
                assert_eq!(member.citation.id, id);
                assert!(std::ptr::eq(
                    chain.resolve(&member.citation).unwrap(),
                    member.finding
                ));
                assert!(other.resolve(&member.citation).is_none());
            }
        }
        assert_eq!(
            view.findings[0].shared(&independent.findings[0]),
            Err(Mismatch)
        );
    }
}

#[test]
fn empty_base_plan_keeps_optional_advice_eligible_only_when_requested() {
    let mut d = discovery();
    d.opportunities[0].matches.clear();
    for requested in [false, true] {
        let input = PlanInput::generate_with_assessments(&d, 1, requested).unwrap();
        let chain = Chain::capture(roles(&input), None, Checks::default(), None).unwrap();
        for stage in [Stage::Plan, Stage::Prepare] {
            let view = synthesize(stage, &chain).unwrap();
            assert!(matches!(view.required, Assessment::Available(r) if r.findings().is_empty()));
            let eligible = view.eligible_advice().unwrap();
            assert_eq!(!eligible.is_empty(), requested);
            assert_eq!(view.primary().unwrap().is_some(), requested);
            if !requested {
                assert!(matches!(
                    view.analyze().unwrap().outcome(),
                    Outcome::NoRecommendationAvailable
                ));
            }
            assert!(
                eligible
                    .iter()
                    .all(|a| a.source == Source::Pair(Role::Opportunity))
            );
        }
    }
}

#[test]
fn multi_citation_abstention_preserves_the_original_advice_and_evidence() {
    let mut d = discovery();
    let op = &mut d.opportunities[0];
    op.structural_evidence.clear();
    op.matches = ["src/lib.rs", "src/other.rs"]
        .map(|path| {
            let mut row = op.matches[0].clone();
            row.file = path.into();
            row.evidence = vec!["possible lead".into()];
            row
        })
        .to_vec();
    let mut input = PlanInput::generate_with_assessments(&d, 1, false).unwrap();
    // Producers currently emit singleton advice. Exercise the report contract
    // with one check citing both original, independently actionable findings.
    let Assessment::Available(report) = &mut input.assessments.as_mut().unwrap().base_plan else {
        panic!("expected base plan");
    };
    assert_eq!(report.findings().len(), 2);
    assert!(report.findings().iter().all(|f| !decision::gap(f)));
    let advice = Recommendation {
        action: ReviewAction::InvestigatePlanJustification,
        findings: report.findings().iter().map(|f| f.id.clone()).collect(),
    };
    *report = IntelligenceReport::new(
        report.layer,
        report.subject.clone(),
        report.evidence.clone(),
        report.findings.clone(),
        vec![advice],
        report.limitations.clone(),
    )
    .unwrap();
    let before = report.clone();
    let chain = Chain::capture(roles(&input), None, Checks::default(), None).unwrap();
    let view = synthesize(Stage::Plan, &chain).unwrap();
    let Assessment::Available(original) = &chain.pair.base_plan else {
        unreachable!()
    };
    assert_eq!(view.advice.len(), 1);
    assert!(matches!(
        view.analyze().unwrap().outcome(),
        Outcome::InsufficientEvidence
    ));
    let primary = view.primary().unwrap().unwrap();
    assert!(std::ptr::eq(
        primary.recommendation,
        &original.recommendations()[0]
    ));
    assert_eq!(primary.citations.len(), 2);
    for (&index, finding) in primary.citations.iter().zip(original.findings()) {
        let member = &view.findings[index];
        assert_eq!(member.citation.role, Source::Pair(Role::BasePlan));
        assert!(std::ptr::eq(
            chain.resolve(&member.citation).unwrap(),
            finding
        ));
        assert!(std::ptr::eq(member.finding, finding));
    }
    assert_eq!(original, &before);
}

#[test]
fn stage_preference_breaks_ties_only_after_priority_under_permutation() {
    let mut d = discovery();
    d.opportunities[0].structural_evidence.clear();
    d.opportunities[0].matches.truncate(1);
    d.opportunities[0].matches[0].evidence = vec!["possible lead".into()];
    let path = &d.opportunities[0].matches[0].file;
    let input = PlanInput::generate_with_assessments(&d, 1, false).unwrap();
    let mut edits = [
        edit(path, IntentOperation::Modify),
        edit(path, IntentOperation::Delete),
    ];
    let mut order = roles(&input);
    let mut previous = None;
    for stage in [Stage::Plan, Stage::Prepare] {
        let intent = input.bind_intent(&edits).unwrap();
        let chain = Chain::capture(order, Some(&intent), Checks::default(), None).unwrap();
        let view = synthesize(stage, &chain).unwrap();
        let first = view.primary().unwrap().unwrap();
        assert!(matches!(
            view.analyze().unwrap().outcome(),
            Outcome::PrioritizedNextAction
        ));
        assert_eq!(first.source, Source::Pair(Role::BasePlan));
        assert_eq!(first.priority, Priority::Investigation);
        let groups = view.groups().unwrap();
        assert_eq!(groups.len(), 3);
        assert!(groups.iter().all(|g| g.companion.is_none()));
        let a = groups[1].first;
        let b = groups[2].first;
        assert_eq!((a.source, b.source), (Source::Intent, Source::Intent));
        assert_eq!((a.priority, b.priority), (first.priority, first.priority));
        assert!(a.recommendation.findings < b.recommendation.findings);
        let sequence: Vec<_> = groups
            .iter()
            .map(|g| g.first.recommendation.clone())
            .collect();
        if let Some(original) = previous.replace(sequence.clone()) {
            assert_eq!(original, sequence);
        }
        order.reverse();
        edits.reverse();
    }
}

#[test]
fn opportunity_advice_keeps_label_targets_and_excludes_observation_only_claims() {
    use ReviewAction::*;
    let mut d = discovery();
    d.opportunities[0].issue.labels = vec!["Duplicate".into(), "resolved".into()];
    d.opportunities[0].structural_evidence_truncated = true;
    let input = PlanInput::generate_with_assessments(&d, 1, true).unwrap();
    let chain = Chain::capture(roles(&input), None, Checks::default(), None).unwrap();
    let view = synthesize(Stage::Plan, &chain).unwrap();
    let eligible = view.eligible_advice().unwrap();
    let opportunity = Source::Pair(Role::Opportunity);
    assert_eq!(
        view.primary().unwrap().unwrap().recommendation.action,
        VerifyCanonicalIssue
    );
    assert_eq!(eligible[1].recommendation.action, VerifyReportedFix);
    for (label, action, wrong) in [
        ("Duplicate", VerifyCanonicalIssue, VerifyReportedFix),
        ("resolved", VerifyReportedFix, VerifyCanonicalIssue),
    ] {
        let advice = eligible
            .iter()
            .find(|a| a.recommendation.action == action)
            .unwrap();
        assert_eq!(advice.source, opportunity);
        let [index] = advice.citations[..] else {
            panic!("expected one label")
        };
        let original = chain.resolve(&view.findings[index].citation).unwrap();
        assert_eq!(original.id.claim, Claim::LabelRecorded);
        assert_eq!(original.id.subject, label);
        assert_support_is_specific(opportunity, action, original);
        assert!(!opportunity.supports(wrong, original));
    }
    let named = entry(&view, Claim::IdentifierNamed);
    assert!(!opportunity.supports(InspectReferencedLocation, named.finding));
    assert!(!eligible.iter().any(|a| {
        a.citations
            .iter()
            .any(|&i| std::ptr::eq(&view.findings[i], named))
    }));
    let candidate = entry(&view, Claim::CandidateRelevance);
    assert_support_is_specific(
        opportunity,
        InvestigateWhichDeclarationIsRelevant,
        candidate.finding,
    );
    assert!(opportunity.supports(InvestigateWhichDeclarationIsRelevant, candidate.finding));
    assert!(!opportunity.supports(InspectReferencedLocation, candidate.finding));
}

#[test]
fn filename_lead_requires_overlap_on_its_own_path() {
    let mut d = discovery();
    let row = d.opportunities[0]
        .structural_evidence
        .iter_mut()
        .find(|row| row.file.as_deref() == Some("src/lib.rs"))
        .unwrap();
    row.basis.push(StructuralEvidenceBasis {
        kind: StructuralEvidenceBasisKind::FileNameTokenOverlap,
        detail: "lib".into(),
    });
    let input = PlanInput::generate_with_assessments(&d, 1, true).unwrap();
    let chain = Chain::capture(roles(&input), None, Checks::default(), None).unwrap();
    let view = synthesize(Stage::Plan, &chain).unwrap();
    let lead = entry(&view, Claim::FilenameLead);
    let action = ReviewAction::InspectFilenameMatch;
    assert!(lead.citation.role.supports(action, lead.finding));
    let mut probe = lead.finding.clone();
    probe.id.subject = "other/lib.rs".into();
    assert!(!lead.citation.role.supports(action, &probe));
    let mut probe = lead.finding.clone();
    probe.evidence.clear();
    assert!(!lead.citation.role.supports(action, &probe));
}

#[test]
fn plan_and_intent_justification_keep_their_distinct_support() {
    use ClaimSupport::*;
    for (witness, claim, plan_support, intent_support) in [
        (true, Claim::PlanScopeLead, Inferred, Inferred),
        (
            false,
            Claim::PlanCandidateRecorded,
            DirectObservation,
            Insufficient,
        ),
    ] {
        let mut d = discovery();
        let op = &mut d.opportunities[0];
        op.structural_evidence.clear();
        op.matches.truncate(1);
        op.matches[0].file = "review.rs".into();
        op.matches[0].evidence = if witness {
            vec!["possible lead".into()]
        } else {
            vec![]
        };
        let input = PlanInput::generate_with_assessments(&d, 1, true).unwrap();
        let intent = input
            .bind_intent(&[edit("review.rs", IntentOperation::Modify)])
            .unwrap();
        let chain = Chain::capture(roles(&input), Some(&intent), Checks::default(), None).unwrap();
        let view = synthesize(Stage::Plan, &chain).unwrap();
        for (source, claim, support) in [
            (Source::Pair(Role::BasePlan), claim, plan_support),
            (
                Source::Intent,
                Claim::IntentAlignmentToInvestigate,
                intent_support,
            ),
        ] {
            let finding = entry(&view, claim).finding;
            assert_eq!(finding.support, support);
            assert_support_is_specific(source, ReviewAction::InvestigatePlanJustification, finding);
            assert!(!source.supports(ReviewAction::InspectReferencedLocation, finding));
            if source == Source::Intent && witness {
                let mut probe = finding.clone();
                let scope = probe
                    .evidence
                    .iter_mut()
                    .find(|id| {
                        matches!(
                            id.record().observation(),
                            Observation::RecordedPlanScope { .. }
                                | Observation::ArtifactScope { .. }
                        )
                    })
                    .unwrap();
                let mut observation = scope.record().observation().clone();
                match &mut observation {
                    Observation::RecordedPlanScope { path, .. }
                    | Observation::ArtifactScope { path, .. } => *path = "other.rs".into(),
                    _ => unreachable!(),
                }
                *scope = EvidenceRecord::identify(scope.record().subject(), observation).unwrap();
                assert!(!source.supports(ReviewAction::InvestigatePlanJustification, &probe));
            }
        }
    }
}

#[test]
fn intent_exact_reference_must_match_the_subjects_bound_edit() {
    let input = PlanInput::generate_with_assessments(&discovery(), 1, true).unwrap();
    let intent = input
        .bind_intent(&[
            edit("src/lib.rs", IntentOperation::Modify),
            edit("unrelated.md", IntentOperation::Add),
        ])
        .unwrap();
    let chain = Chain::capture(roles(&input), Some(&intent), Checks::default(), None).unwrap();
    let view = synthesize(Stage::Plan, &chain).unwrap();
    let original = entry(&view, Claim::IntentPathCorrespondence).finding;
    let mut wrong = original.clone();
    wrong.id.subject = entry(&view, Claim::IntentAlignmentToInvestigate)
        .finding
        .id
        .subject
        .clone();
    assert!(matches!(Keys::read(&chain, &wrong), Err(Mismatch)));

    let mut wrong = original.clone();
    let candidate = wrong
        .evidence
        .iter_mut()
        .find(|id| matches!(id.record().observation(), Observation::PlanCandidate { .. }))
        .unwrap();
    let mut observation = candidate.record().observation().clone();
    let Observation::PlanCandidate { path, .. } = &mut observation else {
        unreachable!()
    };
    *path = "unrelated.md".into();
    *candidate = EvidenceRecord::identify(candidate.record().subject(), observation).unwrap();
    assert!(!Source::Intent.supports(ReviewAction::InvestigatePlanJustification, &wrong));
}

#[test]
fn combined_language_uncertainties_require_both_detections_on_the_same_path() {
    let mut d = discovery();
    let files = &mut d.analysis.repository.inventory.files;
    let file = files.iter_mut().find(|f| f.path == "src/lib.rs").unwrap();
    let candidates = vec![LanguageId::C, LanguageId::Cpp];
    file.language = LanguageDetection::Ambiguous(candidates.clone());
    let mut second = file.clone();
    second.language = LanguageDetection::Unverified(candidates);
    files.push(second);
    let input = PlanInput::generate_with_assessments(&d, 1, true).unwrap();
    let chain = Chain::capture(roles(&input), None, Checks::default(), None).unwrap();
    let view = synthesize(Stage::Plan, &chain).unwrap();
    let member = entry(&view, Claim::LanguageAttribution);
    let role = member.citation.role;
    let action = ReviewAction::CheckLanguageUsage;
    let finding = member.finding;
    assert!(finding.uncertainties.contains(&Uncertainty::Evidence(
        EvidenceUncertainty::AmbiguousCandidates
    )));
    assert!(
        finding
            .uncertainties
            .contains(&Uncertainty::LanguageUnverified)
    );
    assert!(role.supports(action, finding));
    assert_eq!(finding.evidence.len(), 2);
    for index in 0..2 {
        let mut probe = finding.clone();
        probe.evidence.remove(index);
        assert!(!role.supports(action, &probe));
    }
}

#[test]
fn uncertainty_requires_subject_bound_observations() {
    use ReviewAction::*;
    for detection in [
        LanguageDetection::Ambiguous(vec![LanguageId::C, LanguageId::Cpp]),
        LanguageDetection::Unverified(vec![LanguageId::Rust]),
    ] {
        let mut d = discovery();
        d.analysis
            .repository
            .inventory
            .files
            .iter_mut()
            .find(|file| file.path == "src/lib.rs")
            .unwrap()
            .language = detection;
        let input = PlanInput::generate_with_assessments(&d, 1, true).unwrap();
        let intent = input
            .bind_intent(&[edit("unrelated.md", IntentOperation::Add)])
            .unwrap();
        let chain = Chain::capture(roles(&input), Some(&intent), Checks::default(), None).unwrap();
        let view = synthesize(Stage::Plan, &chain).unwrap();
        for (claim, action) in [
            (
                Claim::CandidateRelevance,
                InvestigateWhichDeclarationIsRelevant,
            ),
            (Claim::LanguageAttribution, CheckLanguageUsage),
            (
                Claim::IntentAlignmentToInvestigate,
                InvestigatePlanJustification,
            ),
        ] {
            let member = entry(&view, claim);
            let role = member.citation.role;
            assert!(role.supports(action, member.finding));
            let mut probe = member.finding.clone();
            probe.uncertainties = vec![Uncertainty::Evidence(
                EvidenceUncertainty::CausalityUnverified,
            )];
            assert!(!role.supports(action, &probe));
            let mut probe = member.finding.clone();
            probe.evidence.retain(|id| {
                !matches!(
                    id.record().observation(),
                    Observation::Declaration { .. }
                        | Observation::PathInventory { .. }
                        | Observation::PlanLocationLookup { .. }
                )
            });
            assert!(!role.supports(action, &probe));
            if claim == Claim::LanguageAttribution {
                let mut probe = member.finding.clone();
                probe.uncertainties = if probe
                    .uncertainties
                    .contains(&Uncertainty::LanguageUnverified)
                {
                    vec![Uncertainty::Evidence(
                        EvidenceUncertainty::AmbiguousCandidates,
                    )]
                } else {
                    vec![Uncertainty::LanguageUnverified]
                };
                assert!(!role.supports(action, &probe));
            }
        }
    }
}

#[test]
fn incomplete_reference_comparison_leaves_the_original_inspection_actionable() {
    let mut d = discovery();
    let op = &mut d.opportunities[0];
    op.matches.retain(|m| m.file == "src/lib.rs");
    op.structural_evidence.retain_mut(|row| {
        row.basis
            .retain(|b| b.kind == StructuralEvidenceBasisKind::ExactPathReference);
        !row.basis.is_empty()
    });
    let row = &mut op.structural_evidence[0];
    row.basis.resize(9, row.basis[0].clone());
    let input = PlanInput::generate_with_assessments(&d, 1, true).unwrap();
    let intent = input
        .bind_intent(&[edit("src/lib.rs", IntentOperation::Modify)])
        .unwrap();
    let mut order = roles(&input);
    for _ in 0..2 {
        let chain = Chain::capture(order, Some(&intent), Checks::default(), None).unwrap();
        let view = synthesize(Stage::Plan, &chain).unwrap();
        let analysis = view.analyze().unwrap();
        let primary = view.primary().unwrap().unwrap();
        let [i] = primary.citations[..] else {
            panic!("expected one location")
        };
        let selected = &view.findings[i];
        assert_eq!(selected.finding.id.claim, Claim::PlanPathReferenceRecorded);
        assert_eq!(selected.review_question(), Question::Finding);
        assert!(matches!(analysis.outcome(), Outcome::PrioritizedNextAction));
        let relations = analysis.relations();
        let gap = relations
            .iter()
            .find(|r| {
                r.question == Question::IssueReference && std::ptr::eq(r.left, &selected.citation)
            })
            .unwrap();
        assert_eq!(gap.kind, Kind::InsufficientEvidence);
        assert!(std::ptr::eq(
            chain.resolve(gap.left).unwrap(),
            selected.finding
        ));
        assert!(relations.iter().any(|r| r.kind == Kind::Complementary
            && r.question == Question::PlanCandidate
            && std::ptr::eq(r.left, &selected.citation)
            && r.right.is_some_and(|c| c.role == Source::Intent)));
        order.reverse();
    }
}

#[test]
fn issue_reference_and_plan_witness_have_distinct_identity_requirements() {
    for truncated in [false, true] {
        let mut d = discovery();
        if truncated {
            // Exceed the planner's eight-basis projection on the original exact path.
            for row in &mut d.opportunities[0].structural_evidence {
                if let Some(basis) = row
                    .basis
                    .iter()
                    .find(|b| b.kind == StructuralEvidenceBasisKind::ExactPathReference)
                    .cloned()
                {
                    row.basis.resize(9, basis);
                }
            }
        }
        let input = PlanInput::generate_with_assessments(&d, 1, true).unwrap();
        let intent = input
            .bind_intent(&[edit("src/lib.rs", IntentOperation::Modify)])
            .unwrap();
        let chain = Chain::capture(roles(&input), Some(&intent), Checks::default(), None).unwrap();
        let view = synthesize(Stage::Plan, &chain).unwrap();
        let analysis = view.analyze().unwrap();
        let named = entry(&view, Claim::PathNamed);
        let planned = entry(&view, Claim::PlanPathReferenceRecorded);
        let stated = entry(&view, Claim::IntentPathCorrespondence);
        for (member, action) in [
            (named, ReviewAction::InspectReferencedLocation),
            (planned, ReviewAction::InspectReferencedLocation),
            (stated, ReviewAction::InvestigatePlanJustification),
        ] {
            assert_support_is_specific(member.citation.role, action, member.finding);
        }
        let reference = named.shared(planned).unwrap();
        assert_eq!(reference.issue_reference, !truncated);
        let groups = view.groups().unwrap();
        let pairs: Vec<_> = groups
            .iter()
            .filter_map(|g| g.companion.map(|c| (g.first, c)))
            .collect();
        assert_eq!(pairs.len(), usize::from(!truncated));
        assert_eq!(groups.len() + pairs.len(), view.advice.len());
        for (first, second) in pairs {
            for (a, expected) in [(first, planned), (second, named)] {
                let [i] = a.citations[..] else {
                    panic!("expected one issue reference")
                };
                assert!(std::ptr::eq(
                    chain.resolve(&view.findings[i].citation).unwrap(),
                    expected.finding
                ));
            }
        }
        let relations = analysis.relations();
        assert_eq!(
            relations.iter().any(|r| r.kind == Kind::Agreement
                && r.question == Question::IssueReference
                && std::ptr::eq(r.left, &named.citation)
                && r.right
                    .is_some_and(|right| std::ptr::eq(right, &planned.citation))),
            !truncated
        );
        assert_eq!(
            relations
                .iter()
                .any(|r| r.kind == Kind::InsufficientEvidence
                    && r.question == Question::IssueReference
                    && std::ptr::eq(r.left, &planned.citation)),
            truncated
        );
        assert!(!reference.candidate);
        let shared = planned.shared(stated).unwrap();
        assert!(shared.candidate && shared.witness);
        assert_eq!(shared.issue_reference, !truncated);
        assert_eq!(
            entry(&view, Claim::CandidateRelevance)
                .shared(planned)
                .unwrap(),
            Shared::default()
        );
    }
}

#[test]
fn same_edit_does_not_merge_check_targets_patterns_or_cargo_questions() {
    let input = PlanInput::generate_with_review_context(&discovery(), 1, true).unwrap();
    let edit = edit("src/lib.rs", IntentOperation::Modify);
    let intent = input.bind_intent(std::slice::from_ref(&edit)).unwrap();
    let relationships = input
        .bind_consistency_checks(
            &intent,
            &["a.rs", "b.rs"].map(|target| RelationshipCheck {
                edit: edit.clone(),
                kind: RelationshipKind::ModuleDependency,
                target_path: target.into(),
            }),
        )
        .unwrap();
    let patterns = input
        .bind_local_pattern_checks(
            &intent,
            &[
                consistency::RustImportForm::Crate,
                consistency::RustImportForm::Bare,
            ]
            .map(|proposed| LocalPatternCheck {
                edit: edit.clone(),
                pattern: consistency::LocalPattern::RustImportForm {
                    module_context: vec![],
                    proposed,
                },
            }),
        )
        .unwrap();
    let cargo = input
        .capture_cargo(
            &intent,
            Err(verified_git::Error::Unavailable),
            "Cargo.toml",
            &["serde", "other"].map(|name| cargo::CargoCheck {
                edit: edit.clone(),
                dependency: name.into(),
            }),
        )
        .unwrap();
    let chain = Chain::capture(
        roles(&input),
        Some(&intent),
        Checks {
            relationships: Some(Ok(&relationships)),
            patterns: Some(Ok(&patterns)),
            cargo: Some(Ok(&cargo)),
        },
        None,
    )
    .unwrap();
    let view = synthesize(Stage::Prepare, &chain).unwrap();
    let analysis = view.analyze().unwrap();
    let role_entries = |role| {
        view.findings
            .iter()
            .filter(|e| e.citation.role == role)
            .collect::<Vec<_>>()
    };
    for role in [Source::Relationships, Source::LocalPatterns] {
        let entries = role_entries(role);
        assert_eq!(entries.len(), 2);
        for member in &entries {
            let advice = view
                .eligible_advice()
                .unwrap()
                .iter()
                .find(|a| {
                    a.source == role
                        && a.recommendation.findings == std::slice::from_ref(&member.finding.id)
                })
                .unwrap();
            assert_eq!(
                advice.recommendation.action,
                ReviewAction::InspectReferencedLocation
            );
            let [index] = advice.citations[..] else {
                panic!("expected one check")
            };
            assert!(std::ptr::eq(&view.findings[index], *member));
            assert!(
                !Source::Pair(Role::BasePlan)
                    .supports(advice.recommendation.action, member.finding)
            );
        }
        let shared = entries[0].shared(entries[1]).unwrap();
        assert_eq!(
            shared,
            Shared {
                accepted_edit: true,
                ..Shared::default()
            }
        );
        assert!(
            entries[0]
                .shared(entry(&view, Claim::IntentPathCorrespondence))
                .unwrap()
                .accepted_edit
        );
    }
    let entries = role_entries(Source::Cargo);
    let relations = analysis.relations();
    assert_eq!(
        relations
            .iter()
            .filter(|r| r.question == Question::CargoQuestion && r.kind == Kind::Complementary)
            .count(),
        2
    );
    assert!(!relations.iter().any(|r| matches!(
        r.kind,
        Kind::ContradictoryEvidence | Kind::ConflictingRequirements
    )));
    for r in relations {
        if let Some(right) = r.right {
            assert!(
                !(r.left.role == right.role
                    && matches!(right.role, Source::Relationships | Source::LocalPatterns))
            );
        }
    }
    assert_eq!(entries.len(), 4);
    for a in &entries {
        let related: Vec<_> = entries
            .iter()
            .filter(|b| !std::ptr::eq(*a, **b) && a.shared(b).unwrap().cargo_question)
            .collect();
        assert_eq!(related.len(), 1);
        assert_ne!(a.citation.id.claim, related[0].citation.id.claim);
    }
    assert!(!view.advice.iter().any(|a| a.source == Source::Cargo));
}

fn input_with_imports(imports: &str) -> PlanInput {
    use std::fs;
    let root = std::env::temp_dir().join(format!(
        "hecate-questions-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/anchor.rs"), "pub fn refresh_cache() {}").unwrap();
    fs::write(root.join("src/lib.rs"), format!("mod other;\n{imports}")).unwrap();
    fs::write(root.join("src/other.rs"), "").unwrap();
    let report = crate::intelligence::plan::tests::discovery_at(&root, "src/anchor.rs");
    let input = PlanInput::generate_with_review_context(&report, 1, true).unwrap();
    fs::remove_dir_all(root).unwrap();
    input
}

fn assert_check_gap<'a>(
    chain: &'a Chain<'_>,
    role: Source,
    claim: Claim,
) -> &'a ContributionFinding {
    let (_, Assessment::Available(report)) = chain
        .sources()
        .into_iter()
        .find(|(r, _)| *r == role)
        .unwrap()
    else {
        panic!("expected an available check assessment");
    };
    let [finding] = report.findings() else {
        panic!("expected one check")
    };
    assert_eq!(finding.id.claim, claim);
    assert_eq!(finding.support, ClaimSupport::Insufficient);
    let mut wrong = finding.clone();
    wrong.id.subject = "0".repeat(64);
    assert!(matches!(Keys::read(chain, &wrong), Err(Mismatch)));
    let view = synthesize(Stage::Prepare, chain).unwrap();
    let analysis = view.analyze().unwrap();
    let [recommendation] = report.recommendations() else {
        panic!("expected diagnostic advice")
    };
    assert!(view.groups().unwrap().iter().any(|g| g.first.source == role
        && g.first.priority == Priority::EvidenceGap
        && g.companion.is_none()));
    assert_eq!(
        recommendation.action,
        ReviewAction::InspectReferencedLocation
    );
    assert_support_is_specific(role, recommendation.action, finding);
    assert!(!role.supports_incomplete_check(ReviewAction::InvestigatePlanJustification, finding));
    assert!(
        view.eligible_advice()
            .unwrap()
            .iter()
            .any(|a| a.source == role && std::ptr::eq(a.recommendation, recommendation))
    );
    let relations = analysis.relations();
    let mut gaps = relations
        .iter()
        .filter(|r| r.left.role == role && r.kind == Kind::InsufficientEvidence);
    let gap = gaps.next().unwrap();
    assert!(gaps.next().is_none());
    assert_eq!(gap.question, Question::Finding);
    assert!(gap.right.is_none());
    assert!(std::ptr::eq(chain.resolve(gap.left).unwrap(), finding));
    assert!(
        !relations
            .iter()
            .any(|r| r.kind == Kind::ContradictoryEvidence)
    );
    let named = entry(&view, Claim::PathNamed);
    assert_eq!(named.finding.support, ClaimSupport::DirectObservation);
    assert!(relations.iter().any(|r| {
        r.kind == Kind::Agreement
            && r.question == Question::IssueReference
            && std::ptr::eq(r.left, &named.citation)
            && r.right
                .is_some_and(|c| c.id.claim == Claim::PlanPathReferenceRecorded)
    }));
    finding
}

#[test]
fn missing_relationship_context_is_a_finding_scoped_gap() {
    let input = PlanInput::generate_with_assessments(&discovery(), 1, true).unwrap();
    let check = RelationshipCheck {
        edit: edit("src/lib.rs", IntentOperation::Modify),
        kind: RelationshipKind::ModuleDependency,
        target_path: "src/other.rs".into(),
    };
    let intent = input
        .bind_intent(std::slice::from_ref(&check.edit))
        .unwrap();
    let bound = input
        .bind_consistency_checks(&intent, std::slice::from_ref(&check))
        .unwrap();
    let chain = Chain::capture(
        roles(&input),
        Some(&intent),
        Checks {
            relationships: Some(Ok(&bound)),
            ..Checks::default()
        },
        None,
    )
    .unwrap();
    let finding = assert_check_gap(&chain, Source::Relationships, Claim::RelationshipComparison);
    let mut observations =
        finding
            .evidence
            .iter()
            .filter_map(|id| match id.record().observation() {
                Observation::RelationshipReview { observation, .. } => Some(observation),
                _ => None,
            });
    assert!(
        observations
            .clone()
            .any(|o| matches!(o, RelationshipObservation::Check(c) if c == &check))
    );
    let lookup = observations.find_map(|o| match o {
        RelationshipObservation::Lookup {
            check,
            outcome,
            coverage,
            ..
        } => Some((check, *outcome, coverage.as_ref())),
        _ => None,
    });
    assert_eq!(
        lookup,
        Some((&check, consistency::LookupOutcome::ContextUnavailable, None))
    );
}

#[test]
fn incomplete_local_patterns_are_finding_scoped_gaps() {
    use consistency::LocalPatternOutcome::*;
    let check = LocalPatternCheck {
        edit: edit("src/lib.rs", IntentOperation::Modify),
        pattern: consistency::LocalPattern::RustImportForm {
            module_context: vec![],
            proposed: consistency::RustImportForm::Crate,
        },
    };
    for (imports, expected) in [
        ("use crate::a; use self::b;\nuse crate::c;", Unavailable),
        ("use crate::a;", InsufficientExamples),
        ("use crate::a;\nuse self::b;", ConflictingExamples),
    ] {
        let input = input_with_imports(imports);
        let intent = input
            .bind_intent(std::slice::from_ref(&check.edit))
            .unwrap();
        let bound = input
            .bind_local_pattern_checks(&intent, std::slice::from_ref(&check))
            .unwrap();
        let chain = Chain::capture(
            roles(&input),
            Some(&intent),
            Checks {
                patterns: Some(Ok(&bound)),
                ..Checks::default()
            },
            None,
        )
        .unwrap();
        let finding =
            assert_check_gap(&chain, Source::LocalPatterns, Claim::LocalPatternComparison);
        let mut observations =
            finding
                .evidence
                .iter()
                .filter_map(|id| match id.record().observation() {
                    Observation::LocalPatternReview { observation, .. } => Some(observation),
                    _ => None,
                });
        assert!(
            observations
                .clone()
                .any(|o| matches!(o, LocalPatternObservation::Check(c) if c == &check))
        );
        let comparison = observations.find_map(|o| match o {
            LocalPatternObservation::Comparison { check, outcome, .. } => Some((check, *outcome)),
            _ => None,
        });
        assert_eq!(comparison, Some((&check, expected)));
    }
}

#[test]
fn distinct_check_targets_and_patterns_remain_unrelated() {
    use consistency::{LocalPatternOutcome::*, LookupOutcome::*, RustImportForm};
    let input = input_with_imports("use crate::a;\nuse crate::b;");
    let edit = edit("src/lib.rs", IntentOperation::Modify);
    let intent = input.bind_intent(std::slice::from_ref(&edit)).unwrap();
    let targets = ["src/other.rs", "src/anchor.rs"].map(|target| RelationshipCheck {
        edit: edit.clone(),
        kind: RelationshipKind::ModuleDependency,
        target_path: target.into(),
    });
    let forms = [RustImportForm::Crate, RustImportForm::Bare].map(|proposed| LocalPatternCheck {
        edit: edit.clone(),
        pattern: consistency::LocalPattern::RustImportForm {
            module_context: vec![],
            proposed,
        },
    });
    assert!(
        input
            .bind_consistency_checks(&intent, &[targets[0].clone(), targets[0].clone()])
            .is_err()
    );
    assert!(
        input
            .bind_local_pattern_checks(&intent, &[forms[0].clone(), forms[0].clone()])
            .is_err()
    );
    let relationships = input.bind_consistency_checks(&intent, &targets).unwrap();
    let patterns = input.bind_local_pattern_checks(&intent, &forms).unwrap();
    let chain = Chain::capture(
        roles(&input),
        Some(&intent),
        Checks {
            relationships: Some(Ok(&relationships)),
            patterns: Some(Ok(&patterns)),
            ..Checks::default()
        },
        None,
    )
    .unwrap();
    let view = synthesize(Stage::Prepare, &chain).unwrap();
    let analysis = view.analyze().unwrap();
    let relations = analysis.relations();
    let mut answers = 0;
    for e in &view.findings {
        for id in &e.finding.evidence {
            match id.record().observation() {
                Observation::RelationshipReview {
                    observation: RelationshipObservation::Lookup { check, outcome, .. },
                    ..
                } => {
                    let key = e.keys.relationship.unwrap();
                    assert!(!std::ptr::eq(key, check));
                    assert_eq!(key, check);
                    assert_eq!(
                        *outcome,
                        if check == &targets[0] {
                            MatchingObservations
                        } else {
                            NoMatchingRelationship
                        }
                    );
                }
                Observation::LocalPatternReview {
                    observation: LocalPatternObservation::Comparison { check, outcome, .. },
                    ..
                } => {
                    let key = e.keys.pattern.unwrap();
                    assert!(!std::ptr::eq(key, check));
                    assert_eq!(key, check);
                    assert_eq!(
                        *outcome,
                        if check == &forms[0] {
                            MatchesLocalExamples
                        } else {
                            DiffersFromLocalExamples
                        }
                    );
                }
                _ => continue,
            }
            answers += 1;
            // Try a foreign subject and a foreign answer independently on the same edit.
            let other = view
                .findings
                .iter()
                .find(|f| f.citation.role == e.citation.role && f.finding.id != e.finding.id)
                .unwrap();
            let mut wrong = e.finding.clone();
            wrong.id.subject = other.finding.id.subject.clone();
            assert!(matches!(Keys::read(&chain, &wrong), Err(Mismatch)));
            let mut wrong = e.finding.clone();
            let other_answer = other
                .finding
                .evidence
                .iter()
                .find(|ev| {
                    matches!(
                        ev.record().observation(),
                        Observation::RelationshipReview {
                            observation: RelationshipObservation::Lookup { .. },
                            ..
                        } | Observation::LocalPatternReview {
                            observation: LocalPatternObservation::Comparison { .. },
                            ..
                        }
                    )
                })
                .unwrap();
            let index = wrong.evidence.iter().position(|ev| ev == id).unwrap();
            wrong.evidence[index] = other_answer.clone();
            assert!(matches!(Keys::read(&chain, &wrong), Err(Mismatch)));
            assert_eq!(e.finding.support, ClaimSupport::DirectObservation);
            assert_support_is_specific(
                e.citation.role,
                ReviewAction::InspectReferencedLocation,
                e.finding,
            );
            assert!(relations.iter().any(|r| {
                r.kind == Kind::Complementary
                    && r.question == Question::AcceptedEdit
                    && r.right
                        .is_some_and(|c| std::ptr::eq(chain.resolve(c).unwrap(), e.finding))
            }));
        }
    }
    assert_eq!(answers, 4);
    assert!(!matches!(
        analysis.outcome(),
        Outcome::ContradictoryEvidence(_)
    ));
    assert!(
        !relations
            .iter()
            .any(|r| r.kind == Kind::ContradictoryEvidence
                || matches!(r.question, Question::Relationship | Question::LocalPattern))
    );
}

#[test]
fn distinct_patch_locations_do_not_identify_one_plan_location() {
    with_operations(
        &["new.md"],
        &[edit("new.md", IntentOperation::Add)],
        |chain| {
            let view = synthesize(Stage::Contribute, &chain).unwrap();
            let mut rows = view
                .findings
                .into_iter()
                .filter(|e| e.finding.id.claim == Claim::Patch(Patch::UntouchedLocation));
            let mut first = rows.next().unwrap();
            let second = rows.next().unwrap();
            assert_eq!(first.review_question(), Question::PlanLocation);
            assert_eq!(second.review_question(), Question::PlanLocation);
            assert_ne!(first.keys.location, second.keys.location);

            // Probe extraction only. Never insert a mixed row into the sealed report.
            let mut probe = first.finding.clone();
            probe
                .evidence
                .extend(second.finding.evidence.iter().cloned());
            let mut reversed = probe.clone();
            reversed.evidence.reverse();
            for finding in [&probe, &reversed] {
                first.keys = Keys::read(&chain, finding).unwrap();
                assert_eq!(first.review_question(), Question::Finding);
                assert!(!first.shared(&second).unwrap().location);
            }
        },
    );
}

#[test]
fn only_operation_rows_share_the_sealed_operation() {
    check_operation_rows(&["new.md"]);
}

#[test]
fn lookup_retains_earlier_and_later_operations_without_identifying_either() {
    check_operation_rows(&["new.md", "other.md"]);
}

fn with_operations(paths: &[&str], edits: &[StatedEdit], check: impl FnOnce(Chain<'_>)) {
    let (root, workspace) = workspace::tests::patch_fixture_with(&mut discovery(), |d| {
        PlanInput::generate_with_assessments(d, 1, true).unwrap()
    });
    {
        let input = workspace.patch_input().unwrap();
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
        let intent = input.bind_intent(edits).unwrap();
        let proposal = PatchProposal::new(
            paths
                .iter()
                .map(|path| FilePatch {
                    path: (*path).into(),
                    operation: PatchOperation::Create {
                        content: "new".into(),
                    },
                })
                .collect(),
        );
        let (_, review) =
            ValidatedReview::validate(&workspace, &context, &proposal, Some(&intent)).unwrap();
        let chain = Chain::capture(
            roles(input),
            Some(&intent),
            Checks::default(),
            Some((&review, review.inputs().unwrap().0)),
        )
        .unwrap();
        check(chain);
    }
    drop(workspace);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn contribute_distinguishes_incomplete_checks_from_missing_assessments() {
    let statement = edit("other.rs", IntentOperation::Modify);
    with_operations(&["new.md"], std::slice::from_ref(&statement), |original| {
        let input = original.input;
        let intent = original.intent.unwrap();
        let review = original.review.unwrap();
        let relationships = input
            .bind_consistency_checks(
                intent,
                &[RelationshipCheck {
                    edit: statement.clone(),
                    kind: RelationshipKind::ModuleDependency,
                    target_path: "src/lib.rs".into(),
                }],
            )
            .unwrap();
        let patterns = input
            .bind_local_pattern_checks(
                intent,
                &[LocalPatternCheck {
                    edit: statement.clone(),
                    pattern: consistency::LocalPattern::RustImportForm {
                        module_context: vec![],
                        proposed: consistency::RustImportForm::Crate,
                    },
                }],
            )
            .unwrap();
        let chain = Chain::capture(
            roles(input),
            Some(intent),
            Checks {
                relationships: Some(Ok(&relationships)),
                patterns: Some(Ok(&patterns)),
                cargo: None,
            },
            Some((review, review.inputs().unwrap().0)),
        )
        .unwrap();
        let text = advisory::render_contribution(&chain);
        for role in ["Intent", "Relationships", "LocalPatterns"] {
            assert!(
                text.contains(&format!("{role}: available (1 finding)")),
                "{text}"
            );
            assert!(
                text.contains(&format!("Insufficient evidence for finding: {role}/F1")),
                "{text}"
            );
        }
        assert!(text.contains("Cargo: not requested."));
    });
}

fn check_operation_rows(paths: &[&str]) {
    let edits = [
        edit("new.md", IntentOperation::Add),
        edit("new.md", IntentOperation::Delete),
        edit("src/lib.rs", IntentOperation::Modify),
    ];
    with_operations(paths, &edits, |chain| {
        for stage in [Stage::Plan, Stage::Prepare] {
            let view = synthesize(stage, &chain).unwrap();
            assert!(
                view.findings
                    .iter()
                    .all(|e| e.citation.role != Source::PatchCorrespondence)
            );
            assert!(
                view.advice
                    .iter()
                    .all(|a| a.source != Source::PatchCorrespondence)
            );
        }
        let view = synthesize(Stage::Contribute, &chain).unwrap();
        assert!(std::ptr::eq(view.required, &chain.correspondence));
        let eligible = view.eligible_advice().unwrap();
        assert!(eligible.iter().any(|a| a.source == Source::Intent
            && a.recommendation.action == ReviewAction::InvestigatePlanJustification));
        let reconcile = ReviewAction::Patch(patch::correspondence::Review::ReconcileOperationKinds);
        let advice = eligible
            .iter()
            .find(|a| {
                a.source == Source::PatchCorrespondence && a.recommendation.action == reconcile
            })
            .unwrap();
        let direct = entry(&view, Claim::Patch(Patch::Direct));
        let mismatch = entry(&view, Claim::Patch(Patch::KindMismatch));
        assert!(std::ptr::eq(view.primary().unwrap().unwrap(), advice));
        assert_eq!(advice.priority, Priority::OperationConflict);
        assert!(eligible.iter().any(|a| a.priority == Priority::Untouched
            && a.recommendation.findings[0].claim == Claim::Patch(Patch::UnmatchedIntent)));
        assert_support_is_specific(Source::PatchCorrespondence, reconcile, mismatch.finding);
        assert!(!Source::PatchCorrespondence.supports(reconcile, direct.finding));
        let [index] = advice.citations[..] else {
            panic!("expected one mismatch")
        };
        assert!(std::ptr::eq(&view.findings[index], mismatch));
        let unmatched = entry(&view, Claim::Patch(Patch::UnmatchedIntent));
        let shared = direct.shared(mismatch).unwrap();
        assert!(shared.operation && !shared.accepted_edit);
        assert!(!direct.shared(unmatched).unwrap().operation);
        let cited: Vec<_> = unmatched
            .finding
            .evidence
            .iter()
            .filter_map(|id| match id.record().observation() {
                Observation::PatchOperation(op) => Some(op.path()),
                _ => None,
            })
            .collect();
        assert_eq!(cited, paths);
        assert_eq!(unmatched.keys.operations.count_ones() as usize, paths.len());
        assert_eq!(unmatched.specific_operations(), 0);
        assert_eq!(direct.keys.operations, 1);
        assert_eq!(unmatched.keys.operations & direct.keys.operations, 1);
        if paths.len() == 2 {
            let later = view
                .findings
                .iter()
                .find(|e| {
                    e.citation.role == Source::PatchCorrespondence
                        && e.finding.id.subject == paths[1]
                })
                .unwrap();
            assert_eq!(later.specific_operations(), 2);
            assert_eq!(unmatched.keys.operations & later.keys.operations, 2);
            assert!(!direct.shared(later).unwrap().operation);
            assert!(!later.shared(unmatched).unwrap().operation);
        }
        let stated = entry(&view, Claim::IntentPathCorrespondence);
        let shared = stated.shared(unmatched).unwrap();
        assert!(shared.location && shared.accepted_edit);
        assert!(!direct.shared(stated).unwrap().accepted_edit);
    });
}

#[test]
fn a_single_edit_has_one_sealed_operation_answer() {
    for (operation, answer) in [
        (IntentOperation::Add, Patch::Direct),
        (IntentOperation::Delete, Patch::KindMismatch),
    ] {
        let edit = edit("new.md", operation);
        with_operations(&["new.md"], std::slice::from_ref(&edit), |chain| {
            let view = synthesize(Stage::Contribute, &chain).unwrap();
            let analysis = view.analyze().unwrap();
            let relations = analysis.relations();
            let patch = entry(&view, Claim::Patch(answer));
            match (answer, analysis.outcome()) {
                // Agreement about the edit leaves the missing justification open.
                (Patch::Direct, Outcome::InsufficientEvidence) => {}
                (Patch::KindMismatch, Outcome::ContradictoryEvidence(reason)) => {
                    assert_eq!(reason.kind, Kind::ConflictingRequirements);
                    assert!(std::ptr::eq(reason.left, &patch.citation));
                    assert!(reason.right.is_none());
                }
                _ => panic!("unexpected outcome for {answer:?}"),
            }
            let pair = relations
                .iter()
                .find(|r| {
                    r.question == Question::AcceptedEdit
                        && r.right.is_some_and(|c| std::ptr::eq(c, &patch.citation))
                })
                .unwrap();
            assert_eq!(pair.question, Question::AcceptedEdit);
            assert_eq!(pair.left.role, Source::Intent);
            let Assessment::Available(report) = &chain.intent_report else {
                panic!("expected an available Intent assessment");
            };
            let [expected] = report.findings() else {
                panic!("expected one finding for the single accepted edit");
            };
            let original = chain.resolve(pair.left).unwrap();
            assert!(std::ptr::eq(original, expected));
            assert_eq!(original.id.claim, Claim::IntentAlignmentToInvestigate);
            assert!(original.evidence.iter().any(|id| matches!(
                id.record().observation(),
                Observation::StatedEdit { edit: stated, .. } if stated == &edit
            )));
            let right = pair.right.unwrap();
            assert_eq!(right.role, Source::PatchCorrespondence);
            assert!(std::ptr::eq(chain.resolve(right).unwrap(), patch.finding));
            assert_eq!(
                pair.kind,
                if answer == Patch::Direct {
                    Kind::Agreement
                } else {
                    Kind::Complementary
                }
            );
            assert_eq!(
                relations
                    .iter()
                    .filter(|r| r.kind == Kind::ConflictingRequirements)
                    .count(),
                usize::from(answer == Patch::KindMismatch)
            );
            assert!(
                !relations
                    .iter()
                    .any(|r| r.kind == Kind::ContradictoryEvidence)
            );
        });
    }
}

#[test]
fn mixed_requirements_retain_both_comparisons_and_reconciliation_advice() {
    let edits = [
        edit("new.md", IntentOperation::Add),
        edit("new.md", IntentOperation::Delete),
        edit("new.md", IntentOperation::Modify),
    ];
    with_operations(&["new.md"], &edits, |chain| {
        let view = synthesize(Stage::Contribute, &chain).unwrap();
        let analysis = view.analyze().unwrap();
        let relations = analysis.relations();
        let conflicts: Vec<_> = relations
            .iter()
            .filter(|r| r.kind == Kind::ConflictingRequirements)
            .collect();
        assert_eq!(conflicts.len(), 1);
        let conflict = conflicts[0];
        assert_eq!(conflict.question, Question::OperationKind);
        let left = chain.resolve(conflict.left).unwrap();
        let right = chain.resolve(conflict.right.unwrap()).unwrap();
        let Outcome::ContradictoryEvidence(reason) = analysis.outcome() else {
            panic!("reconciliation must leave the operation conflict open");
        };
        assert_eq!(reason.kind, Kind::ConflictingRequirements);
        assert_eq!(reason.question, Question::OperationKind);
        assert!(std::ptr::eq(reason.left, conflict.left));
        assert!(std::ptr::eq(reason.right.unwrap(), conflict.right.unwrap()));
        let primary = view.primary().unwrap().unwrap();
        assert_eq!(primary.priority, Priority::OperationConflict);
        assert_eq!(
            view.findings[primary.citations[0]].review_question(),
            Question::OperationKind
        );
        // Reconciliation always ranks first. Exercise the same outcome logic on
        // the admitted inspection without changing selection or the sealed row.
        let inspection = view
            .advice
            .iter()
            .find(|a| {
                a.recommendation.action
                    == ReviewAction::Patch(
                        patch::correspondence::Review::InspectEditAgainstStatement,
                    )
            })
            .unwrap();
        let [i] = inspection.citations[..] else {
            panic!("expected one direct row")
        };
        assert!(std::ptr::eq(&view.findings[i].citation, reason.left));
        assert_eq!(view.findings[i].review_question(), Question::AcceptedEdit);
        assert!(matches!(
            bounds::Analysis::for_inspection(&view, i)
                .unwrap()
                .outcome(),
            Outcome::PrioritizedNextAction
        ));
        assert!(relations.iter().any(|r| {
            r.question == Question::AcceptedEdit
                && r.kind == Kind::Complementary
                && r.right
                    .is_some_and(|side| std::ptr::eq(side, reason.right.unwrap()))
        }));
        for side in [reason.left, reason.right.unwrap()] {
            assert_eq!(side.role, Source::PatchCorrespondence);
            assert!(view.advice.iter().any(|a| {
                a.source == side.role
                    && a.citations
                        .iter()
                        .any(|&i| std::ptr::eq(&view.findings[i].citation, side))
            }));
        }
        assert!(
            relations
                .iter()
                .any(|r| r.kind == Kind::InsufficientEvidence && r.left.role == Source::Intent)
        );
        assert_eq!(left.id.claim, Claim::Patch(Patch::Direct));
        assert_eq!(right.id.claim, Claim::Patch(Patch::KindMismatch));
        let statements: Vec<_> = [left, right]
            .into_iter()
            .flat_map(|f| &f.evidence)
            .filter_map(|id| match id.record().observation() {
                Observation::PatchComparison(row) => Some(row.edits()),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(statements.len(), edits.len());
        assert!(edits.iter().all(|edit| statements.contains(&edit)));
        assert!(
            !relations
                .iter()
                .any(|r| r.kind == Kind::ContradictoryEvidence)
        );
        assert!(view.advice.iter().any(|a| a.recommendation.action
            == ReviewAction::Patch(patch::correspondence::Review::ReconcileOperationKinds)));
        assert!(
            relations
                .iter()
                .any(|r| r.question == Question::AcceptedEdit && r.kind == Kind::Agreement)
        );
    });
}

#[test]
fn mismatches_on_other_operations_do_not_consume_a_direct_match() {
    let edits = [
        edit("a.md", IntentOperation::Add),
        edit("b.md", IntentOperation::Delete),
        edit("c.md", IntentOperation::Modify),
    ];
    let check = |chain: Chain<'_>| {
        let view = synthesize(Stage::Contribute, &chain).unwrap();
        let analysis = view.analyze().unwrap();
        let Outcome::ContradictoryEvidence(reason) = analysis.outcome() else {
            panic!("expected unresolved requirements");
        };
        assert_eq!(reason.kind, Kind::ConflictingRequirements);
        assert_eq!(reason.left.id.subject, "b.md");
        let primary = view.primary().unwrap().unwrap();
        assert_eq!(
            primary.recommendation.findings,
            std::slice::from_ref(reason.left.id)
        );
        let relations = analysis.relations();
        let conflicts: Vec<_> = relations
            .iter()
            .filter(|r| r.kind == Kind::ConflictingRequirements)
            .map(|r| {
                assert!(r.right.is_none());
                assert_eq!(r.left.id.claim, Claim::Patch(Patch::KindMismatch));
                r.left.id.subject.as_str()
            })
            .collect();
        assert_eq!(conflicts, ["b.md", "c.md"]);
        assert!(
            !relations
                .iter()
                .any(|r| r.kind == Kind::ContradictoryEvidence)
        );
        assert!(relations.iter().any(|r| {
            r.kind == Kind::Agreement
                && r.right
                    .is_some_and(|c| c.id.claim == Claim::Patch(Patch::Direct))
        }));
    };
    with_operations(&["c.md", "b.md", "a.md"], &edits, check);
    with_operations(&["a.md", "b.md", "c.md"], &edits, check);
}

#[test]
fn an_unrelated_intent_gap_survives_label_priority() {
    for label in [false, true] {
        let mut d = discovery();
        d.opportunities[0].structural_evidence.clear();
        d.opportunities[0].matches.clear();
        if label {
            d.opportunities[0].issue.labels.push("duplicate".into());
        }
        let input = PlanInput::generate_with_assessments(&d, 1, true).unwrap();
        let intent = input
            .bind_intent(&[edit("unrelated.md", IntentOperation::Add)])
            .unwrap();
        let chain = Chain::capture(roles(&input), Some(&intent), Checks::default(), None).unwrap();
        let view = synthesize(Stage::Plan, &chain).unwrap();
        let analysis = view.analyze().unwrap();
        let primary = view.primary().unwrap().unwrap();
        if label {
            assert_eq!(
                primary.recommendation.action,
                ReviewAction::VerifyCanonicalIssue
            );
            let partial = Analysis::run(&view, 0, 1).unwrap();
            assert!(!partial.coverage.complete());
            assert!(matches!(partial.outcome(), Outcome::PrioritizedNextAction));
            assert!(matches!(analysis.outcome(), Outcome::PrioritizedNextAction));
        } else {
            assert_eq!(primary.source, Source::Intent);
            assert!(matches!(analysis.outcome(), Outcome::InsufficientEvidence));
        }
        let gap = analysis
            .relations()
            .iter()
            .find(|r| r.kind == Kind::InsufficientEvidence)
            .unwrap();
        assert_eq!(gap.question, Question::Finding);
        assert_eq!(gap.left.role, Source::Intent);
        assert_eq!(
            chain.resolve(gap.left).unwrap().id.claim,
            Claim::IntentAlignmentToInvestigate
        );
    }
}

#[test]
fn unsupported_intent_is_scoped_and_does_not_erase_an_exact_reference() {
    let input = PlanInput::generate_with_assessments(&discovery(), 1, true).unwrap();
    let intent = input
        .bind_intent(&[edit("unrelated.md", IntentOperation::Add)])
        .unwrap();
    let chain = Chain::capture(roles(&input), Some(&intent), Checks::default(), None).unwrap();
    let view = synthesize(Stage::Plan, &chain).unwrap();
    let analysis = view.analyze().unwrap();
    let relations = analysis.relations();
    assert!(
        relations
            .iter()
            .any(|r| r.kind == Kind::InsufficientEvidence
                && r.left.id.claim == Claim::IntentAlignmentToInvestigate
                && r.right.is_none())
    );
    assert!(
        relations
            .iter()
            .any(|r| r.kind == Kind::Agreement && r.question == Question::IssueReference)
    );
    assert!(
        !relations
            .iter()
            .any(|r| r.kind == Kind::ContradictoryEvidence)
    );
}
