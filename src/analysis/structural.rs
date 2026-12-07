//! Owned, language-neutral structural analysis records.
//!
//! The model keeps source-unit and scope distinctions explicit. Rust, Python,
//! and registered Tree-sitter analyzers populate it with different levels of
//! coverage; language-specific details retain those differences. A successful
//! file parse does not imply complete language understanding or semantics.

use super::architecture::ArchitectureMap;
use super::dependencies::DependencyGraph;
use super::import_resolution::{CargoDependency, ImportResolutionAnalysis, ImportResolutionKind};
use super::module_index::ModuleIndex;
use super::symbols::SymbolAnalysis;
use super::test_gaps::TestGapAnalysis;
use crate::analysis::analyzer::LanguageId;
use crate::inspection::RepositoryInfo;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StructuralId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[allow(dead_code)] // Some legacy analysis paths provide only line ranges.
pub enum RangePrecision {
    Lines,
    Exact,
}

/// Line numbers are one-based. Columns are zero-based byte columns and byte
/// offsets are zero-based. `Lines` ranges use an inclusive end line; `Exact`
/// ranges use half-open byte offsets. Existing Rust results only provide line
/// bounds, so their projected ranges use `Lines` precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SourceRange {
    pub start_line: usize,
    pub start_column: Option<usize>,
    pub start_byte: Option<usize>,
    pub end_line: usize,
    pub end_column: Option<usize>,
    pub end_byte: Option<usize>,
    pub precision: RangePrecision,
}

