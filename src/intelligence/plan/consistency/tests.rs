use super::*;
use crate::analysis::structural::{SourceUnitKind, StructuralFile, StructuralRelationship};
use crate::intelligence::plan::tests::{discovery, stored};

fn file(report: &mut DiscoveryReport, path: &str, language: LanguageId, status: ParseStatus) {
    report.analysis.structural.files.push(StructuralFile {
        id: StructuralId(path.into()),
        path: path.into(),
        language,
        unit_kind: SourceUnitKind::RustSourceFile,
        parse_status: status,
    });
}
fn relation(source: &str, target: &str) -> StructuralRelationship {
    StructuralRelationship {
        source: StructuralId(source.into()),
        target: Some(StructuralId(target.into())),
        target_candidates: vec![],
        target_path: Some(target.into()),
        kind: RelationshipKind::ModuleDependency,
        details: LanguageRelationshipDetails::RustModuleDeclaration {
            module_name: target.into(),
            module_context: vec![],
        },
    }
}
fn fixture() -> DiscoveryReport {
    let mut d = discovery();
    for p in ["outside.rs", "target.rs", "other.rs"] {
        file(&mut d, p, LanguageId::Rust, ParseStatus::Complete);
    }
    d.analysis
        .structural
        .relationships
        .push(relation("outside.rs", "target.rs"));
    d
}
fn check(path: &str, target: &str) -> RelationshipCheck {
    RelationshipCheck {
        edit: StatedEdit {
            path: path.into(),
            operation: IntentOperation::Modify,
            description: None,
        },
        kind: RelationshipKind::ModuleDependency,
        target_path: target.into(),
    }
}
fn review(input: &PlanInput, checks: &[RelationshipCheck]) -> IntelligenceReport {
    let edits: BTreeSet<_> = checks.iter().map(|c| c.edit.clone()).collect();
    let intent = input
        .bind_intent(&edits.into_iter().collect::<Vec<_>>())
        .unwrap();
    let bound = input.bind_consistency_checks(&intent, checks).unwrap();
    evaluate_consistency(input, &intent, &bound).unwrap()
}
fn lookup(report: &IntelligenceReport) -> (LookupOutcome, Option<&PathCoverage>, usize) {
    report
        .evidence()
        .iter()
        .find_map(|e| match e.record().observation() {
            Observation::RelationshipReview {
                observation:
                    RelationshipObservation::Lookup {
                        outcome,
                        coverage,
                        citations_omitted,
                        ..
                    },
                ..
            } => Some((*outcome, coverage.as_ref(), *citations_omitted)),
            _ => None,
        })
        .unwrap()
}
fn integrity(report: &IntelligenceReport, count: usize) {
    assert_eq!(report.findings().len(), count);
    for f in report.findings() {
        assert_eq!(f.impact, Impact::Unassessed);
        assert!(f.evidence.iter().all(|e| report.evidence().contains(e)));
        assert!(
            f.evidence
                .iter()
                .any(|e| matches!(e.record().observation(), Observation::StatedEdit { .. }))
        );
        for predicate in [0, 1] {
            assert!(f.evidence.iter().any(|e| match e.record().observation() {
                Observation::RelationshipReview { observation, .. } => matches!(
                    (predicate, observation),
                    (0, RelationshipObservation::Check(_))
                        | (1, RelationshipObservation::Lookup { .. })
                ),
                _ => false,
            }));
        }
    }
    assert!(report.recommendations().iter().all(|r| {
        r.findings
            .iter()
            .all(|id| report.findings().iter().any(|f| &f.id == id))
    }));
    assert_eq!(
        IntelligenceReport::new(
            Layer::Plan,
            report.subject.clone(),
            report.evidence.clone(),
            report.findings.clone(),
            report.recommendations.clone(),
            report.limitations.clone()
        )
        .unwrap(),
        *report
    );
}

#[test]
fn outside_plan_path_uses_original_projection_and_preserves_plan_and_existing_reports() {
    let mut d = fixture();
    let normal = PlanInput::generate(&d, 1).unwrap();
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert!(!input.plan.locations.iter().any(|l| l.file == "outside.rs"));
    assert_eq!(normal.plan, input.plan);
    assert_eq!(
        encode_plan(&normal.plan).unwrap(),
        encode_plan(&input.plan).unwrap()
    );
    assert_eq!(
        super::super::evaluate(&normal),
        super::super::evaluate(&input)
    );
    let c = check("outside.rs", "target.rs");
    let before = review(&input, &[c.clone()]);
    d.analysis.structural.relationships.clear();
    d.github_repository.commit = "newer-revision".into();
    assert_eq!(before, review(&input, &[c]));
    assert_eq!(lookup(&before).0, LookupOutcome::MatchingObservations);
    integrity(&before, 1);
}

