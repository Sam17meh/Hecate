use crate::analysis::architecture::{ArchitectureMap, build_architecture_map};
use crate::analysis::dependencies::{DependencyGraph, build_dependency_graph};
use crate::analysis::findings::{Finding, build_findings};
use crate::analysis::import_resolution::{ImportResolutionAnalysis, build_import_resolution};
use crate::analysis::module_index::{ModuleIndex, build_module_index};
use crate::analysis::python::analyze_python_repository;
use crate::analysis::structural::{StructuralAnalysis, project_rust_analysis};
use crate::analysis::symbols::{SymbolAnalysis, analyze_repository};
use crate::analysis::test_gaps::{TestGapAnalysis, analyze_test_gaps};
use crate::inspection::RepositoryInfo;

/// Stable identifiers for the language catalog. Identifiers do not imply that
/// HECATE currently detects or analyzes each language.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum LanguageId {
    Rust,
    C,
    Cpp,
    Java,
    Python,
    #[serde(rename = "javascript")]
    JavaScript,
    #[serde(rename = "typescript")]
    TypeScript,
    Go,
    #[serde(rename = "csharp")]
    CSharp,
    Php,
    Ruby,
    Kotlin,
    Swift,
    Dart,
    Shell,
    Lua,
    Scala,
    R,
}

