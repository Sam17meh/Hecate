use super::*;
use crate::application::{DiscoveryReport, patch_review::ValidatedReview};
use crate::discovery::{
    StructuralEvidence, StructuralEvidenceAssessment as Status, StructuralEvidenceBasis,
    StructuralEvidenceBasisKind,
};
use correspondence::{Assessment::*, evaluate};
use plan::intent::{
    IntentOperation::{self, *},
    StatedEdit,
};

fn edit(path: &str, operation: IntentOperation) -> StatedEdit {
    StatedEdit {
        path: path.into(),
        operation,
        description: (operation == Unspecified).then(|| "investigate".into()),
    }
}

fn discovery(paths: &[&str]) -> DiscoveryReport {
    let mut report = plan::tests::discovery();
    let opportunity = &mut report.opportunities[0];
    let sample = opportunity.matches[0].clone();
    opportunity.matches = paths
        .iter()
        .map(|path| {
            let mut matched = sample.clone();
            matched.file = (*path).into();
            matched
        })
        .collect();
    opportunity.structural_evidence.clear();
    opportunity.structural_evidence_truncated = false;
    report
}

fn candidate(path: &str, status: Status) -> StructuralEvidence {
    StructuralEvidence {
        language: Some(if status == Status::Unsupported {
            LanguageId::Go
        } else {
            LanguageId::Python
        }),
        file: Some(path.into()),
        declaration_id: None,
        symbol_id: None,
        source_range: None,
        parse_status: match status {
            Status::Unsupported => None,
            Status::Partial => Some(ParseStatus::Partial),
            _ => Some(ParseStatus::Complete),
        },
        basis: if status == Status::Heuristic {
            vec![StructuralEvidenceBasis {
                kind: StructuralEvidenceBasisKind::FileNameTokenOverlap,
                detail: "weak".into(),
            }]
        } else {
            vec![]
        },
        assessment: status,
        ambiguous_candidates: vec![],
        explicit_import: None,
        explicit_relationship: None,
    }
}

fn with_workspace(
    mut discovery: DiscoveryReport,
    check: impl FnOnce(&workspace::WorkspaceResult, &ContributionContext, &DiscoveryReport),
) {
    let (root, prepared) = workspace::tests::patch_fixture(&mut discovery);
    let plan = prepared.patch_input().unwrap().generated_plan().unwrap();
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
    check(&prepared, &context, &discovery);
    drop(prepared);
    std::fs::remove_dir_all(root).unwrap();
}

fn has(report: &IntelligenceReport, path: &str, assessment: correspondence::Assessment) -> bool {
    report
        .findings()
        .iter()
        .any(|f| f.id.subject == path && f.id.claim == Claim::Patch(assessment))
}

fn rebuild(report: &IntelligenceReport) -> Result<IntelligenceReport, &'static str> {
    IntelligenceReport::new(
        report.layer,
        report.subject.clone(),
        report.evidence.clone(),
        report.findings.clone(),
        report.recommendations.clone(),
        report.limitations.clone(),
    )
}