#[test]
fn complete_negative_is_exact_and_only_describes_retained_model() {
    let input = PlanInput::generate_with_relationships(&fixture(), 1).unwrap();
    for target in ["other.rs", "Target.rs", "dir/target.rs"] {
        let r = review(&input, &[check("outside.rs", target)]);
        assert_eq!(lookup(&r).0, LookupOutcome::NoMatchingRelationship);
        assert_eq!(
            lookup(&r).1.unwrap().analysis,
            AnalysisAvailability::CompleteRetainedModel
        );
        assert!(
            r.findings()[0]
                .uncertainties
                .contains(&Uncertainty::Evidence(
                    EvidenceUncertainty::StructuralCapabilityPartial
                ))
        );
        integrity(&r, 1);
    }
}

#[test]
fn omitted_paths_and_unavailable_context_are_not_negative_lookups() {
    let mut d = fixture();
    for i in 0..70 {
        file(
            &mut d,
            &format!("a{i:03}.rs"),
            LanguageId::Rust,
            ParseStatus::Complete,
        );
    }
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(input.consistency.as_ref().unwrap().paths.len(), MAX_PATHS);
    let r = review(&input, &[check("outside.rs", "target.rs")]);
    assert_eq!(lookup(&r).0, LookupOutcome::PathNotRetained);
    assert!(
        r.limitations()
            .contains(&Uncertainty::CoverageDetailsOmitted)
    );
    for input in [
        PlanInput::generate(&d, 1).unwrap(),
        stored(&input.plan, &input.binding.subject),
    ] {
        let r = review(&input, &[check("outside.rs", "target.rs")]);
        assert_eq!(lookup(&r).0, LookupOutcome::ContextUnavailable);
        integrity(&r, 1);
    }
}

#[test]
fn fact_omissions_are_path_specific_and_do_not_manufacture_ambiguity() {
    let mut d = fixture();
    for i in 0..300 {
        let mut r = relation("outside.rs", "target.rs");
        r.details = LanguageRelationshipDetails::RustModuleDeclaration {
            module_name: format!("m{i:03}"),
            module_context: vec![],
        };
        d.analysis.structural.relationships.push(r);
    }
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    let r = review(&input, &[check("outside.rs", "absent.rs")]);
    assert_eq!(lookup(&r).0, LookupOutcome::FactsOmitted);
    assert!(!lookup(&r).1.unwrap().ambiguous_targets);
    assert_eq!(
        lookup(&review(&input, &[check("other.rs", "absent.rs")])).0,
        LookupOutcome::NoMatchingRelationship
    );
    let matching = review(&input, &[check("outside.rs", "target.rs")]);
    assert_eq!(lookup(&matching).0, LookupOutcome::MatchingObservations);
    assert!(lookup(&matching).2 > 0);
    assert!(
        matching
            .limitations()
            .contains(&Uncertainty::ReportOutputTruncated)
    );
    integrity(&matching, 1);
}

#[test]
fn ambiguous_targets_remain_ambiguous_even_when_whole_fact_is_omitted() {
    let mut d = fixture();
    let mut r = relation("outside.rs", "target.rs");
    r.target = None;
    r.target_candidates = vec![
        StructuralId("target.rs".into()),
        StructuralId("other.rs".into()),
    ];
    d.analysis.structural.relationships = vec![r.clone()];
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    let report = review(&input, &[check("outside.rs", "other.rs")]);
    assert_eq!(lookup(&report).0, LookupOutcome::MatchingObservations);
    assert!(
        report.findings()[0]
            .uncertainties
            .contains(&Uncertainty::Evidence(
                EvidenceUncertainty::AmbiguousCandidates
            ))
    );
    r.target_candidates = (0..17)
        .map(|i| StructuralId(format!("missing-{i}")))
        .collect();
    d.analysis.structural.relationships = vec![r];
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    let report = review(&input, &[check("outside.rs", "other.rs")]);
    assert_eq!(lookup(&report).0, LookupOutcome::FactsOmitted);
    assert!(lookup(&report).1.unwrap().ambiguous_targets);
    integrity(&report, 1);
}

