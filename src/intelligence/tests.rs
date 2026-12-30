use super::*;
use crate::analysis::evidence_reporting::build_evidence_coverage;
use crate::application::analyze_local_repository;
use crate::discovery::{discover_opportunities, discover_opportunities_with_structural};
use std::collections::BTreeSet;
use std::path::Path;

pub(super) fn repository() -> GitHubRepository {
    GitHubRepository {
        id: None,
        owner: "example".into(),
        name: "project".into(),
        default_branch: "main".into(),
        commit: "a".repeat(40),
        url: "https://github.com/example/project".into(),
    }
}

pub(super) fn issue(number: u64, title: &str) -> GitHubIssue {
    GitHubIssue {
        number,
        title: title.into(),
        body: String::new(),
        labels: vec![],
        url: format!("https://github.com/example/project/issues/{number}"),
        comments: 0,
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-02T00:00:00Z".into(),
    }
}

#[test]
fn ambiguous_identifier_preserves_provenance_and_discovery_behavior() {
    let analysis = analyze_local_repository(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier"),
    )
    .unwrap();
    let issues = [
        issue(1, "Typography"),
        issue(4, "Investigate refresh_cache"),
        GitHubIssue {
            labels: vec!["security".into()],
            body: "See src/other.rs".into(),
            ..issue(3, "Investigate")
        },
        issue(2, "Investigate refresh_cache"),
    ];
    let legacy = discover_opportunities(
        &issues,
        &analysis.repository,
        &analysis.module_index,
        &analysis.symbols,
        &analysis.imports,
        &analysis.architecture,
    );
    let enriched = discover_opportunities_with_structural(
        &issues,
        &analysis.repository,
        &analysis.module_index,
        &analysis.symbols,
        &analysis.imports,
        &analysis.architecture,
        &analysis.structural_index(),
    );
    assert_eq!(
        enriched.iter().map(|o| o.issue.number).collect::<Vec<_>>(),
        [2, 4, 3, 1]
    );
    for (opportunity, original) in enriched.iter().zip(&legacy) {
        assert_eq!(opportunity.issue.number, original.issue.number);
        assert_eq!(opportunity.matches, original.matches);
        assert_eq!(opportunity.ranking, original.ranking);
    }
    let repo = repository();
    let opportunity = &enriched[0];
    assert_eq!(opportunity.matches.len(), 2);
    assert!(
        opportunity
            .matches
            .iter()
            .all(|m| m.symbol.as_deref() == Some("refresh_cache") && m.relevance == 90)
    );
    assert_eq!(
        (opportunity.ranking.score, enriched[3].ranking.score),
        (73, 26)
    );
    let coverage = build_evidence_coverage(&analysis.structural_index());
    let evaluate = |opportunity: &ContributionOpportunity| {
        opportunity::evaluate(
            &repo,
            opportunity,
            &analysis.repository.inventory,
            &coverage,
        )
    };
    assert_eq!(enriched[2].ranking.score, 73);
    assert!(enriched[2].ranking.relevance < enriched[1].ranking.relevance);
    let snapshot = enriched.clone();
    for opportunity in &enriched {
        evaluate(opportunity).unwrap();
    }
    assert_eq!(snapshot, enriched);
    let report = evaluate(opportunity).unwrap();
    let mut reordered = opportunity.clone();
    reordered.structural_evidence.reverse();
    assert_eq!(report, evaluate(&reordered).unwrap());
    assert_eq!(report.evidence().len(), 3);
    let subject = ContributionSubject::new(&repo, &opportunity.issue).unwrap();
    let mut locations = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for evidence in report.evidence() {
        assert_eq!(evidence.record().subject(), &subject);
        if let Observation::Declaration {
            declaration,
            path,
            language,
            range,
            identifier,
            ..
        } = evidence.record().observation()
        {
            assert_eq!(*language, LanguageId::Rust);
            assert_eq!(identifier, "refresh_cache");
            ids.insert(declaration);
            locations.insert((path.replace('\\', "/"), range.start_line, range.end_line));
            assert!(
                analysis
                    .structural
                    .declarations
                    .iter()
                    .any(|d| &d.id == declaration && d.file == *path && d.range == *range)
            );
        }
    }
    assert_eq!(ids.len(), 2);
    assert_eq!(
        locations,
        [("src/lib.rs".into(), 3, 3), ("src/other.rs".into(), 1, 1)].into()
    );
    let [direct, inferred] = report.findings() else {
        panic!("expected two claims")
    };
    assert_eq!(direct.id.claim, Claim::IdentifierNamed);
    assert_eq!(direct.support, ClaimSupport::DirectObservation);
    assert!(
        matches!(&direct.evidence[..], [id] if matches!(id.record().observation(), Observation::IssueNamesIdentifier { identifier } if identifier == "refresh_cache"))
    );
    assert_eq!(inferred.id.claim, Claim::CandidateRelevance);
    assert_eq!(inferred.support, ClaimSupport::Inferred);
    assert_eq!(inferred.impact, Impact::Unassessed);
    assert!(inferred.uncertainties.contains(&Uncertainty::Evidence(
        EvidenceUncertainty::AmbiguousCandidates
    )));
    assert_eq!(inferred.evidence, report.evidence());
    assert_eq!(
        report.recommendations(),
        &[Recommendation {
            action: ReviewAction::InvestigateWhichDeclarationIsRelevant,
            findings: vec![inferred.id.clone()]
        }]
    );
    // Discovery tests identifier uniqueness within each language. Its records can
    // each be unambiguous while the issue mention still has multiple candidates.
    let mut mixed = opportunity.clone();
    for entry in &mut mixed.structural_evidence {
        entry.assessment = StructuralEvidenceAssessment::ExactReference;
        entry.ambiguous_candidates.clear();
        if entry
            .file
            .as_deref()
            .is_some_and(|p| p.ends_with("other.rs"))
        {
            entry.language = Some(LanguageId::Python);
            entry.file = Some("pkg/other.py".into());
            entry.declaration_id = Some(StructuralId("python:pkg/other.py:refresh_cache".into()));
            entry.symbol_id = None;
        }
    }
    let mixed_report = evaluate(&mixed).unwrap();
    assert_eq!(mixed_report.evidence().len(), 3);
    assert!(
        mixed_report.findings()[1]
            .uncertainties
            .contains(&Uncertainty::Evidence(
                EvidenceUncertainty::AmbiguousCandidates
            ))
    );

    reordered.structural_evidence_truncated = true;
    let limited = evaluate(&reordered).unwrap();
    assert_eq!(
        limited.limitations(),
        &[Uncertainty::Evidence(
            EvidenceUncertainty::EvidenceTruncated
        )]
    );
    // The discovery-wide evidence limit can cut off a known ambiguous group.
    reordered
        .structural_evidence
        .retain(|entry| entry.file.as_deref().is_some_and(|p| p.ends_with("lib.rs")));
    let incomplete = evaluate(&reordered).unwrap();
    assert_eq!(incomplete.evidence().len(), 2);
    assert_eq!(incomplete.limitations(), limited.limitations());
    assert!(
        incomplete.findings()[1]
            .uncertainties
            .contains(&Uncertainty::Evidence(
                EvidenceUncertainty::AmbiguousCandidates
            ))
    );
    mixed
        .structural_evidence
        .retain(|entry| entry.language == Some(LanguageId::Rust));
    mixed.structural_evidence_truncated = true;
    assert!(
        !evaluate(&mixed)
            .unwrap()
            .findings()
            .iter()
            .any(|f| f.uncertainties.contains(&Uncertainty::Evidence(
                EvidenceUncertainty::AmbiguousCandidates
            )))
    );
}

