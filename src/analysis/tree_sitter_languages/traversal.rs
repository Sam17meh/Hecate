use super::declarations::{classify, details};
use super::*;

pub(super) fn walk(
    language: LanguageId,
    path: &str,
    source: &str,
    node: Node<'_>,
    parent_scope: Option<StructuralId>,
    parent_name: &str,
    out: &mut StructuralAnalysis,
    node_count: &mut usize,
    limited: &mut bool,
    depth: usize,
) {
    if *limited {
        return;
    }
    if depth > MAX_AST_DEPTH {
        *limited = true;
        return;
    }
    *node_count += 1;
    if *node_count > NODE_LIMIT_FILE {
        *limited = true;
        return;
    }
    let kind = node.kind();
    if matches!(
        kind,
        "import_declaration"
            | "package_declaration"
            | "import_statement"
            | "preproc_include"
            | "using_declaration"
            | "using_directive"
            | "namespace_use_declaration"
            | "import_header"
            | "import_or_export"
    ) || (language == LanguageId::Ruby
        && kind == "call"
        && text(node, source).trim_start().starts_with("require"))
        || (language == LanguageId::Lua
            && kind == "function_call"
            && text(node, source).trim_start().starts_with("require"))
        || (language == LanguageId::R
            && kind == "call"
            && ["library", "require", "source"]
                .iter()
                .any(|callee| text(node, source).trim_start().starts_with(callee)))
        || (language == LanguageId::Shell
            && kind == "command"
            && ["source ", ". "]
                .iter()
                .any(|prefix| text(node, source).trim_start().starts_with(prefix)))
    {
        let spelling = text(node, source).trim().to_owned();
        let import_id = id(
            "import",
            language,
            path,
            parent_name,
            kind,
            &spelling,
            node.start_byte(),
            node.end_byte(),
        );
        let delimiter = if spelling.contains('<') {
            IncludeDelimiter::Angled
        } else {
            IncludeDelimiter::Quoted
        };
        let (import_kind, import_details) = match language {
            LanguageId::C => (
                ImportKind::Include,
                LanguageImportDetails::C(CIncludeDetails { delimiter }),
            ),
            LanguageId::Cpp => (
                ImportKind::Include,
                LanguageImportDetails::Cpp(CIncludeDetails { delimiter }),
            ),
            LanguageId::Java => (
                if kind == "package_declaration" {
                    ImportKind::Package
                } else {
                    ImportKind::Import
                },
                LanguageImportDetails::Java(JavaImportDetails {
                    is_static: spelling.starts_with("import static"),
                    is_wildcard: spelling.contains(".*"),
                }),
            ),
            LanguageId::JavaScript => (
                ImportKind::Import,
                LanguageImportDetails::JavaScript(JavaScriptImportDetails {
                    syntax: kind.to_owned(),
                    imported_names: Vec::new(),
                }),
            ),
            LanguageId::TypeScript => (
                ImportKind::Import,
                LanguageImportDetails::TypeScript(TypeScriptImportDetails {
                    is_type_only: spelling.starts_with("import type"),
                    imported_names: Vec::new(),
                }),
            ),
            LanguageId::CSharp
            | LanguageId::Php
            | LanguageId::Ruby
            | LanguageId::Kotlin
            | LanguageId::Swift => (
                if language == LanguageId::Ruby {
                    ImportKind::Require
                } else {
                    ImportKind::Import
                },
                LanguageImportDetails::Other(OtherImportDetails {
                    syntax: kind.to_owned(),
                    alias: None,
                }),
            ),
            LanguageId::Dart
            | LanguageId::Shell
            | LanguageId::Lua
            | LanguageId::Scala
            | LanguageId::R => (
                if language == LanguageId::Shell {
                    ImportKind::Other
                } else {
                    ImportKind::Import
                },
                LanguageImportDetails::Other(OtherImportDetails {
                    syntax: kind.to_owned(),
                    alias: None,
                }),
            ),
            _ => unreachable!(),
        };
        out.imports.push(StructuralImport {
            id: import_id,
            file: path.to_owned(),
            language,
            spelling,
            kind: import_kind,
            range: range(node),
            parent_scope: parent_scope.clone(),
            resolution: ImportResolution::ExternalCandidate,
            target_file: None,
            target_symbol: None,
            details: import_details,
        });
    }
    let name_node = (language == LanguageId::R && kind == "function_definition")
        .then(|| {
            node.parent()
                .and_then(|parent| parent.child_by_field_name("lhs"))
        })
        .flatten()
        .or_else(|| node.child_by_field_name("name"))
        .or_else(|| node.child_by_field_name("declarator"))
        .or_else(|| {
            if language != LanguageId::Kotlin {
                return None;
            }
            let mut cursor = node.walk();
            node.named_children(&mut cursor).find(|child| {
                matches!(
                    child.kind(),
                    "identifier" | "simple_identifier" | "type_identifier"
                )
            })
        });
    let name = name_node
        .map(|n| text(n, source).trim().to_owned())
        .unwrap_or_else(|| {
            if language == LanguageId::Java && kind == "package_declaration" {
                text(node, source)
                    .trim()
                    .strip_prefix("package")
                    .unwrap_or_default()
                    .trim()
                    .trim_end_matches(';')
                    .trim()
                    .to_owned()
            } else {
                format!("<anonymous@{}>", node.start_position().row + 1)
            }
        });
    let mut lexical_scope = parent_scope.clone();
    let mut lexical_parent_name = parent_name.to_owned();
    let is_anonymous_ruby_module =
        language == LanguageId::Ruby && kind == "module" && name_node.is_none();
    if let Some((symbol_kind, makes_scope)) =
        classify(language, kind).filter(|_| !is_anonymous_ruby_module)
    {
        let declaration_id = id(
            "decl",
            language,
            path,
            parent_name,
            kind,
            &name,
            node.start_byte(),
            node.end_byte(),
        );
        let form = if language == LanguageId::C && kind == "function_declaration" {
            DeclarationForm::Declaration
        } else {
            DeclarationForm::Definition
        };
        out.declarations.push(StructuralDeclaration {
            id: declaration_id.clone(),
            file: path.to_owned(),
            language,
            name: name.clone(),
            kind: symbol_kind,
            form,
            range: range(node),
            parent_scope: parent_scope.clone(),
            details: details(language, node, source, parent_name),
        });
        let qualified = if parent_name.is_empty() {
            name.clone()
        } else {
            format!("{parent_name}::{name}")
        };
        out.symbols.push(StructuralSymbol {
            id: id(
                "symbol",
                language,
                path,
                parent_name,
                kind,
                &name,
                node.start_byte(),
                node.end_byte(),
            ),
            declaration: declaration_id.clone(),
            name: name.clone(),
            qualified_name: qualified.clone(),
            kind: symbol_kind,
        });
        if makes_scope {
            let scope_id = id(
                "scope",
                language,
                path,
                parent_name,
                kind,
                &name,
                node.start_byte(),
                node.end_byte(),
            );
            out.scopes.push(StructuralScope {
                id: scope_id.clone(),
                file: path.to_owned(),
                language,
                kind: match kind {
                    "namespace_definition" | "namespace_declaration" => {
                        if language == LanguageId::Cpp {
                            ScopeKind::CppNamespace
                        } else {
                            ScopeKind::Namespace
                        }
                    }
                    "package_declaration" | "package_clause" => ScopeKind::Namespace,
                    "module" => ScopeKind::Module,
                    "function_declaration"
                    | "function_definition"
                    | "function_item"
                    | "method_definition"
                    | "method_declaration"
                    | "method_signature"
                    | "constructor_declaration" => ScopeKind::Function,
                    "method"
                    | "singleton_method"
                    | "secondary_constructor"
                    | "init_declaration" => ScopeKind::Function,
                    _ => ScopeKind::Type,
                },
                name: name.clone(),
                range: Some(range(node)),
                parent: parent_scope,
            });
            lexical_scope = Some(scope_id);
            lexical_parent_name = qualified;
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk(
            language,
            path,
            source,
            child,
            lexical_scope.clone(),
            &lexical_parent_name,
            out,
            node_count,
            limited,
            depth + 1,
        );
        if *limited {
            break;
        }
    }
}
