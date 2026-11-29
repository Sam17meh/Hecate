//! Bounded, syntax-only Python structural analysis.

use super::analyzer::LanguageId;
use super::structural::{
    DeclarationForm, DiagnosticKind, DiagnosticStage, ImportKind, ImportResolution,
    LanguageImportDetails, LanguageRelationshipDetails, LanguageSymbolDetails, ParseStatus,
    PythonImportAlias, PythonImportDetails, PythonParameter, PythonParameterKind,
    PythonSymbolDetails, RangePrecision, RelationshipKind, ScopeKind, SourceRange, SourceUnitKind,
    StructuralAnalysis, StructuralDeclaration, StructuralDiagnostic, StructuralFile, StructuralId,
    StructuralImport, StructuralRelationship, StructuralScope, StructuralSymbol, SymbolKind,
};
use crate::inspection::RepositoryInfo;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::ops::ControlFlow;
use std::path::{Component, Path};
use tree_sitter::{Node, ParseOptions, Parser};

const MAX_PYTHON_FILE_BYTES: usize = 1024 * 1024;
const MAX_PYTHON_TOTAL_BYTES: usize = 16 * 1024 * 1024;
const MAX_PYTHON_FILES: usize = 10_000;
const MAX_PARSE_PROGRESS_CALLBACKS: usize = 100_000;
const MAX_NODES_PER_FILE: usize = 20_000;
const MAX_TOTAL_STRUCTURAL_NODES: usize = 100_000;
const MAX_DIAGNOSTICS_PER_FILE: usize = 64;
const MAX_PARAMETERS_PER_DECLARATION: usize = 4096;
const MAX_LEXICAL_SCOPE_DEPTH: usize = 128;

#[derive(Clone)]
struct ScopeContext {
    id: StructuralId,
    kind: ScopeKind,
    qualified_path: Vec<String>,
}