#[test]
fn intent_kinds_are_exact_and_reordering_is_deterministic() {
    with_workspace(discovery(&["README.md"]), |workspace, context, _| {
        let input = workspace.patch_input().unwrap();
        for operation in [Add, Modify, Delete, Unspecified] {
            let intent = input
                .bind_intent(&[edit("new.md", operation), edit("README.md", operation)])
                .unwrap();
            let (_, bound) =
                ValidatedReview::validate(workspace, context, &proposal("new"), Some(&intent))
                    .unwrap();
            let report = evaluate(&bound).unwrap();
            let expected = match operation {
                Add => (Direct, KindMismatch),
                Modify => (KindMismatch, Direct),
                Delete => (KindMismatch, KindMismatch),
                Unspecified => (UnableToAssess, Planned),
            };
            assert!(has(&report, "new.md", expected.0));
            assert!(has(&report, "README.md", expected.1));
            assert_eq!(report, evaluate(&bound).unwrap());
            assert_eq!(report, rebuild(&report).unwrap());
            assert!(
                report
                    .findings()
                    .iter()
                    .all(|f| f.impact == Impact::Unassessed)
            );
        }
        let mut edits = [
            edit("new.md", Add),
            edit("new.md", Delete),
            edit("new.md", Unspecified),
            StatedEdit {
                description: Some("another reason".into()),
                ..edit("new.md", Add)
            },
        ];
        let intent = input.bind_intent(&edits).unwrap();
        let mut proposal = proposal("new");
        let (_, bound) =
            ValidatedReview::validate(workspace, context, &proposal, Some(&intent)).unwrap();
        let report = evaluate(&bound).unwrap();
        assert!(has(&report, "new.md", Direct));
        assert!(has(&report, "new.md", KindMismatch));
        for finding in report
            .findings()
            .iter()
            .filter(|f| f.id.subject == "new.md")
        {
            let cited = finding
                .evidence
                .iter()
                .find_map(|id| match id.record().observation() {
                    Observation::PatchComparison(row) => {
                        assert_eq!(row.contextual_edits(), &[edit("new.md", Unspecified)]);
                        Some(row.edits())
                    }
                    _ => None,
                })
                .unwrap();
            let kinds: Vec<_> = cited.iter().map(|edit| edit.operation).collect();
            let advice = match finding.id.claim {
                Claim::Patch(Direct) => {
                    assert_eq!(kinds, [Add, Add]);
                    correspondence::Review::InspectEditAgainstStatement
                }
                Claim::Patch(KindMismatch) => {
                    assert_eq!(kinds, [Delete]);
                    correspondence::Review::ReconcileOperationKinds
                }
                _ => panic!("unexpected assessment"),
            };
            assert!(report.recommendations().iter().any(|r| {
                r.action == ReviewAction::Patch(advice) && r.findings == [finding.id.clone()]
            }));
        }
        assert_eq!(
            report
                .findings()
                .iter()
                .filter(|f| f.id.subject == "new.md")
                .count(),
            2
        );
        proposal.files.reverse();
        edits.reverse();
        let reordered = input.bind_intent(&edits).unwrap();
        let (_, second) =
            ValidatedReview::validate(workspace, context, &proposal, Some(&reordered)).unwrap();
        assert_eq!(report, evaluate(&second).unwrap());
        proposal.files.push(proposal.files[0].clone());
        assert!(ValidatedReview::validate(workspace, context, &proposal, Some(&intent)).is_err());
    });
}

#[test]
fn mixed_intent_context_is_complete_ordered_and_acceptance_bound() {
    with_workspace(discovery(&["README.md"]), |workspace, context, _| {
        let input = workspace.patch_input().unwrap();
        let run = |edits: &[StatedEdit]| {
            let intent = input.bind_intent(edits).unwrap();
            let (_, review) =
                ValidatedReview::validate(workspace, context, &proposal("new"), Some(&intent))
                    .unwrap();
            evaluate(&review).unwrap()
        };
        for (path, kind, expected) in [
            ("new.md", Add, Direct),
            ("README.md", Modify, Direct),
            ("README.md", Delete, KindMismatch),
        ] {
            let described = |operation, text: &str| StatedEdit {
                description: Some(text.into()),
                ..edit(path, operation)
            };
            let mut edits = [
                described(kind, "explicit change"),
                described(Unspecified, "check examples"),
                described(Unspecified, "review migration instructions"),
            ];
            let report = run(&edits);
            assert_eq!(rebuild(&report).unwrap(), report);
            assert_eq!(report.findings().len(), 2);
            assert!(has(&report, path, expected));
            let slot = report
                .evidence()
                .iter()
                .position(|id| {
                    matches!(id.record().observation(),
                        Observation::PatchComparison(row) if row.path() == path)
                })
                .unwrap();
            let Observation::PatchComparison(row) = report.evidence[slot].record().observation()
            else {
                panic!("expected sealed comparison");
            };
            assert_eq!(row.edits(), &edits[..1]);
            assert_eq!(row.contextual_edits(), &edits[1..]);

            edits.reverse();
            let other = run(&edits);
            assert_eq!(report, other);
            // Substitute the equal-valued contextual row and its citation together.
            let mut mixed = report.clone();
            mixed.evidence[slot] = other.evidence[slot].clone();
            for finding in &mut mixed.findings {
                for id in &mut finding.evidence {
                    if *id == report.evidence[slot] {
                        *id = other.evidence[slot].clone();
                    }
                }
            }
            assert!(rebuild(&mixed).is_err());
        }
    });
}