#[test]
fn partial_failed_and_not_parsed_sources_never_support_negative_lookups() {
    for (status, uncertainty) in [
        (ParseStatus::Partial, EvidenceUncertainty::PartialParse),
        (ParseStatus::Failed, EvidenceUncertainty::ParseFailed),
        (ParseStatus::NotParsed, EvidenceUncertainty::NotParsed),
    ] {
        let mut d = fixture();
        d.analysis
            .structural
            .files
            .iter_mut()
            .find(|f| f.path == "outside.rs")
            .unwrap()
            .parse_status = status;
        let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
        let r = review(&input, &[check("outside.rs", "absent.rs")]);
        assert_eq!(lookup(&r).0, LookupOutcome::AnalysisUnavailable);
        assert!(
            r.findings()[0]
                .uncertainties
                .contains(&Uncertainty::Evidence(uncertainty))
        );
        integrity(&r, 1);
    }
}

#[test]
fn unsupported_inventory_path_is_unavailable_and_unresolved_targets_prevent_absence() {
    let mut d = fixture();
    let mut inventory = d.analysis.repository.inventory.files[0].clone();
    inventory.path = "unsupported.go".into();
    inventory.language = LanguageDetection::Detected(LanguageId::Go);
    d.analysis.repository.inventory.files.push(inventory);
    let mut relation = relation("outside.rs", "target.rs");
    relation.target = None;
    relation.target_path = None;
    d.analysis.structural.relationships = vec![relation];
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    let r = review(&input, &[check("unsupported.go", "target.rs")]);
    assert_eq!(
        lookup(&r).1.unwrap().analysis,
        AnalysisAvailability::Unsupported
    );
    assert_eq!(lookup(&r).0, LookupOutcome::AnalysisUnavailable);
    assert_eq!(
        lookup(&review(&input, &[check("outside.rs", "absent.rs")])).0,
        LookupOutcome::AnalysisUnavailable
    );
}

#[test]
fn duplicate_projections_do_not_consume_capacity_and_capture_order_is_deterministic() {
    let mut d = fixture();
    let original = PlanInput::generate_with_relationships(&d, 1).unwrap();
    for _ in 0..300 {
        d.analysis
            .structural
            .relationships
            .push(relation("outside.rs", "target.rs"));
    }
    d.analysis.structural.relationships.reverse();
    d.analysis.structural.files.reverse();
    d.analysis.repository.inventory.files.reverse();
    let repeated = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        review(&original, &[check("outside.rs", "target.rs")]),
        review(&repeated, &[check("outside.rs", "target.rs")])
    );
}

#[test]
fn pointer_identity_rejects_equal_inputs_and_independently_bound_equal_intents() {
    let d = fixture();
    let a = PlanInput::generate_with_relationships(&d, 1).unwrap();
    let b = PlanInput::generate_with_relationships(&d, 1).unwrap();
    let c = check("outside.rs", "target.rs");
    let i = a.bind_intent(&[c.edit.clone()]).unwrap();
    let j = a.bind_intent(&[c.edit.clone()]).unwrap();
    let bound = a.bind_consistency_checks(&i, &[c.clone()]).unwrap();
    assert!(evaluate_consistency(&a, &j, &bound).is_err());
    assert!(evaluate_consistency(&b, &i, &bound).is_err());
    assert!(b.bind_consistency_checks(&i, &[c]).is_err());
    assert!(evaluate_consistency(&a, &i, &bound).is_ok());
}

#[test]
fn mismatched_context_digest_revision_and_issue_are_rejected() {
    for mutation in 0..3 {
        let mut input = PlanInput::generate_with_relationships(&fixture(), 1).unwrap();
        let binding = &mut input.consistency.as_mut().unwrap().binding;
        match mutation {
            0 => binding.digest[0] ^= 1,
            1 => binding.subject.revision.push('x'),
            _ => binding.subject.issue_text_sha256[0] ^= 1,
        }
        let c = check("outside.rs", "target.rs");
        let intent = input.bind_intent(&[c.edit.clone()]).unwrap();
        assert!(input.bind_consistency_checks(&intent, &[c]).is_err());
    }
}