impl LanguageId {
    /// The planned language catalog. Entries here are identifiers only; an
    /// analyzer must still be registered before a language is supported.
    pub const ALL: &'static [Self] = &[
        Self::Rust,
        Self::C,
        Self::Cpp,
        Self::Java,
        Self::Python,
        Self::JavaScript,
        Self::TypeScript,
        Self::Go,
        Self::CSharp,
        Self::Php,
        Self::Ruby,
        Self::Kotlin,
        Self::Swift,
        Self::Dart,
        Self::Shell,
        Self::Lua,
        Self::Scala,
        Self::R,
    ];

    /// Returns the stable lowercase identifier used in reports and metadata.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::C => "c",
            Self::Cpp => "cpp",
            Self::Java => "java",
            Self::Python => "python",
            Self::JavaScript => "javascript",
            Self::TypeScript => "typescript",
            Self::Go => "go",
            Self::CSharp => "csharp",
            Self::Php => "php",
            Self::Ruby => "ruby",
            Self::Kotlin => "kotlin",
            Self::Swift => "swift",
            Self::Dart => "dart",
            Self::Shell => "shell",
            Self::Lua => "lua",
            Self::Scala => "scala",
            Self::R => "r",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalysisLevel {
    LanguageAndEcosystemDetection,
    Structural,
    RepositoryIntelligence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityStatus {
    Unsupported,
    Partial,
    Supported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnalyzerCapabilities {
    pub detection: CapabilityStatus,
    pub structural: CapabilityStatus,
    pub repository_intelligence: CapabilityStatus,
}

impl AnalyzerCapabilities {
    pub const UNSUPPORTED: Self = Self {
        detection: CapabilityStatus::Unsupported,
        structural: CapabilityStatus::Unsupported,
        repository_intelligence: CapabilityStatus::Unsupported,
    };

    /// Language inventory can identify these languages, but no structural
    /// analyzer or repository-intelligence implementation is registered.
    pub const DETECTION_ONLY: Self = Self {
        detection: CapabilityStatus::Supported,
        structural: CapabilityStatus::Unsupported,
        repository_intelligence: CapabilityStatus::Unsupported,
    };

    pub const RUST: Self = Self {
        detection: CapabilityStatus::Supported,
        structural: CapabilityStatus::Partial,
        repository_intelligence: CapabilityStatus::Partial,
    };

    pub const PYTHON: Self = Self {
        detection: CapabilityStatus::Supported,
        structural: CapabilityStatus::Supported,
        repository_intelligence: CapabilityStatus::Unsupported,
    };

    pub const fn at(self, level: AnalysisLevel) -> CapabilityStatus {
        match level {
            AnalysisLevel::LanguageAndEcosystemDetection => self.detection,
            AnalysisLevel::Structural => self.structural,
            AnalysisLevel::RepositoryIntelligence => self.repository_intelligence,
        }
    }
}

/// Results from built-in analyzers. Rust retains its legacy typed structures;
/// Python currently returns the shared structural model only.
#[derive(Debug)]
pub enum LanguageAnalysis {
    Rust(RustAnalysis),
    Python(PythonAnalysis),
    Structural(StructuralAnalysis),
}

#[derive(Debug)]
pub struct PythonAnalysis {
    pub structural: StructuralAnalysis,
}

#[derive(Debug)]
pub struct RustAnalysis {
    pub module_index: ModuleIndex,
    pub dependency_graph: DependencyGraph,
    pub symbols: SymbolAnalysis,
    pub test_gaps: TestGapAnalysis,
    pub imports: ImportResolutionAnalysis,
    pub architecture: ArchitectureMap,
    pub findings: Vec<Finding>,
    /// Language-neutral projection; legacy Rust structures remain available.
    pub structural: StructuralAnalysis,
}

/// Built-in analyzers are compiled into HECATE. Repository contents are never
/// loaded as analyzer plugins or executable code.
pub trait LanguageAnalyzer: Sync {
    fn language(&self) -> LanguageId;

    fn capabilities(&self) -> AnalyzerCapabilities;

    fn analyze(&self, repository: &RepositoryInfo) -> Result<LanguageAnalysis, String>;
}

pub struct RustAnalyzer;

pub struct PythonAnalyzer;

pub struct TreeSitterLanguageAnalyzer(pub LanguageId);

impl LanguageAnalyzer for TreeSitterLanguageAnalyzer {
    fn language(&self) -> LanguageId {
        self.0
    }

    fn capabilities(&self) -> AnalyzerCapabilities {
        AnalyzerCapabilities {
            detection: CapabilityStatus::Supported,
            structural: CapabilityStatus::Partial,
            repository_intelligence: CapabilityStatus::Unsupported,
        }
    }

    fn analyze(&self, repository: &RepositoryInfo) -> Result<LanguageAnalysis, String> {
        Ok(LanguageAnalysis::Structural(
            crate::analysis::tree_sitter_languages::analyze_repository(self.0, repository)?,
        ))
    }
}

impl LanguageAnalyzer for PythonAnalyzer {
    fn language(&self) -> LanguageId {
        LanguageId::Python
    }

    fn capabilities(&self) -> AnalyzerCapabilities {
        AnalyzerCapabilities::PYTHON
    }

    fn analyze(&self, repository: &RepositoryInfo) -> Result<LanguageAnalysis, String> {
        Ok(LanguageAnalysis::Python(PythonAnalysis {
            structural: analyze_python_repository(repository)?,
        }))
    }
}

impl LanguageAnalyzer for RustAnalyzer {
    fn language(&self) -> LanguageId {
        LanguageId::Rust
    }

    fn capabilities(&self) -> AnalyzerCapabilities {
        AnalyzerCapabilities::RUST
    }

    fn analyze(&self, repository: &RepositoryInfo) -> Result<LanguageAnalysis, String> {
        let module_index = build_module_index(repository);
        let dependency_graph = build_dependency_graph(repository)?;
        let symbols = analyze_repository(&repository.source_files, &repository.root)?;
        let test_gaps = analyze_test_gaps(&repository.source_files, &repository.root, &symbols);
        let imports = build_import_resolution(repository, &module_index, &symbols);
        let architecture = build_architecture_map(repository, &dependency_graph, &symbols);
        let findings = build_findings(&imports, &dependency_graph);
        let structural = project_rust_analysis(
            repository,
            &module_index,
            &dependency_graph,
            &symbols,
            &test_gaps,
            &imports,
            &architecture,
        );

        Ok(LanguageAnalysis::Rust(RustAnalysis {
            module_index,
            dependency_graph,
            symbols,
            test_gaps,
            imports,
            architecture,
            findings,
            structural,
        }))
    }
}

static RUST_ANALYZER: RustAnalyzer = RustAnalyzer;
static PYTHON_ANALYZER: PythonAnalyzer = PythonAnalyzer;
static JAVA_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::Java);
static JAVASCRIPT_ANALYZER: TreeSitterLanguageAnalyzer =
    TreeSitterLanguageAnalyzer(LanguageId::JavaScript);
static TYPESCRIPT_ANALYZER: TreeSitterLanguageAnalyzer =
    TreeSitterLanguageAnalyzer(LanguageId::TypeScript);
static C_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::C);
static CPP_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::Cpp);
static CSHARP_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::CSharp);
static PHP_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::Php);
static RUBY_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::Ruby);
static KOTLIN_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::Kotlin);
static SWIFT_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::Swift);
static DART_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::Dart);
static SHELL_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::Shell);
static LUA_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::Lua);
static SCALA_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::Scala);
static R_ANALYZER: TreeSitterLanguageAnalyzer = TreeSitterLanguageAnalyzer(LanguageId::R);
static BUILT_IN_ANALYZERS: [&dyn LanguageAnalyzer; 17] = [
    &RUST_ANALYZER,
    &PYTHON_ANALYZER,
    &JAVA_ANALYZER,
    &JAVASCRIPT_ANALYZER,
    &TYPESCRIPT_ANALYZER,
    &C_ANALYZER,
    &CPP_ANALYZER,
    &CSHARP_ANALYZER,
    &PHP_ANALYZER,
    &RUBY_ANALYZER,
    &KOTLIN_ANALYZER,
    &SWIFT_ANALYZER,
    &DART_ANALYZER,
    &SHELL_ANALYZER,
    &LUA_ANALYZER,
    &SCALA_ANALYZER,
    &R_ANALYZER,
];

