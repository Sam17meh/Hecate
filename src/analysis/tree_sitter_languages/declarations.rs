use super::*;
#[path = "declarations/c_family.rs"]
mod c_family;
#[path = "declarations/ecmascript.rs"]
mod ecmascript;
#[path = "declarations/java.rs"]
mod java;
#[path = "declarations/other.rs"]
mod other;

pub(super) fn classify(language: LanguageId, kind: &str) -> Option<(SymbolKind, bool)> {
    let found = match kind {
        "class_declaration" | "class_definition" | "class_specifier" => (SymbolKind::Class, true),
        "interface_declaration" => (SymbolKind::Interface, true),
        "enum_declaration" | "enum_specifier" => (SymbolKind::Enum, true),
        "struct_declaration" | "struct_specifier" => (SymbolKind::Struct, true),
        "record_declaration" => (SymbolKind::Class, true),
        "record_struct_declaration" => (SymbolKind::Struct, true),
        "function_declaration" | "function_definition" | "function_item" => {
            (SymbolKind::Function, true)
        }
        "constructor_declaration" | "secondary_constructor" | "init_declaration" => {
            (SymbolKind::Method, true)
        }
        "method_definition" | "method_declaration" | "function_signature" | "method_signature" => {
            (SymbolKind::Method, true)
        }
        "namespace_definition" | "namespace_declaration" => (SymbolKind::Module, true),
        "module" => (SymbolKind::Module, true),
        "class" if language == LanguageId::Ruby => (SymbolKind::Class, true),
        "trait_declaration" | "protocol_declaration" => (SymbolKind::Trait, true),
        "object_declaration" | "companion_object" => (SymbolKind::Class, true),
        "extension_declaration" => (SymbolKind::Implementation, true),
        "property_declaration" | "property_definition" | "field_declaration" => {
            (SymbolKind::Variable, false)
        }
        "singleton_method" | "method" => (SymbolKind::Method, true),
        "type_alias_declaration" | "type_declaration" => (SymbolKind::Type, true),
        "mixin_declaration" | "trait_definition" => (SymbolKind::Trait, true),
        "object_definition" => (SymbolKind::Class, true),
        "given_definition" | "extension_definition" => (SymbolKind::Implementation, true),
        "package_declaration" | "package_clause" => (SymbolKind::Module, true),
        "local_function" if language == LanguageId::Lua => (SymbolKind::Function, true),
        "top_level_variable_declaration" => (SymbolKind::Variable, false),
        _ => return None,
    };
    Some(
        if found.0 == SymbolKind::Function && language == LanguageId::Java {
            (SymbolKind::Method, found.1)
        } else {
            found
        },
    )
}