#[test]
fn observation_identity_includes_the_source_and_the_fact() {
    let mut repo = repository();
    let mut issue = issue(7, "A");
    let subject = ContributionSubject::new(&repo, &issue).unwrap();
    let declaration = |scope: &ContributionSubject, line| {
        EvidenceRecord::identify(
            scope,
            Observation::Declaration {
                identifier: "A".into(),
                declaration: StructuralId("decl".into()),
                language: LanguageId::Python,
                path: "a.py".into(),
                range: SourceRange::from_lines(line, line).unwrap(),
                parse_status: Some(ParseStatus::Complete),
            },
        )
        .unwrap()
    };
    let original = declaration(&subject, 1);
    assert_eq!(original, declaration(&subject, 1));
    assert_ne!(original, declaration(&subject, 2));
    issue.body = "Version with the same timestamp".into();
    assert_ne!(
        original,
        declaration(&ContributionSubject::new(&repo, &issue).unwrap(), 1)
    );
    issue.body.clear();
    let previous_update = std::mem::replace(&mut issue.updated_at, "2026-01-03T00:00:00Z".into());
    assert_ne!(
        original,
        declaration(&ContributionSubject::new(&repo, &issue).unwrap(), 1)
    );
    issue.updated_at = previous_update;
    repo.commit = "b".repeat(40);
    assert_ne!(
        original,
        declaration(&ContributionSubject::new(&repo, &issue).unwrap(), 1)
    );
    let operation = |hash, kind| {
        EvidenceRecord::identify(
            &subject,
            patch::test_operation(&subject, [hash; 32], "a.py", kind),
        )
        .unwrap()
    };
    assert_ne!(
        operation(1, OperationKind::Create),
        operation(2, OperationKind::Create)
    );
    assert_ne!(
        operation(1, OperationKind::Create),
        operation(1, OperationKind::Replace)
    );
    let plan_lookup = |digest| {
        EvidenceRecord::identify(
            &subject,
            Observation::PlanJustificationLookup {
                plan_sha256: [digest; 32],
                path: "a.py".into(),
                outcome: PlanLookupOutcome::MissingFromRetainedCandidates,
            },
        )
        .unwrap()
    };
    assert_ne!(plan_lookup(1), plan_lookup(2));
    assert_ne!(plan_lookup(1), operation(1, OperationKind::Create));
}

