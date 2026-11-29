use super::*;
use tree_sitter::Language;

pub(super) fn grammar(language: LanguageId) -> Language {
    match language {
        LanguageId::Java => tree_sitter_java::LANGUAGE.into(),
        LanguageId::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
        LanguageId::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        LanguageId::C => tree_sitter_c::LANGUAGE.into(),
        LanguageId::Cpp => tree_sitter_cpp::LANGUAGE.into(),
        LanguageId::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
        LanguageId::Php => tree_sitter_php::LANGUAGE_PHP.into(),
        LanguageId::Ruby => tree_sitter_ruby::LANGUAGE.into(),
        LanguageId::Kotlin => tree_sitter_kt::LANGUAGE.into(),
        LanguageId::Swift => tree_sitter_swift::LANGUAGE.into(),
        LanguageId::Dart => tree_sitter_dart::LANGUAGE.into(),
        LanguageId::Shell => tree_sitter_bash::LANGUAGE.into(),
        LanguageId::Lua => tree_sitter_lua::LANGUAGE.into(),
        LanguageId::Scala => tree_sitter_scala::LANGUAGE.into(),
        LanguageId::R => tree_sitter_r::LANGUAGE.into(),
        _ => unreachable!("grammar requested for an unsupported language"),
    }
}

pub(super) fn extensions(language: LanguageId) -> &'static [&'static str] {
    match language {
        LanguageId::Java => &["java"],
        LanguageId::JavaScript => &["js", "jsx", "mjs", "cjs"],
        LanguageId::TypeScript => &["ts", "tsx", "mts", "cts"],
        LanguageId::C => &["c", "h"],
        LanguageId::Cpp => &["cc", "cpp", "cxx", "h", "hh", "hpp", "hxx"],
        LanguageId::CSharp => &["cs", "csx"],
        LanguageId::Php => &["php", "phtml", "php3", "php4", "php5", "phps"],
        LanguageId::Ruby => &["rb", "rake", "gemspec"],
        LanguageId::Kotlin => &["kt", "kts"],
        LanguageId::Swift => &["swift"],
        LanguageId::Dart => &["dart"],
        LanguageId::Shell => &["sh", "bash", "zsh"],
        LanguageId::Lua => &["lua"],
        LanguageId::Scala => &["scala", "sc"],
        LanguageId::R => &["r", "R"],
        _ => &[],
    }
}

pub(super) fn unit_kind(language: LanguageId, path: &str) -> SourceUnitKind {
    match language {
        LanguageId::Java => SourceUnitKind::JavaCompilationUnit,
        LanguageId::JavaScript => SourceUnitKind::JavaScriptModule,
        LanguageId::TypeScript if path.ends_with(".tsx") => SourceUnitKind::TsxModule,
        LanguageId::TypeScript => SourceUnitKind::TypeScriptModule,
        LanguageId::C if path.ends_with(".h") => SourceUnitKind::CHeader,
        LanguageId::C => SourceUnitKind::CTranslationUnit,
        LanguageId::Cpp
            if [".h", ".hh", ".hpp", ".hxx"]
                .iter()
                .any(|e| path.ends_with(e)) =>
        {
            SourceUnitKind::CppHeader
        }
        LanguageId::Cpp => SourceUnitKind::CppTranslationUnit,
        LanguageId::CSharp => SourceUnitKind::CSharpSourceFile,
        LanguageId::Php => SourceUnitKind::PhpSourceFile,
        LanguageId::Ruby => SourceUnitKind::RubySourceFile,
        LanguageId::Kotlin => SourceUnitKind::KotlinSourceFile,
        LanguageId::Swift => SourceUnitKind::SwiftSourceFile,
        LanguageId::Dart => SourceUnitKind::DartSourceFile,
        LanguageId::Shell => SourceUnitKind::ShellSourceFile,
        LanguageId::Lua => SourceUnitKind::LuaSourceFile,
        LanguageId::Scala => SourceUnitKind::ScalaSourceFile,
        LanguageId::R => SourceUnitKind::RSourceFile,
        _ => unreachable!(),
    }
}

pub(super) fn ambiguous_c_family_header(repository: &RepositoryInfo, path: &str) -> bool {
    repository.inventory.files.iter().any(|record| {
        record.path == path
            && matches!(
                &record.language,
                crate::inspection::LanguageDetection::Ambiguous(languages)
                    if languages.contains(&LanguageId::C) && languages.contains(&LanguageId::Cpp)
            )
    })
}

pub(super) fn id(
    tag: &str,
    language: LanguageId,
    path: &str,
    parent: &str,
    kind: &str,
    name: &str,
    start: usize,
    end: usize,
) -> StructuralId {
    StructuralId(format!(
        "{tag}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
        language.as_str(),
        path.len(),
        path,
        parent.len(),
        parent,
        kind,
        name.len(),
        name,
        start,
        end
    ))
}

pub(super) fn range(node: Node<'_>) -> SourceRange {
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

pub(super) fn text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or("")
}
