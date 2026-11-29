//! Bounded structural projections for the non-Rust/Python Tree-sitter grammars.
//!
//! This is syntax extraction only. It deliberately does not resolve names,
//! imports, overloads, or compiler semantics.

use super::analyzer::LanguageId;
use super::structural::*;
mod declarations;
mod grammar;
mod traversal;
use crate::inspection::RepositoryInfo;
use grammar::{ambiguous_c_family_header, extensions, grammar, id, range, text, unit_kind};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::ops::ControlFlow;
use std::path::{Component, Path};
use tree_sitter::{Node, ParseOptions, Parser};

const FILE_LIMIT: usize = 1024 * 1024;
const TOTAL_LIMIT: usize = 16 * 1024 * 1024;
const FILE_COUNT_LIMIT: usize = 10_000;
const NODE_LIMIT_FILE: usize = 20_000;
const NODE_LIMIT_TOTAL: usize = 100_000;
const WORK_LIMIT: usize = 100_000;
const MAX_AST_DEPTH: usize = 128;

pub fn analyze_repository(
    language: LanguageId,
    repository: &RepositoryInfo,
) -> Result<StructuralAnalysis, String> {
    let inventory_candidates: BTreeMap<
        String,
        (
            crate::inspection::FileRole,
            Option<crate::inspection::ExclusionReason>,
        ),
    > = repository
        .inventory
        .files
        .iter()
        .filter(|record| match &record.language {
            crate::inspection::LanguageDetection::Detected(found) => *found == language,
            crate::inspection::LanguageDetection::Ambiguous(candidates) => {
                candidates.contains(&language)
            }
            crate::inspection::LanguageDetection::Unverified(candidates) => {
                candidates.contains(&language)
            }
            crate::inspection::LanguageDetection::Unknown => false,
        })
        .map(|record| (record.path.clone(), (record.role, record.exclusion)))
        .collect();
    let paths: Vec<String> = if repository.inventory.files.is_empty() {
        repository.source_files.clone()
    } else {
        inventory_candidates.keys().cloned().collect()
    }
    .iter()
    .filter(|path| {
        extensions(language)
            .iter()
            .any(|ext| path.rsplit_once('.').is_some_and(|(_, e)| e == *ext))
    })
    .cloned()
    .collect::<BTreeSet<_>>()
    .into_iter()
    .collect();
    let mut out = StructuralAnalysis::default();
    let mut parser = Parser::new();
    parser
        .set_language(&grammar(language))
        .map_err(|e| format!("Could not load {} grammar: {e}", language.as_str()))?;
    let mut total_bytes = 0usize;
    let mut total_nodes = 0usize;
    let mut work = WORK_LIMIT;
    for (index, path) in paths.iter().enumerate() {
        let file_id = id("file", language, path, "", "", "", 0, 0);
        let unit = unit_kind(language, path);
        if index >= FILE_COUNT_LIMIT
            || total_bytes >= TOTAL_LIMIT
            || total_nodes >= NODE_LIMIT_TOTAL
            || work == 0
        {
            out.files.push(StructuralFile {
                id: file_id,
                path: path.clone(),
                language,
                unit_kind: unit,
                parse_status: ParseStatus::NotParsed,
            });
            out.diagnostics.push(StructuralDiagnostic {
                file: path.clone(),
                range: None,
                stage: DiagnosticStage::TreeSitterParsing,
                kind: DiagnosticKind::Limit,
                message: "Tree-sitter repository work limit reached; file was not parsed".into(),
            });
            continue;
        }
        let mut file = StructuralFile {
            id: file_id,
            path: path.clone(),
            language,
            unit_kind: unit,
            parse_status: ParseStatus::NotParsed,
        };
        if let Some((role, exclusion)) = inventory_candidates.get(path) {
            if let Some(reason) = exclusion {
                out.diagnostics.push(StructuralDiagnostic {
                    file: path.clone(),
                    range: None,
                    stage: DiagnosticStage::TreeSitterParsing,
                    kind: DiagnosticKind::Other,
                    message: format!("Inventory withheld this candidate from parsing: {reason:?}"),
                });
                out.files.push(file);
                continue;
            }
            if !matches!(
                role,
                crate::inspection::FileRole::Source
                    | crate::inspection::FileRole::Test
                    | crate::inspection::FileRole::Header
            ) {
                out.diagnostics.push(StructuralDiagnostic {
                    file: path.clone(),
                    range: None,
                    stage: DiagnosticStage::TreeSitterParsing,
                    kind: DiagnosticKind::Other,
                    message: format!(
                        "Inventory role {role:?} is not selected for structural parsing"
                    ),
                });
                out.files.push(file);
                continue;
            }
        }
        if matches!(language, LanguageId::C | LanguageId::Cpp)
            && path.ends_with(".h")
            && ambiguous_c_family_header(repository, path)
        {
            out.diagnostics.push(StructuralDiagnostic {
                file: path.clone(),
                range: None,
                stage: DiagnosticStage::TreeSitterParsing,
                kind: DiagnosticKind::Other,
                message:
                    "Ambiguous .h header was not assigned to C or C++ without language evidence"
                        .to_owned(),
            });
            out.files.push(file);
            continue;
        }
        if language == LanguageId::Shell && path.ends_with(".zsh") {
            out.diagnostics.push(StructuralDiagnostic {
                file: path.clone(),
                range: None,
                stage: DiagnosticStage::TreeSitterParsing,
                kind: DiagnosticKind::Other,
                message: "Zsh syntax was not parsed with the Bash grammar".to_owned(),
            });
            out.files.push(file);
            continue;
        }
        let relative = Path::new(path);
        if !safe_path(relative) {
            file.parse_status = ParseStatus::Failed;
            out.diagnostics.push(diag(
                path,
                DiagnosticKind::Read,
                "Source path is not a safe repository-relative path",
            ));
            out.files.push(file);
            continue;
        }
        let read_limit = FILE_LIMIT.min(TOTAL_LIMIT - total_bytes);
        let bytes = match read_safe(&repository.root, relative, read_limit) {
            Ok(bytes) if bytes.len() <= read_limit => bytes,
            Ok(_) => {
                out.diagnostics.push(diag(
                    path,
                    DiagnosticKind::Limit,
                    if TOTAL_LIMIT - total_bytes <= FILE_LIMIT {
                        "Source exceeds the remaining Tree-sitter aggregate byte budget"
                    } else {
                        "Source exceeds the Tree-sitter per-file byte limit"
                    },
                ));
                out.files.push(file);
                if TOTAL_LIMIT - total_bytes <= FILE_LIMIT {
                    total_bytes = TOTAL_LIMIT;
                }
                continue;
            }
            Err(error) => {
                file.parse_status = ParseStatus::Failed;
                out.diagnostics.push(diag(
                    path,
                    DiagnosticKind::Read,
                    &format!("Could not safely read source: {error}"),
                ));
                out.files.push(file);
                continue;
            }
        };
        total_bytes += bytes.len();
        let source = match String::from_utf8(bytes) {
            Ok(source) => source,
            Err(_) => {
                file.parse_status = ParseStatus::Failed;
                out.diagnostics.push(diag(
                    path,
                    DiagnosticKind::Parse,
                    "Source is not valid UTF-8",
                ));
                out.files.push(file);
                continue;
            }
        };
        let mut exhausted = false;
        let mut input = |byte, _| source.as_bytes().get(byte..).unwrap_or_default();
        let tree = parser.parse_with_options(
            &mut input,
            None,
            Some(ParseOptions::new().progress_callback(&mut |_| {
                if work == 0 {
                    exhausted = true;
                    ControlFlow::Break(())
                } else {
                    work -= 1;
                    ControlFlow::Continue(())
                }
            })),
        );
        let Some(tree) = tree else {
            file.parse_status = if exhausted {
                ParseStatus::NotParsed
            } else {
                ParseStatus::Failed
            };
            out.diagnostics.push(diag(
                path,
                DiagnosticKind::Limit,
                "Tree-sitter parser work budget exhausted; no syntax tree was returned",
            ));
            out.files.push(file);
            continue;
        };
        let module_id = id(
            "scope",
            language,
            path,
            "",
            "module",
            "<file>",
            0,
            source.len(),
        );
        out.scopes.push(StructuralScope {
            id: module_id.clone(),
            file: path.clone(),
            language,
            kind: match language {
                LanguageId::Java => ScopeKind::SourceFile,
                LanguageId::JavaScript => ScopeKind::JavaScriptModule,
                LanguageId::TypeScript => ScopeKind::TypeScriptModule,
                _ => ScopeKind::SourceFile,
            },
            name: path.clone(),
            range: Some(range(tree.root_node())),
            parent: None,
        });
        let mut nodes = 0;
        let mut limited = false;
        traversal::walk(
            language,
            path,
            &source,
            tree.root_node(),
            Some(module_id),
            "",
            &mut out,
            &mut nodes,
            &mut limited,
            0,
        );
        total_nodes += nodes;
        file.parse_status = if tree.root_node().has_error() || limited {
            ParseStatus::Partial
        } else {
            ParseStatus::Complete
        };
        if tree.root_node().has_error() {
            collect_error_diagnostics(path, tree.root_node(), &mut out, 64);
        }
        if limited {
            out.diagnostics.push(StructuralDiagnostic {
                file: path.clone(),
                range: None,
                stage: DiagnosticStage::TreeSitterExtraction,
                kind: DiagnosticKind::Limit,
                message: "Per-file structural node limit reached; declarations are partial"
                    .to_owned(),
            });
        }
        out.files.push(file);
    }
    out.files.sort_by(|a, b| a.path.cmp(&b.path));
    out.scopes.sort_by(|a, b| a.id.cmp(&b.id));
    out.declarations.sort_by(|a, b| a.id.cmp(&b.id));
    out.symbols.sort_by(|a, b| a.id.cmp(&b.id));
    out.imports.sort_by(|a, b| a.id.cmp(&b.id));
    out.diagnostics.sort_by(|a, b| {
        (&a.file, a.stage, a.message.as_str()).cmp(&(&b.file, b.stage, b.message.as_str()))
    });
    Ok(out)
}

