use super::*;
use crate::{
    application::analyze_local_repository, discovery::discover_opportunities_with_structural,
    planning::*,
};
use std::path::Path;

pub(crate) fn discovery() -> DiscoveryReport {
    discovery_at(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier"),
        "src/lib.rs",
    )
}

pub(crate) fn discovery_at(root: &Path, path: &str) -> DiscoveryReport {
    let mut issue = super::super::tests::issue(1, &format!("Trace refresh_cache in {path}"));
    issue.body = format!("Check {path}");
    discover_issue(root, issue)
}

pub(crate) fn discover_issue(root: &Path, issue: crate::github::GitHubIssue) -> DiscoveryReport {
    let analysis = analyze_local_repository(root).unwrap();
    discover_with_inventory(analysis, issue, true)
}

fn discover_with_inventory(
    analysis: crate::application::RepositoryAnalysis,
    issue: crate::github::GitHubIssue,
    include_inventory: bool,
) -> DiscoveryReport {
    let repository = super::super::tests::repository();
    let issues = vec![issue];
    let index = if include_inventory {
        analysis.structural_index()
    } else {
        crate::analysis::structural_index::StructuralIndex::new(&analysis.structural)
    };
    let opportunities = discover_opportunities_with_structural(
        &issues,
        &analysis.repository,
        &analysis.module_index,
        &analysis.symbols,
        &analysis.imports,
        &analysis.architecture,
        &index,
    );
    DiscoveryReport {
        github_repository: repository,
        coverage: Arc::new(crate::analysis::evidence_reporting::build_evidence_coverage(&index)),
        issues,
        analysis,
        opportunities,
    }
}

// Check concrete counterexamples in planner-authored fields, excluding the reporter excerpt.
pub(crate) fn assert_no_direct_edit(plan: &ContributionPlan, path: &str) {
    assert!(
        plan.interpretation
            .starts_with("Reporter description (unverified): ")
    );
    for line in std::iter::once(&plan.expected_outcome)
        .chain(&plan.steps)
        .chain(&plan.risks_and_assumptions)
        .chain(&plan.test_recommendations)
        .chain(&plan.unresolved_questions)
    {
        let lower = line.to_lowercase();
        assert!(!lower.contains("extend them"), "{line}");
        for verb in [
            "modify", "edit", "change", "update", "extend", "rewrite", "delete",
        ] {
            assert!(
                !lower.contains(&format!("{verb} {path}"))
                    && !lower.contains(&format!("{verb} `{path}`")),
                "{line}"
            );
        }
    }
}

#[test]
fn negative_and_neutral_path_mentions_retain_the_same_reference_evidence() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier");
    let plan = |body: &str| {
        let mut issue = super::super::tests::issue(1, "Unexpected behavior");
        issue.body = body.into();
        let d = discover_issue(&root, issue);
        PlanInput::generate(&d, 1).unwrap().plan
    };
    let negative = plan("Do not modify src/lib.rs");
    let neutral = plan("For context see src/lib.rs");
    let diagnostic = plan("Example diagnostic: src/lib.rs");
    assert!(
        diagnostic
            .interpretation
            .contains("Example diagnostic: src/lib.rs")
    );
    assert_eq!(
        diagnostic.change_justifications,
        neutral.change_justifications
    );
    assert_eq!(
        negative.interpretation,
        "Reporter description (unverified): Do not modify src/lib.rs"
    );
    assert!(
        neutral
            .interpretation
            .contains("For context see src/lib.rs")
    );
    // The reporter's words differ, but the reference carries no edit intent.
    assert_eq!(
        negative.change_justifications,
        neutral.change_justifications
    );
    for plan in [&negative, &neutral, &diagnostic] {
        assert_no_direct_edit(plan, "src/lib.rs");
        assert_eq!(plan.steps, neutral.steps);
        assert_eq!(plan.unresolved_questions, neutral.unresolved_questions);
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("instructions and constraints"))
        );
        assert!(plan.steps.iter().any(|s| s.contains("Start with the paths")
            && s.contains("neither cause nor permission to edit")));
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("verified behavior") && s.contains("only when necessary"))
        );
    }
    assert!(negative.change_justifications.iter().any(|row| {
        row.path.as_deref() == Some("src/lib.rs")
            && row.support == CandidateSupport::DirectIssueReference
            && row.evidence.contains(&ChangeEvidence::IssueReference {
                reference: IssueReferenceKind::ExactPath,
                detail: "src/lib.rs".into(),
            })
            && row
                .evidence
                .iter()
                .any(|e| matches!(e, ChangeEvidence::Structural { .. }))
            && row
                .uncertainties
                .contains(&PlanUncertainty::CausalityUnverified)
    }));
}

#[test]
fn clarification_keywords_do_not_track_the_reported_outcome() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier");
    for body in [
        "Expected behavior is unclear.",
        "Acceptance criteria TBD.",
        "Unexpected behavior occurs.",
        "## Expected behavior\n\n## Actual behavior\n\n## Steps to reproduce\n",
        "## Acceptance criteria\n\n- [ ]",
        "Saving account settings should preserve the selected timezone.",
    ] {
        let mut issue = super::super::tests::issue(1, "Account settings");
        issue.body = body.into();
        let d = discover_issue(&root, issue);
        let plan = PlanInput::generate(&d, 1).unwrap().plan;
        assert!(
            plan.interpretation
                .contains(&body.split_whitespace().collect::<Vec<_>>().join(" "))
        );
        assert!(plan.change_justifications.is_empty() && plan.locations.is_empty());
        assert!(plan.expected_outcome.contains("description is available"));
        assert!(
            plan.expected_outcome
                .contains("Verify the intended behavior and constraints")
        );
        assert!(
            plan.unresolved_questions
                .iter()
                .any(|q| q.contains("observable result") && q.contains("if any")),
            "{body:?}"
        );
        assert!(
            !plan
                .unresolved_questions
                .iter()
                .any(|q| q.contains("omitted"))
        );
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("acceptance criteria before editing"))
        );
    }
}

