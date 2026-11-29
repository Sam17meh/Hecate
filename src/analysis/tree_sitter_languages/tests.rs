use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn fixture(files: &[(&str, &str)]) -> (std::path::PathBuf, RepositoryInfo) {
    let root = std::env::temp_dir().join(format!(
        "hecate_tier1_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).unwrap();
    for (path, source) in files {
        if let Some(parent) = root.join(path).parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(root.join(path), source).unwrap();
    }
    let repository = RepositoryInfo {
        root: root.clone(),
        is_git_repository: false,
        entries: vec![],
        project_markers: vec![],
        source_files: files.iter().map(|(path, _)| (*path).to_owned()).collect(),
        language_counts: vec![],
        inventory: Default::default(),
    };
    (root, repository)
}

#[test]
fn parses_each_registered_tier_one_grammar_with_ranges_and_imports() {
    let cases = [
        (
            LanguageId::Java,
            "src/A.java",
            "package demo; import java.util.List; class A { void run(int n) {} }",
            "A",
        ),
        (
            LanguageId::JavaScript,
            "src/a.js",
            "import x from './x.js'; export class A { run(n) { return n; } }",
            "A",
        ),
        (
            LanguageId::TypeScript,
            "src/a.ts",
            "import type { X } from './x'; export interface A { run(n: number): X; }",
            "A",
        ),
        (
            LanguageId::C,
            "src/a.c",
            "#include <stdio.h>\nstruct A { int value; }; int run(int n) { return n; }",
            "run",
        ),
        (
            LanguageId::Cpp,
            "src/a.cpp",
            "#include <vector>\nnamespace demo { class A { void run(int n) {} }; }",
            "A",
        ),
    ];
    for (language, path, source, expected) in cases {
        let (root, repository) = fixture(&[(path, source)]);
        let first = analyze_repository(language, &repository).unwrap();
        let second = analyze_repository(language, &repository).unwrap();
        assert_eq!(first, second, "unstable result for {}", language.as_str());
        assert_eq!(
            first.files[0].parse_status,
            ParseStatus::Complete,
            "{}",
            language.as_str()
        );
        assert!(
            first
                .declarations
                .iter()
                .any(|declaration| declaration.name.contains(expected)),
            "missing declaration for {}: {:?}",
            language.as_str(),
            first.declarations
        );
        assert!(
            first
                .declarations
                .iter()
                .all(|declaration| declaration.range.precision == RangePrecision::Exact)
        );
        assert!(
            !first.imports.is_empty(),
            "missing import for {}",
            language.as_str()
        );
        assert!(
            first
                .declarations
                .iter()
                .all(|declaration| declaration.language == language)
        );
        if language == LanguageId::TypeScript {
            let details = first
                .declarations
                .iter()
                .find(|declaration| declaration.name == "run")
                .map(|declaration| &declaration.details)
                .unwrap();
            let LanguageSymbolDetails::TypeScript(details) = details else {
                panic!("TypeScript declaration has incompatible details")
            };
            assert!(details.parameters.iter().any(|parameter| {
                parameter.name.contains('n') && parameter.type_annotation.is_some()
            }));
            assert!(details.return_type.is_some());
        }
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn java_package_and_nested_type_method_scopes_keep_containment() {
    let source = "package demo.core;\nclass Outer { class Inner { int value() { return 1; } } }\n";
    let (root, repository) = fixture(&[("src/Outer.java", source)]);
    let analysis = analyze_repository(LanguageId::Java, &repository).unwrap();

    let package_scope = analysis
        .scopes
        .iter()
        .find(|scope| scope.name == "demo.core")
        .unwrap_or_else(|| panic!("package scope should be extracted: {:?}", analysis.scopes));
    assert_eq!(package_scope.kind, ScopeKind::Namespace);
    assert!(package_scope.parent.is_some());
    let outer = analysis
        .scopes
        .iter()
        .find(|scope| scope.name == "Outer")
        .expect("outer type scope should be extracted");
    let inner = analysis
        .scopes
        .iter()
        .find(|scope| scope.name == "Inner")
        .expect("nested type scope should be extracted");
    let method = analysis
        .declarations
        .iter()
        .find(|declaration| declaration.name == "value")
        .expect("method should be extracted");
    assert!(outer.parent.is_some());
    assert_eq!(inner.parent.as_ref(), Some(&outer.id));
    assert_eq!(method.parent_scope.as_ref(), Some(&inner.id));
    assert_eq!(analysis.files[0].parse_status, ParseStatus::Complete);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn empty_malformed_oversized_and_mixed_files_are_reported_without_rust_python_leakage() {
    let big = " ".repeat(FILE_LIMIT + 1);
    let (root, repository) = fixture(&[
        ("a.js", ""),
        ("bad.js", "function ( {"),
        ("huge.js", &big),
        ("keep.py", "def python_only(): pass\n"),
        ("keep.rs", "pub fn rust_only() {}\n"),
    ]);
    let result = analyze_repository(LanguageId::JavaScript, &repository).unwrap();
    assert_eq!(result.files.len(), 3);
    assert_eq!(
        result
            .files
            .iter()
            .find(|f| f.path == "a.js")
            .unwrap()
            .parse_status,
        ParseStatus::Complete
    );
    assert_eq!(
        result
            .files
            .iter()
            .find(|f| f.path == "bad.js")
            .unwrap()
            .parse_status,
        ParseStatus::Partial
    );
    assert!(
        result
            .files
            .iter()
            .find(|f| f.path == "huge.js")
            .unwrap()
            .parse_status
            != ParseStatus::Complete
    );
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.kind == DiagnosticKind::Parse)
    );
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| { d.kind == DiagnosticKind::Parse && d.range.is_some() })
    );
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.kind == DiagnosticKind::Limit)
    );
    assert!(
        result
            .files
            .iter()
            .all(|f| f.language == LanguageId::JavaScript)
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn refuses_symlinked_source_paths() {
    use std::os::unix::fs::symlink;

    let (root, mut repository) = fixture(&[("target.js", "export function safe() {}\n")]);
    symlink(root.join("target.js"), root.join("alias.js")).unwrap();
    repository.source_files.push("alias.js".to_owned());
    let result = analyze_repository(LanguageId::JavaScript, &repository).unwrap();
    assert_eq!(
        result
            .files
            .iter()
            .find(|file| file.path == "alias.js")
            .unwrap()
            .parse_status,
        ParseStatus::Failed
    );
    assert!(result.diagnostics.iter().any(|diagnostic| {
        diagnostic.file == "alias.js" && diagnostic.kind == DiagnosticKind::Read
    }));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn inventory_ambiguous_header_is_not_assigned_to_both_languages() {
    let (root, mut repository) =
        fixture(&[("include/shared.h", "struct Shared { int value; };\n")]);
    repository
        .inventory
        .files
        .push(crate::inspection::FileInventoryRecord {
            path: "include/shared.h".to_owned(),
            language: crate::inspection::LanguageDetection::Ambiguous(vec![
                LanguageId::C,
                LanguageId::Cpp,
            ]),
            role: crate::inspection::FileRole::Header,
            evidence: vec![],
            exclusion: None,
        });
    let c = analyze_repository(LanguageId::C, &repository).unwrap();
    let cpp = analyze_repository(LanguageId::Cpp, &repository).unwrap();
    assert_eq!(c.files[0].parse_status, ParseStatus::NotParsed);
    assert_eq!(cpp.files[0].parse_status, ParseStatus::NotParsed);
    assert!(c.declarations.is_empty() && cpp.declarations.is_empty());
    assert!(
        c.diagnostics
            .iter()
            .any(|d| d.kind == DiagnosticKind::Other)
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn duplicate_names_keep_distinct_stable_ids_and_resource_limits_are_explicit() {
    let source = "function same(a) {}\nfunction same(b) {}\nclass Box { same(c) {} }\n";
    let (root, repository) = fixture(&[("duplicates.js", source)]);
    let analysis = analyze_repository(LanguageId::JavaScript, &repository).unwrap();
    let same: Vec<_> = analysis
        .declarations
        .iter()
        .filter(|decl| decl.name == "same")
        .collect();
    assert!(same.len() >= 3);
    let ids: BTreeSet<_> = same.iter().map(|decl| decl.id.clone()).collect();
    assert_eq!(ids.len(), same.len());
    assert_eq!(
        analysis,
        analyze_repository(LanguageId::JavaScript, &repository).unwrap()
    );
    fs::remove_dir_all(root).unwrap();

    let source = "function f() {}\n".repeat(4000);
    let (root, repository) = fixture(&[("large.js", &source)]);
    let analysis = analyze_repository(LanguageId::JavaScript, &repository).unwrap();
    assert_ne!(analysis.files[0].parse_status, ParseStatus::Complete);
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == DiagnosticKind::Limit)
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn parses_managed_and_dynamic_tier_two_grammars() {
    let cases = [
        (
            LanguageId::CSharp,
            "src/Box.cs",
            "using System; namespace Demo { public class Box : Base { public int Add(int x) { return x; } } }",
            "Box",
        ),
        (
            LanguageId::Php,
            "src/Box.php",
            "<?php namespace Demo; use Foo\\Bar; class Box { public function add(int $x): int { return $x; } }",
            "Box",
        ),
        (
            LanguageId::Ruby,
            "src/box.rb",
            "require 'json'\nmodule Demo\n class Box\n  def add(x)\n   x\n  end\n end\nend\n",
            "Box",
        ),
        (
            LanguageId::Kotlin,
            "src/Box.kt",
            "package demo\nimport kotlin.collections.List\nclass Box { fun add(x: Int): Int = x }\n",
            "Box",
        ),
        (
            LanguageId::Swift,
            "src/Box.swift",
            "import Foundation\nprotocol Runner { func run(value: Int) -> String }\nstruct Box: Runner { func run(value: Int) -> String { \"\" } }\n",
            "Box",
        ),
    ];
    for (language, path, source, expected) in cases {
        let (root, repository) = fixture(&[(path, source)]);
        let analysis = analyze_repository(language, &repository).unwrap();
        assert_eq!(
            analysis.files[0].parse_status,
            ParseStatus::Complete,
            "{}",
            language.as_str()
        );
        assert!(
            analysis
                .declarations
                .iter()
                .any(|decl| decl.name.contains(expected)),
            "{} declarations: {:?}",
            language.as_str(),
            analysis.declarations
        );
        assert!(
            !analysis.imports.is_empty(),
            "{} imports: {:?}",
            language.as_str(),
            analysis.imports
        );
        assert!(
            analysis
                .declarations
                .iter()
                .all(|decl| decl.language == language)
        );
        let has_parameter_details = analysis.declarations.iter().any(|declaration| {
                matches!(&declaration.details, LanguageSymbolDetails::Other(details) if !details.parameters.is_empty())
            });
        assert!(
            has_parameter_details,
            "{} parameter metadata missing: {:?}",
            language.as_str(),
            analysis.declarations
        );
        assert_eq!(analysis, analyze_repository(language, &repository).unwrap());
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn parses_dart_shell_lua_scala_and_r_fixtures() {
    let cases = [
        (
            LanguageId::Dart,
            "src/box.dart",
            "import 'dart:math';\nclass Box { int add(int x) => x; }\nmixin Runner {}\n",
            "Box",
        ),
        (
            LanguageId::Shell,
            "src/run.sh",
            "source ./common.sh\nrun() { echo hi; }\n",
            "run",
        ),
        (
            LanguageId::Lua,
            "src/mod.lua",
            "local json = require('json')\nlocal M = {}\nfunction M.run(x) return x end\nreturn M\n",
            "run",
        ),
        (
            LanguageId::Scala,
            "src/Box.scala",
            "package demo\nimport scala.util.Try\ntrait Runner\nobject Box { def run(x: Int): String = \"\" }\n",
            "Box",
        ),
        (
            LanguageId::R,
            "R/box.R",
            "library(stats)\nadd_one <- function(x) { x + 1 }\n",
            "add_one",
        ),
    ];
    for (language, path, source, expected) in cases {
        let (root, repository) = fixture(&[(path, source)]);
        let analysis = analyze_repository(language, &repository).unwrap();
        assert_eq!(
            analysis.files[0].parse_status,
            ParseStatus::Complete,
            "{} diagnostics: {:?}",
            language.as_str(),
            analysis.diagnostics
        );
        assert!(
            analysis
                .declarations
                .iter()
                .any(|decl| decl.name.contains(expected)),
            "{} declarations: {:?}",
            language.as_str(),
            analysis.declarations
        );
        assert!(
            analysis
                .declarations
                .iter()
                .all(|decl| decl.language == language)
        );
        assert!(
            analysis
                .declarations
                .iter()
                .all(|decl| decl.range.precision == RangePrecision::Exact)
        );
        if language != LanguageId::Shell {
            assert!(analysis.declarations.iter().any(|declaration| {
                    matches!(&declaration.details, LanguageSymbolDetails::Other(details) if !details.parameters.is_empty())
                }), "{} parameters missing: {:?}", language.as_str(), analysis.declarations);
        }
        assert!(
            !analysis.imports.is_empty(),
            "{} module references missing",
            language.as_str()
        );
        assert_eq!(analysis, analyze_repository(language, &repository).unwrap());
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn unsupported_zsh_dialect_is_reported_instead_of_sent_through_bash_grammar() {
    let (root, repository) = fixture(&[("script.zsh", "function greet { print hello }\n")]);
    let analysis = analyze_repository(LanguageId::Shell, &repository).unwrap();
    assert_eq!(analysis.files[0].parse_status, ParseStatus::NotParsed);
    assert!(analysis.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::Other && diagnostic.message.contains("Zsh")
    }));
    fs::remove_dir_all(root).unwrap();
}
