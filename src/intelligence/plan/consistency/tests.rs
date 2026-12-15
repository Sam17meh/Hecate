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

fn rust_fixture(lib: &str, files: &[(&str, &str)]) -> PlanInput {
    rust_fixture_with(lib, files, |_| {})
}

fn rust_fixture_with(
    lib: &str,
    files: &[(&str, &str)],
    prepare: impl FnOnce(&mut DiscoveryReport),
) -> PlanInput {
    use std::{fs, time::SystemTime};
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("hecate-pattern-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for (path, source) in std::iter::once(("src/lib.rs", lib)).chain(files.iter().copied()) {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, source).unwrap();
    }
    // Keep the reviewed file outside the plan so unresolved imports don't enter stored plan rows.
    fs::write(root.join("src/anchor.rs"), "pub fn refresh_cache() {}").unwrap();
    let mut report = crate::intelligence::plan::tests::discovery_at(&root, "src/anchor.rs");
    prepare(&mut report);
    let input = PlanInput::generate_with_relationships(&report, 1).unwrap();
    fs::remove_dir_all(root).unwrap();
    input
}

fn source_review(
    input: &PlanInput,
    path: &str,
    mut check: LocalPatternCheck,
) -> (LocalPatternOutcome, usize, usize) {
    check.edit.path = path.into();
    local_outcome(&local_review(input, &[check]))
}

#[test]
fn grouped_wildcards_block_only_their_import_context() {
    for group in ["*", "Named, *", "Named, nested::{*}"] {
        let source = format!("use crate::a;\nuse crate::b;\nuse crate::utilities::{{{group}}};");
        let input = rust_fixture_with(&source, &[], |d| {
            let imports = &d.analysis.imports;
            assert_eq!(imports.unsupported_groups.records.len(), 1);
            let glob = &imports.unsupported_groups.records[0];
            assert_eq!(glob.line, 3);
            assert_eq!(
                glob.inherited_glob.as_deref().unwrap(),
                if group.contains("nested") {
                    "crate::utilities::nested"
                } else {
                    "crate::utilities"
                }
            );
            assert_eq!(imports.imports.len(), if group == "*" { 2 } else { 3 });
        });
        assert_eq!(
            source_review(&input, "src/lib.rs", import_check(RustImportForm::Crate)).0,
            LocalPatternOutcome::Unavailable
        );
    }
    let input = rust_fixture(
        "use crate::a;\nuse crate::b;\nmod other { use crate::utilities::{*}; }",
        &[],
    );
    assert_eq!(
        source_review(&input, "src/lib.rs", import_check(RustImportForm::Crate)),
        (LocalPatternOutcome::MatchesLocalExamples, 2, 0)
    );
}

#[test]
fn absolute_groups_are_unsupported_without_adding_ranked_imports() {
    for group in [
        "::{std::collections::*}",
        "::{std::fmt::Debug, std::collections::*}",
        "::{std::{fmt::Debug, collections::{*}}}",
        "{::{std::collections::*}}",
    ] {
        let source = format!("use crate::a;\nuse crate::b;\nuse {group};");
        let input = rust_fixture_with(&source, &[], |d| {
            let imports = &d.analysis.imports;
            assert_eq!(imports.imports.len(), 2, "{group}");
            let records = &imports.unsupported_groups.records;
            assert_eq!(records.len(), 1, "{group}");
            assert!(records[0].inherited_glob.is_none());
            assert_eq!(records[0].line, 3);
        });
        for form in [RustImportForm::Crate, RustImportForm::Bare] {
            assert_eq!(
                source_review(&input, "src/lib.rs", import_check(form)).0,
                LocalPatternOutcome::Unavailable,
                "{group}"
            );
        }
    }
}

#[test]
fn exhausted_group_budget_withholds_comparisons_after_discarding_records() {
    let source = format!(
        "use crate::a;\nuse {}::{{{}}};\nuse crate::b;",
        "x".repeat(3830),
        "*,".repeat(513)
    );
    let input = rust_fixture_with(&source, &[], |d| {
        let imports = &d.analysis.imports;
        assert_eq!(imports.imports.len(), 2);
        assert!(imports.unsupported_groups.incomplete);
        assert!(imports.unsupported_groups.records.is_empty());
    });
    for form in [RustImportForm::Crate, RustImportForm::Bare] {
        assert_eq!(
            source_review(&input, "src/lib.rs", import_check(form)),
            (LocalPatternOutcome::Unavailable, 2, 0)
        );
    }
}