#[test]
fn title_references_survive_a_vague_description_without_promoting_legacy_matches() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier");
    for (title, reference, detail) in [
        (
            "Inspect src/lib.rs",
            IssueReferenceKind::ExactPath,
            "src/lib.rs",
        ),
        (
            "Trace refresh_cache",
            IssueReferenceKind::ExactIdentifier,
            "refresh_cache",
        ),
    ] {
        let mut issue = super::super::tests::issue(1, title);
        let title_only = discover_issue(&root, issue.clone());
        issue.body = "Something seems wrong.".into();
        let vague = discover_issue(&root, issue);
        let first = PlanInput::generate(&title_only, 1).unwrap();
        let second = PlanInput::generate(&vague, 1).unwrap();
        assert_ne!(first.binding.subject, second.binding.subject);
        assert!(first.plan.expected_outcome.contains("Only the issue title"));
        assert!(
            second
                .plan
                .expected_outcome
                .contains("description is available")
        );
        assert_eq!(first.plan.steps, second.plan.steps);
        assert_eq!(first.plan.locations, second.plan.locations);
        let rows = &first.plan.change_justifications;
        assert_eq!(rows, &second.plan.change_justifications);
        assert!(
            rows.iter()
                .any(|row| row.support == CandidateSupport::DirectIssueReference
                    && row.evidence.contains(&ChangeEvidence::IssueReference {
                        reference,
                        detail: detail.into()
                    }))
        );
        if reference == IssueReferenceKind::ExactIdentifier {
            assert!(
                second
                    .plan
                    .unresolved_questions
                    .iter()
                    .any(|q| q.contains("competing"))
            );
            for path in ["src/lib.rs", "src/other.rs"] {
                assert!(second.scope_for_path(path).0.competing.is_some());
                assert!(rows.iter().any(|row| row.path.as_deref() == Some(path)
                    && row.support == CandidateSupport::Heuristic
                    && row.evidence.iter().any(|e| matches!(
                        e,
                        ChangeEvidence::DiscoveryMatch {
                            legacy_relevance: 90,
                            ..
                        }
                    ))));
            }
        }
    }
}

#[test]
fn equal_excerpts_preserve_distinct_full_issue_subjects_and_late_constraints() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier");
    let prefix = "Reported symptom. ".repeat(50);
    let generate = |suffix: &str| {
        let mut issue = super::super::tests::issue(1, "Unexpected behavior");
        issue.body = format!("{prefix}\n\nRequirements\n{suffix}");
        let d = discover_issue(&root, issue);
        assert!(d.opportunities[0].issue.body.ends_with(suffix));
        let input = PlanInput::generate(&d, 1).unwrap();
        assert_eq!(
            input.binding.subject,
            ContributionSubject::new(&d.github_repository, &d.issues[0]).unwrap()
        );
        let excerpt = format!("{}…", prefix.chars().take(699).collect::<String>());
        assert!(input.plan.interpretation.contains(&excerpt));
        assert!(
            input
                .plan
                .test_recommendations
                .iter()
                .any(|s| s.contains("constraints outside the excerpt"))
        );
        assert!(
            input
                .plan
                .expected_outcome
                .contains("Only a description excerpt")
        );
        assert!(
            input
                .plan
                .expected_outcome
                .contains("additional requirements or constraints")
        );
        assert!(
            input
                .plan
                .unresolved_questions
                .iter()
                .any(|q| q.contains("omitted text"))
        );
        assert!(!input.plan.interpretation.contains("Requirements"));
        assert!(input.plan.steps.iter().any(|s| s.contains("full issue")));
        assert!(
            input
                .plan
                .change_justifications
                .iter()
                .any(
                    |row| row.evidence.contains(&ChangeEvidence::IssueReference {
                        reference: IssueReferenceKind::ExactPath,
                        detail: "src/lib.rs".into()
                    })
                )
        );
        assert_no_direct_edit(&input.plan, "src/lib.rs");
        input
    };
    let a = generate("Do not modify src/lib.rs. Preserve ordering.");
    let b = generate("Do not modify src/lib.rs. Preserve grouping.");
    assert_eq!(a.plan.interpretation, b.plan.interpretation);
    assert_eq!(a.plan.issue_number, b.plan.issue_number);
    assert_eq!(a.plan.updated_at, b.plan.updated_at);
    assert_eq!(a.plan.issue_title, b.plan.issue_title);
    assert_eq!(a.plan.locations, b.plan.locations);
    assert_eq!(a.plan.change_justifications, b.plan.change_justifications);
    assert_ne!(a.binding.subject, b.binding.subject);
    assert_ne!(evaluate(&a).unwrap().subject, evaluate(&b).unwrap().subject);
}

#[test]
fn excerpt_warning_uses_actual_truncation_even_with_a_literal_ellipsis() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier");
    let generate = |suffix: &str| {
        let mut issue = super::super::tests::issue(1, "Inspect settings");
        issue.body = format!("\x1b\n{}…{suffix}", "é".repeat(699));
        let d = discover_issue(&root, issue);
        let mut entry = GuidedOpportunity::displayed(&d, 1).next().unwrap();
        entry.review().plan().clone()
    };
    let exact = generate(" \t");
    let limited = generate("x");
    assert_eq!(exact.interpretation, limited.interpretation);
    assert!(exact.expected_outcome.contains("description is available"));
    assert!(limited.expected_outcome.contains("excerpt"));
    assert_eq!(exact.change_justifications, limited.change_justifications);
    assert!(
        !exact
            .unresolved_questions
            .iter()
            .any(|q| q.contains("omitted"))
    );
    assert!(
        limited
            .unresolved_questions
            .iter()
            .any(|q| q.contains("omitted"))
    );
}

#[test]
fn comments_and_status_labels_remain_metadata_and_verification_requests() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier");
    for labels in [
        vec![],
        vec!["resolved"],
        vec!["duplicate"],
        vec!["duplicate", "resolved"],
    ] {
        for count in [0, 3] {
            let mut issue = super::super::tests::issue(1, "Unexpected behavior");
            issue.comments = count;
            issue.labels = labels.iter().map(|s| s.to_string()).collect();
            let d = discover_issue(&root, issue);
            let mut entry = GuidedOpportunity::displayed(&d, 1).next().unwrap();
            let plan = entry.review().plan();
            assert_eq!(plan.comments, count);
            assert_eq!(plan.labels, labels);
            assert_eq!(
                plan.unresolved_questions
                    .iter()
                    .any(|q| q.contains("comments")),
                count > 0
            );
            assert!(plan.risks_and_assumptions.iter().any(|s| s.contains(
                "Verify the latest issue status, discussion, assignment and existing work"
            )));
            assert!(
                !plan
                    .risks_and_assumptions
                    .iter()
                    .any(|s| s.contains("Assume the issue"))
            );
            assert!(plan.expected_outcome.contains("Only the issue title"));
            let assessment = entry.assessment().unwrap();
            assert_eq!(assessment.recommendations().len(), labels.len());
            for label in &labels {
                let action = if *label == "duplicate" {
                    ReviewAction::VerifyCanonicalIssue
                } else {
                    ReviewAction::VerifyReportedFix
                };
                let finding = assessment
                    .findings()
                    .iter()
                    .find(|f| f.id.claim == Claim::LabelRecorded && f.id.subject == *label)
                    .unwrap();
                assert_eq!(finding.support, ClaimSupport::DirectObservation);
                assert!(
                    assessment
                        .recommendations()
                        .iter()
                        .any(|r| r.action == action && r.findings.contains(&finding.id))
                );
            }
        }
    }
}

