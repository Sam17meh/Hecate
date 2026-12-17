use super::*;
use crate::agent::{
    patch::{FilePatch, PatchOperation, PatchProposal, TextEdit},
    patch_validation::PatchValidator,
    session::{ContributionContext, ContributionPlanReference, PlanReviewStatus},
};
use crate::workspace;

mod review;

fn proposal(content: &str) -> PatchProposal {
    PatchProposal::new(vec![
        FilePatch {
            path: "new.md".into(),
            operation: PatchOperation::Create {
                content: content.into(),
            },
        },
        FilePatch {
            path: "README.md".into(),
            operation: PatchOperation::Replace {
                expected_original_sha256: format!("{:x}", Sha256::digest(b"original source")),
                edits: vec![TextEdit {
                    old_text: "original".into(),
                    new_text: "updated".into(),
                }],
            },
        },
    ])
}

fn fixture() -> (
    crate::application::DiscoveryReport,
    std::path::PathBuf,
    workspace::WorkspaceResult,
    PatchValidator,
) {
    let mut discovery = plan::tests::discovery();
    let (root, prepared) = workspace::tests::patch_fixture(&mut discovery);
    let plan = prepared.patch_input().unwrap().generated_plan().unwrap();
    let validator = PatchValidator::new(
        &prepared,
        &ContributionContext {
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
        },
    )
    .unwrap();
    (discovery, root, prepared, validator)
}

