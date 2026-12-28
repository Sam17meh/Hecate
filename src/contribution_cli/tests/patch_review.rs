use super::*;
use crate::intelligence::patch::correspondence::EVALUATIONS;
use crate::intelligence::plan::{
    intent::{IntentOperation::*, StatedEdit},
    tests::discovery,
};
use crate::workspace::tests::{patch_fixture, patch_fixture_with};

fn prepared(truncated: bool) -> Fixture {
    prepare_review(truncated, true)
}

fn prepare_review(truncated: bool, with_assessments: bool) -> Fixture {
    let mut report = discovery();
    let opportunity = &mut report.opportunities[0];
    opportunity.structural_evidence.clear();
    opportunity.structural_evidence_truncated = truncated;
    let mut location = opportunity.matches[0].clone();
    location.file = "widget.rs".into();
    opportunity.matches = vec![location];
    report
        .analysis
        .repository
        .source_files
        .push("widget_test.rs".into());
    let (root, prepared) = if with_assessments {
        patch_fixture_with(&mut report, |d| {
            crate::intelligence::plan::PlanReview::generate(d, 1)
                .unwrap()
                .into_patch_input()
                .1
                .unwrap()
        })
    } else {
        patch_fixture(&mut report)
    };
    let plan = prepared.patch_input().unwrap().generated_plan().unwrap();
    let context = ContributionContext {
        repository_url: plan.repository_url.clone(),
        issue_number: plan.issue_number,
        issue_title: plan.issue_title.clone(),
        plan: ContributionPlanReference {
            artifact_id: ".hecate/plan-v1.json".into(),
            repository_url: plan.repository_url.clone(),
            issue_number: plan.issue_number,
            schema_version: crate::workspace::PLAN_SCHEMA_VERSION,
            review_status: PlanReviewStatus::Approved,
        },
    };
    Fixture {
        source: root.clone(),
        root,
        prepared,
        context,
    }
}

fn create(path: &str) -> FilePatch {
    FilePatch {
        path: path.into(),
        operation: PatchOperation::Create {
            content: "new file\n".into(),
        },
    }
}

#[test]
fn conflict_and_context_precede_complete_diff_and_explicit_approval() {
    let fixture = prepared(false);
    let workspace = &fixture.prepared;
    let input = workspace.patch_input().unwrap();
    let intent = input
        .bind_intent(&[
            StatedEdit {
                path: "new.md".into(),
                operation: Add,
                description: Some("Write a guide".into()),
            },
            StatedEdit {
                path: "new.md".into(),
                operation: Delete,
                description: Some("Remove old guide".into()),
            },
            StatedEdit {
                path: "new.md".into(),
                operation: Unspecified,
                description: Some("Check\nexamples\x1b[31m\u{202e}".into()),
            },
            StatedEdit {
                path: "deferred.rs".into(),
                operation: Modify,
                description: None,
            },
        ])
        .unwrap();
    let target = workspace.checkout_path.join("new.md");
    let transcript = fixture.root.join("review.txt");
    let mut output = File::create(&transcript).unwrap();
    let mut preview = Vec::new();
    let report = validate_approve_apply(
        workspace,
        &fixture.context,
        &PatchProposal::new(vec![create("new.md")]),
        "review",
        Some(&intent),
        true,
        &mut output,
        |patch, validator, session| {
            assert!(!target.exists());
            let shown = fs::read_to_string(&transcript).unwrap();
            assert!(
                shown.find("Review advisory — Unresolved conflict").unwrap()
                    < shown.find("The complete diff follows").unwrap()
            );
            let conflict = shown
                .lines()
                .find(|s| s.contains("Conflicting requirements for operation kind"))
                .expect(&shown);
            assert_eq!(conflict.matches("Patch/F").count(), 2);
            assert!(conflict.contains("Add") && conflict.contains("Delete"));
            assert!(shown.contains("Intent: available"));
            assert!(shown.contains("Operation-kind mismatch"));
            assert!(shown.contains(patch.patch_sha256()));
            let hash = patch.patch_sha256().to_owned();
            let expected = patch.summary().preview.clone();
            let approved = approve_with_io(
                patch,
                validator,
                session,
                true,
                true,
                Cursor::new(format!("approve {hash}\n")),
                &mut preview,
            )?;
            assert!(!target.exists());
            let text = std::str::from_utf8(&preview).unwrap();
            assert!(
                text.find(&expected).unwrap()
                    < text.find(&format!("Type `approve {hash}`")).unwrap()
            );
            Ok(approved)
        },
        apply_approved_patch,
    )
    .unwrap();
    assert_eq!(report.status, ApplicationStatus::AppliedAndVerified);
    assert_eq!(fs::read(target).unwrap(), b"new file\n");
    let output = fs::read_to_string(transcript).unwrap();
    for expected in [
        "PATCH INTELLIGENCE (advisory)",
        "Direct correspondence",
        "Operation-kind mismatch",
        "accepted Add",
        "accepted Delete",
        "Add: Write a guide",
        "Delete: Remove old guide",
        "Context only (Unspecified): Check\\nexamples\\x1b[31m\\u{202e}",
        "Unmatched intent",
        "deferred.rs",
        "Untouched planned location",
        "Untouched candidate",
        "checked the full patch",
        "plan location 0",
        "Plan SHA-256:",
        "Review: Reconcile",
        "The complete diff follows",
    ] {
        assert!(output.contains(expected), "{expected}\n{output}");
    }
    assert!(!output.contains(['\x1b', '\u{202e}']));
    assert!(!output.contains("accepted Unspecified"));
}

