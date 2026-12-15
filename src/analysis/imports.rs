use tree_sitter::{Node, Parser};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportDeclaration {
    pub source: String,
    pub module_context: Vec<String>,
    pub path: String,
    pub alias: Option<String>,
    pub is_glob: bool,
    pub line: usize,
}

/// Syntax outside the resolver's projection, retained only for local comparisons.
#[derive(Debug, Default)]
pub struct UnsupportedGroups {
    pub records: Vec<UnsupportedGroup>,
    pub incomplete: bool,
    bytes: usize,
}

#[derive(Debug)]
pub struct UnsupportedGroup {
    pub source: String,
    pub module_context: Vec<String>,
    // Capture needs only the context. Keep source provenance in the original analysis.
    #[allow(dead_code)]
    pub line: usize,
    /// None means an absolute group whose leaves were not projected.
    #[allow(dead_code)]
    pub inherited_glob: Option<String>,
}

impl UnsupportedGroups {
    const LIMIT: usize = 2 * 1024 * 1024;

    fn record(&mut self, file: &str, context: &[String], line: usize, prefix: Option<&str>) {
        if self.incomplete {
            return;
        }
        let charge = 256
            + file.len()
            + prefix.map_or(0, str::len)
            + context.iter().map(|part| part.len() + 96).sum::<usize>();
        if charge > Self::LIMIT - self.bytes {
            self.records.clear();
            self.incomplete = true;
            return;
        }
        self.bytes += charge;
        self.records.push(UnsupportedGroup {
            source: file.to_owned(),
            module_context: context.to_vec(),
            line,
            inherited_glob: prefix.map(str::to_owned),
        });
    }
}

pub fn extract_imports(
    source_code: &str,
    file_path: &str,
    groups: &mut UnsupportedGroups,
) -> Result<Vec<ImportDeclaration>, String> {
    let mut parser = Parser::new();

    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .map_err(|error| format!("Could not load Rust grammar: {error}"))?;

    let tree = parser
        .parse(source_code, None)
        .ok_or_else(|| format!("Could not parse {}", file_path))?;

    if tree.root_node().has_error() {
        return Err(format!("Syntax errors found in {}", file_path));
    }

    let mut imports = Vec::new();

    collect_imports(
        tree.root_node(),
        source_code,
        file_path,
        &mut Vec::new(),
        &mut imports,
        groups,
    );

    Ok(imports)
}

fn collect_imports(
    node: Node,
    source_code: &str,
    file_path: &str,
    module_context: &mut Vec<String>,
    imports: &mut Vec<ImportDeclaration>,
    groups: &mut UnsupportedGroups,
) {
    if node.kind() == "use_declaration" {
        if let Some(argument) = node.child_by_field_name("argument") {
            collect_use_tree(
                argument,
                "",
                source_code,
                file_path,
                module_context,
                node.start_position().row + 1,
                imports,
                groups,
            );
        }

        return;
    }

    if node.kind() == "mod_item" {
        if let (Some(name_node), Some(body)) = (
            node.child_by_field_name("name"),
            node.child_by_field_name("body"),
        ) {
            let module_name = node_text(name_node, source_code);

            module_context.push(module_name);

            collect_imports(
                body,
                source_code,
                file_path,
                module_context,
                imports,
                groups,
            );

            module_context.pop();
        }

        return;
    }

    for index in 0..node.named_child_count() {
        if let Some(child) =
            node.named_child(u32::try_from(index).expect("Tree-sitter child index exceeds u32"))
        {
            collect_imports(
                child,
                source_code,
                file_path,
                module_context,
                imports,
                groups,
            );
        }
    }
}

fn collect_use_tree(
    node: Node,
    prefix: &str,
    source_code: &str,
    file_path: &str,
    module_context: &[String],
    line: usize,
    imports: &mut Vec<ImportDeclaration>,
    groups: &mut UnsupportedGroups,
) {
    match node.kind() {
        "scoped_use_list" => {
            if let Some(path_node) = node.child_by_field_name("path") {
                let path = node_text(path_node, source_code);
                let combined = combine_path(prefix, &path);

                if let Some(list) = node.child_by_field_name("list") {
                    collect_use_tree(
                        list,
                        &combined,
                        source_code,
                        file_path,
                        module_context,
                        line,
                        imports,
                        groups,
                    );
                }
            } else {
                // Absolute groups (:: {...}) have no supported leading qualifier.
                groups.record(file_path, module_context, line, None);
            }
        }

        "use_list" => {
            for index in 0..node.named_child_count() {
                if let Some(child) = node
                    .named_child(u32::try_from(index).expect("Tree-sitter child index exceeds u32"))
                {
                    collect_use_tree(
                        child,
                        prefix,
                        source_code,
                        file_path,
                        module_context,
                        line,
                        imports,
                        groups,
                    );
                }
            }
        }

        "use_as_clause" => {
            if let Some(path_node) = node.child_by_field_name("path") {
                let path = node_text(path_node, source_code);

                let alias = node
                    .child_by_field_name("alias")
                    .map(|alias_node| node_text(alias_node, source_code));

                imports.push(ImportDeclaration {
                    source: file_path.to_string(),
                    module_context: module_context.to_vec(),
                    path: combine_path(prefix, &path),
                    alias,
                    is_glob: false,
                    line,
                });
            }
        }

        "use_wildcard" => {
            // A bare star inside a use list inherits the enclosing path.
            let Some(child) = node.named_child(0) else {
                groups.record(file_path, module_context, line, Some(prefix));
                return;
            };
            imports.push(ImportDeclaration {
                source: file_path.to_string(),
                module_context: module_context.to_vec(),
                path: combine_path(prefix, &source_code[child.byte_range()]),
                alias: None,
                is_glob: true,
                line,
            });
        }

        _ => {
            let path = node_text(node, source_code);

            imports.push(ImportDeclaration {
                source: file_path.to_string(),
                module_context: module_context.to_vec(),
                path: combine_path(prefix, &path),
                alias: None,
                is_glob: false,
                line,
            });
        }
    }
}