/// Runs only on `.py` and `.pyi` paths present in the bounded repository
/// inventory. It never searches directories or executes Python code.
pub fn analyze_python_repository(
    repository: &RepositoryInfo,
) -> Result<StructuralAnalysis, String> {
    let paths: BTreeSet<String> = repository
        .source_files
        .iter()
        .filter(|path| is_python_path(path))
        .cloned()
        .collect();
    let mut output = StructuralAnalysis::default();
    let mut files: Vec<_> = paths
        .iter()
        .map(|path| {
            let is_package = is_package_file(path);
            StructuralFile {
                id: python_file_id(path),
                path: path.clone(),
                language: LanguageId::Python,
                unit_kind: if is_package {
                    SourceUnitKind::PythonPackage
                } else {
                    SourceUnitKind::PythonModule
                },
                parse_status: ParseStatus::NotParsed,
            }
        })
        .collect();

    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .map_err(|error| format!("Failed to load Python grammar: {error}"))?;

    let mut remaining_bytes = MAX_PYTHON_TOTAL_BYTES;
    let mut remaining_parse_steps = MAX_PARSE_PROGRESS_CALLBACKS;
    let mut total_nodes = 0usize;
    let mut file_limit_reported = false;
    let mut resource_limit_reported = false;

    for (index, file) in files.iter_mut().enumerate() {
        if index >= MAX_PYTHON_FILES {
            if !file_limit_reported {
                push_diagnostic(
                    &mut output,
                    &file.path,
                    None,
                    DiagnosticStage::PythonParsing,
                    DiagnosticKind::Limit,
                    "Python file-count limit reached; remaining Python files were not parsed",
                );
                file_limit_reported = true;
            }
            continue;
        }

        if remaining_bytes == 0
            || remaining_parse_steps == 0
            || total_nodes >= MAX_TOTAL_STRUCTURAL_NODES
        {
            if !resource_limit_reported {
                push_diagnostic(
                    &mut output,
                    &file.path,
                    None,
                    DiagnosticStage::PythonParsing,
                    DiagnosticKind::Limit,
                    if remaining_bytes == 0 {
                        "Python aggregate source-byte limit reached; remaining files were not parsed"
                    } else if remaining_parse_steps == 0 {
                        "Python parser work limit reached; remaining files were not parsed"
                    } else {
                        "Python repository structural-node limit reached; remaining files were not parsed"
                    },
                );
                resource_limit_reported = true;
            }
            continue;
        }

        let path = Path::new(&file.path);
        if !is_safe_relative_path(path) {
            file.parse_status = ParseStatus::Failed;
            push_diagnostic(
                &mut output,
                &file.path,
                None,
                DiagnosticStage::PythonParsing,
                DiagnosticKind::Read,
                "Python source path is not a safe repository-relative path",
            );
            continue;
        }

        let read_limit = MAX_PYTHON_FILE_BYTES.min(remaining_bytes);
        let bytes = match read_bounded(&repository.root, path, read_limit) {
            Ok(bytes) => bytes,
            Err(error) => {
                file.parse_status = ParseStatus::Failed;
                push_diagnostic(
                    &mut output,
                    &file.path,
                    None,
                    DiagnosticStage::PythonParsing,
                    DiagnosticKind::Read,
                    &format!("Could not read Python source: {error}"),
                );
                continue;
            }
        };
        if bytes.len() > read_limit {
            file.parse_status = ParseStatus::NotParsed;
            let total_limit = remaining_bytes < MAX_PYTHON_FILE_BYTES;
            push_diagnostic(
                &mut output,
                &file.path,
                None,
                DiagnosticStage::PythonParsing,
                DiagnosticKind::Limit,
                if total_limit {
                    "Python aggregate source-byte limit reached; file was not parsed"
                } else {
                    "Python source exceeds the 1 MiB per-file parsing limit"
                },
            );
            remaining_bytes = remaining_bytes.saturating_sub(bytes.len().min(remaining_bytes));
            if total_limit {
                remaining_bytes = 0;
            }
            continue;
        }
        remaining_bytes -= bytes.len();

        let source = match String::from_utf8(bytes) {
            Ok(source) => source,
            Err(_) => {
                file.parse_status = ParseStatus::Failed;
                push_diagnostic(
                    &mut output,
                    &file.path,
                    None,
                    DiagnosticStage::PythonParsing,
                    DiagnosticKind::Parse,
                    "Python source is not valid UTF-8",
                );
                continue;
            }
        };

        let tree = match parse_source(&mut parser, &source, &mut remaining_parse_steps) {
            Ok(tree) => tree,
            Err(parse_budget_exhausted) => {
                file.parse_status = ParseStatus::Failed;
                push_diagnostic(
                    &mut output,
                    &file.path,
                    None,
                    DiagnosticStage::PythonParsing,
                    DiagnosticKind::Limit,
                    if parse_budget_exhausted {
                        "Python parser work limit reached; parse was cancelled"
                    } else {
                        "Python parser did not return a syntax tree"
                    },
                );
                continue;
            }
        };

        let context = module_scope(&mut output, &file.path, &paths);
        let (_nodes, extraction_limited, error_count) = extract_tree(
            &mut output,
            &file.path,
            &source,
            &tree,
            context,
            &mut total_nodes,
        );
        let has_syntax_errors = tree.root_node().has_error();
        if extraction_limited {
            push_diagnostic(
                &mut output,
                &file.path,
                None,
                DiagnosticStage::PythonExtraction,
                DiagnosticKind::Limit,
                "Python structural node or lexical-depth limit reached; results are partial",
            );
        }
        let parameter_metadata_limited = output.diagnostics.iter().any(|diagnostic| {
            diagnostic.file == file.path
                && diagnostic.stage == DiagnosticStage::PythonExtraction
                && diagnostic.kind == DiagnosticKind::Limit
        });
        if error_count >= MAX_DIAGNOSTICS_PER_FILE {
            push_diagnostic(
                &mut output,
                &file.path,
                None,
                DiagnosticStage::PythonParsing,
                DiagnosticKind::Limit,
                "Additional Python syntax-error diagnostics were omitted",
            );
        }
        file.parse_status = if has_syntax_errors || extraction_limited || parameter_metadata_limited
        {
            ParseStatus::Partial
        } else {
            ParseStatus::Complete
        };
    }

    output.files = files;
    sort_output(&mut output);
    Ok(output)
}

fn is_python_path(path: &str) -> bool {
    matches!(
        Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str()),
        Some("py" | "pyi")
    )
}

fn is_package_file(path: &str) -> bool {
    matches!(
        Path::new(path).file_name().and_then(|name| name.to_str()),
        Some("__init__.py" | "__init__.pyi")
    )
}

fn is_safe_relative_path(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn read_bounded(root: &Path, relative_path: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut path = root.to_path_buf();
    for component in relative_path.components() {
        let Component::Normal(part) = component else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "unsafe repository-relative path",
            ));
        };
        path.push(part);
        let metadata = std::fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() || is_reparse_point(&metadata) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "symbolic links and reparse points are not followed",
            ));
        }
    }
    let mut bytes = Vec::with_capacity(limit.min(16 * 1024));
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn parse_source(
    parser: &mut Parser,
    source: &str,
    remaining_callbacks: &mut usize,
) -> Result<tree_sitter::Tree, bool> {
    let mut budget_exhausted = false;
    let source_bytes = source.as_bytes();
    let mut input =
        |byte_offset: usize, _position| source_bytes.get(byte_offset..).unwrap_or_default();
    let tree = parser.parse_with_options(
        &mut input,
        None,
        Some(ParseOptions::new().progress_callback(&mut |_| {
            if *remaining_callbacks == 0 {
                budget_exhausted = true;
                ControlFlow::Break(())
            } else {
                *remaining_callbacks -= 1;
                ControlFlow::Continue(())
            }
        })),
    );
    tree.ok_or(budget_exhausted)
}