#[test]
fn issue_detail_without_repository_links_preserves_an_empty_map() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier");
    for body in [
        "",
        " \n\t ",
        "The expected behavior and acceptance criteria are unclear.",
        "When a payment expires, show a retry button and preserve the cart contents.",
    ] {
        let mut issue = super::super::tests::issue(1, "Unexpected behavior");
        issue.body = body.into();
        let d = discover_issue(&root, issue);
        let plan = PlanInput::generate(&d, 1).unwrap().plan;
        assert!(plan.locations.is_empty() && plan.change_justifications.is_empty());
        assert!(!plan.change_justifications_truncated);
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("cannot yet establish") && s.contains("trace it manually"))
        );
        if body.trim().is_empty() {
            assert!(plan.interpretation.contains("title"));
            assert!(!plan.unresolved_questions.is_empty());
        } else {
            assert!(plan.interpretation.contains(body));
        }
    }
}

#[test]
fn empty_guided_scope_retains_inventory_and_diagnostic_limits_separately() {
    use crate::inspection::{TraversalLimit, TraversalWarning};

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier");
    // None models a structural index built without an inventory. Enough traversal
    // warnings also exercise the separate cap on retained diagnostic examples.
    for count in [Some(0), None, Some(1), Some(65)] {
        let mut analysis = analyze_local_repository(&root).unwrap();
        analysis.repository.inventory.traversal_warnings = (0..count.unwrap_or(0))
            .map(|i| TraversalWarning {
                path: format!("limited/{i}"),
                limit: TraversalLimit::TotalEntries,
            })
            .collect();
        let d = discover_with_inventory(
            analysis,
            super::super::tests::issue(1, "Unexpected behavior"),
            count.is_some(),
        );
        let mut entry = GuidedOpportunity::displayed(&d, 1).next().unwrap();
        let review = entry.review();
        let coverage = d.coverage.as_ref();
        assert!(std::ptr::eq(coverage, review.coverage()));
        assert_eq!(coverage.inventory_available, count.is_some());
        assert_eq!(coverage.inventory_truncated, count.unwrap_or(0) > 0);
        assert_eq!(coverage.traversal_warning_count, count.unwrap_or(0));
        assert_eq!(coverage.details_truncated, count == Some(65));
        assert_eq!(
            coverage.traversal_warnings.len(),
            count.unwrap_or(0).min(64)
        );
        let plan = review.plan();
        assert!(plan.locations.is_empty() && plan.change_justifications.is_empty());
        let risks = plan.risks_and_assumptions.join(" ");
        let checks = plan.test_recommendations.join(" ");
        assert!(
            checks.contains("No specific test identified") && checks.contains("behind the title")
        );
        assert_eq!(checks.contains("test suites manually"), count.is_none());
        assert_eq!(
            checks.contains("beyond the retained inventory"),
            count.unwrap_or(0) > 0
        );
        assert!(plan.steps.iter().any(|s| s.contains("cannot yet establish")
            && s.contains("reproduce")
            && s.contains("trace it manually")));
        assert!(risks.contains("Relevant code may still exist"));
        assert_eq!(risks.contains("inventory unavailable"), count.is_none());
        assert_eq!(
            risks.contains("incomplete inventory"),
            count.unwrap_or(0) > 0
        );
        assert_eq!(risks.contains("examples omitted"), count == Some(65));
        assert!(!risks.contains("Collection limits"));
        assert!(!plan.change_justifications_truncated);
        assert_eq!(
            plan.change_justifications_truncation_reasons.as_deref(),
            Some(&[][..])
        );
        let limits = entry.assessment().unwrap().limitations();
        assert_eq!(
            limits.contains(&Uncertainty::InventoryUnavailable),
            !coverage.inventory_available
        );
        assert_eq!(
            limits.contains(&Uncertainty::InventoryIncomplete),
            coverage.inventory_truncated
        );
        assert_eq!(
            limits.contains(&Uncertainty::CoverageDetailsOmitted),
            coverage.details_truncated
        );
    }
}

#[test]
fn repository_limits_do_not_change_the_scope_of_an_unaffected_declaration() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier");
    // In the title, "other" would also match the module declaration in lib.rs.
    let mut issue = super::super::tests::issue(1, "Unexpected behavior");
    issue.body = "Inspect src/other.rs".into();
    let original = discover_issue(&root, issue.clone());
    let baseline = PlanInput::generate(&original, 1).unwrap().plan;
    assert!(
        baseline
            .change_justifications
            .iter()
            .any(|row| row.path.as_deref() == Some("src/other.rs") && row.declaration_id.is_some())
    );
    for (status, expected) in [
        (ParseStatus::Partial, "partial parses"),
        (ParseStatus::Failed, "parse failures"),
        (ParseStatus::NotParsed, "files without parsing"),
    ] {
        let mut analysis = analyze_local_repository(&root).unwrap();
        analysis
            .structural
            .files
            .iter_mut()
            .find(|f| f.path == "src/lib.rs")
            .unwrap()
            .parse_status = status;
        let d = discover_with_inventory(analysis, issue.clone(), true);
        let plan = PlanInput::generate(&d, 1).unwrap().plan;
        assert_eq!(plan.change_justifications, baseline.change_justifications);
        assert_eq!(plan.locations, baseline.locations);
        assert_eq!(plan.steps, baseline.steps);
        assert!(
            !baseline
                .risks_and_assumptions
                .iter()
                .any(|s| s.contains(expected))
        );
        assert!(
            plan.risks_and_assumptions
                .iter()
                .any(|s| s.contains("Repository coverage")
                    && s.contains(expected)
                    && !s.contains("other.rs"))
        );
    }
}

#[test]
fn hostile_issue_text_keeps_bound_evidence_and_escapes_for_single_line_display() {
    let mut issue = super::super::tests::issue(1, "Trace refresh_cache\n\x1b[2J\u{202e}report");
    issue.body = "See src/lib.rs\r\n\x1b[31m\u{2066}details".into();
    let d = discover_issue(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier"),
        issue,
    );
    let first = PlanInput::generate(&d, 1).unwrap();
    let second = PlanInput::generate(&d, 1).unwrap();
    assert_eq!(first.plan, second.plan);
    assert_eq!(first.binding, second.binding);
    assert_eq!(first.plan.issue_title, d.issues[0].title);
    assert!(first.plan.change_justifications.iter().any(|row| {
        row.evidence.contains(&ChangeEvidence::IssueReference {
            reference: IssueReferenceKind::ExactPath,
            detail: "src/lib.rs".into(),
        })
    }));
    // The CLI's safe_line! escapes at presentation, after binding.
    let title = crate::terminal::escape::single_line(&first.plan.issue_title);
    let body = crate::terminal::escape::single_line(&first.plan.interpretation);
    assert!(title.contains(r"\n\x1b[2J\u{202e}report"));
    assert!(body.contains(r"\u{2066}details"));
    for field in [title, body] {
        assert!(!field.chars().any(char::is_control));
        assert!(!field.contains(['\u{202e}', '\u{2066}']));
    }
}

