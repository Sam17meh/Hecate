use super::*;

pub(super) fn details(language: LanguageId, node: Node<'_>, source: &str) -> LanguageSymbolDetails {
    LanguageSymbolDetails::Other(OtherSymbolDetails {
        language: Some(language),
        modifiers: node
            .child_by_field_name("modifiers")
            .map(|node| {
                text(node, source)
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        parameters: structural_parameters(language, node, source),
        return_type: return_type(language, node, source),
        bases: base_types(node, source),
        is_exported: has_export(node),
    })
}