#[test]
fn report_rejects_dangling_duplicate_foreign_and_oversized_inputs() {
    let scope = ContributionSubject::new(&repository(), &issue(1, "A")).unwrap();
    let mention = |scope: &ContributionSubject| {
        EvidenceRecord::identify(
            scope,
            Observation::IssueNamesIdentifier {
                identifier: "A".into(),
            },
        )
        .unwrap()
    };
    let evidence = mention(&scope);
    let finding = ContributionFinding {
        id: FindingId {
            claim: Claim::IdentifierNamed,
            subject: "A".into(),
        },
        impact: Impact::Unassessed,
        support: ClaimSupport::DirectObservation,
        evidence: vec![evidence.clone()],
        uncertainties: vec![],
    };
    let advice = Recommendation {
        action: ReviewAction::InvestigateWhichDeclarationIsRelevant,
        findings: vec![finding.id.clone()],
    };
    let build =
        |e, f, r| IntelligenceReport::new(Layer::Opportunity, scope.clone(), e, f, r, vec![]);
    assert!(build(vec![], vec![finding.clone()], vec![]).is_err());
    assert!(build(vec![], vec![], vec![advice.clone()]).is_err());
    assert!(build(vec![evidence.clone(); 2], vec![], vec![]).is_err());
    assert!(build(vec![evidence.clone()], vec![finding.clone(); 2], vec![]).is_err());
    let other = ContributionSubject::new(&repository(), &issue(2, "A")).unwrap();
    assert!(build(vec![mention(&other)], vec![], vec![]).is_err());
    assert_eq!(
        build(vec![evidence.clone(); MAX_EVIDENCE + 1], vec![], vec![]).unwrap_err(),
        "report collection limit exceeded"
    );
    assert_eq!(
        build(vec![], vec![finding.clone(); MAX_FINDINGS + 1], vec![]).unwrap_err(),
        "report collection limit exceeded"
    );
    assert_eq!(
        build(vec![], vec![], vec![advice; MAX_RECOMMENDATIONS + 1]).unwrap_err(),
        "report collection limit exceeded"
    );
    let too_many_refs = ContributionFinding {
        evidence: vec![evidence.clone(); MAX_REFERENCES + 1],
        ..finding
    };
    assert_eq!(
        build(vec![evidence], vec![too_many_refs], vec![]).unwrap_err(),
        "report collection limit exceeded"
    );
}