#[test]
fn vague_description_binds_without_manufacturing_candidates() {
    let mut issue = super::super::tests::issue(1, "Unexpected behavior");
    issue.body = "Something seems wrong.".into();
    let d = discover_issue(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier"),
        issue,
    );
    let input = PlanInput::generate(&d, 1).unwrap();
    assert!(input.plan.locations.is_empty());
    assert!(input.plan.change_justifications.is_empty());
    assert!(!input.plan.change_justifications_truncated);
    assert!(input.review.as_ref().unwrap().paths.is_empty());
    assert!(evaluate(&input).unwrap().findings().is_empty());
}

#[test]
fn guided_and_standalone_actions_survive_binding_and_schema_v1_round_trip() {
    let d = discovery();
    let mut entry = GuidedOpportunity::displayed(&d, 1).next().unwrap();
    let guided = entry.review();
    let plan = guided.plan();
    let (actions, notes) = plan.steps.split_at(PLAN_ACTION_COUNT);
    assert!(actions[0].contains("instructions and constraints"));
    assert!(actions[1].contains("Compare responsibilities"));
    assert!(actions[2].contains("If a change is justified"));
    assert!(notes.len() == plan.change_justifications.len());
    for (index, (row, note)) in plan.change_justifications.iter().zip(notes).enumerate() {
        assert!(note.starts_with(&format!("Candidate index {index} — ")));
        assert!(note.contains(row.path.as_deref().unwrap()));
        if row.support == CandidateSupport::Heuristic {
            assert!(!actions[1].contains(&format!("index {index} — ")));
        }
    }
    let (preview, input) = PlanReview::generate(&d, 1).unwrap().into_patch_input();
    let input = input.unwrap();
    assert_eq!(plan, &preview);
    assert_eq!(input.generated_plan(), Some(plan));
    let bytes = encode_plan(plan).unwrap();
    assert_eq!(crate::workspace::PLAN_SCHEMA_VERSION, 1);
    assert_eq!(decode_plan(&bytes).unwrap(), *plan);
    assert_eq!(
        input.binding.digest,
        <[u8; 32]>::from(Sha256::digest(&bytes))
    );
    assert_eq!(guided.base().unwrap().subject, input.binding.subject);
}

#[test]
fn narrative_indices_follow_advisory_and_competing_declaration_witnesses() {
    let d = discovery();
    let review = PlanReview::generate(&d, 1).unwrap();
    let summary = review.with_advisory(crate::cli::advisory::summary).unwrap();
    let plan = review.plan();
    assert!(plan.steps.iter().any(
        |s| s.contains("Compare responsibilities and uses") && s.contains("supporting context")
    ));
    let step = |index: usize| {
        let prefix = format!("Candidate index {index} — ");
        plan.steps
            .iter()
            .find_map(|s| s.strip_prefix(&prefix))
            .unwrap()
    };
    let mut paths = BTreeSet::new();
    for record in review.base().unwrap().evidence() {
        let Observation::RecordedPlanScope { path, scope, .. } = record.record().observation()
        else {
            continue;
        };
        paths.insert(path.as_str());
        let (index, item) = scope.witnesses[&scope::ScopeBasis::IssueIdentifier];
        let (current, other) = scope.competing.unwrap();
        assert_eq!(current, index);
        let declaration = &plan.change_justifications[index];
        assert_eq!(declaration.path.as_ref(), Some(path));
        assert_eq!(
            declaration.evidence[item],
            ChangeEvidence::IssueReference {
                reference: IssueReferenceKind::ExactIdentifier,
                detail: "refresh_cache".into(),
            }
        );
        let alternative = &plan.change_justifications[other];
        assert_ne!(alternative.declaration_id, declaration.declaration_id);
        assert!(alternative.evidence.contains(&declaration.evidence[item]));
        for position in [index, other] {
            let row = &plan.change_justifications[position];
            assert!(plan.steps[1].contains(&format!(
                "index {position} — {}",
                row.path.as_ref().unwrap()
            )));
            assert!(step(position).starts_with(row.path.as_ref().unwrap()));
            assert!(
                step(position).contains("refresh_cache") && step(position).contains("Ambiguous")
            );
        }
        let legacy = plan
            .change_justifications
            .iter()
            .position(|row| {
                row.path.as_ref() == Some(path)
                    && row.roles.contains(&ChangeCandidateRole::DiscoveryMatch)
            })
            .unwrap();
        assert_ne!(legacy, index);
        let matched = &plan.change_justifications[legacy];
        assert_eq!(matched.symbol_name.as_deref(), Some("refresh_cache"));
        assert_eq!(matched.support, CandidateSupport::Heuristic);
        assert!(matched.evidence.iter().any(|item| matches!(
            item,
            ChangeEvidence::DiscoveryMatch {
                legacy_relevance: 90,
                ..
            }
        )));
        assert!(
            declaration
                .uncertainties
                .contains(&PlanUncertainty::StructuralCapabilityPartial)
        );
        assert!(declaration.evidence.iter().any(|item| matches!(
            item,
            ChangeEvidence::Structural {
                capability: Some(PlanCapabilityStatus::Partial),
                ..
            }
        )));
        assert!(matched.declaration_id.is_none());
        assert!(declaration.declaration_id.is_some());
        assert_ne!(matched.evidence, declaration.evidence);
        assert!(step(legacy).contains("heuristic discovery match"));
        if path == "src/other.rs" {
            assert!(
                summary.contains(&format!(
                    "IssueIdentifier lead at candidate {index}, evidence {item}"
                )),
                "{summary}"
            );
        }
    }
    assert_eq!(paths, BTreeSet::from(["src/lib.rs", "src/other.rs"]));
}

#[test]
fn complete_rust_parse_with_limited_capability_is_not_a_partial_parse() {
    let d = discovery();
    let input = PlanInput::generate(&d, 1).unwrap();
    let (index, row) = input
        .plan
        .change_justifications
        .iter()
        .enumerate()
        .find(|(_, row)| {
            row.uncertainties.contains(&PlanUncertainty::PartialParse)
                && row.evidence.iter().any(|item| {
                    matches!(
                        item,
                        ChangeEvidence::Structural {
                            parse_status: Some(PlanParseStatus::Complete),
                            capability: Some(PlanCapabilityStatus::Partial),
                            ..
                        }
                    )
                })
        })
        .unwrap();
    assert_eq!(row.language, Some(LanguageId::Rust));
    assert!(
        input
            .plan
            .steps
            .iter()
            .any(|s| s.starts_with(&format!("Candidate index {index} — "))
                && s.contains("limited structural analysis"))
    );
    assert!(!input.plan.steps.iter().any(|s| s.contains("partial parse")));
}

