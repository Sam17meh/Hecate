use super::*;
use crate::agent::{
    patch::{FilePatch, PatchOperation, PatchProposal},
    session::{ContributionContext, ContributionPlanReference, PlanReviewStatus},
};
use crate::analysis::structural::RelationshipKind;
use crate::application::verified_git as git;
use crate::intelligence::plan::tests::discovery;
use crate::workspace;
use intent::{IntentOperation, StatedEdit};

fn roles(input: &PlanInput) -> [(Role, &PlanInput); 2] {
    [(Role::Opportunity, input), (Role::BasePlan, input)]
}

fn edit() -> StatedEdit {
    StatedEdit {
        path: "src/lib.rs".into(),
        operation: IntentOperation::Modify,
        description: None,
    }
}

fn available(source: &Assessment) -> &IntelligenceReport {
    let Assessment::Available(report) = source else {
        panic!("expected a report, got {source:?}");
    };
    report
}

fn rejected(result: Result<Chain<'_>, AssemblyError>) {
    assert!(matches!(result, Err(Mismatch)));
}

#[test]
fn generation_and_acceptance_are_required_even_for_equal_inputs_and_edits() {
    let d = discovery();
    let input = PlanInput::generate_with_review_context(&d, 1, true).unwrap();
    let other = PlanInput::generate_with_review_context(&d, 1, true).unwrap();
    assert_eq!(input.original_binding(), other.original_binding());
    let intent = input.bind_intent(&[edit()]).unwrap();
    let foreign = other.bind_intent(&[edit()]).unwrap();
    rejected(Chain::capture(
        roles(&input),
        Some(&foreign),
        Checks::default(),
        None,
    ));
    rejected(Chain::capture(
        [(Role::BasePlan, &other), (Role::Opportunity, &input)],
        Some(&intent),
        Checks::default(),
        None,
    ));
    for standalone in [
        PlanInput::generate(&d, 1).unwrap(),
        PlanInput::from_stored(&encode_plan(&input.plan).unwrap(), Some(&input.binding)).unwrap(),
    ] {
        let accepted = standalone.bind_intent(&[edit()]).unwrap();
        rejected(Chain::capture(
            roles(&standalone),
            Some(&accepted),
            Checks::default(),
            None,
        ));
    }
    let again = input.bind_intent(&[edit()]).unwrap();
    let relationships = input.bind_consistency_checks(&again, &[]).unwrap();
    let patterns = input.bind_local_pattern_checks(&again, &[]).unwrap();
    let cargo = input
        .capture_cargo(
            &again,
            Err(git::Error::Unavailable),
            "Cargo.toml",
            &[cargo::CargoCheck {
                edit: edit(),
                dependency: "serde".into(),
            }],
        )
        .unwrap();
    for checks in [
        Checks {
            relationships: Some(Ok(&relationships)),
            ..Checks::default()
        },
        Checks {
            patterns: Some(Ok(&patterns)),
            ..Checks::default()
        },
        Checks {
            cargo: Some(Ok(&cargo)),
            ..Checks::default()
        },
    ] {
        rejected(Chain::capture(roles(&input), Some(&intent), checks, None));
    }
    let empty = Chain::capture(
        roles(&input),
        Some(&again),
        Checks {
            relationships: Some(Ok(&relationships)),
            patterns: Some(Ok(&patterns)),
            cargo: Some(Ok(&cargo)),
        },
        None,
    )
    .unwrap();
    for source in [&empty.relationships, &empty.patterns] {
        assert!(available(source).findings().is_empty());
    }
    assert_eq!(available(&empty.cargo).findings().len(), 2);
    assert!(
        available(&empty.cargo)
            .findings()
            .iter()
            .all(|f| f.support == ClaimSupport::Insufficient)
    );
}