#[test]
fn absent_truncated_ambiguous_and_legacy_evidence_remain_distinct() {
    let scope = ContributionSubject::new(&repository(), &issue(1, "A")).unwrap();
    let limitations = vec![
        Uncertainty::LegacyMetadataUnavailable,
        Uncertainty::Evidence(EvidenceUncertainty::EvidenceTruncated),
        Uncertainty::Evidence(EvidenceUncertainty::NoSupportingEvidence),
        Uncertainty::Evidence(EvidenceUncertainty::AmbiguousCandidates),
    ];
    let report = IntelligenceReport::new(
        Layer::Plan,
        scope,
        vec![],
        vec![],
        vec![],
        limitations.clone(),
    )
    .unwrap();
    assert_eq!(report.limitations().len(), limitations.len());
    assert!(
        limitations
            .iter()
            .all(|item| report.limitations().contains(item))
    );
    assert!(report.findings().is_empty());
    assert!(report.recommendations().is_empty());
}

#[test]
fn missing_plan_justification_can_request_investigation_with_unassessed_impact() {
    let subject = ContributionSubject::new(&repository(), &issue(7, "Refresh")).unwrap();
    let lookup = EvidenceRecord::identify(
        &subject,
        Observation::PlanJustificationLookup {
            plan_sha256: [3; 32],
            path: "src/other.rs".into(),
            outcome: PlanLookupOutcome::MissingFromRetainedCandidates,
        },
    )
    .unwrap();
    let id = FindingId {
        claim: Claim::PlanJustificationUnavailable,
        subject: "src/other.rs".into(),
    };
    let finding = ContributionFinding {
        id: id.clone(),
        evidence: vec![lookup.clone()],
        support: ClaimSupport::DirectObservation,
        impact: Impact::Unassessed,
        uncertainties: vec![Uncertainty::Evidence(
            EvidenceUncertainty::NoSupportingEvidence,
        )],
    };
    let review = Recommendation {
        action: ReviewAction::InvestigatePlanJustification,
        findings: vec![id],
    };
    let report = IntelligenceReport::new(
        Layer::Plan,
        subject,
        vec![lookup],
        vec![finding],
        vec![review.clone()],
        vec![],
    )
    .unwrap();
    assert_eq!(report.findings()[0].impact, Impact::Unassessed);
    assert_eq!(report.recommendations(), &[review]);
}

#[test]
fn filename_overlap_projects_only_the_heuristic_observation() {
    let scope = ContributionSubject::new(&repository(), &issue(1, "cache")).unwrap();
    let basis = StructuralEvidenceBasis {
        kind: StructuralEvidenceBasisKind::FileNameTokenOverlap,
        detail: "cache".into(),
    };
    let entry = StructuralEvidence {
        language: Some(LanguageId::Python),
        file: Some("pkg/cache.py".into()),
        declaration_id: None,
        symbol_id: None,
        source_range: None,
        parse_status: None,
        basis: vec![basis.clone()],
        assessment: StructuralEvidenceAssessment::Heuristic,
        ambiguous_candidates: vec![],
        explicit_import: None,
        explicit_relationship: None,
    };
    let observed = EvidenceRecord::from_discovery(&scope, &entry, &basis).unwrap();
    assert_eq!(observed.len(), 1);
    assert_eq!(
        observed[0].record().observation(),
        &Observation::FilenameTokenOverlap {
            token: "cache".into(),
            path: "pkg/cache.py".into(),
            language: LanguageId::Python
        }
    );
}