#[test]
fn decoy_imports_and_descendants_inherit_uncertain_ownership() {
    for (lib, extra) in [
        ("#[path = \"custom/a.rs\"]\nmod a;", "src/custom/a.rs"),
        (
            "#[cfg_attr(feature = \"alt\", path = \"custom/a.rs\")]\nmod a;",
            "src/custom/a.rs",
        ),
        ("mod a;", "src/a/mod.rs"),
    ] {
        let input = rust_fixture_with(
            lib,
            &[
                ("src/a.rs", "mod child;\nuse crate::one;\nuse crate::two;"),
                ("src/a/child.rs", "use crate::one;\nuse crate::two;"),
                (extra, ""),
            ],
            |d| {
                assert_eq!(d.analysis.structural.imports.len(), 4);
                assert!(
                    d.analysis
                        .module_index
                        .modules
                        .iter()
                        .any(|m| m.file == "src/a.rs")
                );
            },
        );
        for file in ["src/a.rs", "src/a/child.rs"] {
            assert_eq!(
                source_review(&input, file, import_check(RustImportForm::Crate)).0,
                LocalPatternOutcome::Unavailable,
                "{lib} {file}"
            );
        }
    }
}

#[test]
fn both_patterns_use_the_generated_input_after_repository_deletion() {
    let input = rust_fixture(
        "mod a; mod b;",
        &[
            ("src/a.rs", "use crate::one;\nuse crate::two;"),
            ("src/b.rs", ""),
        ],
    );
    let mut layout = module_check("src/new.rs");
    layout.edit.path = "src/lib.rs".into();
    let mut imports = import_check(RustImportForm::Crate);
    imports.edit.path = "src/a.rs".into();
    let report = local_review(&input, &[layout, imports]);
    assert_eq!(report.findings().len(), 2);
    for finding in report.findings() {
        assert_eq!(finding.impact, Impact::Unassessed);
        assert!(finding.evidence.iter().any(|e| matches!(
            e.record().observation(),
            Observation::LocalPatternReview {
                observation: LocalPatternObservation::Comparison {
                    outcome: LocalPatternOutcome::MatchesLocalExamples,
                    examples: 2,
                    ..
                },
                ..
            }
        )));
    }
}

#[test]
fn import_declaration_lines_bound_independence() {
    for source in [
        "use crate::a; use crate::b;",
        "use crate::{a, b};",
        "use crate::{a::{b, c}, d};",
        "use crate::{\n a,\n b,\n};",
    ] {
        let d = rust_fixture(source, &[]);
        assert_eq!(
            source_review(&d, "src/lib.rs", import_check(RustImportForm::Crate)),
            (LocalPatternOutcome::InsufficientExamples, 1, 0),
            "{source}"
        );
        let d = rust_fixture_with(source, &[], |d| {
            let a = &mut d.analysis.structural;
            assert!(a.imports.len() >= 2);
            let mut duplicate = a.imports[0].clone();
            let mut edge = a
                .relationships
                .iter()
                .find(|r| r.source == duplicate.id)
                .unwrap()
                .clone();
            duplicate.id.0.push_str("-duplicate");
            edge.source = duplicate.id.clone();
            a.imports.push(duplicate);
            a.relationships.push(edge);
        });
        assert_eq!(
            source_review(&d, "src/lib.rs", import_check(RustImportForm::Crate)),
            (LocalPatternOutcome::InsufficientExamples, 1, 0)
        );
    }
}

#[test]
fn oversized_import_context_is_omitted_before_retention() {
    let input = rust_fixture_with("use crate::a;\nuse crate::b;\nuse crate::c;", &[], |d| {
        let LanguageImportDetails::Rust(details) = &mut d.analysis.structural.imports[2].details
        else {
            unreachable!()
        };
        details.module_context = vec!["nested".into(); 65];
    });
    assert!(
        input.consistency.as_ref().unwrap().paths["src/lib.rs"]
            .coverage
            .facts_omitted
    );
    let mut c = import_check(RustImportForm::Crate);
    c.edit.path = "src/lib.rs".into();
    assert_eq!(
        local_outcome(&local_review(&input, &[c])).0,
        LocalPatternOutcome::Unavailable
    );
}