#[cfg(windows)]
fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_: &std::fs::Metadata) -> bool {
    false
}

fn python_file_id(path: &str) -> StructuralId {
    StructuralId(format!("file:python:{}:{}", path.len(), path))
}

fn encoded(value: &str) -> String {
    format!("{}:{value}", value.len())
}

fn module_scope(
    output: &mut StructuralAnalysis,
    path: &str,
    python_paths: &BTreeSet<String>,
) -> ScopeContext {
    let id = python_module_scope_id(path);
    let is_package = is_package_file(path);
    let module_name = Path::new(path)
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string();
    let mut qualified_path: Vec<String> = Path::new(path)
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .filter_map(|part| match part {
            Component::Normal(value) => value.to_str().map(str::to_string),
            _ => None,
        })
        .collect();
    if !is_package {
        qualified_path.push(module_name.clone());
    }
    let name = if is_package {
        qualified_path
            .last()
            .cloned()
            .unwrap_or_else(|| "__init__".into())
    } else {
        module_name
    };
    let parent = nearest_package_scope(output, path, python_paths);
    output.scopes.push(StructuralScope {
        id: id.clone(),
        file: path.to_string(),
        language: LanguageId::Python,
        kind: if is_package {
            ScopeKind::PythonPackage
        } else {
            ScopeKind::PythonModule
        },
        name: name.clone(),
        range: None,
        parent: parent.clone(),
    });
    if let Some(parent) = &parent {
        output.relationships.push(StructuralRelationship {
            source: parent.clone(),
            target: Some(id.clone()),
            target_candidates: Vec::new(),
            target_path: Some(path.to_string()),
            kind: RelationshipKind::Contains,
            details: LanguageRelationshipDetails::PythonContainment {
                child_name: name.clone(),
            },
        });
    }
    ScopeContext {
        id,
        kind: if is_package {
            ScopeKind::PythonPackage
        } else {
            ScopeKind::PythonModule
        },
        qualified_path,
    }
}

fn python_module_scope_id(path: &str) -> StructuralId {
    StructuralId(format!("scope:python-module:{}:{}", path.len(), path))
}

fn nearest_package_scope(
    output: &StructuralAnalysis,
    path: &str,
    python_paths: &BTreeSet<String>,
) -> Option<StructuralId> {
    let mut parent = Path::new(path).parent()?;
    if is_package_file(path) {
        parent = parent.parent()?;
    }
    loop {
        let directory = parent.to_string_lossy().replace('\\', "/");
        let init_py = format!("{directory}/__init__.py");
        let init_pyi = format!("{directory}/__init__.pyi");
        let has_init_py = python_paths.contains(&init_py);
        let has_init_pyi = python_paths.contains(&init_pyi);
        if has_init_py || has_init_pyi {
            if has_init_py && has_init_pyi {
                return None;
            }
            let candidate = python_module_scope_id(if has_init_py { &init_py } else { &init_pyi });
            return output
                .scopes
                .iter()
                .any(|scope| scope.id == candidate)
                .then_some(candidate);
        }
        parent = parent.parent()?;
    }
}

fn range(node: Node<'_>) -> SourceRange {
    let start = node.start_position();
    let end = node.end_position();
    SourceRange {
        start_line: start.row + 1,
        start_column: Some(start.column),
        start_byte: Some(node.start_byte()),
        end_line: end.row + 1,
        end_column: Some(end.column),
        end_byte: Some(node.end_byte()),
        precision: RangePrecision::Exact,
    }
}

fn source_text(node: Node<'_>, source: &str) -> Option<String> {
    node.utf8_text(source.as_bytes()).ok().map(str::to_string)
}

fn push_diagnostic(
    output: &mut StructuralAnalysis,
    file: &str,
    range: Option<SourceRange>,
    stage: DiagnosticStage,
    kind: DiagnosticKind,
    message: &str,
) {
    output.diagnostics.push(StructuralDiagnostic {
        file: file.to_string(),
        range,
        stage,
        kind,
        message: message.to_string(),
    });
}