#[test]
fn sealed_checks_survive_capture_teardown_and_citations_are_assembly_local() {
    let snapshot = git::Snapshot::cargo_fixture(&[
        (
            "Cargo.toml",
            Some("[package]\nname='app'\nversion='1.0.0'\n[dependencies]\nserde='1'\n"),
        ),
        ("Cargo.lock", None),
    ]);
    let mut d = discovery();
    d.github_repository = snapshot.repository().clone();
    d.opportunities[0].issue.url = format!("{}/issues/1", d.github_repository.url);
    let input = PlanInput::generate_with_review_context(&d, 1, true).unwrap();
    drop(d);
    let intent = input.bind_intent(&[edit()]).unwrap();
    let relationships = input
        .bind_consistency_checks(
            &intent,
            &[consistency::RelationshipCheck {
                edit: edit(),
                kind: RelationshipKind::ModuleDependency,
                target_path: "src/a.rs".into(),
            }],
        )
        .unwrap();
    let patterns = input
        .bind_local_pattern_checks(
            &intent,
            &[consistency::LocalPatternCheck {
                edit: edit(),
                pattern: consistency::LocalPattern::RustImportForm {
                    module_context: vec![],
                    proposed: consistency::RustImportForm::Crate,
                },
            }],
        )
        .unwrap();
    let cargo = input
        .capture_cargo(
            &intent,
            Ok(snapshot),
            "Cargo.toml",
            &[cargo::CargoCheck {
                edit: edit(),
                dependency: "serde".into(),
            }],
        )
        .unwrap();
    let checks = || Checks {
        relationships: Some(Ok(&relationships)),
        patterns: Some(Ok(&patterns)),
        cargo: Some(Ok(&cargo)),
    };
    let first = Chain::capture(roles(&input), Some(&intent), checks(), None).unwrap();
    let mut reversed = roles(&input);
    reversed.reverse();
    let second = Chain::capture(reversed, Some(&intent), checks(), None).unwrap();
    assert_eq!(first.sources(), second.sources());
    assert_eq!(
        available(&first.intent_report),
        &intent::evaluate_intent(&input, &intent).unwrap()
    );
    assert_eq!(
        available(&first.relationships),
        &consistency::evaluate_consistency(&input, &intent, &relationships).unwrap()
    );
    assert_eq!(
        available(&first.patterns),
        &consistency::evaluate_local_patterns(&input, &intent, &patterns).unwrap()
    );
    assert_eq!(
        available(&first.cargo),
        &cargo::evaluate_cargo(&input, &intent, &cargo).unwrap()
    );
    assert!(
        available(&first.cargo)
            .findings()
            .iter()
            .any(|f| !f.uncertainties.is_empty())
    );
    for (role, source) in first.sources() {
        if role == Source::PatchCorrespondence {
            assert_eq!(*source, Assessment::NotRequested);
            continue;
        }
        let report = available(source);
        assert!(!report.findings().is_empty());
        let citations: Vec<_> = first.findings().filter(|c| c.role == role).collect();
        assert_eq!(citations.len(), report.findings().len());
        for (citation, expected) in citations.into_iter().zip(report.findings()) {
            assert!(std::ptr::eq(first.resolve(&citation).unwrap(), expected));
            assert!(second.resolve(&citation).is_none());
            let wrong_role = if role == Source::Intent {
                Source::Relationships
            } else {
                Source::Intent
            };
            assert!(
                first
                    .resolve(&Citation {
                        role: wrong_role,
                        ..citation
                    })
                    .is_none()
            );
            assert!(
                expected
                    .evidence
                    .iter()
                    .all(|id| report.evidence().contains(id))
            );
        }
    }
}