#[test]
fn input_limits_duplicates_and_membership_are_validated_and_empty_is_empty() {
    let input = PlanInput::generate_with_relationships(&fixture(), 1).unwrap();
    let c = check("outside.rs", "target.rs");
    let intent = input.bind_intent(&[c.edit.clone()]).unwrap();
    assert!(
        input
            .bind_consistency_checks(&intent, &[c.clone(), c.clone()])
            .is_err()
    );
    assert!(
        input
            .bind_consistency_checks(&intent, &[check("different.rs", "target.rs")])
            .is_err()
    );
    for target in ["../a", "/a", "a\\b", ""] {
        assert!(
            input
                .bind_consistency_checks(&intent, &[check("outside.rs", target)])
                .is_err()
        );
    }
    let checks: Vec<_> = (0..32)
        .map(|i| check("outside.rs", &format!("target{i}.rs")))
        .collect();
    let r = review(&input, &checks);
    integrity(&r, 32);
    let mut reversed = checks.clone();
    reversed.reverse();
    assert_eq!(r, review(&input, &reversed));
    reversed.push(check("outside.rs", "extra.rs"));
    assert!(input.bind_consistency_checks(&intent, &reversed).is_err());
    assert!(review(&input, &[]).findings().is_empty());
}

#[test]
fn large_fields_are_omitted_without_truncating_identity_and_context_is_bounded() {
    let mut d = fixture();
    d.analysis
        .structural
        .relationships
        .iter_mut()
        .find(|r| r.source.0 == "outside.rs")
        .unwrap()
        .details = LanguageRelationshipDetails::RustModuleDeclaration {
        module_name: "x".repeat(4097),
        module_context: vec![],
    };
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        lookup(&review(&input, &[check("outside.rs", "target.rs")])).0,
        LookupOutcome::FactsOmitted
    );
    let context = input.consistency.as_ref().unwrap();
    assert!(context.paths.values().map(|p| p.facts.len()).sum::<usize>() <= MAX_FACTS);
    assert!(
        context
            .paths
            .values()
            .flat_map(|p| &p.facts)
            .map(fact_charge)
            .sum::<usize>()
            <= MAX_CONTEXT_BYTES
    );
}

#[test]
fn normal_analysis_relationship_and_single_resolved_candidate_are_not_ambiguous() {
    let mut d = discovery();
    // This relationship comes from normal inventory, module parsing and structural projection.
    d.analysis.repository.root = std::path::PathBuf::from("nonexistent-do-not-read");
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    let r = review(&input, &[check("src/lib.rs", "src/other.rs")]);
    assert_eq!(lookup(&r).0, LookupOutcome::MatchingObservations);
    integrity(&r, 1);
    let mut d = fixture();
    let relation = d
        .analysis
        .structural
        .relationships
        .iter_mut()
        .find(|r| r.source.0 == "outside.rs")
        .unwrap();
    relation.target_candidates = vec![StructuralId("target.rs".into()); 20];
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    let r = review(&input, &[check("outside.rs", "target.rs")]);
    assert_eq!(lookup(&r).0, LookupOutcome::MatchingObservations);
    assert!(!lookup(&r).1.unwrap().ambiguous_targets);
    assert!(
        !r.findings()[0]
            .uncertainties
            .contains(&Uncertainty::Evidence(
                EvidenceUncertainty::AmbiguousCandidates
            ))
    );
}

#[test]
fn all_checks_keep_mandatory_citations_at_report_saturation() {
    let mut d = fixture();
    for i in 0..10 {
        let mut r = relation("outside.rs", "target.rs");
        r.details = LanguageRelationshipDetails::RustModuleDeclaration {
            module_name: format!("m{i}"),
            module_context: vec![],
        };
        d.analysis.structural.relationships.push(r);
    }
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    let checks: Vec<_> = (0..MAX_CHECKS)
        .map(|i| {
            let mut c = check("outside.rs", "target.rs");
            c.edit.description = Some(format!("explicit statement {i}"));
            c
        })
        .collect();
    let r = review(&input, &checks);
    integrity(&r, MAX_CHECKS);
    assert!(r.evidence().len() <= MAX_EVIDENCE);
    assert!(r.findings().iter().all(|f| f.evidence.len() == 8));
    assert!(
        r.limitations()
            .contains(&Uncertainty::ReportOutputTruncated)
    );
}