fn extract_tree(
    output: &mut StructuralAnalysis,
    file: &str,
    source: &str,
    tree: &tree_sitter::Tree,
    module_context: ScopeContext,
    total_nodes: &mut usize,
) -> (usize, bool, usize) {
    let mut cursor = tree.walk();
    let mut contexts = vec![module_context];
    let mut body_contexts = BTreeMap::<usize, ScopeContext>::new();
    let mut decorators = BTreeMap::<usize, Vec<String>>::new();
    let mut occurrences = BTreeMap::<(StructuralId, String, String, usize, usize), usize>::new();
    let mut import_occurrences = BTreeMap::<(usize, usize), usize>::new();
    let mut relative_resolution_reported = false;
    let mut visited = 0usize;
    let mut extraction_limited = false;
    let mut parse_errors = 0usize;

    loop {
        visited += 1;
        *total_nodes += 1;
        if visited > MAX_NODES_PER_FILE || *total_nodes > MAX_TOTAL_STRUCTURAL_NODES {
            extraction_limited = true;
            break;
        }

        let node = cursor.node();
        let context = contexts.last().expect("module context exists").clone();
        if context.qualified_path.len() > MAX_LEXICAL_SCOPE_DEPTH {
            extraction_limited = true;
            break;
        }
        if node.is_error() || node.is_missing() {
            if parse_errors < MAX_DIAGNOSTICS_PER_FILE {
                push_diagnostic(
                    output,
                    file,
                    Some(range(node)),
                    DiagnosticStage::PythonParsing,
                    DiagnosticKind::Parse,
                    if node.is_missing() {
                        "Missing syntax element"
                    } else {
                        "Syntax error"
                    },
                );
            }
            parse_errors += 1;
        }

        match node.kind() {
            "decorated_definition" => {
                if let Some(definition) = node.child_by_field_name("definition") {
                    let mut child_cursor = node.walk();
                    let values = node
                        .named_children(&mut child_cursor)
                        .filter(|child| child.kind() == "decorator")
                        .filter_map(|child| source_text(child, source))
                        .collect();
                    decorators.insert(definition.id(), values);
                }
            }
            "class_definition" | "function_definition" => {
                if let Some((declaration, scope)) = add_declaration(
                    output,
                    file,
                    source,
                    node,
                    context.clone(),
                    decorators.remove(&node.id()).unwrap_or_default(),
                    &mut occurrences,
                ) {
                    if let Some(body) = node.child_by_field_name("body") {
                        body_contexts.insert(body.id(), scope);
                    }
                    let _ = declaration;
                }
            }
            "import_statement" | "import_from_statement" => {
                add_imports(
                    output,
                    file,
                    source,
                    node,
                    context,
                    &mut import_occurrences,
                    &mut relative_resolution_reported,
                );
            }
            _ => {}
        }

        if cursor.goto_first_child() {
            let child = cursor.node();
            contexts.push(
                body_contexts
                    .get(&child.id())
                    .cloned()
                    .unwrap_or_else(|| contexts.last().expect("module context exists").clone()),
            );
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                let parent_context = contexts
                    .get(contexts.len().saturating_sub(2))
                    .cloned()
                    .unwrap_or_else(|| contexts[0].clone());
                let next_context = body_contexts
                    .get(&cursor.node().id())
                    .cloned()
                    .unwrap_or(parent_context);
                if let Some(current) = contexts.last_mut() {
                    *current = next_context;
                }
                break;
            }
            if !cursor.goto_parent() {
                return (visited, extraction_limited, parse_errors);
            }
            contexts.pop();
        }
    }
    (visited, extraction_limited, parse_errors)
}

