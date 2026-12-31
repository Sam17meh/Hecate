use super::*;
use crate::intelligence::plan::tests::discovery;
use agent::{MockProvider, ModelResponse, ProviderError, ProviderErrorKind};
use std::fs;
mod activity;

fn investigate(
    report: &application::DiscoveryReport,
    number: u64,
    activity: &Activity,
    choose: impl FnOnce(&str, &[&str], usize) -> Result<Option<usize>, String>,
) -> Result<Option<(PlanReview, bool)>, String> {
    let review = application::guided_review(report, number).map_err(before_preparation)?;
    investigate_review(report, review, activity, choose)
}

fn open() -> Activity {
    Activity {
        state: Some("open".into()),
        ..Default::default()
    }
}

fn description(d: &application::DiscoveryReport, activity: &Activity) -> String {
    let issue = &d.opportunities[0].issue;
    let review = PlanReview::generate(d, issue.number).unwrap();
    render_summary(
        &review,
        activity,
        &readiness::decide(&review, issue, activity),
        None,
    )
}

#[test]
fn decision_is_prominent_and_follows_readiness_at_all_widths() {
    use dialoguer::console::{measure_text_width, strip_ansi_codes};
    for (d, allowed) in [(readiness::credible_fixture(), true), (discovery(), false)] {
        let review = PlanReview::generate(&d, 1).unwrap();
        let activity = open();
        let decision = readiness::decide(&review, &d.opportunities[0].issue, &activity);
        assert_eq!(decision.stop.is_none(), allowed);
        for width in [32, 80, 100, 120] {
            let report = Report::sample(width, true, true);
            let text = render_summary(&review, &activity, &decision, Some(&report));
            let raw = strip_ansi_codes(&text);
            assert!(
                raw.lines().all(|s| measure_text_width(s) < width as usize),
                "{raw}"
            );
            let words = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(words.contains(if allowed {
                "Worth investigating"
            } else {
                "Stop here"
            }));
            assert!(
                raw.contains("Decision")
                    && raw.contains("Next")
                    && !raw.contains("Candidate index")
            );
            let plain = render_summary(
                &review,
                &activity,
                &decision,
                Some(&Report::sample(width, false, false)),
            );
            assert!(!plain.contains('\x1b'));
            assert!(plain.contains(if allowed { "+ Decision" } else { "x Decision" }));
        }
    }
}

#[test]
fn unknown_issue_cancellation_and_no_paths_stop_before_preparation() {
    let mut d = discovery();
    let Err(error) = investigate(&d, 99, &open(), |_, _, _| panic!("unexpected prompt")) else {
        panic!()
    };
    assert!(error.contains("open issue") && error.contains("No workspace"));
    assert!(
        investigate(&d, 1, &open(), |_, _, _| Ok(None))
            .unwrap()
            .is_none()
    );
    d.opportunities[0].matches.clear();
    d.opportunities[0].structural_evidence.clear();
    assert!(description(&d, &open()).contains("No file could be identified"));
    assert!(
        investigate(&d, 1, &open(), |_, options, _| {
            assert!(options[0].contains("Stop"));
            Ok(Some(0))
        })
        .unwrap()
        .is_none()
    );
}

#[test]
fn duplicate_label_warns_without_claiming_the_issue_is_closed() {
    let mut d = discovery();
    d.opportunities[0].issue.labels = vec!["duplicate".into()];
    let text = description(&d, &open());
    assert!(
        text.contains("duplicate label") && text.contains("may track"),
        "{text}"
    );
}

#[test]
fn incomplete_search_keeps_limits_and_technical_review_available() {
    let mut d = readiness::credible_fixture();
    std::sync::Arc::make_mut(&mut d.coverage).inventory_truncated = true;
    let result = investigate(&d, 1, &open(), |_, options, _| {
        assert!(options[1].contains("technical details"));
        Ok(Some(1))
    })
    .unwrap();
    let review = PlanReview::generate(&d, 1).unwrap();
    let text = description(&d, &open());
    assert!(
        result.is_none() && text.contains("missing or conflicting") && text.contains("src/"),
        "{text}"
    );
    assert!(!text.contains("Opportunity/F"));
    assert!(advisory::prepare(&review).contains("Review advisory"));
}

#[test]
fn blocked_screen_shows_evidence_only_on_request() {
    const CHILD: &str = "HECATE_TEST_BLOCKED_SCREEN";
    if let Ok(choice) = std::env::var(CHILD) {
        assert!(
            investigate(&discovery(), 1, &open(), |_, _, default| {
                assert_eq!(default, 0);
                Ok(Some(choice.parse().unwrap()))
            })
            .unwrap()
            .is_none()
        );
        return;
    }
    for choice in ["0", "1"] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cli::guided::tests::blocked_screen_shows_evidence_only_on_request",
                "--nocapture",
            ])
            .env(CHILD, choice)
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && text.contains("Stopped before workspace"),
            "{text}"
        );
        if choice == "0" {
            assert!(!text.contains("pull requests checked") && !text.contains("Plan Intelligence"));
            assert!(
                text.contains("Pause here") && text.contains("failing example"),
                "{text}"
            );
        }
        for hidden in [
            "Opportunity: available",
            "Base Plan: available",
            "Inferred scope lead",
            "Investigation notes",
            "Review the plan",
            "Preview a local workspace",
        ] {
            assert!(!text.contains(hidden), "{hidden}");
        }
        for detail in [
            "Structural analysis coverage",
            "Candidate index",
            "Issue metadata",
            "Investigation hints only",
            "Change justification map",
            "GitHub activity and uncertainty",
        ] {
            assert_eq!(text.contains(detail), choice == "1", "{detail}");
        }
    }
}