#[test]
fn import_owners_must_agree() {
    let source = "use crate::a;\nuse crate::b;";
    let d = rust_fixture_with(
        "mod shared;",
        &[("src/main.rs", "mod shared;"), ("src/shared.rs", source)],
        |d| assert_eq!(d.analysis.structural.imports.len(), 4),
    );
    assert_eq!(
        source_review(&d, "src/shared.rs", import_check(RustImportForm::Crate)).0,
        LocalPatternOutcome::Unavailable
    );
    let d = rust_fixture_with(source, &[], |d| {
        d.analysis.structural.imports[0].parent_scope = Some(StructuralId("different".into()));
    });
    assert_eq!(
        source_review(&d, "src/lib.rs", import_check(RustImportForm::Crate)).0,
        LocalPatternOutcome::Unavailable
    );
}

#[test]
fn import_qualifiers_and_unsupported_properties_are_local() {
    let check = import_check(RustImportForm::Crate);
    let d = rust_fixture(
        "use crate ::a;\nuse crate ::b;\nmod inner { use crate::c as C; }",
        &[],
    );
    assert_eq!(
        source_review(&d, "src/lib.rs", check.clone()),
        (LocalPatternOutcome::MatchesLocalExamples, 2, 0)
    );
    let d = rust_fixture(
        "use crate /* comment */ ::a;\nuse crate /* comment */ ::b;",
        &[],
    );
    assert_eq!(
        source_review(&d, "src/lib.rs", check.clone()).0,
        LocalPatternOutcome::Unavailable
    );
    let d = rust_fixture("use crate::a; use self::b;\nuse crate::c;", &[]);
    assert_eq!(
        source_review(&d, "src/lib.rs", check).0,
        LocalPatternOutcome::Unavailable
    );
}

#[test]
fn conventional_decoys_and_competing_targets_block_layout() {
    let check = module_check("src/new.rs");
    let files = [("src/a.rs", ""), ("src/b.rs", ""), ("src/c.rs", "")];
    for (source, extra) in [
        (
            "#[path = \"custom/a.rs\"]\nmod a; mod b; mod c;",
            "src/custom/a.rs",
        ),
        ("mod a; mod b; mod c;", "src/a/mod.rs"),
    ] {
        let mut fixture = files.to_vec();
        fixture.push((extra, ""));
        let d = rust_fixture_with(source, &fixture, |d| {
            assert!(
                d.analysis
                    .dependency_graph
                    .dependencies
                    .iter()
                    .any(|dep| dep.target == "src/a.rs")
            );
        });
        assert_eq!(
            source_review(&d, "src/lib.rs", check.clone()).0,
            LocalPatternOutcome::Unavailable
        );
    }
    let d = rust_fixture("mod a; mod b; mod c;", &files);
    assert_eq!(
        source_review(&d, "src/lib.rs", check.clone()).0,
        LocalPatternOutcome::MatchesLocalExamples
    );
    let d = rust_fixture_with("mod a; mod b; mod c;", &files, |d| {
        let a = &mut d.analysis.structural;
        let edge = a
            .relationships
            .iter_mut()
            .find(|r| r.kind == RelationshipKind::ModuleDependency)
            .unwrap();
        edge.target_candidates = a.files.iter().map(|f| f.id.clone()).collect();
    });
    assert_eq!(
        source_review(&d, "src/lib.rs", check).0,
        LocalPatternOutcome::Unavailable
    );
}