fn path_scenario() -> (
    ContributionOpportunity,
    crate::inspection::RepositoryInventory,
    crate::analysis::evidence_reporting::EvidenceCoverageSummary,
) {
    let analysis = analyze_local_repository(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_identifier"),
    )
    .unwrap();
    let index = analysis.structural_index();
    let issues = [GitHubIssue {
        body: "See src/other.rs".into(),
        ..issue(5, "Investigate")
    }];
    let mut opportunities = discover_opportunities_with_structural(
        &issues,
        &analysis.repository,
        &analysis.module_index,
        &analysis.symbols,
        &analysis.imports,
        &analysis.architecture,
        &index,
    );
    let coverage = build_evidence_coverage(&index);
    (
        opportunities.remove(0),
        analysis.repository.inventory,
        coverage,
    )
}

#[test]
fn exact_paths_and_repeated_filename_leads_preserve_reference_precision() {
    let (mut op, inventory, coverage) = path_scenario();
    assert!(
        op.structural_evidence
            .iter()
            .any(|e| e.declaration_id.is_some())
    );
    op.structural_evidence
        .extend(op.structural_evidence.clone());
    let report = opportunity::evaluate(&repository(), &op, &inventory, &coverage).unwrap();
    assert!(report.evidence().iter().all(|id| !matches!(
        id.record().observation(),
        Observation::IssueNamesIdentifier { .. } | Observation::Declaration { .. }
    )));
    let path = report
        .findings()
        .iter()
        .find(|f| f.id.claim == Claim::PathNamed)
        .unwrap();
    assert_eq!(path.support, ClaimSupport::DirectObservation);
    assert!(
        path.evidence
            .iter()
            .any(|e| matches!(e.record().observation(),
        Observation::ExactPathReference { reference, .. } if reference == "src/other.rs"))
    );
    assert!(path.evidence.iter().any(|e| matches!(
        e.record().observation(),
        Observation::PathInventory {
            detection: LanguageDetection::Detected(LanguageId::Rust),
            ..
        }
    )));
    let filenames: Vec<_> = report
        .findings()
        .iter()
        .filter(|f| f.id.claim == Claim::FilenameLead)
        .collect();
    assert_eq!(filenames.len(), 1);
    assert_eq!(filenames[0].evidence.len(), 1);
    assert_eq!(filenames[0].support, ClaimSupport::Inferred);
}

#[test]
fn candidate_language_and_parse_limits_are_attributed_to_the_exact_path() {
    let (mut op, mut inventory, mut coverage) = path_scenario();
    let mut entry = op.structural_evidence[0].clone();
    entry.file = Some("include/sample.h".into());
    entry.language = Some(LanguageId::C);
    entry.parse_status = Some(ParseStatus::Partial);
    entry.basis = vec![StructuralEvidenceBasis {
        kind: StructuralEvidenceBasisKind::ExactPathReference,
        detail: "include/sample.h".into(),
    }];
    op.structural_evidence = vec![entry];
    let mut header = inventory.files[0].clone();
    header.path = "include/sample.h".into();
    header.language = LanguageDetection::Ambiguous(vec![LanguageId::Cpp, LanguageId::C]);
    inventory.files.push(header.clone());
    header.path = "unrelated.h".into();
    inventory.files.push(header);
    coverage.repository_exclusions_without_language = 1;
    coverage.details_truncated = true;
    coverage.inventory_truncated = true;
    let report = opportunity::evaluate(&repository(), &op, &inventory, &coverage).unwrap();
    let attribution = report
        .findings()
        .iter()
        .find(|f| f.id.claim == Claim::LanguageAttribution)
        .unwrap();
    assert_eq!(attribution.id.subject, "include/sample.h");
    assert_eq!(report.findings().len(), 2);
    assert!(attribution.evidence.iter().any(|e| matches!(e.record().observation(),
        Observation::PathInventory { detection: LanguageDetection::Ambiguous(langs), .. } if langs == &[LanguageId::C, LanguageId::Cpp])));
    let path = report
        .findings()
        .iter()
        .find(|f| f.id.claim == Claim::PathNamed)
        .unwrap();
    assert!(
        path.uncertainties
            .contains(&Uncertainty::Evidence(EvidenceUncertainty::PartialParse))
    );
    for limit in [
        Uncertainty::InventoryIncomplete,
        Uncertainty::RepositoryExclusions,
        Uncertainty::CoverageDetailsOmitted,
    ] {
        assert!(report.limitations().contains(&limit));
        assert!(!path.uncertainties.contains(&limit));
    }
    op.structural_evidence[0].parse_status = None;
    op.structural_evidence[0].assessment = StructuralEvidenceAssessment::InventoryOnly;
    let report = opportunity::evaluate(&repository(), &op, &inventory, &coverage).unwrap();
    assert!(report.findings().iter().any(|f| {
        f.uncertainties
            .contains(&Uncertainty::Evidence(EvidenceUncertainty::InventoryOnly))
    }));
}

