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
    let mut stack = vec![(super::named_children(node), module_context.len())];
    while let Some((children, restore_depth)) = stack.last_mut() {
        let Some(node) = children.next() else {
            module_context.truncate(*restore_depth);
            stack.pop();
            continue;
        };
        if node.kind() == "use_declaration" {
            if let Some(argument) = node.child_by_field_name("argument") {
                collect_use_tree(
                    argument,
                    source_code,
                    file_path,
                    module_context,
                    node.start_position().row + 1,
                    imports,
                    groups,
                );
            }

            continue;
        }

        let depth = module_context.len();
        if node.kind() == "mod_item" {
            if let (Some(name), Some(body)) = (
                node.child_by_field_name("name"),
                node.child_by_field_name("body"),
            ) {
                module_context.push(node_text(name, source_code));
                stack.push((super::named_children(body), depth));
            }
        } else {
            stack.push((super::named_children(node), depth));
        }
    }
}

fn collect_use_tree(
    node: Node,
    source_code: &str,
    file_path: &str,
    module_context: &[String],
    line: usize,
    imports: &mut Vec<ImportDeclaration>,
    groups: &mut UnsupportedGroups,
) {
    // DFS keeps each pending sibling's prefix intact at the start of the path.
    let mut path = String::new();
    let mut stack = vec![(node, 0)];
    while let Some((node, prefix_len)) = stack.pop() {
        path.truncate(prefix_len);
        let (leaf, alias) = match node.kind() {
            "scoped_use_list" => {
                if let Some(prefix) = node.child_by_field_name("path") {
                    if let Some(list) = node.child_by_field_name("list") {
                        append_path(&mut path, &source_code[prefix.byte_range()]);
                        stack.push((list, path.len()));
                    }
                } else {
                    // Absolute groups (:: {...}) have no supported leading qualifier.
                    groups.record(file_path, module_context, line, None);
                }
                continue;
            }
            "use_list" => {
                stack.extend(
                    super::named_children(node)
                        .rev()
                        .map(|child| (child, path.len())),
                );
                continue;
            }
            "use_as_clause" => {
                let Some(target) = node.child_by_field_name("path") else {
                    continue;
                };
                (
                    target,
                    node.child_by_field_name("alias")
                        .map(|alias| node_text(alias, source_code)),
                )
            }
            "use_wildcard" => {
                let Some(target) = node.named_child(0) else {
                    groups.record(file_path, module_context, line, Some(&path));
                    continue;
                };
                (target, None)
            }
            _ => (node, None),
        };
        append_path(&mut path, &source_code[leaf.byte_range()]);
        imports.push(ImportDeclaration {
            source: file_path.to_string(),
            module_context: module_context.to_vec(),
            path: path.clone(),
            alias,
            is_glob: node.kind() == "use_wildcard",
            line,
        });
    }
}

fn node_text(node: Node, source_code: &str) -> String {
    source_code[node.byte_range()].to_string()
}

fn append_path(prefix: &mut String, path: &str) {
    if !prefix.is_empty() && !path.is_empty() {
        prefix.push_str("::");
    }
    prefix.push_str(path);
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
    fn grouped_imports_restore_prefixes_and_module_context_in_source_order() {
        let source = "mod outer {
            mod inner {
                use crate::{First, a::{B as C, sub::*, *, D}, Last};
                use ::{ignored, other::Thing};
            }
            mod external;
            use super::Parent;
        }
        use root::End;";
        let mut groups = UnsupportedGroups::default();
        let imports = super::extract_imports(source, "src/lib.rs", &mut groups).unwrap();
        let inner = &["outer", "inner"][..];
        let expected = [
            ("crate::First", None, false, inner, 3),
            ("crate::a::B", Some("C"), false, inner, 3),
            ("crate::a::sub", None, true, inner, 3),
            ("crate::a::D", None, false, inner, 3),
            ("crate::Last", None, false, inner, 3),
            ("super::Parent", None, false, &["outer"][..], 7),
            ("root::End", None, false, &[][..], 9),
        ];
        assert_eq!(imports.len(), expected.len());
        for (item, (path, alias, glob, context, line)) in imports.iter().zip(expected) {
            assert_eq!(item.source, "src/lib.rs");
            assert_eq!(item.module_context, context);
            assert_eq!(item.line, line);
            assert_eq!(item.path, path);
            assert_eq!(item.alias.as_deref(), alias);
            assert_eq!(item.is_glob, glob);
        }
        assert!(!groups.incomplete);
        assert_eq!(groups.records.len(), 2);
        for (record, (line, prefix)) in groups
            .records
            .iter()
            .zip([(3, Some("crate::a")), (4, None)])
        {
            assert_eq!(record.source, "src/lib.rs");
            assert_eq!(record.module_context, inner);
            assert_eq!(record.line, line);
            assert_eq!(record.inherited_glob.as_deref(), prefix);
        }
    }

    #[test]
    fn deeply_nested_groups_preserve_complete_paths_and_siblings() {
        let source = format!(
            "use crate::{{First, {}{}X as Alias, Y{}, Middle{}, Last}};",
            "a::{".repeat(2000),
            "b::{".repeat(2000),
            "}".repeat(2000),
            "}".repeat(2000),
        );
        let imports = extract_imports(&source, "src/lib.rs").unwrap();
        let middle = format!("crate::{}", "a::".repeat(2000));
        let deepest = format!("{middle}{}", "b::".repeat(2000));
        assert_eq!(imports.len(), 5);
        assert_eq!(imports[0].path, "crate::First");
        assert_eq!(imports[1].path, format!("{deepest}X"));
        assert_eq!(imports[1].alias.as_deref(), Some("Alias"));
        assert_eq!(imports[2].path, format!("{deepest}Y"));
        assert_eq!(imports[3].path, format!("{middle}Middle"));
        assert_eq!(imports[4].path, "crate::Last");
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