#[test]
fn saturated_pattern_reports_show_the_late_contradiction() {
    let input = rust_fixture(
        "use crate::a;\nuse crate::b;\nuse crate::c;\nuse crate::d;\nuse crate::e;\nuse crate::f;\nuse self::g;",
        &[],
    );
    let mut checks: Vec<_> = (0..MAX_CHECKS)
        .map(|n| {
            let mut c = import_check(RustImportForm::Crate);
            c.edit.path = "src/lib.rs".into();
            c.edit.description = Some(format!("statement {n}"));
            c
        })
        .collect();
    let r = local_review(&input, &checks);
    checks.reverse();
    assert_eq!(r, local_review(&input, &checks));
    assert_eq!(
        local_outcome(&r),
        (LocalPatternOutcome::ConflictingExamples, 7, 2)
    );
    assert_eq!(r.findings().len(), MAX_CHECKS);
    assert_eq!(r.recommendations().len(), MAX_CHECKS);
    assert!(r.evidence().len() <= MAX_EVIDENCE);
    for f in r.findings() {
        assert_eq!(f.impact, Impact::Unassessed);
        assert_eq!(f.evidence.len(), 8);
        assert!(f.evidence.iter().all(|e| r.evidence().contains(e)));
        assert!(
            r.recommendations()
                .iter()
                .any(|rec| rec.findings == [f.id.clone()])
        );
        let forms: BTreeSet<_> = f
            .evidence
            .iter()
            .filter_map(|e| match e.record().observation() {
                Observation::LocalPatternReview {
                    observation:
                        LocalPatternObservation::Fact(RelationshipFact {
                            detail: RelationshipDetail::RustImport { form, .. },
                            ..
                        }),
                    ..
                } => *form,
                _ => None,
            })
            .collect();
        assert_eq!(
            forms,
            BTreeSet::from([RustImportForm::Crate, RustImportForm::SelfModule])
        );
    }
}

fn local_review(input: &PlanInput, checks: &[LocalPatternCheck]) -> IntelligenceReport {
    let edits: BTreeSet<_> = checks.iter().map(|c| c.edit.clone()).collect();
    let intent = input
        .bind_intent(&edits.into_iter().collect::<Vec<_>>())
        .unwrap();
    let bound = input.bind_local_pattern_checks(&intent, checks).unwrap();
    evaluate_local_patterns(input, &intent, &bound).unwrap()
}

fn local_outcome(report: &IntelligenceReport) -> (LocalPatternOutcome, usize, usize) {
    let finding = &report.findings()[0];
    assert_eq!(finding.impact, Impact::Unassessed);
    assert!(
        finding
            .evidence
            .iter()
            .all(|e| report.evidence().contains(e))
    );
    assert!(
        finding
            .evidence
            .iter()
            .any(|e| matches!(e.record().observation(), Observation::StatedEdit { .. }))
    );
    report
        .evidence()
        .iter()
        .find_map(|e| match e.record().observation() {
            Observation::LocalPatternReview {
                observation:
                    LocalPatternObservation::Comparison {
                        outcome,
                        examples,
                        omitted,
                        ..
                    },
                ..
            } => Some((*outcome, *examples, *omitted)),
            _ => None,
        })
        .unwrap()
}

fn module_check(path: &str) -> LocalPatternCheck {
    LocalPatternCheck {
        edit: check("outside.rs", "target.rs").edit,
        pattern: LocalPattern::RustSiblingModuleLayout {
            module_context: vec![],
            module_name: "new".into(),
            proposed_path: path.into(),
        },
    }
}

fn add_module(d: &mut DiscoveryReport, name: &str, directory: bool) {
    let target = if directory {
        format!("outside/{name}/mod.rs")
    } else {
        format!("outside/{name}.rs")
    };
    file(d, &target, LanguageId::Rust, ParseStatus::Complete);
    let mut r = relation("outside.rs", &target);
    d.analysis
        .dependency_graph
        .dependencies
        .push(crate::analysis::dependencies::Dependency {
            source: "outside.rs".into(),
            target,
            module_name: name.into(),
            module_context: vec![],
            conventional_layout: true,
        });
    r.details = LanguageRelationshipDetails::RustModuleDeclaration {
        module_name: name.into(),
        module_context: vec![],
    };
    d.analysis.structural.relationships.push(r);
}

fn import_check(form: RustImportForm) -> LocalPatternCheck {
    LocalPatternCheck {
        edit: check("outside.rs", "target.rs").edit,
        pattern: LocalPattern::RustImportForm {
            module_context: vec![],
            proposed: form,
        },
    }
}

fn add_import(d: &mut DiscoveryReport, id: &str, line: usize, spelling: &str, alias: Option<&str>) {
    use crate::analysis::structural::{
        ImportKind, ImportResolution, LanguageImportDetails, RustImportDetails, StructuralImport,
    };
    d.analysis.structural.imports.push(StructuralImport {
        id: StructuralId(id.into()),
        file: "outside.rs".into(),
        language: LanguageId::Rust,
        spelling: spelling.into(),
        kind: ImportKind::Use,
        range: SourceRange::from_lines(line, line).unwrap(),
        parent_scope: Some(StructuralId("outside".into())),
        resolution: ImportResolution::Resolved,
        target_file: None,
        target_symbol: None,
        details: LanguageImportDetails::Rust(RustImportDetails {
            crate_root: "outside.rs".into(),
            module_context: vec![],
            alias: alias.map(str::to_owned),
            is_glob: false,
            cargo_dependency: None,
        }),
    });
    d.analysis
        .structural
        .relationships
        .push(StructuralRelationship {
            source: StructuralId(id.into()),
            target: None,
            target_candidates: vec![],
            target_path: None,
            kind: RelationshipKind::ImportTarget,
            details: LanguageRelationshipDetails::RustImport,
        });
}