#[test]
fn real_ambiguous_header_uses_path_inventory_and_truncation_stays_separate() {
    let analysis = analyze_local_repository(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_header"),
    )
    .unwrap();
    let header = analysis
        .repository
        .inventory
        .files
        .iter()
        .find(|record| record.path == "include/shared.h")
        .unwrap();
    assert_eq!(
        header.language,
        LanguageDetection::Ambiguous(vec![LanguageId::C, LanguageId::Cpp])
    );
    let index = analysis.structural_index();
    let issue = GitHubIssue {
        body: "Please inspect include/shared.h".into(),
        ..issue(9, "Header behavior")
    };
    let mut opportunities = discover_opportunities_with_structural(
        std::slice::from_ref(&issue),
        &analysis.repository,
        &analysis.module_index,
        &analysis.symbols,
        &analysis.imports,
        &analysis.architecture,
        &index,
    );
    let opportunity = opportunities.remove(0);
    let coverage = build_evidence_coverage(&index);
    let report = opportunity::evaluate(
        &repository(),
        &opportunity,
        &analysis.repository.inventory,
        &coverage,
    )
    .unwrap();
    let language_finding = report
        .findings()
        .iter()
        .find(|f| f.id.claim == Claim::LanguageAttribution && f.id.subject == "include/shared.h")
        .unwrap();
    let retained = language_finding
        .evidence
        .iter()
        .find_map(|id| match id.record().observation() {
            Observation::PathInventory {
                path,
                detection: LanguageDetection::Ambiguous(candidates),
            } if path == "include/shared.h" => Some(candidates),
            _ => None,
        })
        .unwrap();
    assert_eq!(retained, &[LanguageId::C, LanguageId::Cpp]);
    assert!(
        report
            .recommendations()
            .iter()
            .any(
                |recommendation| recommendation.action == ReviewAction::CheckLanguageUsage
                    && recommendation.findings == [language_finding.id.clone()]
            )
    );

    let mut only_truncated = opportunity;
    only_truncated.structural_evidence.retain(|e| {
        e.file.as_deref() == Some("include/shared.h")
            && e.basis
                .iter()
                .any(|b| b.kind == StructuralEvidenceBasisKind::ExactPathReference)
    });
    only_truncated.structural_evidence_truncated = true;
    let mut inventory = analysis.repository.inventory.clone();
    let header = inventory
        .files
        .iter_mut()
        .find(|record| record.path == "include/shared.h")
        .unwrap();
    header.language = LanguageDetection::Detected(LanguageId::C);
    let report =
        opportunity::evaluate(&repository(), &only_truncated, &inventory, &coverage).unwrap();
    assert!(
        !report
            .findings()
            .iter()
            .any(
                |finding| finding.uncertainties.contains(&Uncertainty::Evidence(
                    EvidenceUncertainty::AmbiguousCandidates
                ))
            )
    );
    assert!(report.limitations().contains(&Uncertainty::Evidence(
        EvidenceUncertainty::EvidenceTruncated
    )));
}