fn collect_error_diagnostics(
    path: &str,
    root: Node<'_>,
    out: &mut StructuralAnalysis,
    limit: usize,
) {
    let mut stack = vec![root];
    let mut emitted = 0;
    let mut omitted = false;
    let mut visited = 0usize;
    while let Some(node) = stack.pop() {
        visited += 1;
        if visited > NODE_LIMIT_FILE {
            omitted = true;
            break;
        }
        if node.is_error() || node.is_missing() {
            if emitted >= limit {
                omitted = true;
                break;
            }
            out.diagnostics.push(StructuralDiagnostic {
                file: path.to_owned(),
                range: Some(range(node)),
                stage: DiagnosticStage::TreeSitterParsing,
                kind: DiagnosticKind::Parse,
                message: if node.is_missing() {
                    format!("Missing syntax token: {}", node.kind())
                } else {
                    "Syntax error node; declarations from the recoverable syntax tree are partial"
                        .to_owned()
                },
            });
            emitted += 1;
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if stack.len() + visited >= NODE_LIMIT_FILE {
                omitted = true;
                break;
            }
            stack.push(child);
        }
        if omitted {
            break;
        }
    }
    if omitted {
        out.diagnostics.push(StructuralDiagnostic {
            file: path.to_owned(),
            range: None,
            stage: DiagnosticStage::TreeSitterParsing,
            kind: DiagnosticKind::Limit,
            message: "Syntax-error diagnostic traversal reached its configured node bound; additional errors may be omitted".to_owned(),
        });
    }
}

fn diag(path: &str, kind: DiagnosticKind, message: &str) -> StructuralDiagnostic {
    StructuralDiagnostic {
        file: path.to_owned(),
        range: None,
        stage: DiagnosticStage::TreeSitterParsing,
        kind,
        message: message.to_owned(),
    }
}
fn safe_path(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}
fn read_safe(root: &Path, relative: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut path = root.to_owned();
    for component in relative.components() {
        path.push(component.as_os_str());
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() || is_reparse(&metadata) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "symbolic link or reparse point in source path",
            ));
        }
    }
    let file = fs::File::open(path)?;
    let mut bytes = Vec::with_capacity(limit.min(8192));
    file.take(limit.saturating_add(1) as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}
#[cfg(windows)]
fn is_reparse(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}
#[cfg(not(windows))]
fn is_reparse(_: &fs::Metadata) -> bool {
    false
}

#[cfg(test)]
#[path = "tree_sitter_languages/tests.rs"]
mod tests;
