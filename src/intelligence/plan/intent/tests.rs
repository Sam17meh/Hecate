use super::*;
use crate::analysis::analyzer::LanguageId;
use crate::analysis::structural::ParseStatus;
use crate::inspection::LanguageDetection;
use crate::intelligence::plan::tests::{discovery, exact, stored};
use crate::planning::*;

fn edit(path: &str, operation: IntentOperation, desc: Option<&str>) -> StatedEdit {
    StatedEdit {
        path: path.into(),
        operation,
        description: desc.map(str::to_owned),
    }
}

fn review(input: &PlanInput, edits: &[StatedEdit]) -> IntelligenceReport {
    evaluate_intent(input, &input.bind_intent(edits).unwrap()).unwrap()
}

#[test]
fn lexical_paths_and_utf8_limits_are_checked_before_binding() {
    let input = PlanInput::generate(&discovery(), 1).unwrap();
    let bind = |p: &str, op, desc: Option<&str>| input.bind_intent(&[edit(p, op, desc)]).is_ok();
    for path in [
        "", " ", "/a", "C:a", "c:/a", "a\\b", "a//b", "a/", "./a", "a/../b", "a\0b",
    ] {
        assert!(!bind(path, IntentOperation::Add, None), "{path:?}");
    }
    assert!(bind(
        &"é".repeat(2048),
        IntentOperation::Unspecified,
        Some(&"é".repeat(256))
    ));
    assert!(!bind(&"é".repeat(2049), IntentOperation::Add, None));
    assert!(!bind("a", IntentOperation::Modify, Some(&"é".repeat(257))));
    assert!(!bind("a", IntentOperation::Modify, Some("  ")));
    assert!(!bind("a", IntentOperation::Unspecified, None));
    assert!(review(&input, &[]).findings().is_empty());
}

#[test]
fn each_operation_gets_its_own_finding_with_exact_membership_and_review() {
    use IntentOperation::*;
    let input = PlanInput::generate(&discovery(), 1).unwrap();
    let edits = [
        edit("src/lib.rs", Delete, None),
        edit("src/lib.rs", Modify, Some("one")),
        edit("src/lib.rs", Modify, Some("two")),
        edit("tests/lib.rs", Add, Some("modify src/lib.rs")),
        edit("src/Lib.rs", Delete, None),
    ];
    let report = review(&input, &edits);
    assert_eq!(report.findings.len(), edits.len());
    for f in &report.findings {
        let stated = f
            .evidence
            .iter()
            .find_map(|id| match id.record().observation() {
                Observation::StatedEdit { edit, .. } => Some(edit),
                _ => None,
            })
            .unwrap();
        let inside = stated.path == "src/lib.rs";
        assert!(f.evidence.iter().any(|id| matches!(id.record().observation(),Observation::PlanLocationLookup {path, first_location_index,..} if path == &stated.path && first_location_index.is_some() == inside)));
        assert_eq!(f.id.claim == Claim::IntentPathCorrespondence, inside);
        assert_eq!(f.impact, Impact::Unassessed);
        assert!(f.uncertainties.contains(&Uncertainty::Evidence(
            EvidenceUncertainty::CausalityUnverified
        )));
        assert!(
            report
                .recommendations
                .iter()
                .any(|r| r.findings == [f.id.clone()])
        );
        if inside {
            assert!(f.evidence.iter().any(|id| matches!(id.record().observation(), Observation::RecordedPlanScope {scope,..} if scope.competing.is_some())));
        }
    }
}

#[test]
fn every_statement_survives_limits_and_order_is_canonical() {
    let input = PlanInput::generate(&discovery(), 1).unwrap();
    let mut edits: Vec<_> = (0..64)
        .map(|i| {
            edit(
                "src/lib.rs",
                IntentOperation::Modify,
                Some(&format!("edit {i}")),
            )
        })
        .collect();
    let report = review(&input, &edits);
    edits.reverse();
    assert_eq!(report, review(&input, &edits));
    assert_eq!(report.findings.len(), 64);
    assert!(
        report
            .limitations
            .contains(&Uncertainty::ReportOutputTruncated)
    );
    assert!(report.evidence.len() <= MAX_EVIDENCE);
    assert!(
        report
            .findings
            .iter()
            .flat_map(|f| &f.evidence)
            .all(|id| report.evidence.contains(id))
    );
    edits.push(edits[0].clone());
    assert!(input.bind_intent(&edits).is_err());
    edits.remove(1);
    assert!(input.bind_intent(&edits).is_err());
}

#[test]
fn rejects_other_origins_and_invalid_context_before_assessment() {
    let mut d = discovery();
    let original = PlanInput::generate(&d, 1).unwrap();
    let bound = original.bind_intent(&[]).unwrap();
    d.github_repository.commit = "c".repeat(40);
    let revised = PlanInput::generate(&d, 1).unwrap();
    assert_eq!(original.binding.digest, revised.binding.digest);
    assert!(evaluate_intent(&revised, &bound).is_err());
    d.opportunities[0].issue.body.push_str(" changed");
    d.github_repository.commit = original.binding.subject.revision.clone();
    let mut edited = PlanInput::generate(&d, 1).unwrap();
    assert!(evaluate_intent(&edited, &bound).is_err());
    edited.review.as_mut().unwrap().binding.digest[0] ^= 1;
    assert!(edited.bind_intent(&[]).is_err());
    let mut bytes = encode_plan(&original.plan).unwrap();
    let reconstructed = PlanInput::from_stored(&bytes, Some(&original.binding)).unwrap();
    assert!(evaluate_intent(&reconstructed, &bound).is_err());
    bytes.push(b' ');
    assert!(PlanInput::from_stored(&bytes, Some(&original.binding)).is_err());
    let changed_binding = OriginalPlanBinding::from_original_record(
        Sha256::digest(&bytes).into(),
        original.binding.subject.clone(),
    );
    let changed_bytes = PlanInput::from_stored(&bytes, Some(&changed_binding)).unwrap();
    assert!(evaluate_intent(&changed_bytes, &bound).is_err());
    let stored = review(
        &reconstructed,
        &[edit("src/lib.rs", IntentOperation::Delete, None)],
    );
    assert!(
        stored
            .limitations
            .contains(&Uncertainty::OriginalReviewContextUnavailable)
    );
    assert_eq!(stored.findings[0].id.claim, Claim::IntentPathCorrespondence);
}