fn add_declaration(
    output: &mut StructuralAnalysis,
    file: &str,
    source: &str,
    node: Node<'_>,
    parent: ScopeContext,
    decorators: Vec<String>,
    occurrences: &mut BTreeMap<(StructuralId, String, String, usize, usize), usize>,
) -> Option<(StructuralId, ScopeContext)> {
    let name_node = node.child_by_field_name("name")?;
    let name = source_text(name_node, source)?;
    let is_class = node.kind() == "class_definition";
    let is_method = !is_class && parent.kind == ScopeKind::PythonClass;
    let kind = if is_class {
        SymbolKind::Class
    } else if is_method {
        SymbolKind::Method
    } else {
        SymbolKind::Function
    };
    let key = (
        parent.id.clone(),
        node.kind().to_string(),
        name.clone(),
        node.start_byte(),
        node.end_byte(),
    );
    let occurrence = occurrences.entry(key).or_default();
    let id = StructuralId(format!(
        "declaration:python:{}:{}:{}:{}:{}:{}:{}",
        encoded(file),
        encoded(&parent.id.0),
        encoded(node.kind()),
        encoded(&name),
        node.start_byte(),
        node.end_byte(),
        *occurrence
    ));
    *occurrence += 1;
    let scope_kind = if is_class {
        ScopeKind::PythonClass
    } else {
        ScopeKind::Function
    };
    let scope_id = StructuralId(format!("scope:python:{}", encoded(&id.0)));
    let declaration_range = range(node);
    let (parameters, parameters_truncated) = node
        .child_by_field_name("parameters")
        .map(|parameters| extract_parameters(parameters, source))
        .unwrap_or_default();
    if parameters_truncated {
        push_diagnostic(
            output,
            file,
            Some(declaration_range),
            DiagnosticStage::PythonExtraction,
            DiagnosticKind::Limit,
            "Python parameter extraction limit reached; parameter metadata is partial",
        );
    }
    let return_annotation = node
        .child_by_field_name("return_type")
        .and_then(|annotation| source_text(annotation, source));
    let bases = node
        .child_by_field_name("superclasses")
        .map(|bases| {
            let mut cursor = bases.walk();
            bases
                .named_children(&mut cursor)
                .filter_map(|base| source_text(base, source))
                .collect()
        })
        .unwrap_or_default();
    let mut cursor = node.walk();
    let is_async = !is_class
        && node
            .children(&mut cursor)
            .any(|child| child.kind() == "async");

    output.declarations.push(StructuralDeclaration {
        id: id.clone(),
        file: file.to_string(),
        language: LanguageId::Python,
        name: name.clone(),
        kind,
        form: DeclarationForm::Definition,
        range: declaration_range,
        parent_scope: Some(parent.id.clone()),
        details: LanguageSymbolDetails::Python(PythonSymbolDetails {
            decorators,
            is_async,
            parameters,
            return_annotation,
            bases,
        }),
    });
    output.symbols.push(StructuralSymbol {
        id: StructuralId(format!("symbol:{}", encoded(&id.0))),
        declaration: id.clone(),
        name: name.clone(),
        qualified_name: parent
            .qualified_path
            .iter()
            .chain(std::iter::once(&name))
            .cloned()
            .collect::<Vec<_>>()
            .join("."),
        kind,
    });
    output.scopes.push(StructuralScope {
        id: scope_id.clone(),
        file: file.to_string(),
        language: LanguageId::Python,
        kind: scope_kind,
        name: name.clone(),
        range: Some(declaration_range),
        parent: Some(parent.id.clone()),
    });
    output.relationships.push(StructuralRelationship {
        source: parent.id,
        target: Some(id.clone()),
        target_candidates: Vec::new(),
        target_path: Some(file.to_string()),
        kind: RelationshipKind::Contains,
        details: LanguageRelationshipDetails::PythonContainment {
            child_name: name.clone(),
        },
    });
    let context = ScopeContext {
        id: scope_id,
        kind: scope_kind,
        qualified_path: parent
            .qualified_path
            .into_iter()
            .chain(std::iter::once(name))
            .collect(),
    };
    Some((id, context))
}

fn extract_parameters(parameters: Node<'_>, source: &str) -> (Vec<PythonParameter>, bool) {
    let mut output: Vec<PythonParameter> = Vec::new();
    let mut keyword_only = false;
    let mut truncated = false;
    for index in 0..parameters.child_count() {
        let Some(child) = parameters.child(index) else {
            continue;
        };
        match child.kind() {
            "positional_separator" => {
                for parameter in &mut output {
                    if parameter.kind == PythonParameterKind::PositionalOrKeyword {
                        parameter.kind = PythonParameterKind::PositionalOnly;
                    }
                }
                continue;
            }
            "keyword_separator" => {
                keyword_only = true;
                continue;
            }
            _ => {}
        }
        if !child.is_named() || child.kind() == "comment" {
            continue;
        }
        if output.len() >= MAX_PARAMETERS_PER_DECLARATION {
            truncated = true;
            break;
        }
        let is_varargs = child.kind() == "list_splat_pattern";
        let is_varkeywords = child.kind() == "dictionary_splat_pattern";
        let name_node = child
            .child_by_field_name("name")
            .or_else(|| first_parameter_name(child));
        let Some(name_node) = name_node else { continue };
        let Some(name) = source_text(name_node, source) else {
            continue;
        };
        let annotation = child
            .child_by_field_name("type")
            .and_then(|node| source_text(node, source));
        let has_default = matches!(
            child.kind(),
            "default_parameter" | "typed_default_parameter"
        );
        let kind = if is_varargs {
            keyword_only = true;
            PythonParameterKind::VarArgs
        } else if is_varkeywords {
            PythonParameterKind::VarKeywords
        } else if keyword_only {
            PythonParameterKind::KeywordOnly
        } else {
            PythonParameterKind::PositionalOrKeyword
        };
        output.push(PythonParameter {
            name,
            kind,
            has_default,
            annotation,
        });
    }
    (output, truncated)
}