fn reject(
    fixture: &Fixture,
    proposal: &PatchProposal,
    intent: Option<&BoundChangeIntent<'_>>,
) -> String {
    let mut output = Vec::new();
    let before = EVALUATIONS.get();
    let result = validate_approve_apply(
        &fixture.prepared,
        &fixture.context,
        proposal,
        "review",
        intent,
        true,
        &mut output,
        |patch, validator, session| {
            let mut preview = Vec::new();
            let expected = patch.summary().preview.clone();
            let prompt = format!("Type `approve {}`", patch.patch_sha256());
            let result = approve_with_io(
                patch,
                validator,
                session,
                true,
                true,
                Cursor::new("approve wrong\n"),
                &mut preview,
            );
            let text = std::str::from_utf8(&preview).unwrap();
            assert!(text.find(&expected).unwrap() < text.find(&prompt).unwrap());
            result
        },
        |_| panic!("application after rejection"),
    );
    assert!(result.unwrap_err().contains("approval was rejected"));
    assert_eq!(EVALUATIONS.get(), before + 1);
    assert!(!fixture.prepared.checkout_path.join("new.md").exists());
    String::from_utf8(output).unwrap()
}

#[test]
fn file_and_generated_proposals_show_the_same_review() {
    use crate::agent::{
        CancellationToken, ExecutionLimits, MockProvider, ModelResponse,
        proposal_generation::generate_patch_proposal,
    };
    let fixture = prepared(false);
    let workspace = &fixture.prepared;
    let proposal = PatchProposal::new(vec![create("new.md"), create("widget.rs")]);
    let path = fixture.root.join("proposal.json");
    let json = serde_json::to_string(&proposal).unwrap();
    fs::write(&path, &json).unwrap();
    let loaded = load_proposal(&path).unwrap();
    let generated = generate_patch_proposal(
        MockProvider::from_responses([ModelResponse::text(json)]),
        workspace,
        &fixture.context,
        workspace.patch_input().unwrap().generated_plan().unwrap(),
        "review",
        ExecutionLimits::default(),
        &CancellationToken::default(),
    )
    .unwrap();
    let text = reject(&fixture, &loaded, None);
    assert!(text.contains("Review advisory —"), "{text}");
    assert!(text.contains("PatchCorrespondence: available"));
    for role in ["Intent", "Relationships", "LocalPatterns", "Cargo"] {
        assert!(text.contains(&format!("{role}: not requested.")), "{text}");
    }
    assert!(text.contains("Planned location"));
    assert_eq!(text, reject(&fixture, &generated.proposal, None));
}