#[test]
fn validated_review_retains_exact_patch_plan_and_optional_acceptance() {
    let mut d = discovery();
    let (root, workspace) = workspace::tests::patch_fixture_with(&mut d, |d| {
        PlanInput::generate_with_review_context(d, 1, true).unwrap()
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
        let proposal = PatchProposal::new(vec![FilePatch {
            path: "new.md".into(),
            operation: PatchOperation::Create {
                content: "new".into(),
            },
        }]);
        let intent = input.bind_intent(&[edit()]).unwrap();
        let again = input.bind_intent(&[edit()]).unwrap();
        assert!(!intent.acceptance().same_instance(&again.acceptance()));
        let validate = |accepted| {
            ValidatedReview::validate(&workspace, &context, &proposal, accepted)
                .unwrap()
                .1
        };
        let review = validate(Some(&intent));
        review.with_contribution_advisory(|view, detail| {
            let view = view.unwrap();
            assert!(view.is_contribute());
            let (_, source) = view
                .sources()
                .into_iter()
                .find(|(role, _)| *role == Source::PatchCorrespondence)
                .unwrap();
            assert!(std::ptr::eq(available(source), detail.unwrap()));
        });
        let repeated = validate(Some(&intent));
        let other_intent = validate(Some(&again));
        let absent = validate(None);
        let patch = review.inputs().unwrap().0;
        let other_patch = repeated.inputs().unwrap().0;
        assert_eq!(patch.patch_sha256(), other_patch.patch_sha256());
        assert!(!std::ptr::eq(patch, other_patch));
        rejected(Chain::capture(
            roles(input),
            Some(&intent),
            Checks::default(),
            Some((&review, other_patch)),
        ));
        rejected(Chain::capture(
            roles(input),
            Some(&intent),
            Checks::default(),
            Some((&other_intent, other_intent.inputs().unwrap().0)),
        ));
        rejected(Chain::capture(
            roles(input),
            None,
            Checks::default(),
            Some((&review, patch)),
        ));
        let validation = Some((&absent, absent.inputs().unwrap().0));
        rejected(Chain::capture(
            roles(input),
            Some(&intent),
            Checks::default(),
            validation,
        ));
        let other = PlanInput::generate_with_review_context(&d, 1, true).unwrap();
        assert_eq!(other.binding, input.binding);
        rejected(Chain::capture(
            roles(&other),
            None,
            Checks::default(),
            validation,
        ));
        let no_intent = Chain::capture(roles(input), None, Checks::default(), validation).unwrap();
        assert_eq!(no_intent.intent_report, Assessment::NotRequested);
        assert_eq!(
            available(&no_intent.correspondence),
            &patch::correspondence::evaluate(&absent).unwrap()
        );
        let skipped = Chain::capture(
            roles(input),
            Some(&intent),
            Checks::default(),
            Some((&review, patch)),
        )
        .unwrap();
        for source in [&skipped.relationships, &skipped.patterns, &skipped.cargo] {
            assert_eq!(*source, Assessment::NotRequested);
        }
        let failed = Chain::capture(
            roles(input),
            Some(&intent),
            Checks {
                relationships: Some(Err("relationship checks unavailable")),
                patterns: Some(Err("pattern checks unavailable")),
                cargo: Some(Err("capture unavailable")),
            },
            Some((&review, patch)),
        )
        .unwrap();
        for source in [&failed.relationships, &failed.patterns, &failed.cargo] {
            assert!(matches!(source, Assessment::Unavailable(_)));
        }
        assert!(std::ptr::eq(failed.input, input));
        assert!(std::ptr::eq(failed.intent.unwrap(), &intent));
        assert!(std::ptr::eq(
            failed.review.unwrap().inputs().unwrap().0,
            patch
        ));
        assert!(std::ptr::eq(
            available(&failed.pair.base_plan),
            available(&skipped.pair.base_plan)
        ));
        assert_eq!(failed.correspondence, skipped.correspondence);
        let skipped_text = advisory::render_contribution(&skipped);
        let mut reversed = roles(input);
        reversed.reverse();
        let reordered = Chain::capture(
            reversed,
            Some(&intent),
            Checks::default(),
            Some((&repeated, other_patch)),
        )
        .unwrap();
        assert_eq!(skipped_text, advisory::render_contribution(&reordered));
        let failed_text = advisory::render_contribution(&failed);
        assert_eq!(skipped_text.lines().next(), failed_text.lines().next());
        assert!(failed_text.contains("PatchCorrespondence: available"));
        for role in ["Relationships", "LocalPatterns", "Cargo"] {
            assert!(skipped_text.contains(&format!("{role}: not requested.")));
            assert!(failed_text.contains(&format!("{role}: unavailable.")));
        }
        assert!(!failed_text.contains("capture unavailable"));
        assert_eq!(
            available(&failed.correspondence),
            &patch::correspondence::evaluate(&review).unwrap()
        );
        let citation = failed
            .findings()
            .find(|c| c.role == Source::PatchCorrespondence)
            .unwrap();
        assert!(failed.resolve(&citation).is_some());
        assert!(skipped.resolve(&citation).is_none());

        let relationships = input.bind_consistency_checks(&intent, &[]).unwrap();
        let patterns = input.bind_local_pattern_checks(&intent, &[]).unwrap();
        let cargo = input
            .capture_cargo(
                &intent,
                Err(git::Error::Unavailable),
                "Cargo.toml",
                &[cargo::CargoCheck {
                    edit: edit(),
                    dependency: "serde".into(),
                }],
            )
            .unwrap();
        let complete = Chain::capture(
            roles(input),
            Some(&intent),
            Checks {
                relationships: Some(Ok(&relationships)),
                patterns: Some(Ok(&patterns)),
                cargo: Some(Ok(&cargo)),
            },
            Some((&review, patch)),
        )
        .unwrap();
        assert!(
            complete
                .sources()
                .iter()
                .all(|(_, s)| matches!(s, Assessment::Available(_)))
        );
        assert_eq!(complete.correspondence, skipped.correspondence);
        let text = advisory::render_contribution(&complete);
        for role in ["Relationships", "LocalPatterns"] {
            assert!(
                text.contains(&format!("{role}: available (0 findings)")),
                "{text}"
            );
        }
        assert!(text.contains("Cargo: available (2 findings)"), "{text}");
        assert!(
            text.contains("Insufficient evidence for finding: Cargo/F"),
            "{text}"
        );

        let empty = input.bind_intent(&[]).unwrap();
        let review = validate(Some(&empty));
        review.with_contribution_advisory(|view, _| {
            let text = crate::cli::advisory::summary(view.unwrap());
            assert!(text.contains("Intent: available (0 findings)"), "{text}");
        });
    }
    drop(workspace);
    std::fs::remove_dir_all(root).unwrap();
}