#[test]
fn bound_path_and_ambiguous_identifier_have_distinct_witnesses() {
    let d = discovery();
    let input = PlanInput::generate(&d, 1).unwrap();
    let rows = &input.plan.change_justifications;
    assert!(rows.iter().any(|row| {
        row.path.as_deref() == Some("src/lib.rs")
            && row.support == CandidateSupport::DirectIssueReference
            && row.evidence.contains(&ChangeEvidence::IssueReference {
                reference: IssueReferenceKind::ExactPath,
                detail: "src/lib.rs".into(),
            })
    }));
    let identifier = ChangeEvidence::IssueReference {
        reference: IssueReferenceKind::ExactIdentifier,
        detail: "refresh_cache".into(),
    };
    let declarations: Vec<_> = rows
        .iter()
        .filter(|row| row.evidence.contains(&identifier))
        .collect();
    assert_eq!(declarations.len(), 2);
    assert_ne!(
        declarations[0].declaration_id,
        declarations[1].declaration_id
    );
    for path in ["src/lib.rs", "src/other.rs"] {
        assert!(
            input.plan.steps.iter().any(|step| step.contains(path)
                && step.contains("refresh_cache")
                && step.contains("Ambiguous")),
            "Missing alternative {path} in {:?}",
            input.plan.steps
        );
        let row = declarations
            .iter()
            .find(|row| row.path.as_deref() == Some(path))
            .unwrap();
        assert!(
            row.roles
                .contains(&ChangeCandidateRole::StructuralDeclaration)
        );
        assert_eq!(row.support, CandidateSupport::DirectIssueReference);
        assert!(
            row.uncertainties
                .contains(&PlanUncertainty::AmbiguousCandidates)
        );
        assert!(row.evidence.iter().any(|item| matches!(item,
            ChangeEvidence::Structural { ambiguous_candidates, .. }
                if declarations.iter().all(|other| ambiguous_candidates.contains(other.declaration_id.as_ref().unwrap()))
        )));
    }
}

// Stand in for an original producer retaining provenance alongside these fixture bytes.
pub(crate) fn stored(plan: &ContributionPlan, subject: &ContributionSubject) -> PlanInput {
    let bytes = serde_json::to_vec(&crate::workspace::StoredContributionPlan {
        schema_version: 1,
        plan: plan.clone(),
    })
    .unwrap();
    let binding =
        OriginalPlanBinding::from_original_record(Sha256::digest(&bytes).into(), subject.clone());
    PlanInput::from_stored(&bytes, Some(&binding)).unwrap()
}

fn review_modification(input: &PlanInput, path: &str) -> IntelligenceReport {
    let edit = intent::StatedEdit {
        path: path.to_owned(),
        operation: intent::IntentOperation::Modify,
        description: None,
    };
    intent::evaluate_intent(input, &input.bind_intent(&[edit]).unwrap()).unwrap()
}

fn location(path: &str) -> PlannedLocation {
    PlannedLocation {
        file: path.into(),
        symbol: None,
        line: None,
        evidence: vec![],
        relationships: vec![],
        test_gaps: vec![],
    }
}

pub(crate) fn exact(path: &str) -> ChangeJustification {
    ChangeJustification {
        path: Some(path.into()),
        language: None,
        declaration_id: None,
        symbol_id: None,
        symbol_name: None,
        relationship_target_id: None,
        line: None,
        source_range: None,
        roles: vec![ChangeCandidateRole::StructuralFile],
        evidence: vec![ChangeEvidence::IssueReference {
            reference: IssueReferenceKind::ExactPath,
            detail: path.into(),
        }],
        support: CandidateSupport::DirectIssueReference,
        uncertainties: vec![],
        evidence_truncated: false,
    }
}

fn lookup(report: &IntelligenceReport, path: &str) -> Option<PlanLookupOutcome> {
    report
        .evidence()
        .iter()
        .find_map(|id| match id.record().observation() {
            Observation::PlanJustificationLookup {
                path: p, outcome, ..
            } if p == path => Some(*outcome),
            _ => None,
        })
}

#[test]
fn generated_plan_cites_exact_stored_rows_and_preserves_v1_bytes() {
    let discovery = discovery();
    let original = plan_discovered_issue(&discovery, 1).unwrap();
    let bytes = encode_plan(&original).unwrap();
    let input = PlanInput::generate(&discovery, 1).unwrap();
    let report = evaluate(&input).unwrap();
    assert_eq!(report.layer, Layer::Plan);
    assert_eq!(input.plan, original);
    assert_eq!(encode_plan(&input.plan).unwrap(), bytes);
    let stored_report =
        evaluate(&PlanInput::from_stored(&bytes, Some(input.original_binding())).unwrap()).unwrap();
    assert!(
        stored_report
            .limitations
            .contains(&Uncertainty::OriginalReviewContextUnavailable)
    );
    assert!(
        stored_report
            .evidence
            .iter()
            .all(|id| report.evidence.contains(id))
    );
    assert!(report.evidence.iter().any(|id| matches!(id.record().observation(), Observation::RecordedPlanScope { scope, .. } if scope.witnesses.contains_key(&scope::ScopeBasis::IssuePath))));
    assert!(
        report
            .evidence()
            .iter()
            .any(|e| match e.record().observation() {
                Observation::PlanCandidate {
                    path,
                    candidate_index,
                    citation:
                        PlanCitation::ExactPathReference {
                            evidence_index,
                            reference,
                        },
                    plan_sha256,
                    ..
                } if path == "src/lib.rs" => {
                    let row = &original.change_justifications[*candidate_index];
                    row.path.as_ref() == Some(path)
                        && row.evidence[*evidence_index]
                            == (ChangeEvidence::IssueReference {
                                reference: IssueReferenceKind::ExactPath,
                                detail: reference.clone(),
                            })
                        && *plan_sha256 == input.binding.digest
                }
                _ => false,
            })
    );
}

