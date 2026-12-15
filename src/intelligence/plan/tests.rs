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
    let repository = super::super::tests::repository();
    let mut issue = super::super::tests::issue(1, &format!("Trace refresh_cache in {path}"));
    issue.body = format!("Check {path}");
    let analysis = analyze_local_repository(root).unwrap();
    let issues = vec![issue];
    let opportunities = discover_opportunities_with_structural(
        &issues,
        &analysis.repository,
        &analysis.module_index,
        &analysis.symbols,
        &analysis.imports,
        &analysis.architecture,
        &analysis.structural_index(),
    );
    DiscoveryReport {
        github_repository: repository,
        issues,
        analysis,
        opportunities,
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