pub(super) fn structural_parameters(
    language: LanguageId,
    node: Node<'_>,
    source: &str,
) -> Vec<StructuralParameter> {
    let parameters = node.child_by_field_name("parameters").or_else(|| {
        let mut cursor = node.walk();
        node.named_children(&mut cursor).find(|child| {
            matches!(
                child.kind(),
                "function_value_parameters" | "formal_parameters" | "parameter_list" | "parameters"
            )
        })
    });
    let direct_parameters: Vec<Node<'_>> = if parameters.is_none() && language == LanguageId::Swift
    {
        let mut cursor = node.walk();
        node.named_children(&mut cursor)
            .filter(|child| child.kind() == "parameter")
            .collect()
    } else {
        Vec::new()
    };
    let Some(parameters) = parameters else {
        return direct_parameters
            .into_iter()
            .map(|parameter| {
                let mut cursor = parameter.walk();
                let children: Vec<_> = parameter.named_children(&mut cursor).collect();
                let name = children
                    .iter()
                    .find(|child| child.kind() == "simple_identifier")
                    .map(|child| text(*child, source).to_owned())
                    .unwrap_or_default();
                let type_annotation = children
                    .iter()
                    .find(|child| {
                        matches!(
                            child.kind(),
                            "user_type" | "type_identifier" | "type_annotation"
                        )
                    })
                    .map(|child| text(*child, source).to_owned());
                StructuralParameter {
                    name,
                    type_annotation,
                    has_default: text(parameter, source).contains('='),
                    is_variadic: text(parameter, source).contains("..."),
                }
            })
            .collect();
    };
    let mut cursor = parameters.walk();
    parameters
        .named_children(&mut cursor)
        .filter(|parameter| !matches!(parameter.kind(), "comment" | "type_annotation"))
        .map(|parameter| {
            let name = parameter
                .child_by_field_name("name")
                .or_else(|| parameter.child_by_field_name("pattern"))
                .or_else(|| parameter.child_by_field_name("declarator"))
                .or_else(|| (parameter.kind() == "identifier").then_some(parameter))
                .or_else(|| {
                    let mut cursor = parameter.walk();
                    parameter.named_children(&mut cursor).find(|child| {
                        matches!(
                            child.kind(),
                            "identifier" | "simple_identifier" | "variable_name"
                        )
                    })
                })
                .map(|name| text(name, source).trim().to_owned())
                .unwrap_or_else(|| text(parameter, source).trim().to_owned());
            let type_annotation = parameter
                .child_by_field_name("type")
                .or_else(|| parameter.child_by_field_name("type_annotation"))
                .or_else(|| {
                    let mut cursor = parameter.walk();
                    parameter.named_children(&mut cursor).find(|child| {
                        matches!(
                            child.kind(),
                            "user_type" | "predefined_type" | "type_identifier"
                        )
                    })
                })
                .map(|ty| text(ty, source).trim().to_owned())
                .filter(|ty| !ty.is_empty());
            StructuralParameter {
                name,
                type_annotation,
                has_default: parameter.child_by_field_name("value").is_some()
                    || parameter.child_by_field_name("default_value").is_some()
                    || text(parameter, source).contains('='),
                is_variadic: matches!(parameter.kind(), "spread_parameter" | "variadic_parameter")
                    || text(parameter, source).trim_start().starts_with("...")
                    || text(parameter, source).trim_start().starts_with('*'),
            }
        })
        .collect()
}

pub(super) fn return_type(language: LanguageId, node: Node<'_>, source: &str) -> Option<String> {
    node.child_by_field_name("return_type")
        .or_else(|| node.child_by_field_name("type"))
        .or_else(|| {
            if language != LanguageId::Kotlin {
                return None;
            }
            let mut cursor = node.walk();
            node.named_children(&mut cursor).find(|child| {
                matches!(
                    child.kind(),
                    "user_type" | "nullable_type" | "function_type"
                )
            })
        })
        .map(|ty| text(ty, source).trim().to_owned())
        .filter(|ty| !ty.is_empty())
}

pub(super) fn base_types(node: Node<'_>, source: &str) -> Vec<String> {
    [
        "superclass",
        "interfaces",
        "base_list",
        "extends",
        "implements",
    ]
    .iter()
    .filter_map(|field| node.child_by_field_name(field))
    .map(|node| text(node, source).trim().to_owned())
    .filter(|value| !value.is_empty())
    .collect()
}

pub(super) fn has_export(node: Node<'_>) -> bool {
    let mut current = node;
    while let Some(parent) = current.parent() {
        if matches!(parent.kind(), "export_statement" | "export_declaration") {
            return true;
        }
        current = parent;
    }
    false
}

pub(super) fn details(
    language: LanguageId,
    node: Node<'_>,
    source: &str,
    parent_name: &str,
) -> LanguageSymbolDetails {
    match language {
        LanguageId::Java => java::details(node, source),
        LanguageId::JavaScript => ecmascript::javascript(node, source),
        LanguageId::TypeScript => ecmascript::typescript(node, source),
        LanguageId::C => c_family::c(node, source),
        LanguageId::Cpp => c_family::cpp(node, source, parent_name),
        LanguageId::CSharp
        | LanguageId::Php
        | LanguageId::Ruby
        | LanguageId::Kotlin
        | LanguageId::Swift
        | LanguageId::Dart
        | LanguageId::Shell
        | LanguageId::Lua
        | LanguageId::Scala
        | LanguageId::R => other::details(language, node, source),
        _ => unreachable!(),
    }
}