#[test]
fn retained_relationship_and_test_evidence_keep_their_specific_uncertainties() {
    let original = PlanInput::generate(&discovery(), 1).unwrap();
    let path = "src/lib.rs";
    let mut plan = original.plan.clone();
    let mut relationship = exact(path);
    relationship.evidence = vec![ChangeEvidence::ExplicitRelationship {
        kind: PlanRelationshipKind::ModuleDependency,
        source_id: "caller".into(),
        target_id: Some("opaque".into()),
        target_declaration_id: None,
        target_candidates: vec![],
        target_path: None,
        resolution: PlanRelationshipResolution::RecordedTarget,
        target_analysis: PlanTargetAnalysis::Unknown,
        details: PlanRelationshipDetails::RustModuleDeclaration {
            module_name: "target".into(),
            module_context: vec![],
        },
    }];
    relationship.support = CandidateSupport::ExplicitRelationshipContext;
    relationship.roles = vec![ChangeCandidateRole::ExplicitRelationshipCandidate];
    relationship.relationship_target_id = Some("opaque".into());
    relationship.uncertainties = vec![PlanUncertainty::TargetAnalysisUnavailable];
    let mut test = exact(path);
    test.evidence = vec![ChangeEvidence::TestPathHeuristic {
        test_path: path.into(),
        related_source_path: path.into(),
    }];
    test.support = CandidateSupport::Heuristic;
    test.uncertainties = vec![PlanUncertainty::TestRelevanceUnverified];
    let mut heuristic = exact(path);
    heuristic.evidence = vec![ChangeEvidence::FilenameHeuristic {
        detail: "lib".into(),
    }];
    heuristic.support = CandidateSupport::Heuristic;
    heuristic.uncertainties = vec![PlanUncertainty::HeuristicEvidence];

    for (row, basis, expected) in [
        (
            relationship,
            ScopeBasis::Relationship,
            EvidenceUncertainty::TargetAnalysisUnavailable,
        ),
        (
            test,
            ScopeBasis::Heuristic,
            EvidenceUncertainty::TestRelevanceUnverified,
        ),
        (
            heuristic,
            ScopeBasis::Heuristic,
            EvidenceUncertainty::HeuristicEvidence,
        ),
    ] {
        plan.change_justifications = vec![row];
        let input = stored(&plan, &original.binding.subject);
        let report = review(&input, &[edit(path, IntentOperation::Modify, None)]);
        let finding = &report.findings()[0];
        assert_eq!(finding.impact, Impact::Unassessed);
        assert_eq!(finding.support, ClaimSupport::Inferred);
        assert_eq!(finding.id.claim, Claim::IntentAlignmentToInvestigate);
        assert!(
            finding
                .uncertainties
                .contains(&Uncertainty::Evidence(expected))
        );
        assert!(
            finding
                .evidence
                .iter()
                .any(|id| matches!(id.record().observation(), Observation::StatedEdit { .. }))
        );
        assert!(finding.evidence.iter().any(|id| matches!(
            id.record().observation(),
            Observation::PlanLocationLookup {
                first_location_index: Some(_),
                ..
            }
        )));
        assert!(finding.evidence.iter().any(|id| matches!(id.record().observation(), Observation::ArtifactScope { scope, .. } if scope.witnesses.contains_key(&basis))));
        assert!(
            report
                .recommendations()
                .iter()
                .all(|r| r.findings == [finding.id.clone()])
        );
    }
}

#[test]
fn retained_partial_parse_and_unsupported_language_remain_visible_on_intent() {
    let mut discovery = discovery();
    let path = "src/lib.rs";
    discovery
        .analysis
        .structural
        .files
        .iter_mut()
        .find(|file| file.path == path)
        .unwrap()
        .parse_status = ParseStatus::Partial;
    discovery
        .analysis
        .repository
        .inventory
        .files
        .iter_mut()
        .find(|file| file.path == path)
        .unwrap()
        .language = LanguageDetection::Detected(LanguageId::Go);
    let input = PlanInput::generate(&discovery, 1).unwrap();
    let report = review(&input, &[edit(path, IntentOperation::Modify, None)]);
    let finding = &report.findings()[0];
    assert_eq!(finding.impact, Impact::Unassessed);
    for expected in [
        EvidenceUncertainty::PartialParse,
        EvidenceUncertainty::UnsupportedLanguage,
    ] {
        assert!(
            finding
                .uncertainties
                .contains(&Uncertainty::Evidence(expected))
        );
    }
    assert!(
        finding
            .evidence
            .iter()
            .any(|id| matches!(id.record().observation(), Observation::StatedEdit { .. }))
    );
    assert!(finding.evidence.iter().any(|id| matches!(
        id.record().observation(),
        Observation::PlanLocationLookup {
            first_location_index: Some(_),
            ..
        }
    )));
    assert!(
        report
            .recommendations()
            .iter()
            .all(|r| r.findings == [finding.id.clone()])
    );
}