#[test]
fn provenance_requires_the_original_binding_and_compares_exact_bytes() {
    let mut discovery = discovery();
    let original = PlanInput::generate(&discovery, 1).unwrap();
    let mut bytes = encode_plan(&original.plan).unwrap();
    assert!(PlanInput::from_stored(&bytes, None).is_err());
    bytes.push(b' ');
    assert!(PlanInput::from_stored(&bytes, Some(original.original_binding())).is_err());
    let whitespace_binding = OriginalPlanBinding {
        digest: Sha256::digest(&bytes).into(),
        ..original.binding.clone()
    };
    let changed = PlanInput::from_stored(&bytes, Some(&whitespace_binding)).unwrap();
    let ids = evaluate(&original).unwrap().evidence;
    assert_ne!(ids, evaluate(&changed).unwrap().evidence);
    discovery.github_repository.commit = "b".repeat(40);
    let revised = PlanInput::generate(&discovery, 1).unwrap();
    assert_eq!(revised.binding.digest, original.binding.digest);
    assert_ne!(ids, evaluate(&revised).unwrap().evidence);
    discovery.github_repository.commit = original.binding.subject.revision.clone();
    discovery.opportunities[0]
        .issue
        .body
        .push_str(" additional issue context");
    let edited = PlanInput::generate(&discovery, 1).unwrap();
    assert_ne!(original.binding.subject, edited.binding.subject);
    assert_ne!(ids, evaluate(&edited).unwrap().evidence);
}