#[test]
fn module_patterns_require_complete_agreeing_independent_declarations() {
    let mut d = fixture();
    d.analysis.structural.relationships.clear();
    add_module(&mut d, "a", false);
    let one = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(&one, &[module_check("outside/new.rs")])).0,
        LocalPatternOutcome::InsufficientExamples
    );
    d.analysis
        .structural
        .relationships
        .push(d.analysis.structural.relationships.last().unwrap().clone());
    let duplicate = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(&duplicate, &[module_check("outside/new.rs")])).1,
        1
    );
    add_module(&mut d, "b", false);
    let agreeing = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(&agreeing, &[module_check("outside/new.rs")])).0,
        LocalPatternOutcome::MatchesLocalExamples
    );
    assert_eq!(
        local_outcome(&local_review(
            &agreeing,
            &[module_check("outside/new/mod.rs")]
        ))
        .0,
        LocalPatternOutcome::DiffersFromLocalExamples
    );
    assert_eq!(
        local_outcome(&local_review(&agreeing, &[module_check("custom/new.rs")])).0,
        LocalPatternOutcome::Unavailable
    );
    let mut custom = fixture();
    custom.analysis.structural.relationships.clear();
    add_module(&mut custom, "a", false);
    add_module(&mut custom, "b", false);
    let relation = custom.analysis.structural.relationships.iter_mut().find(|r| matches!(&r.details, LanguageRelationshipDetails::RustModuleDeclaration { module_name, .. } if module_name == "b")).unwrap();
    relation.target = Some(StructuralId("target.rs".into()));
    relation.target_path = Some("target.rs".into());
    let custom = PlanInput::generate_with_relationships(&custom, 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(&custom, &[module_check("outside/new.rs")])).0,
        LocalPatternOutcome::Unavailable
    );
    for n in ["c", "d", "e", "f"] {
        add_module(&mut d, n, false);
    }
    add_module(&mut d, "z", true);
    let conflicting = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(
            &conflicting,
            &[module_check("outside/new.rs")]
        )),
        (LocalPatternOutcome::ConflictingExamples, 7, 2)
    );
    d.analysis.structural.relationships.reverse();
    d.analysis.structural.files.reverse();
    let reordered = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_review(&conflicting, &[module_check("outside/new.rs")]),
        local_review(&reordered, &[module_check("outside/new.rs")])
    );
}