/// Returns the compile-time built-in analyzers in deterministic order.
pub fn built_in_analyzers() -> &'static [&'static dyn LanguageAnalyzer] {
    &BUILT_IN_ANALYZERS
}

pub fn analyzer_for(language: LanguageId) -> Option<&'static dyn LanguageAnalyzer> {
    built_in_analyzers()
        .iter()
        .copied()
        .find(|analyzer| analyzer.language() == language)
}

/// Reports inventory detection separately from registered structural analysis.
pub fn capabilities_for(language: LanguageId) -> AnalyzerCapabilities {
    if !LanguageId::ALL.contains(&language) {
        return AnalyzerCapabilities::UNSUPPORTED;
    }

    analyzer_for(language)
        .map(|analyzer| analyzer.capabilities())
        .unwrap_or(AnalyzerCapabilities::DETECTION_ONLY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::architecture::build_architecture_map;
    use crate::analysis::dependencies::build_dependency_graph;
    use crate::analysis::findings::build_findings;
    use crate::analysis::import_resolution::build_import_resolution;
    use crate::analysis::module_index::build_module_index;
    use crate::analysis::symbols::analyze_repository;
    use crate::analysis::test_gaps::analyze_test_gaps;
    use crate::inspection::RepositoryInfo;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);

    fn repository_fixture() -> (PathBuf, RepositoryInfo) {
        let root = std::env::temp_dir().join(format!(
            "hecate_rust_analyzer_test_{}_{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "pub mod service;\n").unwrap();
        fs::write(
            root.join("src/service.rs"),
            "pub fn serve() {}\n#[cfg(test)] mod tests { #[test] fn serves() { super::serve(); } }\n",
        )
        .unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname='fixture'\nversion='0.1.0'\n",
        )
        .unwrap();

        let repository = RepositoryInfo {
            root: root.clone(),
            is_git_repository: false,
            entries: vec!["Cargo.toml".into(), "src".into()],
            project_markers: vec!["Cargo.toml".into()],
            source_files: vec!["src/lib.rs".into(), "src/service.rs".into()],
            language_counts: vec![("Rust".into(), 2)],
            inventory: crate::inspection::RepositoryInventory::default(),
        };
        (root, repository)
    }

    #[test]
    fn built_in_registry_contains_only_integrated_analyzers_with_accurate_capabilities() {
        let analyzers = built_in_analyzers();

        assert_eq!(analyzers.len(), 17);
        assert_eq!(analyzers[0].language(), LanguageId::Rust);
        assert_eq!(analyzers[1].language(), LanguageId::Python);
        assert_eq!(analyzers[2].language(), LanguageId::Java);
        assert_eq!(analyzers[3].language(), LanguageId::JavaScript);
        assert_eq!(analyzers[4].language(), LanguageId::TypeScript);
        assert_eq!(analyzers[5].language(), LanguageId::C);
        assert_eq!(analyzers[6].language(), LanguageId::Cpp);
        assert_eq!(analyzers[7].language(), LanguageId::CSharp);
        assert_eq!(analyzers[8].language(), LanguageId::Php);
        assert_eq!(analyzers[9].language(), LanguageId::Ruby);
        assert_eq!(analyzers[10].language(), LanguageId::Kotlin);
        assert_eq!(analyzers[11].language(), LanguageId::Swift);
        assert_eq!(analyzers[12].language(), LanguageId::Dart);
        assert_eq!(analyzers[13].language(), LanguageId::Shell);
        assert_eq!(analyzers[14].language(), LanguageId::Lua);
        assert_eq!(analyzers[15].language(), LanguageId::Scala);
        assert_eq!(analyzers[16].language(), LanguageId::R);
        assert_eq!(LanguageId::ALL.len(), 18);
        assert_eq!(LanguageId::Rust.as_str(), "rust");
        assert_eq!(LanguageId::Cpp.as_str(), "cpp");
        assert_eq!(LanguageId::CSharp.as_str(), "csharp");
        assert_eq!(
            analyzer_for(LanguageId::Rust).unwrap().language(),
            LanguageId::Rust
        );
        assert_eq!(
            analyzer_for(LanguageId::Python).unwrap().language(),
            LanguageId::Python
        );
        assert_eq!(
            capabilities_for(LanguageId::Rust),
            AnalyzerCapabilities::RUST
        );
        assert_eq!(
            capabilities_for(LanguageId::Python),
            AnalyzerCapabilities::PYTHON
        );
        for language in [
            LanguageId::Java,
            LanguageId::JavaScript,
            LanguageId::TypeScript,
            LanguageId::C,
            LanguageId::Cpp,
            LanguageId::CSharp,
            LanguageId::Php,
            LanguageId::Ruby,
            LanguageId::Kotlin,
            LanguageId::Swift,
            LanguageId::Dart,
            LanguageId::Shell,
            LanguageId::Lua,
            LanguageId::Scala,
            LanguageId::R,
        ] {
            assert_eq!(
                capabilities_for(language).structural,
                CapabilityStatus::Partial
            );
            assert_eq!(
                capabilities_for(language).repository_intelligence,
                CapabilityStatus::Unsupported
            );
            assert_eq!(analyzer_for(language).unwrap().language(), language);
        }
        for language in [LanguageId::Go] {
            assert!(analyzer_for(language).is_none());
            assert_eq!(
                capabilities_for(language).structural,
                CapabilityStatus::Unsupported
            );
        }
        assert_eq!(
            capabilities_for(LanguageId::Python).at(AnalysisLevel::LanguageAndEcosystemDetection),
            CapabilityStatus::Supported
        );
        assert_eq!(
            capabilities_for(LanguageId::Python).at(AnalysisLevel::Structural),
            CapabilityStatus::Supported
        );
        assert_eq!(
            capabilities_for(LanguageId::Python).at(AnalysisLevel::RepositoryIntelligence),
            CapabilityStatus::Unsupported
        );
        assert_eq!(
            AnalyzerCapabilities::RUST.at(AnalysisLevel::Structural),
            CapabilityStatus::Partial
        );
    }

    #[test]
    fn capability_matrix_separates_detection_structure_and_repository_intelligence() {
        use CapabilityStatus::{Partial, Supported, Unsupported};

        let expected = [
            (LanguageId::Rust, Supported, Partial, Partial),
            (LanguageId::C, Supported, Partial, Unsupported),
            (LanguageId::Cpp, Supported, Partial, Unsupported),
            (LanguageId::Java, Supported, Partial, Unsupported),
            (LanguageId::Python, Supported, Supported, Unsupported),
            (LanguageId::JavaScript, Supported, Partial, Unsupported),
            (LanguageId::TypeScript, Supported, Partial, Unsupported),
            (LanguageId::Go, Supported, Unsupported, Unsupported),
            (LanguageId::CSharp, Supported, Partial, Unsupported),
            (LanguageId::Php, Supported, Partial, Unsupported),
            (LanguageId::Ruby, Supported, Partial, Unsupported),
            (LanguageId::Kotlin, Supported, Partial, Unsupported),
            (LanguageId::Swift, Supported, Partial, Unsupported),
            (LanguageId::Dart, Supported, Partial, Unsupported),
            (LanguageId::Shell, Supported, Partial, Unsupported),
            (LanguageId::Lua, Supported, Partial, Unsupported),
            (LanguageId::Scala, Supported, Partial, Unsupported),
            (LanguageId::R, Supported, Partial, Unsupported),
        ];

        assert_eq!(
            LanguageId::ALL,
            &expected.map(|(language, _, _, _)| language)
        );
        for (language, detection, structural, repository_intelligence) in expected {
            let capabilities = capabilities_for(language);
            assert_eq!(capabilities.detection, detection, "{language:?} detection");
            assert_eq!(
                capabilities.structural, structural,
                "{language:?} structural"
            );
            assert_eq!(
                capabilities.repository_intelligence, repository_intelligence,
                "{language:?} repository intelligence"
            );
            assert_eq!(
                analyzer_for(language).is_some(),
                structural != Unsupported,
                "{language:?} registry membership"
            );
        }
    }

    #[test]
    fn rust_adapter_matches_existing_analysis_function_outputs() {
        let (root, repository) = repository_fixture();

        let expected_module_index = build_module_index(&repository);
        let expected_dependency_graph = build_dependency_graph(&repository).unwrap();
        let expected_symbols =
            analyze_repository(&repository.source_files, &repository.root).unwrap();
        let expected_test_gaps = analyze_test_gaps(
            &repository.source_files,
            &repository.root,
            &expected_symbols,
        );
        let expected_imports =
            build_import_resolution(&repository, &expected_module_index, &expected_symbols);
        let expected_architecture =
            build_architecture_map(&repository, &expected_dependency_graph, &expected_symbols);
        let expected_findings = build_findings(&expected_imports, &expected_dependency_graph);

        let LanguageAnalysis::Rust(actual) = analyzer_for(LanguageId::Rust)
            .unwrap()
            .analyze(&repository)
            .unwrap()
        else {
            panic!("Rust registry returned another analyzer result")
        };

        // Compare complete values (including diagnostics and metadata), not
        // only selected summaries, to establish adapter parity.
        assert_eq!(
            format!("{:#?}", actual.module_index),
            format!("{:#?}", expected_module_index)
        );
        assert_eq!(
            format!("{:#?}", actual.dependency_graph),
            format!("{:#?}", expected_dependency_graph)
        );
        assert_eq!(
            format!("{:#?}", actual.symbols),
            format!("{:#?}", expected_symbols)
        );
        assert_eq!(
            format!("{:#?}", actual.test_gaps),
            format!("{:#?}", expected_test_gaps)
        );
        assert_eq!(
            format!("{:#?}", actual.imports),
            format!("{:#?}", expected_imports)
        );
        assert_eq!(
            format!("{:#?}", actual.architecture),
            format!("{:#?}", expected_architecture)
        );
        assert_eq!(
            format!("{:#?}", actual.findings),
            format!("{:#?}", expected_findings)
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn non_rust_detection_is_not_routed_through_rust_structural_analysis() {
        let root = std::env::temp_dir().join(format!(
            "hecate_mixed_language_analyzer_{}_{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/main.rs"), "pub fn rust_entry() {}\n").unwrap();
        fs::write(
            root.join("app.py"),
            "def python_entry():\n    return True\n",
        )
        .unwrap();

        let repository = crate::inspection::inspect_local(&root).unwrap();
        assert!(repository.source_files.iter().any(|path| path == "app.py"));
        assert!(
            repository
                .source_files
                .iter()
                .any(|path| path == "src/main.rs")
        );

        let LanguageAnalysis::Rust(analysis) = analyzer_for(LanguageId::Rust)
            .unwrap()
            .analyze(&repository)
            .unwrap()
        else {
            panic!("Rust registry returned another analyzer result")
        };

        assert!(
            analysis
                .module_index
                .modules
                .iter()
                .all(|module| module.file.ends_with(".rs"))
        );
        assert!(
            analysis
                .dependency_graph
                .dependencies
                .iter()
                .all(|edge| edge.source.ends_with(".rs") && edge.target.ends_with(".rs"))
        );
        assert!(
            analysis
                .symbols
                .symbols
                .iter()
                .all(|symbol| symbol.file.ends_with(".rs"))
        );
        assert!(
            !analysis
                .symbols
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.file == "app.py")
        );
        assert!(
            analysis
                .structural
                .files
                .iter()
                .all(|file| file.path.ends_with(".rs"))
        );
        assert!(
            !analysis
                .structural
                .files
                .iter()
                .any(|file| file.path == "app.py")
        );
        assert!(analysis.structural.declarations.iter().all(|declaration| {
            declaration.language == LanguageId::Rust && declaration.file.ends_with(".rs")
        }));
        assert!(
            !analysis
                .imports
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.file == "Cargo.toml")
        );

        fs::remove_dir_all(root).unwrap();
    }
}