impl SourceRange {
    pub fn from_lines(start_line: usize, end_line: usize) -> Option<Self> {
        if start_line == 0 || end_line < start_line {
            return None;
        }

        Some(Self {
            start_line,
            start_column: None,
            start_byte: None,
            end_line,
            end_column: None,
            end_byte: None,
            precision: RangePrecision::Lines,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[allow(dead_code)] // Failed and not-parsed states are part of the shared contract.
pub enum ParseStatus {
    Complete,
    Partial,
    Failed,
    NotParsed,
}

/// File and package concepts remain distinct across languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[allow(dead_code)] // Not every analyzer emits every language-specific unit kind.
pub enum SourceUnitKind {
    RustCrateRoot,
    RustModule,
    RustSourceFile,
    CTranslationUnit,
    CHeader,
    CppTranslationUnit,
    CppHeader,
    JavaCompilationUnit,
    PythonModule,
    PythonPackage,
    JavaScriptModule,
    TypeScriptModule,
    TsxModule,
    GoSourceFile,
    CSharpSourceFile,
    PhpSourceFile,
    RubySourceFile,
    KotlinSourceFile,
    SwiftSourceFile,
    DartSourceFile,
    ShellSourceFile,
    LuaSourceFile,
    ScalaSourceFile,
    RSourceFile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralFile {
    pub id: StructuralId,
    pub path: String,
    pub language: LanguageId,
    pub unit_kind: SourceUnitKind,
    pub parse_status: ParseStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[allow(dead_code)] // Not every analyzer emits every language-specific scope kind.
pub enum ScopeKind {
    RustCrate,
    RustModule,
    RustInlineModule,
    RustTrait,
    RustImplementation,
    CppNamespace,
    JavaPackage,
    JavaType,
    PythonModule,
    PythonPackage,
    PythonClass,
    JavaScriptModule,
    TypeScriptModule,
    GoPackage,
    SourceFile,
    Namespace,
    Module,
    Type,
    Function,
    Block,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralScope {
    pub id: StructuralId,
    pub file: String,
    pub language: LanguageId,
    pub kind: ScopeKind,
    pub name: String,
    pub range: Option<SourceRange>,
    pub parent: Option<StructuralId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[allow(dead_code)] // Some kinds are meaningful only to selected language analyzers.
pub enum SymbolKind {
    Function,
    Method,
    Class,
    Struct,
    Interface,
    Enum,
    Trait,
    Implementation,
    Module,
    Type,
    Constant,
    Static,
    Variable,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Existing Rust extraction cannot distinguish all declaration forms.
pub enum DeclarationForm {
    Definition,
    Declaration,
    Implementation,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Language-specific variants are populated as adapters are implemented.
pub enum LanguageSymbolDetails {
    Rust(RustSymbolDetails),
    C(CSymbolDetails),
    Cpp(CppSymbolDetails),
    Java(JavaSymbolDetails),
    Python(PythonSymbolDetails),
    JavaScript(JavaScriptSymbolDetails),
    TypeScript(TypeScriptSymbolDetails),
    Go(GoSymbolDetails),
    Other(OtherSymbolDetails),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustSymbolDetails {
    /// Original analyzer kind is retained because its distinctions are richer
    /// than the common symbol-kind vocabulary.
    pub analyzer_kind: String,
    pub visibility: Option<String>,
    pub is_test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CSymbolDetails {
    pub linkage: Option<String>,
    pub parameters: Vec<StructuralParameter>,
    pub return_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CppSymbolDetails {
    pub namespace_path: Vec<String>,
    pub template_parameters: Vec<String>,
    pub overload_signature: Option<String>,
    pub parameters: Vec<StructuralParameter>,
    pub return_type: Option<String>,
    pub bases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JavaSymbolDetails {
    pub modifiers: Vec<String>,
    pub annotations: Vec<String>,
    pub parameters: Vec<StructuralParameter>,
    pub return_type: Option<String>,
    pub bases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PythonSymbolDetails {
    pub decorators: Vec<String>,
    pub is_async: bool,
    pub parameters: Vec<PythonParameter>,
    pub return_annotation: Option<String>,
    pub bases: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PythonParameterKind {
    PositionalOnly,
    PositionalOrKeyword,
    VarArgs,
    KeywordOnly,
    VarKeywords,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonParameter {
    pub name: String,
    pub kind: PythonParameterKind,
    pub has_default: bool,
    pub annotation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JavaScriptSymbolDetails {
    pub is_exported: bool,
    pub is_async: bool,
    pub parameters: Vec<StructuralParameter>,
    pub return_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TypeScriptSymbolDetails {
    pub is_exported: bool,
    pub is_type_only: bool,
    pub parameters: Vec<StructuralParameter>,
    pub return_type: Option<String>,
    pub bases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralParameter {
    pub name: String,
    pub type_annotation: Option<String>,
    pub has_default: bool,
    pub is_variadic: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OtherSymbolDetails {
    pub language: Option<LanguageId>,
    pub modifiers: Vec<String>,
    pub parameters: Vec<StructuralParameter>,
    pub return_type: Option<String>,
    pub bases: Vec<String>,
    pub is_exported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GoSymbolDetails {
    pub receiver: Option<String>,
    pub is_exported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralDeclaration {
    pub id: StructuralId,
    pub file: String,
    pub language: LanguageId,
    pub name: String,
    pub kind: SymbolKind,
    pub form: DeclarationForm,
    pub range: SourceRange,
    pub parent_scope: Option<StructuralId>,
    pub details: LanguageSymbolDetails,
}

/// A searchable symbol points back to the declaration that provides its
/// source location and language-specific semantics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralSymbol {
    pub id: StructuralId,
    pub declaration: StructuralId,
    pub name: String,
    pub qualified_name: String,
    pub kind: SymbolKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Other import forms are reserved for language-specific adapters.
pub enum ImportKind {
    Use,
    Include,
    Import,
    Require,
    Package,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportResolution {
    Resolved,
    StandardLibrary,
    DeclaredDependency,
    ExternalCandidate,
    Unresolved,
    Ambiguous,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Language-specific variants are populated as adapters are implemented.
pub enum LanguageImportDetails {
    Rust(RustImportDetails),
    C(CIncludeDetails),
    Cpp(CIncludeDetails),
    Java(JavaImportDetails),
    Python(PythonImportDetails),
    JavaScript(JavaScriptImportDetails),
    TypeScript(TypeScriptImportDetails),
    Go(GoImportDetails),
    Other(OtherImportDetails),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustImportDetails {
    pub crate_root: String,
    pub module_context: Vec<String>,
    pub alias: Option<String>,
    pub is_glob: bool,
    pub cargo_dependency: Option<CargoDependency>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // C/C++ parsers will preserve the original include delimiter.
pub enum IncludeDelimiter {
    Quoted,
    Angled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CIncludeDetails {
    pub delimiter: IncludeDelimiter,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JavaImportDetails {
    pub is_static: bool,
    pub is_wildcard: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PythonImportDetails {
    pub relative_level: usize,
    pub module: Option<String>,
    pub is_wildcard: bool,
    pub imported_names: Vec<String>,
    pub aliases: Vec<PythonImportAlias>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonImportAlias {
    pub name: String,
    pub alias: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JavaScriptImportDetails {
    pub syntax: String,
    pub imported_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TypeScriptImportDetails {
    pub is_type_only: bool,
    pub imported_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GoImportDetails {
    pub alias: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OtherImportDetails {
    pub syntax: String,
    pub alias: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralImport {
    pub id: StructuralId,
    pub file: String,
    pub language: LanguageId,
    pub spelling: String,
    pub kind: ImportKind,
    pub range: SourceRange,
    pub parent_scope: Option<StructuralId>,
    pub resolution: ImportResolution,
    pub target_file: Option<String>,
    pub target_symbol: Option<String>,
    pub details: LanguageImportDetails,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RelationshipKind {
    Contains,
    ModuleDependency,
    ImportTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanguageRelationshipDetails {
    RustContainment {
        child_name: String,
    },
    RustModuleDeclaration {
        module_name: String,
        module_context: Vec<String>,
    },
    RustImport,
    PythonContainment {
        child_name: String,
    },
    PythonImport,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralRelationship {
    pub source: StructuralId,
    pub target: Option<StructuralId>,
    /// All possible targets when structural evidence cannot choose one safely.
    /// A nonempty list with no `target` represents an ambiguous relationship.
    pub target_candidates: Vec<StructuralId>,
    pub target_path: Option<String>,
    pub kind: RelationshipKind,
    pub details: LanguageRelationshipDetails,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiagnosticStage {
    ModuleIndex,
    DependencyAnalysis,
    SymbolAnalysis,
    TestGapAnalysis,
    ImportResolution,
    Architecture,
    PythonParsing,
    PythonExtraction,
    TreeSitterParsing,
    TreeSitterExtraction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiagnosticKind {
    Parse,
    Read,
    Resolution,
    Other,
    Limit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralDiagnostic {
    pub file: String,
    pub range: Option<SourceRange>,
    pub stage: DiagnosticStage,
    pub kind: DiagnosticKind,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StructuralAnalysis {
    pub files: Vec<StructuralFile>,
    pub scopes: Vec<StructuralScope>,
    pub declarations: Vec<StructuralDeclaration>,
    pub symbols: Vec<StructuralSymbol>,
    pub imports: Vec<StructuralImport>,
    pub relationships: Vec<StructuralRelationship>,
    pub diagnostics: Vec<StructuralDiagnostic>,
}

impl StructuralAnalysis {
    /// Adds another language projection and restores deterministic ordering.
    pub fn append(&mut self, mut other: Self) {
        self.files.append(&mut other.files);
        self.scopes.append(&mut other.scopes);
        self.declarations.append(&mut other.declarations);
        self.symbols.append(&mut other.symbols);
        self.imports.append(&mut other.imports);
        self.relationships.append(&mut other.relationships);
        self.diagnostics.append(&mut other.diagnostics);
        self.files
            .sort_by(|a, b| (&a.language, &a.path).cmp(&(&b.language, &b.path)));
        self.scopes.sort_by(|a, b| a.id.cmp(&b.id));
        self.declarations.sort_by(|a, b| a.id.cmp(&b.id));
        self.symbols.sort_by(|a, b| a.id.cmp(&b.id));
        self.imports.sort_by(|a, b| a.id.cmp(&b.id));
        self.relationships.sort_by(|a, b| {
            (&a.source, a.kind, &a.target_path, &a.target).cmp(&(
                &b.source,
                b.kind,
                &b.target_path,
                &b.target,
            ))
        });
        self.relationships.dedup();
        self.diagnostics.sort_by(|a, b| {
            (
                &a.file,
                a.stage,
                a.range.and_then(|range| range.start_byte),
                &a.message,
            )
                .cmp(&(
                    &b.file,
                    b.stage,
                    b.range.and_then(|range| range.start_byte),
                    &b.message,
                ))
        });
    }
}

fn identity_component(value: &str) -> String {
    format!("{}:{value}", value.len())
}

fn file_id(language: LanguageId, path: &str) -> StructuralId {
    StructuralId(format!("file:{language:?}:{}", identity_component(path)))
}

fn module_scope_id(crate_root: &str, module_path: &[String]) -> StructuralId {
    let path = module_path
        .iter()
        .map(|component| identity_component(component))
        .collect::<Vec<_>>()
        .join("");
    StructuralId(format!(
        "scope:rust-module:{}:{}:{path}",
        identity_component(crate_root),
        module_path.len()
    ))
}

#[derive(Clone)]
struct RustScopeDeclaration {
    index: usize,
    start_line: usize,
    end_line: usize,
    kind: String,
    occurrence: usize,
}

fn is_rust_scope_declaration(kind: &str) -> bool {
    matches!(kind, "module" | "trait" | "implementation")
}

fn collect_rust_scope_declarations(
    symbols: &[super::symbols::Symbol],
) -> BTreeMap<(String, Vec<String>, String), Vec<RustScopeDeclaration>> {
    let mut declarations = BTreeMap::new();
    let mut occurrences =
        BTreeMap::<(String, Vec<String>, String, String, usize, usize), usize>::new();

    for (index, symbol) in symbols.iter().enumerate() {
        if !is_rust_scope_declaration(&symbol.kind) {
            continue;
        }

        let occurrence_key = (
            symbol.file.clone(),
            symbol.scope.clone(),
            symbol.name.clone(),
            symbol.kind.clone(),
            symbol.start_line,
            symbol.end_line,
        );
        let occurrence = occurrences.entry(occurrence_key).or_default();
        let declaration = RustScopeDeclaration {
            index,
            start_line: symbol.start_line,
            end_line: symbol.end_line,
            kind: symbol.kind.clone(),
            occurrence: *occurrence,
        };
        *occurrence += 1;
        declarations
            .entry((
                symbol.file.clone(),
                symbol.scope.clone(),
                symbol.name.clone(),
            ))
            .or_insert_with(Vec::new)
            .push(declaration);
    }

    declarations
}

fn rust_lexical_scope_id(
    file: &str,
    parent: Option<&StructuralId>,
    name: &str,
    depth: usize,
    declaration: &RustScopeDeclaration,
) -> StructuralId {
    let parent_identity = parent.map(|scope| scope.0.as_str()).unwrap_or("root");
    StructuralId(format!(
        "scope:rust-lexical:{}:{}:{}:{}:{}:{}-{}:{}",
        identity_component(file),
        identity_component(parent_identity),
        depth,
        identity_component(name),
        identity_component(&declaration.kind),
        declaration.start_line,
        declaration.end_line,
        declaration.occurrence
    ))
}

fn normalized_import_module_path(
    import: &super::import_resolution::ResolvedImport,
    module_records: &[super::module_index::ModuleRecord],
) -> Option<Vec<String>> {
    let source_modules: Vec<_> = module_records
        .iter()
        .filter(|module| module.crate_root == import.crate_root && module.file == import.source)
        .collect();
    let [source_module] = source_modules.as_slice() else {
        return None;
    };

    let mut segments: Vec<String> = import
        .path
        .split("::")
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
        .collect();
    if segments.is_empty() {
        return None;
    }

    let mut logical_path = match segments.first()?.as_str() {
        "crate" => {
            segments.remove(0);
            segments
        }
        "self" => {
            segments.remove(0);
            let mut path = source_module.module_path.clone();
            path.extend(import.module_context.iter().cloned());
            path.extend(segments);
            path
        }
        "super" => {
            let mut path = source_module.module_path.clone();
            path.extend(import.module_context.iter().cloned());
            while segments.first().is_some_and(|segment| segment == "super") {
                segments.remove(0);
                path.pop()?;
            }
            if segments.first().is_some_and(|segment| segment == "self") {
                segments.remove(0);
            }
            path.extend(segments);
            path
        }
        _ => segments,
    };

    if logical_path.last().map(String::as_str) != import.target_symbol.as_deref() {
        return None;
    }
    logical_path.pop();
    Some(logical_path)
}

#[derive(Clone)]
struct RustDeclarationCandidate {
    id: StructuralId,
    language: LanguageId,
    lexical_scope: Vec<String>,
    parent_scope: Option<StructuralId>,
}

fn rust_import_declaration_candidates(
    import: &super::import_resolution::ResolvedImport,
    declarations: &BTreeMap<(String, String), Vec<RustDeclarationCandidate>>,
    module_records: &[super::module_index::ModuleRecord],
) -> Vec<StructuralId> {
    let (Some(target_file), Some(target_symbol)) =
        (import.target_file.as_ref(), import.target_symbol.as_ref())
    else {
        return Vec::new();
    };
    let Some(target_module_path) = normalized_import_module_path(import, module_records) else {
        return Vec::new();
    };
    let target_modules: Vec<_> = module_records
        .iter()
        .filter(|module| {
            module.crate_root == import.crate_root
                && module.file == *target_file
                && module.module_path == target_module_path
        })
        .collect();
    if target_modules.len() != 1 {
        return Vec::new();
    }
    let expected_module_scope = module_scope_id(
        &target_modules[0].crate_root,
        &target_modules[0].module_path,
    );

    let mut candidates: Vec<_> = declarations
        .get(&(target_file.clone(), target_symbol.clone()))
        .into_iter()
        .flatten()
        .filter(|candidate| {
            candidate.language == LanguageId::Rust
                && candidate.lexical_scope.is_empty()
                && candidate.parent_scope.as_ref() == Some(&expected_module_scope)
        })
        .map(|candidate| candidate.id.clone())
        .collect();
    candidates.sort();
    candidates.dedup();
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::analyzer::{LanguageAnalysis, LanguageId, analyzer_for};
    use crate::analysis::architecture::{ArchitectureMap, ArchitectureSummary};
    use crate::analysis::dependencies::DependencyGraph;
    use crate::analysis::import_resolution::{ImportResolutionKind, ResolvedImport};
    use crate::analysis::module_index::build_module_index;
    use crate::inspection::inspect_local;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);

    struct Fixture(std::path::PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "hecate_structural_model_{}_{}",
                std::process::id(),
                NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn put(&self, path: &str, contents: &str) {
            let full_path = self.0.join(path);
            fs::create_dir_all(full_path.parent().unwrap()).unwrap();
            fs::write(full_path, contents).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn rust_analysis(repository: &RepositoryInfo) -> StructuralAnalysis {
        let LanguageAnalysis::Rust(result) = analyzer_for(LanguageId::Rust)
            .unwrap()
            .analyze(repository)
            .unwrap()
        else {
            panic!("Rust registry returned another analyzer result")
        };
        result.structural
    }

    #[test]
    fn rust_projection_is_deterministic_and_preserves_ranges_and_parentage() {
        let fixture = Fixture::new();
        fixture.put("Cargo.toml", "[package]\nname='fixture'\nversion='0.1.0'\n");
        fixture.put(
            "src/lib.rs",
            "pub mod service;\nuse crate::service::Service;\n",
        );
        fixture.put(
            "src/service.rs",
            "pub struct Service;\nimpl Service {\n    pub fn run(&self) {}\n}\n",
        );
        let repository = inspect_local(&fixture.0).unwrap();

        let first = rust_analysis(&repository);
        let second = rust_analysis(&repository);
        assert_eq!(first, second);
        assert!(
            first
                .files
                .iter()
                .all(|file| file.language == LanguageId::Rust)
        );
        assert_eq!(
            first
                .files
                .iter()
                .find(|file| file.path == "src/lib.rs")
                .unwrap()
                .unit_kind,
            SourceUnitKind::RustCrateRoot
        );
        assert_eq!(
            first
                .files
                .iter()
                .find(|file| file.path == "src/service.rs")
                .unwrap()
                .unit_kind,
            SourceUnitKind::RustModule
        );

        let run = first
            .declarations
            .iter()
            .find(|declaration| declaration.name == "run")
            .unwrap();
        assert_eq!(run.range.start_line, 3);
        assert_eq!(run.range.end_line, 3);
        assert_eq!(run.range.precision, RangePrecision::Lines);
        let parent = run.parent_scope.as_ref().unwrap();
        let scope = first
            .scopes
            .iter()
            .find(|scope| &scope.id == parent)
            .unwrap();
        assert_eq!(scope.kind, ScopeKind::RustImplementation);
        assert_eq!(scope.name, "impl Service");
        assert!(first.relationships.iter().any(|relationship| {
            relationship.source == *parent
                && relationship.target.as_ref() == Some(&run.id)
                && relationship.kind == RelationshipKind::Contains
        }));
        assert!(first.symbols.iter().any(|symbol| {
            symbol.declaration == run.id && symbol.qualified_name == "impl Service::run"
        }));

        let import = first
            .imports
            .iter()
            .find(|import| import.spelling == "crate::service::Service")
            .unwrap();
        assert_eq!(import.range.start_line, 2);
        assert_eq!(import.range.end_line, 2);
        assert_eq!(import.resolution, ImportResolution::Resolved);
        assert!(first.relationships.iter().any(|relationship| {
            relationship.source == import.id
                && relationship.target_path.as_deref() == Some("src/service.rs")
                && relationship.kind == RelationshipKind::ImportTarget
        }));
        assert!(first.relationships.iter().any(|relationship| {
            relationship.source == file_id(LanguageId::Rust, "src/lib.rs")
                && relationship.target_path.as_deref() == Some("src/service.rs")
                && relationship.kind == RelationshipKind::ModuleDependency
        }));
    }

    #[test]
    fn rust_projection_preserves_stage_diagnostics_and_partial_parse_status() {
        let fixture = Fixture::new();
        fixture.put("src/lib.rs", "pub fn valid() {}\npub fn broken( {\n");
        let repository = inspect_local(&fixture.0).unwrap();

        let LanguageAnalysis::Rust(result) = analyzer_for(LanguageId::Rust)
            .unwrap()
            .analyze(&repository)
            .unwrap()
        else {
            panic!("Rust registry returned another analyzer result")
        };
        let projected = &result.structural;

        assert_eq!(projected.files[0].parse_status, ParseStatus::Partial);
        for (stage, kind) in [
            (DiagnosticStage::ModuleIndex, DiagnosticKind::Parse),
            (DiagnosticStage::DependencyAnalysis, DiagnosticKind::Parse),
            (DiagnosticStage::SymbolAnalysis, DiagnosticKind::Parse),
            (DiagnosticStage::TestGapAnalysis, DiagnosticKind::Parse),
            (DiagnosticStage::ImportResolution, DiagnosticKind::Parse),
            (DiagnosticStage::Architecture, DiagnosticKind::Parse),
        ] {
            assert!(
                projected.diagnostics.iter().any(|diagnostic| {
                    diagnostic.stage == stage
                        && diagnostic.kind == kind
                        && diagnostic.file == "src/lib.rs"
                }),
                "missing {stage:?} diagnostic"
            );
        }
        let mut expected = Vec::new();
        expected.extend(result.module_index.diagnostics.iter().map(|item| {
            (
                item.file.clone(),
                DiagnosticStage::ModuleIndex,
                if item.message.starts_with("Failed to read source file:") {
                    DiagnosticKind::Read
                } else {
                    DiagnosticKind::Parse
                },
                item.message.clone(),
            )
        }));
        expected.extend(result.dependency_graph.parse_errors.iter().map(|item| {
            (
                item.source.clone(),
                DiagnosticStage::DependencyAnalysis,
                DiagnosticKind::Parse,
                item.message.clone(),
            )
        }));
        expected.extend(result.symbols.diagnostics.iter().map(|item| {
            (
                item.file.clone(),
                DiagnosticStage::SymbolAnalysis,
                if item.message.starts_with("Failed to read file:") {
                    DiagnosticKind::Read
                } else {
                    DiagnosticKind::Parse
                },
                item.message.clone(),
            )
        }));
        expected.extend(result.test_gaps.diagnostics.iter().map(|item| {
            (
                item.file.clone(),
                DiagnosticStage::TestGapAnalysis,
                if item.message.starts_with("Failed to read source file:") {
                    DiagnosticKind::Read
                } else {
                    DiagnosticKind::Parse
                },
                item.message.clone(),
            )
        }));
        expected.extend(result.imports.diagnostics.iter().map(|item| {
            (
                item.file.clone(),
                DiagnosticStage::ImportResolution,
                if item.file == "Cargo.toml" {
                    DiagnosticKind::Other
                } else if item.message.starts_with("Failed to read source file:") {
                    DiagnosticKind::Read
                } else {
                    DiagnosticKind::Parse
                },
                item.message.clone(),
            )
        }));
        expected.extend(result.architecture.diagnostics.iter().map(|item| {
            (
                item.file.clone().unwrap_or_default(),
                DiagnosticStage::Architecture,
                match item.category.as_str() {
                    "unresolved_module" => DiagnosticKind::Resolution,
                    "dependency_parse_error" => DiagnosticKind::Parse,
                    "symbol_analysis_error" if item.message.starts_with("Failed to read file:") => {
                        DiagnosticKind::Read
                    }
                    "symbol_analysis_error" => DiagnosticKind::Parse,
                    _ => DiagnosticKind::Other,
                },
                item.message.clone(),
            )
        }));
        expected.sort();
        let mut actual: Vec<_> = projected
            .diagnostics
            .iter()
            .map(|item| {
                (
                    item.file.clone(),
                    item.stage,
                    item.kind,
                    item.message.clone(),
                )
            })
            .collect();
        actual.sort();
        assert_eq!(actual, expected);
        assert!(
            projected
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.range.is_none())
        );
    }

    #[test]
    fn unresolved_modules_do_not_imply_parse_failure() {
        let fixture = Fixture::new();
        fixture.put("src/lib.rs", "mod missing;\n");
        let repository = inspect_local(&fixture.0).unwrap();

        let projected = rust_analysis(&repository);

        assert_eq!(projected.files[0].parse_status, ParseStatus::Complete);
        assert!(projected.diagnostics.iter().any(|diagnostic| {
            diagnostic.kind == DiagnosticKind::Resolution
                && diagnostic.stage == DiagnosticStage::Architecture
        }));
        assert!(
            projected
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.kind != DiagnosticKind::Parse)
        );
    }

    fn projection_with_symbols_and_imports(
        repository: &RepositoryInfo,
        symbols: Vec<crate::analysis::symbols::Symbol>,
        imports: Vec<ResolvedImport>,
    ) -> StructuralAnalysis {
        project_rust_analysis(
            repository,
            &build_module_index(repository),
            &DependencyGraph {
                dependencies: Vec::new(),
                unresolved_modules: Vec::new(),
                parse_errors: Vec::new(),
            },
            &SymbolAnalysis {
                symbols,
                diagnostics: Vec::new(),
            },
            &TestGapAnalysis::default(),
            &ImportResolutionAnalysis {
                imports,
                diagnostics: Vec::new(),
            },
            &ArchitectureMap {
                files: Vec::new(),
                summary: ArchitectureSummary::default(),
                diagnostics: Vec::new(),
            },
        )
    }

    fn symbol(name: &str, line: usize, scope: &[&str]) -> crate::analysis::symbols::Symbol {
        symbol_in_file(name, "src/lib.rs", line, scope)
    }

    fn symbol_in_file(
        name: &str,
        file: &str,
        line: usize,
        scope: &[&str],
    ) -> crate::analysis::symbols::Symbol {
        crate::analysis::symbols::Symbol {
            name: name.to_string(),
            kind: "function".to_string(),
            file: file.to_string(),
            start_line: line,
            end_line: line,
            scope: scope.iter().map(|name| (*name).to_string()).collect(),
            visibility: None,
            is_test: false,
        }
    }

    fn scoped_symbol(
        name: &str,
        kind: &str,
        start_line: usize,
        end_line: usize,
        scope: &[&str],
    ) -> crate::analysis::symbols::Symbol {
        crate::analysis::symbols::Symbol {
            name: name.to_string(),
            kind: kind.to_string(),
            file: "src/lib.rs".to_string(),
            start_line,
            end_line,
            scope: scope.iter().map(|name| (*name).to_string()).collect(),
            visibility: None,
            is_test: false,
        }
    }

    #[test]
    fn structural_file_ids_include_language() {
        assert_ne!(
            file_id(LanguageId::C, "include/shared.h"),
            file_id(LanguageId::Cpp, "include/shared.h")
        );
        assert_eq!(
            file_id(LanguageId::C, "include/shared.h"),
            file_id(LanguageId::C, "include/shared.h")
        );
    }

    #[test]
    fn same_named_declarations_in_separate_scopes_have_distinct_stable_ids() {
        let fixture = Fixture::new();
        fixture.put(
            "src/lib.rs",
            "mod left { fn same() {} } mod right { fn same() {} }\n",
        );
        let repository = inspect_local(&fixture.0).unwrap();

        let first = rust_analysis(&repository);
        let second = rust_analysis(&repository);
        let same: Vec<_> = first
            .declarations
            .iter()
            .filter(|declaration| declaration.name == "same")
            .collect();
        assert_eq!(same.len(), 2);
        assert_ne!(same[0].id, same[1].id);
        assert_ne!(same[0].parent_scope, same[1].parent_scope);
        assert_eq!(first, second);
    }

    #[test]
    fn same_named_sibling_scopes_have_distinct_ids_and_declaration_parents() {
        let fixture = Fixture::new();
        fixture.put(
            "src/lib.rs",
            "mod parent { mod sibling { fn first() {} } mod sibling { fn second() {} } }\n",
        );
        let repository = inspect_local(&fixture.0).unwrap();
        let projected = rust_analysis(&repository);
        assert_eq!(projected, rust_analysis(&repository));

        let siblings: Vec<_> = projected
            .scopes
            .iter()
            .filter(|scope| scope.name == "sibling")
            .collect();
        assert_eq!(siblings.len(), 2);
        assert_ne!(siblings[0].id, siblings[1].id);
        assert_eq!(siblings[0].parent, siblings[1].parent);

        let first = projected
            .declarations
            .iter()
            .find(|declaration| declaration.name == "first")
            .unwrap();
        let second = projected
            .declarations
            .iter()
            .find(|declaration| declaration.name == "second")
            .unwrap();
        assert_ne!(first.parent_scope, second.parent_scope);
        assert_eq!(first.parent_scope.as_ref(), Some(&siblings[0].id));
        assert_eq!(second.parent_scope.as_ref(), Some(&siblings[1].id));
    }

    #[test]
    fn duplicate_name_and_range_declarations_do_not_overwrite_each_other() {
        let fixture = Fixture::new();
        fixture.put("src/lib.rs", "");
        let repository = inspect_local(&fixture.0).unwrap();
        let duplicate = symbol("duplicate", 1, &[]);

        let first = projection_with_symbols_and_imports(
            &repository,
            vec![duplicate.clone(), duplicate.clone()],
            Vec::new(),
        );
        let second = projection_with_symbols_and_imports(
            &repository,
            vec![duplicate.clone(), duplicate],
            Vec::new(),
        );
        assert_eq!(first, second);
        assert_eq!(first.declarations.len(), 2);
        assert_ne!(first.declarations[0].id, first.declarations[1].id);
    }

    #[test]
    fn overloads_with_different_ranges_have_distinct_ids() {
        let fixture = Fixture::new();
        fixture.put("src/lib.rs", "");
        let repository = inspect_local(&fixture.0).unwrap();
        let projected = projection_with_symbols_and_imports(
            &repository,
            vec![symbol("overload", 2, &[]), symbol("overload", 4, &[])],
            Vec::new(),
        );

        assert_eq!(projected.declarations.len(), 2);
        assert_ne!(projected.declarations[0].id, projected.declarations[1].id);
    }

    #[test]
    fn ambiguous_import_retains_all_declaration_candidates_without_selecting_one() {
        let fixture = Fixture::new();
        fixture.put("src/lib.rs", "");
        let repository = inspect_local(&fixture.0).unwrap();
        let projected = projection_with_symbols_and_imports(
            &repository,
            vec![symbol("Target", 2, &[]), symbol("Target", 4, &[])],
            vec![ResolvedImport {
                source: "src/lib.rs".to_string(),
                crate_root: "src/lib.rs".to_string(),
                module_context: Vec::new(),
                path: "crate::Target".to_string(),
                alias: None,
                is_glob: false,
                line: 1,
                kind: ImportResolutionKind::ResolvedSymbol,
                target_file: Some("src/lib.rs".to_string()),
                target_symbol: Some("Target".to_string()),
                message: None,
                cargo_dependency: None,
            }],
        );

        assert_eq!(projected.imports[0].resolution, ImportResolution::Ambiguous);
        let relationship = projected
            .relationships
            .iter()
            .find(|relationship| {
                relationship.kind == RelationshipKind::ImportTarget
                    && relationship.source == projected.imports[0].id
            })
            .unwrap();
        assert!(relationship.target.is_none());
        assert_eq!(relationship.target_candidates.len(), 2);
        assert_eq!(
            relationship.target_candidates,
            projected
                .declarations
                .iter()
                .map(|declaration| declaration.id.clone())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn shared_source_file_candidates_stay_with_the_importing_crate_root() {
        let fixture = Fixture::new();
        fixture.put("Cargo.toml", "[package]\nname='fixture'\nversion='0.1.0'\n");
        fixture.put(
            "src/lib.rs",
            "pub mod shared;\nuse crate::shared::Target;\n",
        );
        fixture.put(
            "src/main.rs",
            "mod shared;\nuse crate::shared::Target;\nfn main() {}\n",
        );
        fixture.put("src/shared.rs", "pub fn Target() {}\n");
        let repository = inspect_local(&fixture.0).unwrap();
        let projected = rust_analysis(&repository);

        let shared_targets: Vec<_> = projected
            .declarations
            .iter()
            .filter(|declaration| {
                declaration.file == "src/shared.rs" && declaration.name == "Target"
            })
            .collect();
        assert_eq!(shared_targets.len(), 2);
        assert_ne!(shared_targets[0].id, shared_targets[1].id);
        assert_ne!(
            shared_targets[0].parent_scope,
            shared_targets[1].parent_scope
        );

        for import in projected
            .imports
            .iter()
            .filter(|import| import.spelling == "crate::shared::Target")
        {
            let LanguageImportDetails::Rust(details) = &import.details else {
                panic!("Rust projection should retain Rust import details");
            };
            let expected_scope = module_scope_id(&details.crate_root, &["shared".to_string()]);
            let relationship = projected
                .relationships
                .iter()
                .find(|relationship| {
                    relationship.kind == RelationshipKind::ImportTarget
                        && relationship.source == import.id
                })
                .unwrap();
            assert_eq!(relationship.target_candidates.len(), 1);
            let target = shared_targets
                .iter()
                .find(|declaration| declaration.id == relationship.target_candidates[0])
                .unwrap();
            assert_eq!(target.parent_scope.as_ref(), Some(&expected_scope));
            assert_eq!(relationship.target.as_ref(), Some(&target.id));
        }
    }

    #[test]
    fn import_module_context_selects_top_level_target_over_unrelated_nested_name() {
        let fixture = Fixture::new();
        fixture.put("src/lib.rs", "");
        let repository = inspect_local(&fixture.0).unwrap();
        let projected = projection_with_symbols_and_imports(
            &repository,
            vec![
                symbol("Target", 1, &[]),
                scoped_symbol("unrelated", "module", 2, 4, &[]),
                symbol("Target", 3, &["unrelated"]),
                scoped_symbol("caller", "module", 5, 8, &[]),
            ],
            vec![ResolvedImport {
                source: "src/lib.rs".to_string(),
                crate_root: "src/lib.rs".to_string(),
                module_context: vec!["caller".to_string()],
                path: "super::Target".to_string(),
                alias: None,
                is_glob: false,
                line: 6,
                kind: ImportResolutionKind::ResolvedSymbol,
                target_file: Some("src/lib.rs".to_string()),
                target_symbol: Some("Target".to_string()),
                message: None,
                cargo_dependency: None,
            }],
        );

        let import = &projected.imports[0];
        assert_eq!(import.resolution, ImportResolution::Resolved);
        let relationship = projected
            .relationships
            .iter()
            .find(|relationship| {
                relationship.kind == RelationshipKind::ImportTarget
                    && relationship.source == import.id
            })
            .unwrap();
        let target = projected
            .declarations
            .iter()
            .find(|declaration| {
                declaration.name == "Target"
                    && declaration.parent_scope.as_ref().is_some_and(|parent| {
                        projected
                            .scopes
                            .iter()
                            .any(|scope| scope.id == *parent && scope.kind == ScopeKind::RustCrate)
                    })
            })
            .unwrap();
        assert_eq!(relationship.target.as_ref(), Some(&target.id));
        assert_eq!(relationship.target_candidates, vec![target.id.clone()]);
    }

    #[test]
    fn unresolved_import_path_does_not_select_same_named_declaration() {
        let fixture = Fixture::new();
        fixture.put("src/lib.rs", "");
        let repository = inspect_local(&fixture.0).unwrap();
        let projected = projection_with_symbols_and_imports(
            &repository,
            vec![symbol("Target", 1, &[])],
            vec![ResolvedImport {
                source: "src/lib.rs".to_string(),
                crate_root: "src/lib.rs".to_string(),
                module_context: Vec::new(),
                path: "crate::missing::Target".to_string(),
                alias: None,
                is_glob: false,
                line: 2,
                kind: ImportResolutionKind::ResolvedSymbol,
                target_file: Some("src/lib.rs".to_string()),
                target_symbol: Some("Target".to_string()),
                message: None,
                cargo_dependency: None,
            }],
        );

        assert_eq!(
            projected.imports[0].resolution,
            ImportResolution::Unresolved
        );
        let relationship = projected
            .relationships
            .iter()
            .find(|relationship| {
                relationship.kind == RelationshipKind::ImportTarget
                    && relationship.source == projected.imports[0].id
            })
            .unwrap();
        assert!(relationship.target.is_none());
        assert!(relationship.target_candidates.is_empty());
    }

    #[test]
    fn unknown_module_identity_does_not_make_an_unscoped_declaration_a_candidate() {
        let fixture = Fixture::new();
        fixture.put("src/lib.rs", "");
        fixture.put("src/orphan.rs", "pub fn Target() {}\n");
        let repository = inspect_local(&fixture.0).unwrap();
        let projected = projection_with_symbols_and_imports(
            &repository,
            vec![symbol_in_file("Target", "src/orphan.rs", 1, &[])],
            vec![ResolvedImport {
                source: "src/lib.rs".to_string(),
                crate_root: "src/lib.rs".to_string(),
                module_context: Vec::new(),
                path: "crate::orphan::Target".to_string(),
                alias: None,
                is_glob: false,
                line: 1,
                kind: ImportResolutionKind::ResolvedSymbol,
                target_file: Some("src/orphan.rs".to_string()),
                target_symbol: Some("Target".to_string()),
                message: None,
                cargo_dependency: None,
            }],
        );

        let declaration = projected
            .declarations
            .iter()
            .find(|declaration| declaration.file == "src/orphan.rs")
            .unwrap();
        assert!(declaration.parent_scope.is_none());
        assert_eq!(
            projected.imports[0].resolution,
            ImportResolution::Unresolved
        );
        let relationship = projected
            .relationships
            .iter()
            .find(|relationship| {
                relationship.kind == RelationshipKind::ImportTarget
                    && relationship.source == projected.imports[0].id
            })
            .unwrap();
        assert!(relationship.target.is_none());
        assert!(relationship.target_candidates.is_empty());
    }

    #[test]
    fn line_ranges_reject_invalid_lines() {
        assert!(SourceRange::from_lines(0, 1).is_none());
        assert!(SourceRange::from_lines(3, 2).is_none());
        assert_eq!(SourceRange::from_lines(4, 6).unwrap().end_line, 6);
    }
}

fn symbol_kind(kind: &str) -> SymbolKind {
    match kind {
        "function" => SymbolKind::Function,
        "struct" => SymbolKind::Struct,
        "enum" => SymbolKind::Enum,
        "trait" => SymbolKind::Trait,
        "implementation" => SymbolKind::Implementation,
        "module" => SymbolKind::Module,
        "type" => SymbolKind::Type,
        "constant" => SymbolKind::Constant,
        "static" => SymbolKind::Static,
        _ => SymbolKind::Other,
    }
}

fn import_resolution(kind: &ImportResolutionKind) -> ImportResolution {
    match kind {
        ImportResolutionKind::ResolvedModule | ImportResolutionKind::ResolvedSymbol => {
            ImportResolution::Resolved
        }
        ImportResolutionKind::StandardLibrary => ImportResolution::StandardLibrary,
        ImportResolutionKind::DeclaredDependency => ImportResolution::DeclaredDependency,
        ImportResolutionKind::ExternalCandidate => ImportResolution::ExternalCandidate,
        ImportResolutionKind::Unresolved => ImportResolution::Unresolved,
        ImportResolutionKind::Ambiguous => ImportResolution::Ambiguous,
    }
}

fn push_diagnostic(
    diagnostics: &mut Vec<StructuralDiagnostic>,
    file: impl Into<String>,
    stage: DiagnosticStage,
    kind: DiagnosticKind,
    message: impl Into<String>,
) {
    diagnostics.push(StructuralDiagnostic {
        file: file.into(),
        range: None,
        stage,
        kind,
        message: message.into(),
    });
}

fn rust_scope_kind(kind: &str) -> ScopeKind {
    match kind {
        "trait" => ScopeKind::RustTrait,
        "implementation" => ScopeKind::RustImplementation,
        _ => ScopeKind::RustInlineModule,
    }
}

fn add_rust_lexical_scope(
    output: &mut StructuralAnalysis,
    file: &str,
    id: StructuralId,
    name: &str,
    kind: ScopeKind,
    parent: Option<StructuralId>,
) {
    if output.scopes.iter().any(|scope| scope.id == id) {
        return;
    }
    output.scopes.push(StructuralScope {
        id: id.clone(),
        file: file.to_string(),
        language: LanguageId::Rust,
        kind,
        name: name.to_string(),
        range: None,
        parent: parent.clone(),
    });
    if let Some(parent) = parent {
        output.relationships.push(StructuralRelationship {
            source: parent,
            target: Some(id),
            target_candidates: Vec::new(),
            target_path: Some(file.to_string()),
            kind: RelationshipKind::Contains,
            details: LanguageRelationshipDetails::RustContainment {
                child_name: name.to_string(),
            },
        });
    }
}

fn ensure_rust_lexical_scopes(
    output: &mut StructuralAnalysis,
    file: &str,
    base_scope: Option<StructuralId>,
    names: &[String],
    declaration_index: usize,
    start_line: usize,
    end_line: usize,
    scope_declarations: &BTreeMap<(String, Vec<String>, String), Vec<RustScopeDeclaration>>,
) -> Option<StructuralId> {
    let mut parent_scope = base_scope;
    for (depth, name) in names.iter().enumerate() {
        let parent_names = names[..depth].to_vec();
        let candidates = scope_declarations.get(&(file.to_string(), parent_names, name.clone()))?;
        let declaration = candidates.iter().rev().find(|declaration| {
            declaration.index < declaration_index
                && declaration.start_line <= start_line
                && declaration.end_line >= end_line
        })?;
        let id = rust_lexical_scope_id(file, parent_scope.as_ref(), name, depth, declaration);
        add_rust_lexical_scope(
            output,
            file,
            id.clone(),
            name,
            rust_scope_kind(&declaration.kind),
            parent_scope.clone(),
        );
        parent_scope = Some(id);
    }
    parent_scope
}

fn resolve_rust_import_scope(
    output: &mut StructuralAnalysis,
    file: &str,
    base_scope: Option<StructuralId>,
    names: &[String],
    line: usize,
    scope_declarations: &BTreeMap<(String, Vec<String>, String), Vec<RustScopeDeclaration>>,
) -> Option<StructuralId> {
    let mut parent_scope = base_scope;
    for (depth, name) in names.iter().enumerate() {
        let parent_names = names[..depth].to_vec();
        let candidates = scope_declarations.get(&(file.to_string(), parent_names, name.clone()))?;
        let mut matching = candidates
            .iter()
            .filter(|declaration| declaration.start_line <= line && declaration.end_line >= line);
        let declaration = matching.next()?;
        if matching.next().is_some() {
            // A line-only import location cannot distinguish overlapping
            // same-named scopes. Leave its parent unknown rather than guessing.
            return None;
        }
        let id = rust_lexical_scope_id(file, parent_scope.as_ref(), name, depth, declaration);
        add_rust_lexical_scope(
            output,
            file,
            id.clone(),
            name,
            rust_scope_kind(&declaration.kind),
            parent_scope.clone(),
        );
        parent_scope = Some(id);
    }
    parent_scope
}

#[allow(clippy::too_many_arguments)]
fn project_rust_symbol(
    output: &mut StructuralAnalysis,
    symbol: &super::symbols::Symbol,
    symbol_index: usize,
    base_scope: Option<StructuralId>,
    scope_declarations: &BTreeMap<(String, Vec<String>, String), Vec<RustScopeDeclaration>>,
    trait_names: &BTreeSet<(String, String)>,
    declaration_occurrences: &mut BTreeMap<
        (String, Option<StructuralId>, String, String, usize, usize),
        usize,
    >,
    declaration_candidates: &mut BTreeMap<(String, String), Vec<RustDeclarationCandidate>>,
) {
    let Some(range) = SourceRange::from_lines(symbol.start_line, symbol.end_line) else {
        return;
    };
    let parent_scope = ensure_rust_lexical_scopes(
        output,
        &symbol.file,
        base_scope,
        &symbol.scope,
        symbol_index,
        symbol.start_line,
        symbol.end_line,
        scope_declarations,
    );

    let kind = if symbol.kind == "function"
        && symbol.scope.iter().any(|scope| {
            scope.starts_with("impl ")
                || trait_names.contains(&(symbol.file.clone(), scope.clone()))
        }) {
        SymbolKind::Method
    } else {
        symbol_kind(&symbol.kind)
    };
    let occurrence_key = (
        symbol.file.clone(),
        parent_scope.clone(),
        symbol.name.clone(),
        symbol.kind.clone(),
        symbol.start_line,
        symbol.end_line,
    );
    let occurrence = declaration_occurrences.entry(occurrence_key).or_default();
    let current_occurrence = *occurrence;
    *occurrence += 1;
    let parent_identity = parent_scope
        .as_ref()
        .map(|scope| scope.0.as_str())
        .unwrap_or("root");
    let id = StructuralId(format!(
        "declaration:rust:{}:{}:{}:{}:{}:{}:{}",
        identity_component(&symbol.file),
        identity_component(parent_identity),
        identity_component(&symbol.kind),
        identity_component(&symbol.name),
        symbol.start_line,
        symbol.end_line,
        current_occurrence
    ));
    declaration_candidates
        .entry((symbol.file.clone(), symbol.name.clone()))
        .or_default()
        .push(RustDeclarationCandidate {
            id: id.clone(),
            language: LanguageId::Rust,
            lexical_scope: symbol.scope.clone(),
            parent_scope: parent_scope.clone(),
        });
    output.declarations.push(StructuralDeclaration {
        id: id.clone(),
        file: symbol.file.clone(),
        language: LanguageId::Rust,
        name: symbol.name.clone(),
        kind,
        form: match symbol.kind.as_str() {
            "implementation" => DeclarationForm::Implementation,
            "function" => DeclarationForm::Unknown,
            _ => DeclarationForm::Definition,
        },
        range,
        parent_scope: parent_scope.clone(),
        details: LanguageSymbolDetails::Rust(RustSymbolDetails {
            analyzer_kind: symbol.kind.clone(),
            visibility: symbol.visibility.clone(),
            is_test: symbol.is_test,
        }),
    });
    if let Some(parent) = parent_scope {
        output.relationships.push(StructuralRelationship {
            source: parent,
            target: Some(id.clone()),
            target_candidates: Vec::new(),
            target_path: Some(symbol.file.clone()),
            kind: RelationshipKind::Contains,
            details: LanguageRelationshipDetails::RustContainment {
                child_name: symbol.name.clone(),
            },
        });
    }
    let qualified_name = symbol
        .scope
        .iter()
        .chain(std::iter::once(&symbol.name))
        .cloned()
        .collect::<Vec<_>>()
        .join("::");
    output.symbols.push(StructuralSymbol {
        id: StructuralId(format!("symbol:{}", id.0)),
        declaration: id,
        name: symbol.name.clone(),
        qualified_name,
        kind,
    });
}

/// Projects existing Rust analyzer outputs without reparsing source or
/// changing the legacy result structures. Rust provides line-only locations;
/// exact byte/column ranges are intentionally left unset.
#[allow(clippy::too_many_arguments)]
pub fn project_rust_analysis(
    repository: &RepositoryInfo,
    module_index: &ModuleIndex,
    dependency_graph: &DependencyGraph,
    symbols: &SymbolAnalysis,
    test_gaps: &TestGapAnalysis,
    imports: &ImportResolutionAnalysis,
    architecture: &ArchitectureMap,
) -> StructuralAnalysis {
    let mut output = StructuralAnalysis::default();
    let rust_paths: BTreeSet<String> = repository
        .source_files
        .iter()
        .filter(|path| path.ends_with(".rs"))
        .cloned()
        .collect();
    let mut unit_kinds = BTreeMap::<String, SourceUnitKind>::new();
    let mut module_records = module_index.modules.clone();
    module_records.sort_by(|a, b| {
        (&a.crate_root, &a.module_path, &a.file).cmp(&(&b.crate_root, &b.module_path, &b.file))
    });

    for path in &rust_paths {
        unit_kinds.insert(path.clone(), SourceUnitKind::RustSourceFile);
        output.files.push(StructuralFile {
            id: file_id(LanguageId::Rust, path),
            path: path.clone(),
            language: LanguageId::Rust,
            unit_kind: SourceUnitKind::RustSourceFile,
            parse_status: ParseStatus::Complete,
        });
    }

    for module in &module_records {
        if !rust_paths.contains(&module.file) {
            continue;
        }
        let id = module_scope_id(&module.crate_root, &module.module_path);
        let (kind, name, parent) = if module.module_path.is_empty() {
            unit_kinds.insert(module.file.clone(), SourceUnitKind::RustCrateRoot);
            (ScopeKind::RustCrate, module.crate_root.clone(), None)
        } else {
            unit_kinds.insert(module.file.clone(), SourceUnitKind::RustModule);
            let name = module.module_path.last().cloned().unwrap_or_default();
            let parent_path = module.module_path[..module.module_path.len() - 1].to_vec();
            let parent = Some(module_scope_id(&module.crate_root, &parent_path));
            (ScopeKind::RustModule, name, parent)
        };
        output.scopes.push(StructuralScope {
            id: id.clone(),
            file: module.file.clone(),
            language: LanguageId::Rust,
            kind,
            name,
            range: None,
            parent: parent.clone(),
        });
        if let Some(parent) = parent {
            output.relationships.push(StructuralRelationship {
                source: parent,
                target: Some(id),
                target_candidates: Vec::new(),
                target_path: Some(module.file.clone()),
                kind: RelationshipKind::Contains,
                details: LanguageRelationshipDetails::RustContainment {
                    child_name: module.module_path.last().cloned().unwrap_or_default(),
                },
            });
        }
    }

    for file in &mut output.files {
        if let Some(kind) = unit_kinds.get(&file.path) {
            file.unit_kind = *kind;
        }
    }

    let trait_names: BTreeSet<(String, String)> = symbols
        .symbols
        .iter()
        .filter(|symbol| symbol.kind == "trait")
        .map(|symbol| (symbol.file.clone(), symbol.name.clone()))
        .collect();
    let scope_declarations = collect_rust_scope_declarations(&symbols.symbols);
    let mut declaration_candidates =
        BTreeMap::<(String, String), Vec<RustDeclarationCandidate>>::new();
    let mut declaration_occurrences =
        BTreeMap::<(String, Option<StructuralId>, String, String, usize, usize), usize>::new();

    for (symbol_index, symbol) in symbols.symbols.iter().enumerate() {
        if !rust_paths.contains(&symbol.file) {
            continue;
        }
        let mut module_contexts: Vec<Option<StructuralId>> = module_records
            .iter()
            .filter(|record| record.file == symbol.file)
            .map(|record| Some(module_scope_id(&record.crate_root, &record.module_path)))
            .collect();
        if module_contexts.is_empty() {
            module_contexts.push(None);
        }
        for base_scope in module_contexts {
            project_rust_symbol(
                &mut output,
                symbol,
                symbol_index,
                base_scope,
                &scope_declarations,
                &trait_names,
                &mut declaration_occurrences,
                &mut declaration_candidates,
            );
        }
    }

    for (index, import) in imports.imports.iter().enumerate() {
        if !rust_paths.contains(&import.source) {
            continue;
        }
        let range = match SourceRange::from_lines(import.line, import.line) {
            Some(range) => range,
            None => continue,
        };
        let base_scope = module_records
            .iter()
            .find(|record| record.file == import.source && record.crate_root == import.crate_root)
            .map(|record| module_scope_id(&record.crate_root, &record.module_path));
        let parent_scope = resolve_rust_import_scope(
            &mut output,
            &import.source,
            base_scope,
            &import.module_context,
            import.line,
            &scope_declarations,
        );
        let id = StructuralId(format!(
            "import:rust:{}:{}:{}:{}",
            import.source, import.line, index, import.path
        ));
        let target_candidates =
            rust_import_declaration_candidates(import, &declaration_candidates, &module_records);
        let has_unresolved_symbol_target =
            import.target_symbol.is_some() && target_candidates.is_empty();
        let is_ambiguous_symbol = target_candidates.len() > 1;
        output.imports.push(StructuralImport {
            id: id.clone(),
            file: import.source.clone(),
            language: LanguageId::Rust,
            spelling: import.path.clone(),
            kind: ImportKind::Use,
            range,
            parent_scope,
            resolution: if is_ambiguous_symbol {
                ImportResolution::Ambiguous
            } else if has_unresolved_symbol_target {
                ImportResolution::Unresolved
            } else {
                import_resolution(&import.kind)
            },
            target_file: import.target_file.clone(),
            target_symbol: import.target_symbol.clone(),
            details: LanguageImportDetails::Rust(RustImportDetails {
                crate_root: import.crate_root.clone(),
                module_context: import.module_context.clone(),
                alias: import.alias.clone(),
                is_glob: import.is_glob,
                cargo_dependency: import.cargo_dependency.clone(),
            }),
        });
        let target = import.target_file.as_ref().and_then(|path| {
            if import.target_symbol.is_some() {
                match target_candidates.as_slice() {
                    [id] => Some(id.clone()),
                    [] => None,
                    _ => None,
                }
            } else {
                Some(file_id(LanguageId::Rust, path))
            }
        });
        output.relationships.push(StructuralRelationship {
            source: id,
            target,
            target_candidates,
            target_path: import.target_file.clone(),
            kind: RelationshipKind::ImportTarget,
            details: LanguageRelationshipDetails::RustImport,
        });
    }

    for dependency in &dependency_graph.dependencies {
        output.relationships.push(StructuralRelationship {
            source: file_id(LanguageId::Rust, &dependency.source),
            target: Some(file_id(LanguageId::Rust, &dependency.target)),
            target_candidates: Vec::new(),
            target_path: Some(dependency.target.clone()),
            kind: RelationshipKind::ModuleDependency,
            details: LanguageRelationshipDetails::RustModuleDeclaration {
                module_name: dependency.module_name.clone(),
                module_context: dependency.module_context.clone(),
            },
        });
    }
    for unresolved in &dependency_graph.unresolved_modules {
        output.relationships.push(StructuralRelationship {
            source: file_id(LanguageId::Rust, &unresolved.source),
            target: None,
            target_candidates: Vec::new(),
            target_path: None,
            kind: RelationshipKind::ModuleDependency,
            details: LanguageRelationshipDetails::RustModuleDeclaration {
                module_name: unresolved.module_name.clone(),
                module_context: unresolved.module_context.clone(),
            },
        });
    }
    for unresolved in &module_index.unresolved_modules {
        output.relationships.push(StructuralRelationship {
            source: file_id(LanguageId::Rust, &unresolved.source),
            target: None,
            target_candidates: Vec::new(),
            target_path: None,
            kind: RelationshipKind::ModuleDependency,
            details: LanguageRelationshipDetails::RustModuleDeclaration {
                module_name: unresolved.module_name.clone(),
                module_context: unresolved.module_context.clone(),
            },
        });
    }

    for diagnostic in &module_index.diagnostics {
        push_diagnostic(
            &mut output.diagnostics,
            &diagnostic.file,
            DiagnosticStage::ModuleIndex,
            if diagnostic
                .message
                .starts_with("Failed to read source file:")
            {
                DiagnosticKind::Read
            } else {
                DiagnosticKind::Parse
            },
            &diagnostic.message,
        );
    }
    for diagnostic in &dependency_graph.parse_errors {
        push_diagnostic(
            &mut output.diagnostics,
            &diagnostic.source,
            DiagnosticStage::DependencyAnalysis,
            DiagnosticKind::Parse,
            &diagnostic.message,
        );
    }
    for diagnostic in &symbols.diagnostics {
        push_diagnostic(
            &mut output.diagnostics,
            &diagnostic.file,
            DiagnosticStage::SymbolAnalysis,
            if diagnostic.message.starts_with("Failed to read file:") {
                DiagnosticKind::Read
            } else {
                DiagnosticKind::Parse
            },
            &diagnostic.message,
        );
    }
    for diagnostic in &test_gaps.diagnostics {
        push_diagnostic(
            &mut output.diagnostics,
            &diagnostic.file,
            DiagnosticStage::TestGapAnalysis,
            if diagnostic
                .message
                .starts_with("Failed to read source file:")
            {
                DiagnosticKind::Read
            } else {
                DiagnosticKind::Parse
            },
            &diagnostic.message,
        );
    }
    for diagnostic in &imports.diagnostics {
        push_diagnostic(
            &mut output.diagnostics,
            &diagnostic.file,
            DiagnosticStage::ImportResolution,
            if diagnostic.file == "Cargo.toml" {
                DiagnosticKind::Other
            } else if diagnostic
                .message
                .starts_with("Failed to read source file:")
            {
                DiagnosticKind::Read
            } else {
                DiagnosticKind::Parse
            },
            &diagnostic.message,
        );
    }
    for diagnostic in &architecture.diagnostics {
        push_diagnostic(
            &mut output.diagnostics,
            diagnostic.file.as_deref().unwrap_or(""),
            DiagnosticStage::Architecture,
            match diagnostic.category.as_str() {
                "unresolved_module" => DiagnosticKind::Resolution,
                "dependency_parse_error" => DiagnosticKind::Parse,
                "symbol_analysis_error"
                    if diagnostic.message.starts_with("Failed to read file:") =>
                {
                    DiagnosticKind::Read
                }
                "symbol_analysis_error" => DiagnosticKind::Parse,
                _ => DiagnosticKind::Other,
            },
            &diagnostic.message,
        );
    }

    let failed_files: BTreeSet<&str> = output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.kind == DiagnosticKind::Read)
        .map(|diagnostic| diagnostic.file.as_str())
        .collect();
    let partial_files: BTreeSet<&str> = output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.kind == DiagnosticKind::Parse)
        .map(|diagnostic| diagnostic.file.as_str())
        .collect();
    for file in &mut output.files {
        if failed_files.contains(file.path.as_str()) {
            file.parse_status = ParseStatus::Failed;
        } else if partial_files.contains(file.path.as_str()) {
            file.parse_status = ParseStatus::Partial;
        }
    }

    output.files.sort_by(|a, b| a.path.cmp(&b.path));
    output.scopes.sort_by(|a, b| a.id.cmp(&b.id));
    output.declarations.sort_by(|a, b| a.id.cmp(&b.id));
    output.symbols.sort_by(|a, b| a.id.cmp(&b.id));
    output.imports.sort_by(|a, b| a.id.cmp(&b.id));
    output.relationships.sort_by(|a, b| {
        (&a.source, a.kind, &a.target_path, &a.target).cmp(&(
            &b.source,
            b.kind,
            &b.target_path,
            &b.target,
        ))
    });
    output.relationships.dedup();
    output
        .diagnostics
        .sort_by(|a, b| (&a.file, a.stage, &a.message).cmp(&(&b.file, b.stage, &b.message)));
    output
}