#[test]
fn joins_only_planned_files_and_keeps_present_rows_distinct_from_misses() {
    let input = PlanInput::generate(&discovery(), 1).unwrap();
    let mut plan = input.plan;
    plan.locations = ["src/a.rs", "src/a.rs", "other/a.rs", "heur.rs", "rel.rs"]
        .map(location)
        .to_vec();
    let mut rows = vec![];
    for name in ["first", "second"] {
        let mut row = exact("src/a.rs");
        row.symbol_name = Some(name.into());
        row.declaration_id = Some(name.into());
        row.roles = vec![ChangeCandidateRole::StructuralDeclaration];
        row.evidence.push(ChangeEvidence::Structural {
            assessment: PlanStructuralAssessment::ExactReference,
            parse_status: Some(PlanParseStatus::Complete),
            capability: Some(PlanCapabilityStatus::Supported),
            declaration_id: Some(name.into()),
            symbol_id: None,
            basis: vec![PlanStructuralBasis::ExactPathReference],
            ambiguous_candidates: vec![],
        });
        rows.push(row);
    }
    let mut heuristic = exact("heur.rs");
    heuristic.evidence = vec![ChangeEvidence::FilenameHeuristic {
        detail: "heur".into(),
    }];
    heuristic.support = CandidateSupport::Heuristic;
    rows.push(heuristic);
    let mut relation = exact("rel.rs");
    relation.evidence = vec![ChangeEvidence::ExplicitRelationship {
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
    relation.support = CandidateSupport::ExplicitRelationshipContext;
    relation.roles = vec![ChangeCandidateRole::ExplicitRelationshipCandidate];
    relation.relationship_target_id = Some("opaque".into());
    relation.uncertainties = vec![PlanUncertainty::TargetAnalysisUnavailable];
    rows.push(relation.clone());
    relation.path = None;
    rows.push(relation);
    plan.change_justifications = rows;
    let discovery = discovery();
    for (path, basis) in [
        ("heur.rs", scope::ScopeBasis::Heuristic),
        ("rel.rs", scope::ScopeBasis::Relationship),
    ] {
        let context = scope::RecordedScope::capture(path, &plan, &discovery);
        let intent_report = review_modification(&stored(&plan, &input.binding.subject), path);
        assert_eq!(intent_report.findings[0].support, ClaimSupport::Inferred);
        assert!(intent_report.evidence.iter().any(|e| matches!(e.record().observation(), Observation::ArtifactScope {scope,..} if scope.witnesses.contains_key(&basis))));
        assert_eq!(
            context.witnesses.keys().copied().collect::<Vec<_>>(),
            [basis]
        );
    }
    let report = evaluate(&stored(&plan, &input.binding.subject)).unwrap();
    assert_eq!(report.findings.len(), 4);
    assert_eq!(
        lookup(&report, "other/a.rs"),
        Some(PlanLookupOutcome::MissingFromRetainedCandidates)
    );
    for path in ["src/a.rs", "heur.rs", "rel.rs"] {
        let f = report
            .findings
            .iter()
            .find(|f| f.id.subject == path)
            .unwrap();
        assert_eq!(
            f.id.claim,
            if path == "src/a.rs" {
                Claim::PlanPathReferenceRecorded
            } else {
                Claim::PlanCandidateRecorded
            }
        );
        assert_eq!(f.evidence.len(), if path == "src/a.rs" { 2 } else { 1 });
    }
    assert_eq!(report.recommendations.len(), 2);
    let text = crate::cli::plan_intelligence_text(&Ok(report));
    assert!(text.contains("Recorded issue reference: src/a.rs"));
    assert!(text.contains("Recorded plan context: heur.rs"));
    assert!(text.contains("Recorded plan context: rel.rs"));
    assert!(text.contains("Justification to investigate: other/a.rs"));
    assert!(text.contains("no matching row in the retained map"));
    assert!(text.contains("declaration relevance still needs investigation"));
    assert_eq!(text.matches("  Review (").count(), 2);
}

#[test]
fn legacy_absence_is_unknown_and_positive_rows_survive() {
    let input = PlanInput::generate(&discovery(), 1).unwrap();
    let mut plan = input.plan;
    plan.locations = ["known", "other"].map(location).to_vec();
    plan.change_justifications.clear();
    let run = |p: &ContributionPlan| evaluate(&stored(p, &input.binding.subject)).unwrap();
    assert_eq!(
        lookup(&run(&plan), "known"),
        Some(PlanLookupOutcome::MissingFromRetainedCandidates)
    );
    plan.change_justification_format = None;
    plan.change_justifications_truncation_reasons = None;
    let legacy = review_modification(&stored(&plan, &input.binding.subject), "known");
    assert!(
        legacy
            .limitations
            .contains(&Uncertainty::LegacyMetadataUnavailable)
    );
    assert_eq!(legacy.findings[0].support, ClaimSupport::Insufficient);
    assert_eq!(
        lookup(&run(&plan), "known"),
        Some(PlanLookupOutcome::LegacyMetadataUnavailable)
    );
    plan.change_justifications.push(exact("known"));
    plan.change_justifications_truncated = true;
    let report = run(&plan);
    assert!(
        report
            .limitations
            .contains(&Uncertainty::PlanMapTruncated(None))
    );
    assert_eq!(
        lookup(&report, "other"),
        Some(PlanLookupOutcome::LegacyMetadataUnavailable)
    );
    assert!(report.evidence.iter().any(|e| matches!(
        e.record().observation(),
        Observation::PlanCandidate {
            citation: PlanCitation::ExactPathReference { .. },
            ..
        }
    )));
    let text = crate::cli::plan_intelligence_text(&Ok(report));
    assert!(text.contains("Legacy justification metadata is unavailable"));
    assert!(text.contains("Legacy input plan reports truncation"));
    assert!(text.contains("legacy metadata cannot establish lookup completeness"));
}

#[test]
fn input_truncation_keeps_row_and_collection_scopes() {
    let input = PlanInput::generate(&discovery(), 1).unwrap();
    let mut plan = input.plan;
    plan.locations = ["known", "other"].map(location).to_vec();
    let mut row = exact("known");
    row.evidence_truncated = true;
    row.uncertainties.push(PlanUncertainty::EvidenceTruncated);
    for reason in [
        PlanTruncationReason::TestCandidateLimit,
        PlanTruncationReason::RelationshipTargetLimit,
        PlanTruncationReason::UpstreamStructuralEvidence,
        PlanTruncationReason::CandidateLimit,
    ] {
        plan.change_justifications = vec![row.clone()];
        if reason == PlanTruncationReason::CandidateLimit {
            plan.change_justifications
                .extend((1..MAX_CHANGE_JUSTIFICATIONS).map(|i| exact(&format!("extra{i}"))));
        }
        plan.change_justifications_truncated = true;
        plan.change_justifications_truncation_reasons = Some(vec![reason]);
        let report = evaluate(&stored(&plan, &input.binding.subject)).unwrap();
        assert_eq!(
            report.limitations,
            [
                Uncertainty::PlanMapTruncated(Some(reason)),
                Uncertainty::OriginalReviewContextUnavailable
            ]
        );
        assert_eq!(
            lookup(&report, "other"),
            Some(if reason == PlanTruncationReason::CandidateLimit {
                PlanLookupOutcome::CandidatesTruncated
            } else {
                PlanLookupOutcome::MissingFromRetainedCandidates
            })
        );
        let text = crate::cli::plan_intelligence_text(&Ok(report.clone()));
        assert!(text.contains("Candidate evidence was truncated in the input plan."));
        let expected = match reason {
            PlanTruncationReason::CandidateLimit => "Input plan candidate limit",
            PlanTruncationReason::UpstreamStructuralEvidence => {
                "upstream structural evidence was truncated"
            }
            PlanTruncationReason::RelationshipTargetLimit => "Input plan relationship-target limit",
            PlanTruncationReason::TestCandidateLimit => "Input plan test-candidate limit",
        };
        assert!(text.contains(expected));
        assert!(!text.contains("Evaluator output limit"));
        assert!(!text.contains("CLI display limits"));
        for f in report.findings {
            assert_eq!(
                f.uncertainties.contains(&Uncertainty::Evidence(
                    EvidenceUncertainty::EvidenceTruncated
                )),
                f.id.subject == "known"
            );
        }
    }
}

#[test]
fn output_limits_keep_complete_reference_chains_deterministically() {
    let input = PlanInput::generate(&discovery(), 1).unwrap();
    let mut plan = input.plan;
    plan.locations = (0..80)
        .rev()
        .map(|i| location(&format!("file-{i:02}")))
        .collect();
    plan.change_justifications = (0..120)
        .map(|i| {
            let mut row = exact(&format!("file-{:02}", i / 3));
            row.evidence.resize(32, row.evidence[0].clone());
            row
        })
        .collect();
    let input = stored(&plan, &input.binding.subject);
    let report = evaluate(&input).unwrap();
    assert_eq!(report, evaluate(&input).unwrap());
    assert_eq!(
        report.limitations,
        [
            Uncertainty::ReportOutputTruncated,
            Uncertainty::OriginalReviewContextUnavailable
        ]
    );
    assert_eq!(report.evidence.len(), MAX_EVIDENCE);
    assert_eq!(report.findings.len(), MAX_FINDINGS);
    assert_eq!(report.recommendations.len(), MAX_RECOMMENDATIONS);
    let text = crate::cli::plan_intelligence_text(&Ok(report.clone()));
    assert!(text.contains("Evaluator output limit"));
    assert!(text.contains("CLI display limits: 58 finding(s)"));
    assert!(text.contains("58 recommendation(s) omitted"));
    assert!(!text.contains("Review (F7"));
    assert!(text.chars().count() <= 12_000);
    for index in 1..=6 {
        let start = text.find(&format!("  F{index} ")).unwrap();
        let evidence = text[start..].find("    E1:").unwrap() + start;
        let review = text.find(&format!("  Review (F{index},")).unwrap();
        assert!(start < evidence && evidence < review);
    }
    for r in &report.recommendations {
        let f = report
            .findings
            .iter()
            .find(|f| r.findings == [f.id.clone()])
            .unwrap();
        assert!(f.id.subject.as_str() <= "file-63");
        assert_eq!(f.impact, Impact::Unassessed);
        assert_eq!(f.support, ClaimSupport::DirectObservation);
        assert!((1..=MAX_REFERENCES).contains(&f.evidence.len()));
        assert!(f.evidence.iter().all(|id| report.evidence.contains(id)));
    }
}

#[test]
fn application_uses_selected_snapshot_and_preserves_generated_value_and_bytes() {
    let mut discovery = discovery();
    let plan = plan_discovered_issue(&discovery, 1).unwrap();
    let bytes = encode_plan(&plan).unwrap();
    let snapshot = plan.clone();
    let original = ContributionSubject::new(
        &discovery.github_repository,
        &discovery.opportunities[0].issue,
    )
    .unwrap();
    discovery.issues[0].body = "Different issue list snapshot".into();
    let bound = PlanInput::generate(&discovery, 1).unwrap();
    let report = crate::application::evaluate_generated_plan(&bound).unwrap();
    assert_eq!(report.subject, original);
    assert_eq!(plan, snapshot);
    assert_eq!(encode_plan(&plan).unwrap(), bytes);
    for id in report.evidence() {
        assert_eq!(id.record().subject(), &original);
        let digest = match id.record().observation() {
            Observation::PlanCandidate { plan_sha256, .. }
            | Observation::RecordedPlanScope { plan_sha256, .. }
            | Observation::PlanJustificationLookup { plan_sha256, .. } => plan_sha256,
            _ => panic!("unexpected plan observation"),
        };
        assert_eq!(*digest, <[u8; 32]>::from(Sha256::digest(&bytes)));
    }
    discovery.github_repository.commit = "c".repeat(40);
    let revised = crate::application::evaluate_generated_plan(&bound).unwrap();
    assert_eq!(report, revised);
    let (new_plan, newly_bound) = PlanInput::generate_with_plan(&discovery, 1).unwrap();
    assert_eq!(new_plan, plan);
    let revised = crate::application::evaluate_generated_plan(&newly_bound.unwrap()).unwrap();
    assert_ne!(report.subject, revised.subject);
}

#[test]
fn review_context_requires_matching_artifact_revision_and_issue() {
    let mut discovery = discovery();
    let first = PlanInput::generate(&discovery, 1).unwrap();
    let mut second = PlanInput::generate(&discovery, 1).unwrap();
    assert_eq!(evaluate(&first), evaluate(&second));
    second.review.as_mut().unwrap().binding.digest[0] ^= 1;
    assert!(evaluate(&second).is_err());
    discovery.github_repository.commit = "b".repeat(40);
    let mut revised = PlanInput::generate(&discovery, 1).unwrap();
    assert_eq!(revised.binding.digest, first.binding.digest);
    revised.review = first.review;
    assert!(evaluate(&revised).is_err());
    discovery.github_repository.commit = first.binding.subject.revision.clone();
    discovery.opportunities[0]
        .issue
        .body
        .push_str(" updated context");
    let mut edited = PlanInput::generate(&discovery, 1).unwrap();
    edited.review = revised.review;
    assert!(evaluate(&edited).is_err());
}

#[test]
fn scope_preserves_competing_declarations_and_path_specific_coverage() {
    let mut discovery = discovery();
    let path = "src/lib.rs";
    let inventory = discovery
        .analysis
        .repository
        .inventory
        .files
        .iter_mut()
        .find(|f| f.path == path)
        .unwrap();
    inventory.language = LanguageDetection::Ambiguous(vec![LanguageId::C, LanguageId::Cpp]);
    discovery
        .analysis
        .structural
        .files
        .iter_mut()
        .find(|f| f.path == path)
        .unwrap()
        .parse_status = ParseStatus::Partial;
    let input = PlanInput::generate(&discovery, 1).unwrap();
    let scope = &input.review.as_ref().unwrap().paths[path];
    let review = review_modification(&input, path);
    let uncertainty = &review.findings[0].uncertainties;
    assert!(uncertainty.contains(&Uncertainty::Evidence(
        EvidenceUncertainty::AmbiguousCandidates
    )));
    assert!(uncertainty.contains(&Uncertainty::Evidence(EvidenceUncertainty::PartialParse)));
    assert!(scope.competing.is_some());
    assert!(
        scope
            .uncertainties
            .contains(&PlanUncertainty::AmbiguousCandidates)
    );
    assert!(
        scope
            .parses
            .contains(&(LanguageId::Rust, ParseStatus::Partial))
    );
    discovery
        .analysis
        .repository
        .inventory
        .files
        .iter_mut()
        .find(|f| f.path == path)
        .unwrap()
        .language = LanguageDetection::Detected(LanguageId::Go);
    let input = PlanInput::generate(&discovery, 1).unwrap();
    assert!(
        review_modification(&input, path).findings[0]
            .uncertainties
            .contains(&Uncertainty::Evidence(
                EvidenceUncertainty::UnsupportedLanguage
            ))
    );
    assert!(
        input.review.as_ref().unwrap().paths[path]
            .uncertainties
            .contains(&PlanUncertainty::UnsupportedLanguage)
    );
}

#[test]
fn generated_scope_bounds_keep_citations_and_paths_together() {
    let mut discovery = discovery();
    let opportunity = &mut discovery.opportunities[0];
    let mut matched = opportunity.matches[0].clone();
    for i in (0..80).rev() {
        matched.file = format!("extra-{i:02}.rs");
        opportunity.matches.push(matched.clone());
    }
    let input = PlanInput::generate(&discovery, 1).unwrap();
    let outside_context = review_modification(&input, "extra-79.rs");
    assert!(
        outside_context.findings[0]
            .uncertainties
            .contains(&Uncertainty::CoverageDetailsOmitted)
    );
    assert!(outside_context.evidence.iter().any(|e| matches!(
        e.record().observation(),
        Observation::PlanLocationLookup {
            first_location_index: Some(_),
            ..
        }
    )));
    assert_eq!(input.review.as_ref().unwrap().paths.len(), MAX_FINDINGS);
    let report = evaluate(&input).unwrap();
    assert_eq!(report, evaluate(&input).unwrap());
    assert!(
        report
            .limitations
            .contains(&Uncertainty::ReportOutputTruncated)
    );
    for finding in report.findings() {
        assert!(
            finding
                .evidence
                .iter()
                .all(|id| report.evidence().contains(id))
        );
        assert!(finding.evidence.iter().any(|id| matches!(id.record().observation(), Observation::RecordedPlanScope {path,..} if path == &finding.id.subject)));
    }
}

#[test]
fn renderer_retains_candidate_truncation_when_citation_is_hidden() {
    let input = PlanInput::generate(&discovery(), 1).unwrap();
    let mut plan = input.plan;
    plan.locations = vec![location("src/a.rs")];
    plan.change_justifications = (0..4).map(|_| exact("src/a.rs")).collect();
    plan.change_justifications[3].evidence_truncated = true;
    plan.change_justifications[3]
        .uncertainties
        .push(PlanUncertainty::EvidenceTruncated);
    let report = evaluate(&stored(&plan, &input.binding.subject)).unwrap();
    let text = crate::cli::plan_intelligence_text(&Ok(report));
    assert!(text.contains("Candidate evidence was truncated in the input plan; its citation is outside this display limit."));
    assert!(text.contains("1 evidence item(s) within displayed findings"));
    assert!(text.contains("Review (F1, evidence above)"));
}

#[test]
fn plan_renderer_bounds_untrusted_paths_and_reports_empty_or_unavailable_neutrally() {
    let input = PlanInput::generate(&discovery(), 1).unwrap();
    let mut plan = input.plan;
    plan.change_justifications.clear();
    plan.locations = (0..8)
        .map(|i| location(&format!("path{i}\u{1b}[2J\n\u{202e}{}", "z".repeat(3000))))
        .collect();
    let report = evaluate(&stored(&plan, &input.binding.subject)).unwrap();
    let text = crate::cli::plan_intelligence_text(&Ok(report));
    assert!(!text.contains('\u{1b}'));
    assert!(!text.contains('\u{202e}'));
    assert!(text.contains("\\x1b[2J\\n\\u{202e}"));
    assert!(!text.contains(&"z".repeat(200)));
    assert!(text.contains("CLI display limits: 2 finding(s)"));
    assert!(text.chars().count() <= 12_000);
    plan.locations.clear();
    let empty =
        crate::cli::plan_intelligence_text(&Ok(
            evaluate(&stored(&plan, &input.binding.subject)).unwrap()
        ));
    assert!(
        empty.contains("No additional location findings were produced from retained evidence.")
    );
    assert!(!empty.contains("Review ("));
    let unavailable = crate::cli::plan_intelligence_text(&Err("unsafe\u{1b}[2J detail".into()));
    assert!(unavailable.contains("Review unavailable"));
    assert!(!unavailable.contains("unsafe"));
}