#[test]
fn planned_outside_and_three_omission_categories_are_separate() {
    let mut report = discovery(&["README.md", "inspect.rs", "inspect.rs"]);
    report.opportunities[0]
        .structural_evidence
        .push(candidate("weak.py", Status::Heuristic));
    with_workspace(report, |workspace, context, _| {
        let intent = workspace
            .patch_input()
            .unwrap()
            .bind_intent(&[edit("pending.rs", Delete)])
            .unwrap();
        let (_, bound) =
            ValidatedReview::validate(workspace, context, &proposal("new"), Some(&intent)).unwrap();
        let report = evaluate(&bound).unwrap();
        for (path, expected) in [
            ("README.md", Planned),
            ("new.md", OutsideRecordedScope),
            ("pending.rs", UnmatchedIntent),
            ("inspect.rs", UntouchedLocation),
            ("weak.py", UntouchedCandidate),
        ] {
            assert!(has(&report, path, expected), "{path}");
        }
        assert_eq!(report.findings().len(), 5);
        for finding in report.findings() {
            assert_eq!(
                finding.evidence.len(),
                if matches!(
                    finding.id.claim,
                    Claim::Patch(UnmatchedIntent | UntouchedLocation | UntouchedCandidate)
                ) {
                    3
                } else {
                    2
                }
            );
        }
        assert_eq!(report.recommendations().len(), 5);
    });
}

#[test]
fn inferred_leads_and_unavailable_evidence_preserve_their_basis() {
    let mut discovery = discovery(&[]);
    let cases = [
        (
            "syntax.py",
            Status::CompleteParse,
            Indirect,
            EvidenceUncertainty::NoIssueLinkEvidence,
        ),
        (
            "weak.py",
            Status::Heuristic,
            Indirect,
            EvidenceUncertainty::HeuristicEvidence,
        ),
        (
            "ambiguous.py",
            Status::Ambiguous,
            UnableToAssess,
            EvidenceUncertainty::AmbiguousCandidates,
        ),
        (
            "partial.py",
            Status::Partial,
            UnableToAssess,
            EvidenceUncertainty::PartialParse,
        ),
        (
            "unsupported.go",
            Status::Unsupported,
            UnableToAssess,
            EvidenceUncertainty::UnsupportedLanguage,
        ),
    ];
    let mut files = Vec::new();
    for (path, status, _, _) in cases {
        discovery.opportunities[0]
            .structural_evidence
            .push(candidate(path, status));
        files.push(FilePatch {
            path: path.into(),
            operation: PatchOperation::Create {
                content: "example".into(),
            },
        });
    }
    with_workspace(discovery, |workspace, context, _| {
        let (_, bound) =
            ValidatedReview::validate(workspace, context, &PatchProposal::new(files), None)
                .unwrap();
        let report = evaluate(&bound).unwrap();
        for (path, _, assessment, uncertainty) in cases {
            assert!(has(&report, path, assessment), "{path}");
            let finding = report
                .findings()
                .iter()
                .find(|f| f.id.subject == path)
                .unwrap();
            assert!(
                finding
                    .uncertainties
                    .contains(&Uncertainty::Evidence(uncertainty)),
                "{path}"
            );
            assert_eq!(
                finding.support,
                if assessment == Indirect {
                    ClaimSupport::Inferred
                } else {
                    ClaimSupport::Insufficient
                }
            );
        }
    });
}

#[test]
fn filename_only_test_lead_stays_inferred_and_never_implies_test_coverage() {
    let mut report = discovery(&["widget.rs"]);
    report
        .analysis
        .repository
        .source_files
        .push("widget_test.rs".into());
    with_workspace(report, |workspace, context, _| {
        let proposal = PatchProposal::new(vec![FilePatch {
            path: "widget_test.rs".into(),
            operation: PatchOperation::Create {
                content: "// candidate".into(),
            },
        }]);
        let (_, review) = ValidatedReview::validate(workspace, context, &proposal, None).unwrap();
        let report = evaluate(&review).unwrap();
        assert!(has(&report, "widget_test.rs", Indirect));
        let finding = report
            .findings()
            .iter()
            .find(|f| f.id.subject == "widget_test.rs")
            .unwrap();
        assert!(finding.uncertainties.contains(&Uncertainty::Evidence(
            EvidenceUncertainty::TestRelevanceUnverified
        )));
        assert!(finding.evidence.iter().any(|id| matches!(id.record().observation(),
            Observation::PatchComparison(row) if row.scope().witnesses.len() == 1
            && row.scope().witnesses.contains_key(&plan::scope::ScopeBasis::Heuristic)
            && row.location_index().is_none() && row.candidate_index().is_some() && !row.has_intent())));
    });
}