#[test]
fn import_patterns_deduplicate_grouped_leaves_and_reject_unsupported_or_ambiguous_facts() {
    let mut d = fixture();
    d.analysis
        .module_index
        .modules
        .push(crate::analysis::module_index::ModuleRecord {
            file: "outside.rs".into(),
            crate_root: "outside.rs".into(),
            module_path: vec![],
        });
    add_import(&mut d, "one", 1, "crate::a", None);
    add_import(&mut d, "group-a", 2, "crate::b", None);
    add_import(&mut d, "group-b", 2, "crate::c", None);
    let agreeing = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(
            &agreeing,
            &[import_check(RustImportForm::Crate)]
        )),
        (LocalPatternOutcome::MatchesLocalExamples, 2, 0)
    );
    assert_eq!(
        local_outcome(&local_review(
            &agreeing,
            &[import_check(RustImportForm::Bare)]
        ))
        .0,
        LocalPatternOutcome::DiffersFromLocalExamples
    );
    d.analysis.structural.imports.retain(|i| i.id.0 != "one");
    d.analysis
        .structural
        .relationships
        .retain(|r| r.source.0 != "one");
    let grouped_only = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(
            &grouped_only,
            &[import_check(RustImportForm::Crate)]
        )),
        (LocalPatternOutcome::InsufficientExamples, 1, 0)
    );
    add_import(&mut d, "aliased", 3, "crate::d", Some("D"));
    let unsupported = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(
            &unsupported,
            &[import_check(RustImportForm::Crate)]
        ))
        .0,
        LocalPatternOutcome::Unavailable
    );
    d.analysis
        .structural
        .imports
        .retain(|i| i.id.0 != "aliased");
    d.analysis
        .structural
        .relationships
        .retain(|r| r.source.0 != "aliased");
    let mut collision = d.analysis.structural.imports[0].clone();
    collision.spelling = "self::different".into();
    d.analysis.structural.imports.push(collision);
    let ambiguous = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(
            &ambiguous,
            &[import_check(RustImportForm::Crate)]
        ))
        .0,
        LocalPatternOutcome::Unavailable
    );
    d.analysis.structural.imports.reverse();
    d.analysis.structural.relationships.reverse();
    let ambiguous_reordered = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_review(&ambiguous, &[import_check(RustImportForm::Crate)]),
        local_review(&ambiguous_reordered, &[import_check(RustImportForm::Crate)])
    );
    d.analysis.structural.imports.reverse();
    d.analysis.structural.relationships.reverse();
    d.analysis.structural.imports.pop();
    add_import(&mut d, "different", 4, "self::other", None);
    let conflicting = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(
            &conflicting,
            &[import_check(RustImportForm::Crate)]
        ))
        .0,
        LocalPatternOutcome::ConflictingExamples
    );
    d.analysis.structural.imports.reverse();
    d.analysis.structural.relationships.reverse();
    let reordered = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_review(&conflicting, &[import_check(RustImportForm::Crate)]),
        local_review(&reordered, &[import_check(RustImportForm::Crate)])
    );
    d.analysis
        .structural
        .relationships
        .retain(|r| r.source.0 != "different");
    let missing_projection = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(
            &missing_projection,
            &[import_check(RustImportForm::Crate)]
        ))
        .0,
        LocalPatternOutcome::Unavailable
    );
}

#[test]
fn local_patterns_withhold_comparison_for_missing_incomplete_or_truncated_scope_and_wrong_binding()
{
    let mut d = fixture();
    d.analysis.structural.relationships.clear();
    add_module(&mut d, "a", false);
    add_module(&mut d, "b", false);
    let original = PlanInput::generate_with_relationships(&d, 1).unwrap();
    let c = module_check("outside/new.rs");
    let intent = original.bind_intent(&[c.edit.clone()]).unwrap();
    let other_intent = original.bind_intent(&[c.edit.clone()]).unwrap();
    let bound = original
        .bind_local_pattern_checks(&intent, &[c.clone()])
        .unwrap();
    assert!(evaluate_local_patterns(&original, &other_intent, &bound).is_err());
    let other = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert!(
        other
            .bind_local_pattern_checks(&intent, &[c.clone()])
            .is_err()
    );
    assert!(evaluate_local_patterns(&other, &intent, &bound).is_err());
    d.analysis
        .structural
        .files
        .iter_mut()
        .find(|f| f.path == "outside.rs")
        .unwrap()
        .parse_status = ParseStatus::Partial;
    let incomplete = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(&incomplete, &[c.clone()])).0,
        LocalPatternOutcome::Unavailable
    );
    let missing = PlanInput::generate_with_relationships(&discovery(), 1).unwrap();
    assert_eq!(
        local_outcome(&local_review(&missing, &[c.clone()])).0,
        LocalPatternOutcome::Unavailable
    );
    let mut d = fixture();
    d.analysis.structural.relationships.clear();
    for n in 0..=MAX_FACTS {
        add_module(&mut d, &format!("m{n:03}"), false);
    }
    let truncated = PlanInput::generate_with_relationships(&d, 1).unwrap();
    assert!(
        truncated.consistency.as_ref().unwrap().paths["outside.rs"]
            .coverage
            .facts_omitted
    );
    assert_eq!(
        local_outcome(&local_review(&truncated, &[c])).0,
        LocalPatternOutcome::Unavailable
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
    for (
        path,
        CapturedPath {
            coverage,
            facts,
            imports_unavailable,
            glob_contexts,
        },
    ) in paths
    {
        let retained = &actual.paths[path];
        assert_eq!(glob_contexts, &retained.glob_contexts);
        assert_eq!(coverage, &retained.coverage, "coverage for {path}");
        assert_eq!(
            imports_unavailable, &retained.imports_unavailable,
            "import projection for {path}"
        );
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