#[test]
fn disposition_suggestions_require_an_explicit_label_and_keep_its_spelling() {
    let (mut op, inventory, coverage) = path_scenario();
    op.structural_evidence.clear();
    op.issue.title = "Duplicate, resolved: refresh_cache".into();
    op.issue.labels = vec!["possibly resolved".into(), "not a duplicate".into()];
    let empty = opportunity::evaluate(&repository(), &op, &inventory, &coverage).unwrap();
    assert!(empty.findings().is_empty() && empty.recommendations().is_empty());
    assert!(empty.limitations().contains(&Uncertainty::Evidence(
        EvidenceUncertainty::NoSupportingEvidence
    )));
    op.issue
        .labels
        .extend(["Duplicate".into(), "resolved".into(), "Duplicate".into()]);
    let report = opportunity::evaluate(&repository(), &op, &inventory, &coverage).unwrap();
    assert_eq!(report.findings().len(), 2);
    for (label, action) in [
        ("Duplicate", ReviewAction::VerifyCanonicalIssue),
        ("resolved", ReviewAction::VerifyReportedFix),
    ] {
        let finding = report
            .findings()
            .iter()
            .find(|f| f.id.subject == label)
            .unwrap();
        assert_eq!(finding.id.claim, Claim::LabelRecorded);
        assert_eq!(finding.impact, Impact::Unassessed);
        assert_eq!(
            finding.evidence[0].record().observation(),
            &Observation::IssueLabel {
                label: label.into()
            }
        );
        assert!(
            report
                .recommendations()
                .iter()
                .any(|r| r.action == action && r.findings == [finding.id.clone()])
        );
    }
}

#[test]
fn bounded_opportunity_reports_preserve_citations_under_permutation() {
    let (mut op, inventory, coverage) = path_scenario();
    let template = op.structural_evidence[0].clone();
    for (paths, tokens) in [
        (MAX_FINDINGS + 1, 1),
        (1, MAX_REFERENCES + 1),
        (5, MAX_REFERENCES),
    ] {
        op.structural_evidence.clear();
        for p in 0..paths {
            for t in 0..tokens {
                let mut entry = template.clone();
                entry.file = Some(format!("path-{p}"));
                entry.basis = vec![StructuralEvidenceBasis {
                    kind: StructuralEvidenceBasisKind::FileNameTokenOverlap,
                    detail: format!("token-{t}"),
                }];
                op.structural_evidence.push(entry);
            }
        }
        let evaluate = |op: &ContributionOpportunity| {
            opportunity::evaluate(&repository(), op, &inventory, &coverage).unwrap()
        };
        let report = evaluate(&op);
        op.structural_evidence.reverse();
        assert_eq!(report, evaluate(&op));
        assert!(report.limitations().contains(&Uncertainty::Evidence(
            EvidenceUncertainty::EvidenceTruncated
        )));
        assert!(report.evidence().len() <= MAX_EVIDENCE && report.findings().len() <= MAX_FINDINGS);
        assert!(!report.recommendations().is_empty());
        for r in report.recommendations() {
            for id in &r.findings {
                let f = report.findings().iter().find(|f| &f.id == id).unwrap();
                assert!(!f.evidence.is_empty() && f.evidence.len() <= MAX_REFERENCES);
                assert!(f.evidence.iter().all(|e| report.evidence().contains(e)));
            }
        }
    }
}

#[test]
fn disposition_labels_coexist_with_path_advice_without_changing_subject() {
    let (mut op, inventory, coverage) = path_scenario();
    let evaluate = |op: &ContributionOpportunity| {
        opportunity::evaluate(&repository(), op, &inventory, &coverage).unwrap()
    };
    let original = evaluate(&op);
    op.issue.labels = vec!["resolved".into(), "duplicate".into()];
    let labeled = evaluate(&op);
    assert_eq!(original.subject, labeled.subject);
    let actions: Vec<_> = labeled.recommendations().iter().map(|r| r.action).collect();
    assert!(actions.contains(&ReviewAction::InspectReferencedLocation));
    assert!(actions.contains(&ReviewAction::VerifyCanonicalIssue));
    assert!(actions.contains(&ReviewAction::VerifyReportedFix));
    assert!(actions.is_sorted());
    op.issue.labels.reverse();
    assert_eq!(evaluate(&op), labeled);
}