#[test]
fn missing_and_truncated_scope_do_not_establish_deviation() {
    for truncated in [false, true] {
        let mut report = if truncated {
            discovery(&["other.rs"])
        } else {
            discovery(&[])
        };
        report.opportunities[0].structural_evidence_truncated = truncated;
        with_workspace(report, |workspace, context, _| {
            let (_, bound) =
                ValidatedReview::validate(workspace, context, &proposal("new"), None).unwrap();
            let report = evaluate(&bound).unwrap();
            assert!(has(&report, "new.md", UnableToAssess));
            assert_eq!(
                report
                    .limitations()
                    .contains(&Uncertainty::DiscoveryEvidenceTruncated),
                truncated
            );
        });
    }
}

#[test]
fn exact_plan_instance_is_required_even_when_bindings_compare_equal() {
    with_workspace(discovery(&["README.md"]), |workspace, context, report| {
        let original = workspace.patch_input().unwrap();
        let mut other = plan::PlanInput::generate(report, 1).unwrap();
        assert_eq!(original.original_binding(), other.original_binding());
        for variant in 0..4 {
            if variant != 0 {
                let mut changed = discovery(&["README.md"]);
                changed.github_repository.commit = report.github_repository.commit.clone();
                match variant {
                    1 => changed.github_repository.commit = "c".repeat(40),
                    2 => changed.opportunities[0].issue.body.push(' '),
                    _ => changed.opportunities[0].issue.comments += 1,
                }
                other = plan::PlanInput::generate(&changed, 1).unwrap();
            }
            let intent = other.bind_intent(&[edit("new.md", Add)]).unwrap();
            let (_, review) =
                ValidatedReview::validate(workspace, context, &proposal("new"), Some(&intent))
                    .unwrap();
            assert!(evaluate(&review).is_err());
            assert_eq!(review.into_patch().changes().len(), 2);
        }
    });
}

#[test]
fn equal_acceptances_and_foreign_patches_cannot_supply_citations() {
    with_workspace(discovery(&["README.md"]), |workspace, context, _| {
        let input = workspace.patch_input().unwrap();
        let run = |text| {
            let intent = input.bind_intent(&[edit("new.md", Add)]).unwrap();
            let (_, bound) =
                ValidatedReview::validate(workspace, context, &proposal(text), Some(&intent))
                    .unwrap();
            evaluate(&bound).unwrap()
        };
        let a = run("one");
        let b = run("one");
        assert_eq!(a, b);
        let c = run("two");
        assert_eq!(a.subject, c.subject);
        assert_eq!(a.recommendations(), c.recommendations());
        fn direct(report: &IntelligenceReport) -> &ContributionFinding {
            report
                .findings()
                .iter()
                .find(|f| f.id.claim == Claim::Patch(Direct) && f.id.subject == "new.md")
                .unwrap()
        }
        let first = direct(&a);
        let second = direct(&c);
        assert_eq!(first.id, second.id);
        assert_ne!(first.evidence, second.evidence);
        for other in [&b, &c] {
            let mut mixed = a.clone();
            mixed.findings[0] = other.findings[0].clone();
            assert!(rebuild(&mixed).is_err());
            let mut mixed = a.clone();
            let slot = mixed
                .evidence
                .iter()
                .position(|e| matches!(e.record().observation(), Observation::PatchComparison(_)))
                .unwrap();
            mixed.evidence[slot] = other.evidence[slot].clone();
            assert!(rebuild(&mixed).is_err());
            let mut mixed = a.clone();
            let op = mixed
                .evidence
                .iter()
                .position(|e| matches!(e.record().observation(), Observation::PatchOperation(_)))
                .unwrap();
            mixed.evidence[op] = other.evidence[op].clone();
            assert!(rebuild(&mixed).is_err());
        }
        let mut generic = a.clone();
        generic.evidence.push(
            EvidenceRecord::identify(
                &a.subject,
                Observation::PlanLocationLookup {
                    plan_sha256: input.original_binding().digest,
                    path: "README.md".into(),
                    first_location_index: Some(0),
                },
            )
            .unwrap(),
        );
        assert!(rebuild(&generic).is_err());
        let mut stripped = a.clone();
        stripped
            .evidence
            .retain(|id| matches!(id.record().observation(), Observation::PatchComparison(_)));
        stripped.findings.clear();
        stripped.recommendations.clear();
        assert!(rebuild(&stripped).is_err());
        let mut relabeled = a.clone();
        relabeled.findings[0].support = ClaimSupport::Insufficient;
        assert!(rebuild(&relabeled).is_err());
        let mut partial = a.clone();
        partial.recommendations.pop();
        assert!(rebuild(&partial).is_err());
        let mut partial = a.clone();
        partial
            .evidence
            .retain(|e| matches!(e.record().observation(), Observation::PatchOperation(_)));
        partial.findings.clear();
        assert!(rebuild(&partial).is_err());
        partial.recommendations.clear();
        assert!(rebuild(&partial).is_ok());
    });
}