#[test]
fn missing_provider_configuration_is_actionable_without_credentials() {
    const CHILD: &str = "HECATE_TEST_GUIDED_NO_PROVIDER";
    if std::env::var_os(CHILD).is_some() {
        let Err(message) = provider_configuration() else {
            panic!()
        };
        for key in [
            "HECATE_API_KEY",
            "HECATE_BASE_URL",
            "HECATE_MODEL",
            "proposal file",
        ] {
            assert!(message.contains(key));
        }
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "cli::guided::tests::missing_provider_configuration_is_actionable_without_credentials",
        ])
        .env(CHILD, "1")
        .env_remove("HECATE_API_KEY")
        .env_remove("HECATE_MODEL")
        .env_remove("HECATE_BASE_URL")
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed")
    );
}

#[test]
fn guided_plan_to_mock_proposal_rejection_resume_and_verified_local_edit() {
    let mut d = readiness::credible_fixture();
    d.opportunities[0].matches[0].file = "guide.md".into();
    let (root, workspace) = crate::workspace::tests::patch_fixture_with(&mut d, |report| {
        let (review, detailed) = investigate(report, 1, &open(), |_, _, _| Ok(Some(0)))
            .unwrap()
            .unwrap();
        assert!(!detailed);
        review.into_patch_input().1.unwrap()
    });
    let plan = workspace
        .patch_input()
        .unwrap()
        .generated_plan()
        .unwrap()
        .clone();
    let receipt = workspace.receipt().unwrap();
    let target = workspace.checkout_path.join("guide.md");
    let prepared = PreparedContribution {
        repository_id: None,
        receipt: receipt.clone(),
        plan,
        workspace,
        resumed: false,
        checked_at: None,
    };
    let context = prepared.context();
    let generate = |provider| {
        agent::proposal_generation::generate_patch_proposal(
            provider,
            &prepared.workspace,
            &context,
            &prepared.plan,
            "guided",
            agent::ExecutionLimits::default(),
            &agent::CancellationToken::default(),
        )
    };
    let timeout = generate(MockProvider::new([Err(ProviderError::new(
        ProviderErrorKind::Timeout,
        "timeout",
    ))]))
    .err()
    .unwrap();
    assert!(generation_advice(&timeout).contains("connection"));
    assert!(
        generate(MockProvider::from_responses([ModelResponse::text(
            "Cannot propose an edit"
        )]))
        .is_err()
    );
    let proposal = generate(MockProvider::from_responses([ModelResponse::text(r#"{"schema_version":1,"files":[{"path":"guide.md","operation":{"operation":"create","content":"Example"}}]}"#)])).unwrap().proposal;
    let mut invalid = proposal.clone();
    invalid.files[0].path = "../outside".into();
    let error = contribution_cli::review_contribution(
        &prepared.workspace,
        &prepared.plan,
        &context,
        &invalid,
        "guided",
        &receipt,
        false,
        |_| panic!("unexpected scope request"),
        || Ok(()),
        |_, _, _| panic!("invalid patch reached approval"),
    )
    .unwrap_err();
    assert!(error.contains("No patch was applied"));
    let rejected = contribution_cli::review_contribution(
        &prepared.workspace,
        &prepared.plan,
        &context,
        &proposal,
        "guided",
        &receipt,
        false,
        |_| panic!("unexpected scope request"),
        || Ok(()),
        |_, _, _| Err(agent::patch_approval::ApprovalError::Rejected),
    )
    .unwrap_err();
    assert!(rejected.contains("no patch was applied") && !target.exists());
    let (ws, plan) =
        workspace::WorkspaceResult::resume(&prepared.workspace.path, &receipt).unwrap();
    assert_eq!(plan, prepared.plan);
    contribution_cli::review_contribution(
        &ws,
        &plan,
        &context,
        &proposal,
        "guided",
        &receipt,
        false,
        |_| panic!("unexpected scope request"),
        || Ok(()),
        |patch, validator, id| {
            assert!(!target.exists());
            let answer = format!("approve {}\n", patch.patch_sha256());
            let mut output = Vec::new();
            let result = agent::patch_approval::approve_with_io(
                patch,
                validator,
                id,
                true,
                true,
                answer.as_bytes(),
                &mut output,
            );
            assert!(String::from_utf8(output).unwrap().contains("+Example"));
            result
        },
    )
    .unwrap();
    assert_eq!(fs::read_to_string(target).unwrap(), "Example");
    assert!(workspace::WorkspaceResult::resume(&ws.path, &receipt).is_err());
    drop((ws, prepared));
    fs::remove_dir_all(root).unwrap();
}