fn first_parameter_name(node: Node<'_>) -> Option<Node<'_>> {
    let mut pending = vec![node];
    while let Some(current) = pending.pop() {
        if current.kind() == "identifier" {
            return Some(current);
        }
        if matches!(current.kind(), "type" | "expression") {
            continue;
        }
        let mut cursor = current.walk();
        let children: Vec<_> = current.named_children(&mut cursor).collect();
        pending.extend(children.into_iter().rev());
    }
    None
}

fn add_imports(
    output: &mut StructuralAnalysis,
    file: &str,
    source: &str,
    node: Node<'_>,
    parent: ScopeContext,
    occurrences: &mut BTreeMap<(usize, usize), usize>,
    relative_resolution_reported: &mut bool,
) {
    let from_import = node.kind() == "import_from_statement";
    let module_node = from_import
        .then(|| node.child_by_field_name("module_name"))
        .flatten();
    let module_text = module_node.and_then(|module| source_text(module, source));
    let relative_level = if module_node.is_some_and(|module| module.kind() == "relative_import") {
        module_text
            .as_deref()
            .map(|text| text.chars().take_while(|ch| *ch == '.').count())
            .unwrap_or(0)
    } else {
        0
    };
    let module = module_text
        .as_ref()
        .map(|text| text.trim_start_matches('.').to_string());
    let mut cursor = node.walk();
    let names: Vec<Node<'_>> = node
        .named_children(&mut cursor)
        .filter(|child| {
            Some(child.id()) != module_node.map(|module| module.id())
                && child.kind() != "wildcard_import"
        })
        .collect();
    let mut wildcard_cursor = node.walk();
    let wildcard_node = node
        .named_children(&mut wildcard_cursor)
        .any(|child| child.kind() == "wildcard_import");
    let imports: Vec<(String, Option<String>)> = names
        .into_iter()
        .filter_map(|name| import_alias(name, source))
        .collect();
    let effective_imports = if wildcard_node {
        vec![("*".to_string(), None)]
    } else {
        imports
    };
    let import_range = range(node);
    let key = (node.start_byte(), node.end_byte());
    let occurrence = occurrences.entry(key).or_default();
    for (index, (name, alias)) in effective_imports.iter().enumerate() {
        let id = StructuralId(format!(
            "import:python:{}:{}:{}:{}:{}",
            encoded(file),
            node.start_byte(),
            node.end_byte(),
            *occurrence,
            index
        ));
        let relative = relative_level > 0;
        let imported_names = if from_import {
            vec![name.clone()]
        } else {
            Vec::new()
        };
        let details = PythonImportDetails {
            relative_level,
            module: module
                .clone()
                .or_else(|| (!from_import).then(|| name.clone())),
            is_wildcard: wildcard_node,
            imported_names,
            aliases: vec![PythonImportAlias {
                name: name.clone(),
                alias: alias.clone(),
            }],
        };
        let spelling = source_text(node, source).unwrap_or_else(|| name.clone());
        output.imports.push(StructuralImport {
            id: id.clone(),
            file: file.to_string(),
            language: LanguageId::Python,
            spelling,
            kind: ImportKind::Import,
            range: import_range,
            parent_scope: Some(parent.id.clone()),
            resolution: if relative {
                ImportResolution::Unresolved
            } else {
                ImportResolution::ExternalCandidate
            },
            target_file: None,
            target_symbol: if from_import && name != "*" {
                Some(name.clone())
            } else {
                None
            },
            details: LanguageImportDetails::Python(details),
        });
        if relative && !*relative_resolution_reported {
            push_diagnostic(
                output,
                file,
                Some(import_range),
                DiagnosticStage::PythonExtraction,
                DiagnosticKind::Resolution,
                "Relative Python import was extracted but not resolved to a repository file",
            );
            *relative_resolution_reported = true;
        }
        output.relationships.push(StructuralRelationship {
            source: id,
            target: None,
            target_candidates: Vec::new(),
            target_path: None,
            kind: RelationshipKind::ImportTarget,
            details: LanguageRelationshipDetails::PythonImport,
        });
    }
    *occurrence += 1;
}

fn import_alias(node: Node<'_>, source: &str) -> Option<(String, Option<String>)> {
    if node.kind() == "aliased_import" {
        let name = node
            .child_by_field_name("name")
            .and_then(|node| source_text(node, source))?;
        let alias = node
            .child_by_field_name("alias")
            .and_then(|node| source_text(node, source));
        Some((name, alias))
    } else {
        source_text(node, source).map(|name| (name, None))
    }
}

fn sort_output(output: &mut StructuralAnalysis) {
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
    output.diagnostics.sort_by(|a, b| {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::analyzer::{LanguageAnalysis, LanguageAnalyzer, PythonAnalyzer};
    use crate::inspection::{RepositoryInventory, inspect_local};
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct Fixture(std::path::PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "hecate_python_analysis_{}_{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn put(&self, path: &str, source: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, source).unwrap();
        }

        fn analyze(&self) -> StructuralAnalysis {
            let repository = inspect_local(&self.0).unwrap();
            let LanguageAnalysis::Python(analysis) = PythonAnalyzer.analyze(&repository).unwrap()
            else {
                panic!("Python analyzer returned a different language result")
            };
            analysis.structural
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn extracts_python_definitions_scopes_decorators_async_and_parameters() {
        let fixture = Fixture::new();
        fixture.put(
            "pkg/mod.py",
            "@decorator\nasync def fetch(item: str, /, retries=2, *, timeout: float = 1.0, **opts) -> bytes:\n    def nested(value):\n        import math\n        return value\n    return item\nclass Client(Base):\n    @classmethod\n    def connect(cls, host):\n        pass\n",
        );
        let result = fixture.analyze();
        let function = result
            .declarations
            .iter()
            .find(|decl| decl.name == "fetch")
            .unwrap();
        let LanguageSymbolDetails::Python(details) = &function.details else {
            panic!()
        };
        assert!(details.is_async);
        assert_eq!(details.decorators, vec!["@decorator"]);
        assert_eq!(details.return_annotation.as_deref(), Some("bytes"));
        assert_eq!(
            details
                .parameters
                .iter()
                .map(|param| param.name.as_str())
                .collect::<Vec<_>>(),
            vec!["item", "retries", "timeout", "opts"]
        );
        assert_eq!(
            details.parameters[0].kind,
            PythonParameterKind::PositionalOnly
        );
        assert!(details.parameters[1].has_default);
        assert_eq!(details.parameters[2].kind, PythonParameterKind::KeywordOnly);
        assert_eq!(details.parameters[3].kind, PythonParameterKind::VarKeywords);
        let nested = result
            .declarations
            .iter()
            .find(|decl| decl.name == "nested")
            .unwrap();
        assert_eq!(
            nested.parent_scope.as_ref().unwrap(),
            &result
                .scopes
                .iter()
                .find(|scope| scope.name == "fetch")
                .unwrap()
                .id
        );
        let local_import = result
            .imports
            .iter()
            .find(|import| import.spelling.contains("import math"))
            .unwrap();
        assert_eq!(
            local_import.parent_scope.as_ref(),
            Some(
                &result
                    .scopes
                    .iter()
                    .find(|scope| scope.name == "nested")
                    .unwrap()
                    .id
            )
        );
        let connect = result
            .declarations
            .iter()
            .find(|decl| decl.name == "connect")
            .unwrap();
        assert_eq!(connect.kind, SymbolKind::Method);
        assert!(
            matches!(&connect.details, LanguageSymbolDetails::Python(details) if details.decorators == ["@classmethod"])
        );
        assert!(result.files.iter().any(
            |file| file.path == "pkg/mod.py" && file.unit_kind == SourceUnitKind::PythonModule
        ));
    }

    #[test]
    fn extracts_package_alias_relative_and_wildcard_imports() {
        let fixture = Fixture::new();
        fixture.put("pkg/__init__.py", "from .module import thing as alias, other\nfrom ..base import *\nimport os.path as path, json\n");
        fixture.put("pkg/module.py", "thing = 1\n");
        let result = fixture.analyze();
        assert!(
            result
                .files
                .iter()
                .any(|file| file.path == "pkg/__init__.py"
                    && file.unit_kind == SourceUnitKind::PythonPackage)
        );
        let package_scope = result
            .scopes
            .iter()
            .find(|scope| scope.file == "pkg/__init__.py")
            .unwrap();
        let module_scope = result
            .scopes
            .iter()
            .find(|scope| scope.file == "pkg/module.py")
            .unwrap();
        assert_eq!(module_scope.parent.as_ref(), Some(&package_scope.id));
        assert_eq!(result.imports.len(), 5);
        assert!(result.imports.iter().any(|import| matches!(&import.details, LanguageImportDetails::Python(details) if details.relative_level == 1 && details.module.as_deref() == Some("module") && details.aliases.iter().any(|alias| alias.name == "thing" && alias.alias.as_deref() == Some("alias")) && import.resolution == ImportResolution::Unresolved)));
        assert!(result.imports.iter().any(|import| matches!(&import.details, LanguageImportDetails::Python(details) if details.relative_level == 2 && details.is_wildcard && details.aliases[0].name == "*")));
        assert!(result.imports.iter().any(|import| matches!(&import.details, LanguageImportDetails::Python(details) if details.module.as_deref() == Some("os.path") && details.aliases[0].alias.as_deref() == Some("path") && import.resolution == ImportResolution::ExternalCandidate)));
    }

    #[test]
    fn syntax_errors_are_partial_and_diagnostics_have_exact_ranges() {
        let fixture = Fixture::new();
        fixture.put(
            "broken.py",
            "def valid():\n    return 1\ndef broken(:\n    pass\n",
        );
        let result = fixture.analyze();
        assert_eq!(result.files[0].parse_status, ParseStatus::Partial);
        assert!(result.declarations.iter().any(|decl| decl.name == "valid"));
        assert!(result.diagnostics.iter().any(|diagnostic| {
            diagnostic.stage == DiagnosticStage::PythonParsing
                && diagnostic.kind == DiagnosticKind::Parse
                && diagnostic
                    .range
                    .is_some_and(|range| range.precision == RangePrecision::Exact)
        }));
    }

    #[test]
    fn oversized_files_are_explicitly_not_parsed() {
        let fixture = Fixture::new();
        let large = "#".repeat(MAX_PYTHON_FILE_BYTES + 1);
        fixture.put("large.py", &large);
        let result = fixture.analyze();
        assert_eq!(result.files[0].parse_status, ParseStatus::NotParsed);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.kind == DiagnosticKind::Limit
                    && diagnostic.file == "large.py")
        );
    }

    #[test]
    fn parser_work_budget_cancels_instead_of_running_unbounded() {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_python::LANGUAGE.into())
            .unwrap();
        let source = "value = 1\n".repeat(100_000);
        let mut remaining_callbacks = 0;
        assert!(matches!(
            parse_source(&mut parser, &source, &mut remaining_callbacks),
            Err(true)
        ));
    }

    #[test]
    fn mixed_language_repository_keeps_python_and_rust_structures_isolated() {
        let fixture = Fixture::new();
        fixture.put("main.rs", "pub fn rust_only() {}\n");
        fixture.put("app.py", "def python_only():\n    pass\n");
        fixture.put("app.js", "export function js_entry() { return true; }\n");
        fixture.put("app.java", "class JavaEntry {}\n");
        fixture.put("app.ts", "export interface TypeEntry {}\n");
        fixture.put("app.c", "int c_entry(void) { return 0; }\n");
        fixture.put("app.cpp", "namespace demo { class CppEntry {}; }\n");
        fixture.put("app.cs", "class CSharpEntry {}\n");
        fixture.put("app.php", "<?php class PhpEntry {}\n");
        fixture.put("app.rb", "class RubyEntry\nend\n");
        fixture.put("app.kt", "class KotlinEntry\n");
        fixture.put("app.swift", "struct SwiftEntry {}\n");
        fixture.put("app.dart", "class DartEntry {}\n");
        fixture.put("app.sh", "shell_entry() { :; }\n");
        fixture.put("app.lua", "local function lua_entry() end\n");
        fixture.put("app.scala", "object ScalaEntry\n");
        fixture.put("app.R", "r_entry <- function() 1\n");
        let repository = inspect_local(&fixture.0).unwrap();
        let LanguageAnalysis::Python(python) = PythonAnalyzer.analyze(&repository).unwrap() else {
            panic!()
        };
        let LanguageAnalysis::Rust(rust) = crate::analysis::analyzer::RustAnalyzer
            .analyze(&repository)
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            python
                .structural
                .files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            vec!["app.py"]
        );
        assert!(
            python
                .structural
                .declarations
                .iter()
                .all(|decl| decl.language == LanguageId::Python)
        );
        assert!(
            rust.structural
                .files
                .iter()
                .all(|file| file.language == LanguageId::Rust)
        );
        assert!(
            rust.structural
                .declarations
                .iter()
                .all(|decl| decl.language == LanguageId::Rust)
        );
        assert!(
            rust.symbols
                .symbols
                .iter()
                .all(|symbol| symbol.file.ends_with(".rs"))
        );
        let combined = crate::application::analyze_local_repository(&fixture.0).unwrap();
        assert!(
            combined
                .structural
                .files
                .iter()
                .any(|file| { file.path == "app.py" && file.language == LanguageId::Python })
        );
        assert!(
            combined
                .structural
                .files
                .iter()
                .any(|file| { file.path == "main.rs" && file.language == LanguageId::Rust })
        );
        assert!(
            combined
                .structural
                .files
                .iter()
                .any(|file| { file.path == "app.js" && file.language == LanguageId::JavaScript })
        );
        for language in [
            LanguageId::Rust,
            LanguageId::Python,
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
            assert!(
                combined
                    .structural
                    .files
                    .iter()
                    .any(|file| file.language == language),
                "missing aggregated {language:?} structures"
            );
        }
        assert!(
            combined
                .symbols
                .symbols
                .iter()
                .all(|symbol| symbol.file.ends_with(".rs"))
        );
    }

    #[test]
    fn python_ids_and_output_are_deterministic() {
        let fixture = Fixture::new();
        fixture.put(
            "mod.py",
            "def alpha():\n    def child():\n        pass\n    pass\n",
        );
        assert_eq!(fixture.analyze(), fixture.analyze());
    }

    #[test]
    fn unrelated_paths_and_invalid_relative_paths_are_not_processed() {
        let repository = RepositoryInfo {
            root: std::env::temp_dir(),
            is_git_repository: false,
            entries: Vec::new(),
            project_markers: Vec::new(),
            source_files: vec!["../escape.py".into(), "not-python.rs".into()],
            language_counts: Vec::new(),
            inventory: RepositoryInventory::default(),
        };
        let analysis = analyze_python_repository(&repository).unwrap();
        assert_eq!(analysis.files.len(), 1);
        assert_eq!(analysis.files[0].parse_status, ParseStatus::Failed);
        assert!(
            analysis
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.kind == DiagnosticKind::Read)
        );
        assert!(analysis.declarations.is_empty());
    }
}