#[test]
fn saturation_keeps_every_operation_and_never_infers_absence_from_output_limits() {
    let paths: Vec<_> = (0..140).map(|i| format!("file-{i:03}.md")).collect();
    let locations: Vec<_> = paths.iter().map(String::as_str).collect();
    with_workspace(discovery(&locations), |workspace, context, _| {
        let input = workspace.patch_input().unwrap();
        let edits: Vec<_> = (0..MAX_FINDINGS)
            .map(|i| edit(&format!("intent-{i}.md"), Add))
            .collect();
        let intent = input.bind_intent(&edits).unwrap();
        let files = paths
            .iter()
            .rev()
            .take(MAX_PATCH_FILES)
            .map(|path| FilePatch {
                path: path.clone(),
                operation: PatchOperation::Create {
                    content: "new".into(),
                },
            })
            .collect();
        let (_, bound) = ValidatedReview::validate(
            workspace,
            context,
            &PatchProposal::new(files),
            Some(&intent),
        )
        .unwrap();
        let report = evaluate(&bound).unwrap();
        assert_eq!(report.findings().len(), MAX_FINDINGS);
        assert_eq!(report.evidence().len(), MAX_PATCH_FILES + MAX_FINDINGS);
        assert!(
            report
                .limitations()
                .contains(&Uncertainty::ReportOutputTruncated)
        );
        assert!(
            report
                .limitations()
                .iter()
                .any(|u| matches!(u, Uncertainty::PlanMapTruncated(_)))
        );
        for path in paths.iter().rev().take(MAX_PATCH_FILES) {
            assert!(has(&report, path, Planned));
            assert!(report.findings().iter().any(|f| {
                f.id.subject == *path
                    && f.uncertainties
                        .contains(&Uncertainty::CoverageDetailsOmitted)
            }));
        }
        let mut oversized = report.clone();
        oversized
            .evidence
            .resize(MAX_EVIDENCE + 1, report.evidence[0].clone());
        assert!(rebuild(&oversized).is_err());
    });
}

#[test]
fn exact_path_across_reports_without_accepted_intent_stays_planned() {
    use crate::analysis::evidence_reporting::build_evidence_coverage;

    let path = "src/lib.rs";
    with_workspace(plan::tests::discovery(), |workspace, context, discovery| {
        std::fs::create_dir(workspace.checkout_path.join("src")).unwrap();
        let opportunity = opportunity::evaluate(
            &discovery.github_repository,
            &discovery.opportunities[0],
            &discovery.analysis.repository.inventory,
            &build_evidence_coverage(&discovery.analysis.structural_index()),
        )
        .unwrap();
        let plan = plan::evaluate(workspace.patch_input().unwrap()).unwrap();
        let proposal = PatchProposal::new(vec![FilePatch {
            path: path.into(),
            operation: PatchOperation::Create {
                content: "example".into(),
            },
        }]);
        let (_, review) = ValidatedReview::validate(workspace, context, &proposal, None).unwrap();
        let patch = evaluate(&review).unwrap();
        for (report, claim) in [
            (&opportunity, Claim::PathNamed),
            (&plan, Claim::PlanPathReferenceRecorded),
        ] {
            assert_eq!(report.subject, patch.subject);
            assert!(report.recommendations().iter().any(|r| {
                r.action == ReviewAction::InspectReferencedLocation
                    && r.findings
                        .iter()
                        .any(|id| id.claim == claim && id.subject == path)
            }));
        }
        assert!(has(&patch, path, Planned));
        assert!(!has(&patch, path, Direct));
    });
}