fn node_text(node: Node, source_code: &str) -> String {
    source_code[node.byte_range()].to_string()
}

fn combine_path(prefix: &str, path: &str) -> String {
    if prefix.is_empty() {
        path.to_string()
    } else if path.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}::{path}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_imports(source: &str, file: &str) -> Result<Vec<ImportDeclaration>, String> {
        super::extract_imports(source, file, &mut UnsupportedGroups::default())
    }

    #[test]
    fn inherited_glob_budget_charges_each_expanded_prefix_and_module_before_copying() {
        // 512 records at 4096 bytes each fill the shared extraction budget exactly.
        let prefix = "x".repeat(3729);
        let source = format!("mod inner {{ use {prefix}::{{{}}}; }}", "*,".repeat(512));
        for _ in 0..2 {
            let mut groups = UnsupportedGroups::default();
            let ranked = super::extract_imports(&source, "src/lib.rs", &mut groups).unwrap();
            assert!(ranked.is_empty());
            assert_eq!(groups.records.len(), 512);
            assert_eq!(groups.bytes, UnsupportedGroups::LIMIT);
            assert!(!groups.incomplete);
            assert!(groups.records.iter().all(
                |g| g.inherited_glob.as_ref() == Some(&prefix) && g.module_context == ["inner"]
            ));
            let ranked = super::extract_imports(
                "use crate::first; use other::{*, *}; use crate::last;",
                "src/other.rs",
                &mut groups,
            )
            .unwrap();
            assert!(groups.incomplete);
            assert!(groups.records.is_empty());
            assert_eq!(
                ranked.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(),
                ["crate::first", "crate::last"]
            );
        }
    }

    #[test]
    fn extracts_simple_import() {
        let source = "use crate::analysis::symbols::Symbol;";

        let imports = extract_imports(source, "src/main.rs").unwrap();

        assert_eq!(imports.len(), 1);
        assert_eq!(imports[0].path, "crate::analysis::symbols::Symbol");
        assert_eq!(imports[0].alias, None);
        assert!(!imports[0].is_glob);
    }

    #[test]
    fn extracts_aliased_import() {
        let source = "use crate::analysis::symbols::Symbol as RepoSymbol;";

        let imports = extract_imports(source, "src/main.rs").unwrap();

        assert_eq!(imports.len(), 1);
        assert_eq!(imports[0].path, "crate::analysis::symbols::Symbol");
        assert_eq!(imports[0].alias.as_deref(), Some("RepoSymbol"));
    }

    #[test]
    fn extracts_wildcard_import() {
        let source = "use crate::analysis::symbols::*;";

        let imports = extract_imports(source, "src/main.rs").unwrap();

        assert_eq!(imports.len(), 1);
        assert_eq!(imports[0].path, "crate::analysis::symbols");
        assert!(imports[0].is_glob);
    }

    #[test]
    fn extracts_grouped_imports() {
        let source = r#"
            use crate::analysis::{
                symbols::Symbol,
                dependencies::DependencyGraph,
            };
        "#;

        let imports = extract_imports(source, "src/main.rs").unwrap();

        assert_eq!(imports.len(), 2);

        assert!(
            imports
                .iter()
                .any(|item| { item.path == "crate::analysis::symbols::Symbol" })
        );

        assert!(
            imports
                .iter()
                .any(|item| { item.path == "crate::analysis::dependencies::DependencyGraph" })
        );
    }

    #[test]
    fn extracts_alias_inside_group() {
        let source = r#"
            use crate::analysis::symbols::{
                Symbol as RepoSymbol,
            };
        "#;

        let imports = extract_imports(source, "src/main.rs").unwrap();

        assert_eq!(imports.len(), 1);
        assert_eq!(imports[0].path, "crate::analysis::symbols::Symbol");
        assert_eq!(imports[0].alias.as_deref(), Some("RepoSymbol"));
    }

    #[test]
    fn ignores_comments_and_strings() {
        let source = r#"
            // use fake::module::Something;
            let example = "use fake::module::Something;";
            use crate::real::Module;
        "#;

        let imports = extract_imports(source, "src/main.rs").unwrap();

        assert_eq!(imports.len(), 1);
        assert_eq!(imports[0].path, "crate::real::Module");
    }

    #[test]
    fn records_import_line_number() {
        let source = "\n\nuse crate::analysis::symbols::Symbol;";

        let imports = extract_imports(source, "src/main.rs").unwrap();

        assert_eq!(imports[0].line, 3);
    }

    #[test]
    fn records_nested_inline_module_context() {
        let source = r#"
            mod analysis {
                mod helpers {
                    use super::symbols::Symbol;
                }
            }
        "#;

        let imports = extract_imports(source, "src/main.rs").unwrap();

        assert_eq!(imports.len(), 1);
        assert_eq!(imports[0].path, "super::symbols::Symbol");
        assert_eq!(
            imports[0].module_context,
            vec!["analysis".to_string(), "helpers".to_string()]
        );
    }

    #[test]
    fn reports_syntax_errors() {
        let source = "use crate::analysis::{;";

        let result = extract_imports(source, "src/main.rs");

        assert!(result.is_err());
    }
}
