use super::*;

pub(super) fn c(node: Node<'_>, source: &str) -> LanguageSymbolDetails {
    LanguageSymbolDetails::C(CSymbolDetails {
        linkage: None,
        parameters: structural_parameters(LanguageId::C, node, source),
        return_type: return_type(LanguageId::C, node, source),
    })
}

pub(super) fn cpp(node: Node<'_>, source: &str, parent_name: &str) -> LanguageSymbolDetails {
    LanguageSymbolDetails::Cpp(CppSymbolDetails {
        namespace_path: parent_name
            .split("::")
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect(),
        template_parameters: Vec::new(),
        overload_signature: Some(text(node, source).trim().to_owned()),
        parameters: structural_parameters(LanguageId::Cpp, node, source),
        return_type: return_type(LanguageId::Cpp, node, source),
        bases: base_types(node, source),
    })
}