#[test]
fn selected_conflict_keeps_other_operation_conflicts_visible() {
    let fixture = prepared(false);
    let paths = ["new.md", "other.md"];
    let edits: Vec<_> = paths
        .into_iter()
        .flat_map(|path| {
            [Add, Delete].map(|operation| StatedEdit {
                path: path.into(),
                operation,
                description: None,
            })
        })
        .collect();
    let intent = fixture
        .prepared
        .patch_input()
        .unwrap()
        .bind_intent(&edits)
        .unwrap();
    let text = reject(
        &fixture,
        &PatchProposal::new(paths.map(create).to_vec()),
        Some(&intent),
    );
    let summary = text.split_once("Path and kind matches").unwrap().0;
    assert!(summary.chars().count() <= 3_000);
    for path in paths {
        let line = summary
            .lines()
            .find(|line| line.contains("Conflicting requirements") && line.contains(path))
            .expect(summary);
        assert_eq!(line.matches("Patch/F").count(), 2);
        assert_eq!(line.matches(path).count(), 2);
    }
}

#[test]
fn standalone_review_keeps_original_detail_when_assembly_fails() {
    let fixture = prepare_review(false, false);
    let text = reject(
        &fixture,
        &PatchProposal::new(vec![create("widget.rs")]),
        None,
    );
    assert!(text.contains("Combined advisory unavailable"));
    assert!(text.contains("Intent: not requested."));
    assert!(!text.contains("Intent assessment unavailable"));
    assert!(!text.contains("Review advisory —"));
    assert!(text.contains("Planned location"));
    assert!(text.contains("The complete diff follows"));

    let intent = fixture
        .prepared
        .patch_input()
        .unwrap()
        .bind_intent(&[StatedEdit {
            path: "widget.rs".into(),
            operation: Add,
            description: None,
        }])
        .unwrap();
    let text = reject(
        &fixture,
        &PatchProposal::new(vec![create("widget.rs")]),
        Some(&intent),
    );
    assert!(text.contains("Combined advisory unavailable. Accepted intent supplied"));
    assert!(!text.contains("Intent: not requested"));
    assert!(text.contains("Direct correspondence"));
}

#[test]
fn absent_intent_keeps_location_leads_and_outside_scope_advisory() {
    let fixture = prepared(false);
    let proposal = PatchProposal::new(vec![
        create("widget.rs"),
        create("widget_test.rs"),
        create("new.md"),
    ]);
    let output = reject(&fixture, &proposal, None);
    for expected in [
        "no accepted change intent",
        "Planned location",
        "Indirect evidence",
        "Heuristic lead",
        "test relevance is unverified",
        "Outside recorded scope",
        "operation 1 (Create)",
    ] {
        assert!(output.contains(expected), "{expected}\n{output}");
    }
    assert!(!output.contains("Direct correspondence"));
}

#[test]
fn truncated_evidence_cannot_establish_outside_scope() {
    let fixture = prepared(true);
    let output = reject(&fixture, &PatchProposal::new(vec![create("new.md")]), None);
    assert!(output.contains("Unable to assess"));
    assert!(output.contains("discovery evidence was truncated"));
    assert!(!output.contains("Outside recorded scope"));
}

#[test]
fn long_context_is_bounded_without_losing_the_conflict_or_diff_notice() {
    let fixture = prepared(false);
    let mut edits: Vec<_> = (0..63)
        .map(|i| StatedEdit {
            path: "new.md".into(),
            operation: Unspecified,
            description: Some(format!("{i}{}", "x".repeat(480))),
        })
        .collect();
    edits.push(StatedEdit {
        path: "new.md".into(),
        operation: Modify,
        description: None,
    });
    let intent = fixture
        .prepared
        .patch_input()
        .unwrap()
        .bind_intent(&edits)
        .unwrap();
    let output = reject(
        &fixture,
        &PatchProposal::new(vec![create("new.md")]),
        Some(&intent),
    );
    let section = output
        .split_once("PATCH INTELLIGENCE")
        .unwrap()
        .1
        .split_once("The complete diff follows")
        .unwrap()
        .0;
    assert!(section.chars().count() + "PATCH INTELLIGENCE".len() <= 12_000);
    assert!(section.contains("Operation-kind mismatch"));
    assert!(section.contains("[shortened]"));
    assert!(section.contains("Display limit:"));
    assert!(section.contains("descriptions omitted"));
}