#[test]
fn byte_budget_is_enforced_deterministically_before_retention() {
    let mut d = fixture();
    let competing_paths = ["aa-budget.rs", "ab-budget.rs", "ac-budget.rs"];
    for path in competing_paths {
        file(&mut d, path, LanguageId::Rust, ParseStatus::Complete);
        for i in 0..24 {
            let mut r = relation(path, "target.rs");
            r.details = LanguageRelationshipDetails::RustModuleDeclaration {
                module_name: format!("m{i:02}"),
                module_context: vec!["x".repeat(MAX_FIELD_BYTES); [1, 8, 16, 32][i % 4]],
            };
            d.analysis.structural.relationships.push(r);
        }
    }
    // Also exercise non-default path omission and repository-level metadata.
    for i in 0..70 {
        file(
            &mut d,
            &format!("zz-{i:03}.rs"),
            LanguageId::Rust,
            ParseStatus::Complete,
        );
    }
    d.analysis
        .repository
        .inventory
        .traversal_warnings
        .push(crate::inspection::TraversalWarning {
            path: "unexamined".into(),
            limit: crate::inspection::TraversalLimit::Depth,
        });
    d.analysis
        .repository
        .inventory
        .excluded_paths
        .push(crate::inspection::ExcludedPath {
            path: "excluded".into(),
            is_directory: true,
            reason: crate::inspection::ExclusionReason::BuildOutput,
        });
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    let c = input.consistency.as_ref().unwrap();
    let charged: usize = c
        .paths
        .values()
        .flat_map(|p| &p.facts)
        .map(fact_charge)
        .sum();
    assert!(charged + MAX_PATHS * (MAX_FIELD_BYTES + 2048) <= MAX_CONTEXT_BYTES);
    assert!(c.paths_omitted && c.inventory_incomplete && c.repository_exclusions);
    assert!(c.paths[competing_paths[0]].facts.len() > FACTS_PER_CHECK);
    assert!(!c.paths[competing_paths[1]].facts.is_empty());
    assert!(c.paths[competing_paths[1]].coverage.facts_omitted);
    assert!(c.paths[competing_paths[2]].coverage.facts_omitted);
    let r = review(&input, &[check(competing_paths[0], "target.rs")]);
    assert!(lookup(&r).2 > 0); // Full-context comparisons below include these hidden facts.
    integrity(&r, 1);
    for seed in 0..12 {
        permute(&mut d.analysis.structural.relationships, seed);
        permute(&mut d.analysis.structural.files, seed);
        permute(&mut d.analysis.repository.inventory.files, seed);
        let reordered = PlanInput::generate_with_relationships(&d, 1).unwrap();
        assert_same_context(c, reordered.consistency.as_ref().unwrap());
    }
}

// Destructure every field without `..`: adding capture metadata must extend this assertion.
fn assert_same_context(expected: &ConsistencyContext, actual: &ConsistencyContext) {
    let ConsistencyContext {
        binding,
        paths,
        paths_omitted,
        inventory_incomplete,
        repository_exclusions,
    } = expected;
    assert_eq!(binding, &actual.binding);
    assert_eq!(*paths_omitted, actual.paths_omitted);
    assert_eq!(*inventory_incomplete, actual.inventory_incomplete);
    assert_eq!(*repository_exclusions, actual.repository_exclusions);
    assert_eq!(
        paths.keys().collect::<Vec<_>>(),
        actual.paths.keys().collect::<Vec<_>>()
    );
    for (path, CapturedPath { coverage, facts }) in paths {
        let retained = &actual.paths[path];
        assert_eq!(coverage, &retained.coverage, "coverage for {path}");
        // Avoid dumping multi-megabyte facts on assertion failure.
        assert!(
            facts == &retained.facts,
            "entire retained fact sequence differs for {path}"
        );
        assert!(
            facts.windows(2).all(|pair| pair[0] < pair[1]),
            "noncanonical facts for {path}"
        );
    }
}

fn permute<T>(items: &mut [T], seed: u64) {
    if seed == 0 {
        items.reverse();
        return;
    }
    // Deterministic Fisher-Yates permutations without an additional dependency.
    let mut state = seed;
    for i in (1..items.len()).rev() {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        items.swap(i, (state as usize) % (i + 1));
    }
}

fn colliding_imports(conflict: usize) -> Vec<crate::analysis::structural::StructuralImport> {
    use crate::analysis::structural::{
        ImportKind, ImportResolution, LanguageImportDetails, OtherImportDetails, RangePrecision,
        StructuralImport,
    };
    let first = StructuralImport {
        id: StructuralId("colliding-identity".into()),
        file: "outside.rs".into(),
        language: LanguageId::Rust,
        spelling: "target".into(),
        kind: ImportKind::Use,
        range: SourceRange::from_lines(1, 1).unwrap(),
        parent_scope: None,
        resolution: ImportResolution::Resolved,
        target_file: Some("target.rs".into()),
        target_symbol: None,
        details: LanguageImportDetails::Other(OtherImportDetails::default()),
    };
    let mut second = first.clone();
    match conflict {
        0 => second.file = "other.rs".into(),
        1 => second.language = LanguageId::Python,
        2 => second.range = SourceRange::from_lines(2, 2).unwrap(),
        3 => {
            second.range = SourceRange {
                precision: RangePrecision::Exact,
                start_byte: Some(0),
                end_byte: Some(6),
                start_column: Some(0),
                end_column: Some(6),
                ..first.range
            }
        }
        4 => second.resolution = ImportResolution::Ambiguous,
        _ => unreachable!(),
    }
    vec![first, second]
}

