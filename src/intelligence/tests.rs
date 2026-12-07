use super::*;
use crate::application::analyze_local_repository;
use crate::discovery::{discover_opportunities, discover_opportunities_with_structural};
use std::path::Path;

fn repository() -> GitHubRepository {
    GitHubRepository {
        owner: "example".into(),
        name: "project".into(),
        default_branch: "main".into(),
        commit: "a".repeat(40),
        url: "https://github.com/example/project".into(),
    }
}

fn issue(number: u64, title: &str) -> GitHubIssue {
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
        [2, 1]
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
        (opportunity.ranking.score, enriched[1].ranking.score),
        (73, 26)
    );
    let report = ambiguous_identifier_report(&repo, opportunity, "refresh_cache")
        .unwrap()
        .unwrap();
    let mut reordered = opportunity.clone();
    reordered.structural_evidence.reverse();
    assert_eq!(
        report,
        ambiguous_identifier_report(&repo, &reordered, "refresh_cache")
            .unwrap()
            .unwrap()
    );
    assert_eq!(report.evidence().len(), 3);
    let subject = ContributionSubject::new(&repo, &issues[1]).unwrap();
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
    let mixed_report = ambiguous_identifier_report(&repo, &mixed, "refresh_cache")
        .unwrap()
        .unwrap();
    assert_eq!(mixed_report.evidence().len(), 3);
    assert!(
        mixed_report.findings()[1]
            .uncertainties
            .contains(&Uncertainty::Evidence(
                EvidenceUncertainty::AmbiguousCandidates
            ))
    );

    reordered.structural_evidence_truncated = true;
    let limited = ambiguous_identifier_report(&repo, &reordered, "refresh_cache")
        .unwrap()
        .unwrap();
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
    let incomplete = ambiguous_identifier_report(&repo, &reordered, "refresh_cache")
        .unwrap()
        .unwrap();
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
        ambiguous_identifier_report(&repo, &mixed, "refresh_cache")
            .unwrap()
            .is_none()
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
            Observation::PatchOperation {
                patch_sha256: [hash; 32],
                path: "a.py".into(),
                operation: kind,
            },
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