#[test]
fn validated_operations_are_deterministic_and_cannot_be_spliced() {
    let (_, root, prepared, validator) = fixture();
    let input = prepared.patch_input().unwrap();
    let mut proposal_a = proposal("first");
    let patch = validator.validate(&proposal_a).unwrap();
    let evidence = capture(input, &patch).unwrap();
    proposal_a.files.reverse();
    let reordered = validator
        .try_clone()
        .unwrap()
        .validate(&proposal_a)
        .unwrap();
    assert_eq!(evidence, capture(input, &reordered).unwrap());
    assert_eq!(evidence.len(), 2);
    for (id, (path, kind)) in evidence.iter().zip([
        ("README.md", OperationKind::Replace),
        ("new.md", OperationKind::Create),
    ]) {
        let Observation::PatchOperation(op) = id.record().observation() else {
            panic!()
        };
        assert_eq!((op.path(), op.kind), (path, kind));
        assert_eq!(
            op.origin.patch_sha256,
            digest(patch.patch_sha256()).unwrap()
        );
        assert_eq!(&op.origin.plan, input.original_binding());
    }
    let subject = &input.original_binding().subject;
    let report =
        |ids| IntelligenceReport::new(Layer::Patch, subject.clone(), ids, vec![], vec![], vec![]);
    assert!(report(evidence.clone()).is_ok());
    let other = capture(input, &validator.validate(&proposal("second")).unwrap()).unwrap();
    assert_ne!(evidence[0], other[0]);
    assert!(report(vec![evidence[0].clone(), other[1].clone()]).is_err());
    let foreign = EvidenceRecord::identify(
        subject,
        Observation::PlanLocationLookup {
            plan_sha256: [0; 32],
            path: "README.md".into(),
            first_location_index: None,
        },
    )
    .unwrap();
    assert!(report(vec![evidence[0].clone(), foreign]).is_err());
    assert_eq!(
        std::fs::read(prepared.checkout_path.join("README.md")).unwrap(),
        b"original source"
    );
    assert!(!prepared.checkout_path.join("new.md").exists());
    drop((validator, prepared));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn equal_plan_bytes_do_not_authorize_another_issue_snapshot_or_revision() {
    let (mut discovery, root, prepared, validator) = fixture();
    let input = prepared.patch_input().unwrap();
    let patch = validator.validate(&proposal("first")).unwrap();
    let evidence = capture(input, &patch).unwrap();
    let bytes = std::fs::read(&prepared.plan_path).unwrap();
    let stored = PlanInput::from_stored(&bytes, Some(input.original_binding())).unwrap();
    assert!(capture(&stored, &patch).is_err());
    // The interpretation compacts whitespace. The original issue digest preserves it.
    discovery.opportunities[0].issue.body.push(' ');
    let changed = PlanInput::generate(&discovery, 1).unwrap();
    assert_eq!(
        changed.original_binding().digest,
        input.original_binding().digest
    );
    assert!(capture(&changed, &patch).is_err());
    assert!(
        EvidenceRecord::identify(
            &changed.original_binding().subject,
            evidence[0].record().observation().clone()
        )
        .is_err()
    );
    discovery.opportunities[0].issue.body.pop();
    // Comments are serialized into the plan but aren't part of ContributionSubject.
    discovery.opportunities[0].issue.comments += 1;
    let other_plan = PlanInput::generate(&discovery, 1).unwrap();
    assert_eq!(
        other_plan.original_binding().subject,
        input.original_binding().subject
    );
    assert_ne!(
        other_plan.original_binding().digest,
        input.original_binding().digest
    );
    assert!(capture(&other_plan, &patch).is_err());
    discovery.opportunities[0].issue.comments -= 1;
    discovery.github_repository.commit = "b".repeat(40);
    let revised = PlanInput::generate(&discovery, 1).unwrap();
    assert_eq!(
        revised.original_binding().digest,
        input.original_binding().digest
    );
    assert!(capture(&revised, &patch).is_err());
    for substituted in patch.invalid_provenance_for_test() {
        assert!(capture(input, &substituted).is_err());
    }
    drop((validator, prepared));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn clone_preserves_validated_identity_and_rejects_checkout_substitution() {
    let (_, root, prepared, validator) = fixture();
    let input = prepared.patch_input().unwrap();
    let patch = validator.validate(&proposal("first")).unwrap();
    let copy = patch.clone();
    assert_eq!(copy.workspace(), patch.workspace());
    assert_eq!(copy.changes(), patch.changes());
    assert_eq!(copy.patch_sha256(), patch.patch_sha256());
    assert_eq!(copy.origin(), Some(input.original_binding()));
    assert_eq!(copy, patch);
    assert_eq!(
        capture(input, &copy).unwrap(),
        capture(input, &patch).unwrap()
    );

    let foreign = copy.with_foreign_checkout_for_test();
    assert_ne!(foreign.workspace(), patch.workspace());
    assert!(validator.validate_patch_context(&foreign).is_err());
    assert_eq!(copy, patch);
    drop((validator, prepared));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn patch_reports_require_operations_even_with_linked_findings_and_advice() {
    let discovery = plan::tests::discovery();
    let input = PlanInput::generate(&discovery, 1).unwrap();
    let binding = input.original_binding();
    let subject = &binding.subject;
    assert!(
        IntelligenceReport::new(
            Layer::Patch,
            subject.clone(),
            vec![],
            vec![],
            vec![],
            vec![]
        )
        .is_err()
    );
    for (layer, observation, claim) in [
        (
            Layer::Plan,
            Observation::PlanLocationLookup {
                plan_sha256: binding.digest,
                path: "src/lib.rs".into(),
                first_location_index: None,
            },
            Claim::PlanJustificationUnavailable,
        ),
        (
            Layer::Opportunity,
            Observation::IssueLabel {
                label: "duplicate".into(),
            },
            Claim::LabelRecorded,
        ),
    ] {
        let id = EvidenceRecord::identify(subject, observation).unwrap();
        let finding = ContributionFinding {
            id: FindingId {
                claim,
                subject: "review".into(),
            },
            support: ClaimSupport::DirectObservation,
            impact: Impact::Unassessed,
            uncertainties: vec![],
            evidence: vec![id.clone()],
        };
        let advice = Recommendation {
            action: ReviewAction::InspectReferencedLocation,
            findings: vec![finding.id.clone()],
        };
        let report = |layer, findings, advice| {
            IntelligenceReport::new(
                layer,
                subject.clone(),
                vec![id.clone()],
                findings,
                advice,
                vec![],
            )
        };
        assert!(report(Layer::Patch, vec![], vec![]).is_err());
        assert!(report(layer, vec![finding.clone()], vec![advice.clone()]).is_ok());
        assert!(report(Layer::Patch, vec![finding], vec![advice]).is_err());
    }
}

#[test]
fn operation_only_reports_cannot_assert_generic_claims_or_advice() {
    let (_, root, prepared, validator) = fixture();
    let input = prepared.patch_input().unwrap();
    let patch = validator.validate(&proposal("new")).unwrap();
    let operations = capture(input, &patch).unwrap();
    let build = |findings, advice| {
        IntelligenceReport::new(
            Layer::Patch,
            input.original_binding().subject.clone(),
            operations.clone(),
            findings,
            advice,
            vec![],
        )
    };
    assert!(build(vec![], vec![]).is_ok());
    for claim in [
        Claim::IntentPathCorrespondence,
        Claim::PlanPathReferenceRecorded,
        Claim::PlanScopeLead,
        Claim::PathNamed,
    ] {
        let mut finding = ContributionFinding {
            id: FindingId {
                claim,
                subject: "README.md".into(),
            },
            support: ClaimSupport::DirectObservation,
            impact: Impact::Unassessed,
            evidence: vec![operations[0].clone()],
            uncertainties: vec![],
        };
        let advice = Recommendation {
            action: ReviewAction::InspectReferencedLocation,
            findings: vec![finding.id.clone()],
        };
        let error = "patch findings and recommendations require sealed comparisons";
        assert_eq!(build(vec![finding.clone()], vec![]).unwrap_err(), error);
        finding.impact = Impact::CrossFile;
        assert_eq!(build(vec![finding], vec![advice]).unwrap_err(), error);
    }
    drop((validator, prepared));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn genuine_digest_cannot_authenticate_supplemental_observations() {
    let (_, root, prepared, validator) = fixture();
    let input = prepared.patch_input().unwrap();
    let patch = validator.validate(&proposal("first")).unwrap();
    let operations = capture(input, &patch).unwrap();
    let subject = &input.original_binding().subject;
    let plan_sha256 = input.original_binding().digest;
    let path = "README.md".to_owned();
    let scope = plan::scope::RecordedScope {
        witnesses: [(plan::scope::ScopeBasis::Structure, (usize::MAX, 0))].into(),
        parses: Default::default(),
        language: None,
        uncertainties: Default::default(),
        competing: None,
    };
    let report =
        |layer, ids| IntelligenceReport::new(layer, subject.clone(), ids, vec![], vec![], vec![]);
    assert!(report(Layer::Patch, operations.clone()).is_ok());
    for layer in [Layer::Plan, Layer::Opportunity] {
        assert!(report(layer, operations.clone()).is_err());
    }
    for observation in [
        Observation::PlanLocationLookup {
            plan_sha256,
            path: path.clone(),
            first_location_index: Some(usize::MAX),
        },
        Observation::PlanCandidate {
            plan_sha256,
            path: path.clone(),
            candidate_index: usize::MAX,
            citation: PlanCitation::CandidateRow,
            evidence_truncated: false,
        },
        Observation::RecordedPlanScope {
            plan_sha256,
            path: path.clone(),
            scope: scope.clone(),
        },
        Observation::ArtifactScope {
            plan_sha256,
            path: path.clone(),
            scope,
        },
        Observation::PlanJustificationLookup {
            plan_sha256,
            path,
            outcome: PlanLookupOutcome::MissingFromRetainedCandidates,
        },
        Observation::IssueLabel {
            label: "duplicate".into(),
        },
    ] {
        let mut mixed = operations.clone();
        mixed.push(EvidenceRecord::identify(subject, observation).unwrap());
        assert!(report(Layer::Patch, mixed).is_err());
    }
    drop((validator, prepared));
    std::fs::remove_dir_all(root).unwrap();
}
