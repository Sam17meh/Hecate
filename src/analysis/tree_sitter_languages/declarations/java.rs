use super::*;

pub(super) fn details(node: Node<'_>, source: &str) -> LanguageSymbolDetails {
    LanguageSymbolDetails::Java(JavaSymbolDetails {
        modifiers: node
            .child_by_field_name("modifiers")
            .map(|node| {
                text(node, source)
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        annotations: Vec::new(),
        parameters: structural_parameters(LanguageId::Java, node, source),
        return_type: return_type(LanguageId::Java, node, source),
        bases: base_types(node, source),
    })
}