fn assert_endpoint_collision(source_collision: bool) {
    for conflict in 0..5 {
        let mut d = fixture();
        d.analysis
            .structural
            .imports
            .extend(colliding_imports(conflict));
        let mut conflicting = relation("other.rs", "target.rs");
        if source_collision {
            conflicting.source = StructuralId("colliding-identity".into());
        } else {
            conflicting.target = Some(StructuralId("colliding-identity".into()));
            conflicting.target_path = Some("outside.rs".into());
        }
        d.analysis.structural.relationships.push(conflicting);
        let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
        for reverse in [false, true] {
            if reverse {
                d.analysis.structural.imports.reverse();
                d.analysis.structural.files.reverse();
                d.analysis.structural.relationships.reverse();
            }
            assert!(
                endpoint(
                    &d.analysis.structural,
                    &StructuralId("colliding-identity".into())
                )
                .is_none(),
                "conflict {conflict}, reversed {reverse}"
            );
            let reordered = PlanInput::generate_with_relationships(&d, 1).unwrap();
            assert_same_context(
                input.consistency.as_ref().unwrap(),
                reordered.consistency.as_ref().unwrap(),
            );
            // Test both a potential match and an unrelated target: neither can become absence.
            for target in ["outside.rs", "never-observed.rs"] {
                let report = review(&reordered, &[check("other.rs", target)]);
                assert_eq!(
                    lookup(&report).0,
                    if source_collision {
                        LookupOutcome::AnalysisUnavailable
                    } else {
                        LookupOutcome::FactsOmitted
                    },
                    "conflict {conflict}, reversed {reverse}"
                );
                integrity(&report, 1);
            }
            if source_collision {
                let report = review(&reordered, &[check("outside.rs", "never-observed.rs")]);
                assert_eq!(lookup(&report).0, LookupOutcome::AnalysisUnavailable);
            }
            // A separately attributable observation remains usable despite the collision.
            let independent = review(&reordered, &[check("outside.rs", "target.rs")]);
            assert_eq!(lookup(&independent).0, LookupOutcome::MatchingObservations);
            integrity(&independent, 1);
            assert!(
                reordered
                    .consistency
                    .as_ref()
                    .unwrap()
                    .paths
                    .values()
                    .flat_map(|p| &p.facts)
                    .all(|f| {
                        f.source.id.0 != "colliding-identity"
                            && f.target
                                .as_ref()
                                .is_none_or(|e| e.id.0 != "colliding-identity")
                    })
            );
        }
    }
}

#[test]
fn conflicting_source_identities_remain_unavailable_in_both_orders() {
    assert_endpoint_collision(true);
}

#[test]
fn conflicting_target_identities_are_omitted_in_both_orders() {
    assert_endpoint_collision(false);
}

#[test]
fn diagnostic_and_unattributed_source_prevent_negative_claims() {
    use crate::analysis::structural::{DiagnosticKind, DiagnosticStage, StructuralDiagnostic};
    let mut d = fixture();
    d.analysis
        .structural
        .diagnostics
        .push(StructuralDiagnostic {
            file: "outside.rs".into(),
            range: None,
            stage: DiagnosticStage::DependencyAnalysis,
            kind: DiagnosticKind::Other,
            message: "incomplete".into(),
        });
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        lookup(&review(&input, &[check("outside.rs", "absent.rs")])).0,
        LookupOutcome::AnalysisUnavailable
    );
    assert_eq!(
        lookup(&review(&input, &[check("other.rs", "absent.rs")])).0,
        LookupOutcome::NoMatchingRelationship
    );
    d.analysis
        .structural
        .relationships
        .push(relation("unattributable", "target.rs"));
    let input = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        lookup(&review(&input, &[check("other.rs", "absent.rs")])).0,
        LookupOutcome::AnalysisUnavailable
    );
}
