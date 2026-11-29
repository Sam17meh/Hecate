use super::*;

pub(super) fn javascript(node: Node<'_>, source: &str) -> LanguageSymbolDetails {
    LanguageSymbolDetails::JavaScript(JavaScriptSymbolDetails {
        is_exported: has_export(node),
        is_async: text(node, source)
            .split_whitespace()
            .take(3)
            .any(|part| part == "async"),
        parameters: structural_parameters(LanguageId::JavaScript, node, source),
        return_type: return_type(LanguageId::JavaScript, node, source),
    })
}

pub(super) fn typescript(node: Node<'_>, source: &str) -> LanguageSymbolDetails {
    LanguageSymbolDetails::TypeScript(TypeScriptSymbolDetails {
        is_exported: has_export(node),
        is_type_only: matches!(
            node.kind(),
            "interface_declaration" | "type_alias_declaration"
        ),
        parameters: structural_parameters(LanguageId::TypeScript, node, source),
        return_type: return_type(LanguageId::TypeScript, node, source),
        bases: base_types(node, source),
    })
}
