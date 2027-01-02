use crate::analysis::analyzer::LanguageId;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Basic information discovered about a local repository.
#[derive(Debug, Clone)]
pub struct RepositoryInfo {
    pub root: PathBuf,
    pub is_git_repository: bool,
    pub entries: Vec<String>,
    pub project_markers: Vec<String>,
    /// Legacy source list retained for Rust analysis and discovery compatibility.
    pub source_files: Vec<String>,
    /// Legacy extension counts retained for report compatibility.
    pub language_counts: Vec<(String, usize)>,
    /// Detection-only inventory; it does not imply an analyzer exists.
    pub inventory: RepositoryInventory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileRole {
    Source,
    Test,
    Header,
    Configuration,
    Documentation,
    Build,
    Generated,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum LanguageDetection {
    Detected(LanguageId),
    Ambiguous(Vec<LanguageId>),
    /// Extension candidates whose contents could not be verified as text.
    Unverified(Vec<LanguageId>),
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectionEvidence {
    Extension(String),
    Filename(String),
    ContentMarker(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExclusionReason {
    VersionControlMetadata,
    BuildOutput,
    DependencyVendor,
    LanguageCache,
    Symlink,
    ReparsePoint,
    BinaryFile,
    UnreadableFile,
    ContentInspectionLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TraversalLimit {
    Depth,
    EntriesPerDirectory,
    FileCount,
    TotalEntries,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraversalWarning {
    pub path: String,
    pub limit: TraversalLimit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInventoryRecord {
    pub path: String,
    pub language: LanguageDetection,
    pub role: FileRole,
    pub evidence: Vec<DetectionEvidence>,
    /// Set when content inspection establishes that the file is binary.
    pub exclusion: Option<ExclusionReason>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExcludedPath {
    pub path: String,
    pub is_directory: bool,
    pub reason: ExclusionReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EcosystemId {
    Cargo,
    CMake,
    Make,
    Maven,
    Gradle,
    NodeJs,
    Npm,
    Pnpm,
    Yarn,
    Python,
    Pip,
    Poetry,
    Uv,
    GoModules,
    DotNet,
    Composer,
    Bundler,
    SwiftPackageManager,
    Dart,
    Flutter,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcosystemEvidence {
    pub ecosystem: EcosystemId,
    pub manifest_path: String,
    pub evidence: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageFileCount {
    pub language: LanguageId,
    /// Files with an unambiguous extension mapping whose inspected sample contained no NUL.
    pub files: usize,
    pub ambiguous_files: usize,
    pub unverified_files: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryInventory {
    pub files: Vec<FileInventoryRecord>,
    pub language_counts: Vec<LanguageFileCount>,
    pub ecosystems: Vec<EcosystemEvidence>,
    pub excluded_paths: Vec<ExcludedPath>,
    pub traversal_warnings: Vec<TraversalWarning>,
}

const MAX_DEPTH: usize = 64;
const MAX_FILES: usize = 50_000;
const MAX_ENTRIES_PER_DIRECTORY: usize = 20_000;
const MAX_TOTAL_ENTRIES: usize = 200_000;
const CONTENT_SAMPLE: usize = 4096;
const MAX_CONTENT_SAMPLE_BYTES: usize = 16 * 1024 * 1024;
const LEGACY_IGNORED_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".venv",
    "venv",
    "vendor",
    "dist",
    "build",
];
const IGNORED_DIRS: &[(&str, ExclusionReason)] = &[
    (".git", ExclusionReason::VersionControlMetadata),
    (".hg", ExclusionReason::VersionControlMetadata),
    (".svn", ExclusionReason::VersionControlMetadata),
    ("target", ExclusionReason::BuildOutput),
    ("build", ExclusionReason::BuildOutput),
    ("dist", ExclusionReason::BuildOutput),
    ("out", ExclusionReason::BuildOutput),
    ("bin", ExclusionReason::BuildOutput),
    ("obj", ExclusionReason::BuildOutput),
    ("coverage", ExclusionReason::BuildOutput),
    ("htmlcov", ExclusionReason::BuildOutput),
    ("node_modules", ExclusionReason::DependencyVendor),
    ("vendor", ExclusionReason::DependencyVendor),
    ("pods", ExclusionReason::DependencyVendor),
    (".venv", ExclusionReason::LanguageCache),
    ("venv", ExclusionReason::LanguageCache),
    ("__pycache__", ExclusionReason::LanguageCache),
    (".pytest_cache", ExclusionReason::LanguageCache),
    (".mypy_cache", ExclusionReason::LanguageCache),
    (".ruff_cache", ExclusionReason::LanguageCache),
    (".tox", ExclusionReason::LanguageCache),
    (".nox", ExclusionReason::LanguageCache),
    (".gradle", ExclusionReason::LanguageCache),
    (".next", ExclusionReason::LanguageCache),
    (".nuxt", ExclusionReason::LanguageCache),
    (".dart_tool", ExclusionReason::LanguageCache),
    ("deriveddata", ExclusionReason::LanguageCache),
];

#[derive(Clone, Copy)]
struct TraversalLimits {
    max_depth: usize,
    max_files: usize,
    max_entries_per_directory: usize,
    max_total_entries: usize,
}

impl Default for TraversalLimits {
    fn default() -> Self {
        Self {
            max_depth: MAX_DEPTH,
            max_files: MAX_FILES,
            max_entries_per_directory: MAX_ENTRIES_PER_DIRECTORY,
            max_total_entries: MAX_TOTAL_ENTRIES,
        }
    }
}

fn record_truncation(
    inventory: &mut RepositoryInventory,
    root: &Path,
    path: &Path,
    limit: TraversalLimit,
) {
    let path = relative(root, path);
    if !inventory
        .traversal_warnings
        .iter()
        .any(|warning| warning.path == path && warning.limit == limit)
    {
        inventory
            .traversal_warnings
            .push(TraversalWarning { path, limit });
    }
}

fn language_candidates(language: &LanguageDetection) -> Vec<LanguageId> {
    match language {
        LanguageDetection::Detected(language) => vec![*language],
        LanguageDetection::Ambiguous(languages) | LanguageDetection::Unverified(languages) => {
            languages.clone()
        }
        LanguageDetection::Unknown => Vec::new(),
    }
}

fn as_unverified(language: &LanguageDetection) -> LanguageDetection {
    LanguageDetection::Unverified(language_candidates(language))
}

fn record_unverified_candidate(
    root: &Path,
    path: &Path,
    language: &LanguageDetection,
    reason: ExclusionReason,
    inventory: &mut RepositoryInventory,
) {
    let path = relative(root, path);
    let (role, evidence) = role_for(&path, language);
    inventory.files.push(FileInventoryRecord {
        path,
        language: as_unverified(language),
        role,
        evidence,
        exclusion: Some(reason),
    });
}

fn inspect_text_candidate(
    path: &Path,
    content_budget: &mut usize,
) -> Result<Vec<u8>, ExclusionReason> {
    if *content_budget == 0 {
        return Err(ExclusionReason::ContentInspectionLimit);
    }
    let sample =
        read_sample(path, CONTENT_SAMPLE, content_budget).ok_or(ExclusionReason::UnreadableFile)?;
    if sample.contains(&0) {
        Err(ExclusionReason::BinaryFile)
    } else {
        Ok(sample)
    }
}

fn language_for_extension(extension: &str) -> LanguageDetection {
    use LanguageId::*;
    let ext = extension.to_ascii_lowercase();
    let id = match ext.as_str() {
        "rs" => Rust,
        "c" => C,
        "h" => return LanguageDetection::Ambiguous(vec![C, Cpp]),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => Cpp,
        "java" => Java,
        "py" | "pyi" => Python,
        "js" | "jsx" | "mjs" | "cjs" => JavaScript,
        "ts" | "tsx" | "mts" | "cts" => TypeScript,
        "go" => Go,
        "cs" => CSharp,
        "php" => Php,
        "rb" => Ruby,
        "kt" | "kts" => Kotlin,
        "swift" => Swift,
        "dart" => Dart,
        "sh" | "bash" | "zsh" => Shell,
        "lua" => Lua,
        "scala" => Scala,
        "r" => R,
        _ => return LanguageDetection::Unknown,
    };
    LanguageDetection::Detected(id)
}

fn legacy_language(extension: &str) -> Option<&'static str> {
    match extension.to_ascii_lowercase().as_str() {
        "rs" => Some("Rust"),
        "py" => Some("Python"),
        "js" | "jsx" => Some("JavaScript"),
        "ts" | "tsx" => Some("TypeScript"),
        "cpp" | "cc" | "cxx" | "hpp" => Some("C++"),
        "c" => Some("C"),
        "h" => Some("C/C++ Header"),
        "java" => Some("Java"),
        "go" => Some("Go"),
        "rb" => Some("Ruby"),
        "php" => Some("PHP"),
        "cs" => Some("C#"),
        "swift" => Some("Swift"),
        "kt" => Some("Kotlin"),
        "dart" => Some("Dart"),
        "html" => Some("HTML"),
        "css" => Some("CSS"),
        _ => None,
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn role_for(path: &str, language: &LanguageDetection) -> (FileRole, Vec<DetectionEvidence>) {
    let file = Path::new(path);
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let lower = name.to_ascii_lowercase();
    if [
        ".designer.cs",
        ".generated.",
        ".g.cs",
        ".g.i.cs",
        ".pb.go",
        ".gen.go",
    ]
    .iter()
    .any(|p| lower.contains(p))
    {
        return (
            FileRole::Generated,
            vec![DetectionEvidence::Filename(name.to_string())],
        );
    }
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
    let evidence = if ext.is_empty() {
        Vec::new()
    } else {
        vec![DetectionEvidence::Extension(ext.into())]
    };
    if matches!(
        lower.as_str(),
        "readme" | "readme.md" | "changelog.md" | "contributing.md" | "license" | "license.md"
    ) || ext.eq_ignore_ascii_case("md")
        || ext.eq_ignore_ascii_case("rst")
    {
        return (FileRole::Documentation, evidence);
    }
    if matches!(
        lower.as_str(),
        "makefile" | "gnumakefile" | "cmakelists.txt" | "build.rs"
    ) || ["gradle", "mk"].iter().any(|e| ext.eq_ignore_ascii_case(e))
    {
        return (FileRole::Build, evidence);
    }
    if matches!(
        lower.as_str(),
        "cargo.toml"
            | "cargo.lock"
            | "package.json"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "pyproject.toml"
            | "requirements.txt"
            | "go.mod"
            | "go.sum"
            | "pom.xml"
            | "build.gradle"
            | "build.gradle.kts"
            | "cmakelists.txt"
            | "makefile"
            | "gemfile"
            | "composer.json"
            | "pubspec.yaml"
            | "package.swift"
    ) || ["toml", "yaml", "yml", "json", "ini", "cfg"]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
    {
        return (FileRole::Configuration, evidence);
    }
    if matches!(
        language,
        LanguageDetection::Detected(LanguageId::C | LanguageId::Cpp)
            | LanguageDetection::Ambiguous(_)
            | LanguageDetection::Unverified(_)
    ) && ["h", "hpp", "hh", "hxx"]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
    {
        return (FileRole::Header, evidence);
    }
    let is_language_file = matches!(
        language,
        LanguageDetection::Detected(_)
            | LanguageDetection::Ambiguous(_)
            | LanguageDetection::Unverified(_)
    );
    if is_language_file && is_test_path(path) {
        (FileRole::Test, evidence)
    } else if is_language_file {
        (FileRole::Source, evidence)
    } else {
        (FileRole::Unknown, evidence)
    }
}

#[cfg(test)]
pub(crate) const TEST_PATHS: &[&str] = &[
    "tests/cache.rs",
    "test/cache.rs",
    "src/cache_test.rs",
    "src/test_cache.rs",
    "src/cache.test.ts",
    "src/cache.spec.ts",
    "__tests__/cache.js",
    "src/cache_test.go",
];

// Only inspect repository-relative paths. A checkout's parent may itself be named tests.
pub(crate) fn is_test_path(path: &str) -> bool {
    let mut parts = path.split(['/', '\\']);
    let lower_name = parts.next_back().unwrap_or_default().to_ascii_lowercase();
    parts.any(|c| {
        ["test", "tests", "__tests__"]
            .iter()
            .any(|n| c.eq_ignore_ascii_case(n))
    }) || lower_name.starts_with("test_")
        || lower_name.ends_with("_test.rs")
        || lower_name.ends_with("_test.go")
        || lower_name.contains(".test.")
        || lower_name.contains(".spec.")
}

fn read_sample(path: &Path, limit: usize, budget: &mut usize) -> Option<Vec<u8>> {
    let allowance = limit.min(*budget);
    if allowance == 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(allowance.min(CONTENT_SAMPLE));
    File::open(path)
        .ok()?
        .take(allowance as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    *budget -= bytes.len();
    Some(bytes)
}

fn ecosystem_evidence(
    root: &Path,
    path: &Path,
    output: &mut Vec<EcosystemEvidence>,
    content_budget: &mut usize,
) {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let lower = name.to_ascii_lowercase();
    let rel = relative(root, path);
    let mut add = |ecosystem, evidence: &str| {
        output.push(EcosystemEvidence {
            ecosystem,
            manifest_path: rel.clone(),
            evidence: evidence.into(),
        })
    };
    use EcosystemId::*;
    match lower.as_str() {
        "cargo.toml" => add(Cargo, "Cargo.toml"),
        "cmakelists.txt" => add(CMake, "CMakeLists.txt"),
        "makefile" | "gnumakefile" => add(Make, name),
        "pom.xml" => add(Maven, "pom.xml"),
        "build.gradle" | "build.gradle.kts" | "settings.gradle" | "settings.gradle.kts" => {
            add(Gradle, name)
        }
        "package.json" => add(NodeJs, "package.json manifest"),
        "package-lock.json" | "npm-shrinkwrap.json" => add(Npm, name),
        "pnpm-lock.yaml" | "pnpm-workspace.yaml" => add(Pnpm, name),
        "yarn.lock" => add(Yarn, "yarn.lock"),
        "pyproject.toml" => {
            add(Python, "pyproject.toml");
            if let Some(bytes) = read_sample(path, 256 * 1024, content_budget) {
                let sample = String::from_utf8_lossy(&bytes);
                if sample.lines().any(|l| l.trim() == "[tool.poetry]") {
                    add(Poetry, "[tool.poetry]");
                }
                if sample.lines().any(|l| l.trim() == "[tool.uv]") {
                    add(Uv, "[tool.uv]");
                }
            }
        }
        "uv.lock" => add(Uv, "uv.lock"),
        "requirements.txt" => {
            add(Python, "requirements.txt");
            add(Pip, "requirements.txt");
        }
        _ if lower.starts_with("requirements") && lower.ends_with(".txt") => {
            add(Python, name);
            add(Pip, name);
        }
        "setup.py" | "setup.cfg" => {
            add(Python, name);
            add(Pip, name);
        }
        "go.mod" => add(GoModules, "go.mod"),
        _ if lower.ends_with(".csproj")
            || lower.ends_with(".sln")
            || lower.ends_with(".fsproj") =>
        {
            add(DotNet, name)
        }
        "composer.json" | "composer.lock" => add(Composer, name),
        "gemfile" | "gemfile.lock" => add(Bundler, name),
        "package.swift" | "package.resolved" => add(SwiftPackageManager, name),
        "pubspec.yaml" => {
            add(Dart, "pubspec.yaml");
            if let Some(bytes) = read_sample(path, 128 * 1024, content_budget) {
                let sample = String::from_utf8_lossy(&bytes);
                if sample.lines().any(|l| l.trim() == "flutter:") {
                    add(Flutter, "pubspec.yaml flutter section");
                }
            }
        }
        _ => {}
    }
}

fn windows_reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(not(windows))]
    {
        let _ = metadata;
        false
    }
}

// Keep the historical Rust/discovery file inputs stable inside directories that
// are newly excluded from the richer inventory. Existing exclusions remain excluded.
fn scan_legacy_directory(
    root: &Path,
    dir: &Path,
    depth: usize,
    source_files: &mut Vec<String>,
    counts: &mut BTreeMap<String, usize>,
    visited_entries: &mut usize,
    inventory: &mut RepositoryInventory,
    limits: TraversalLimits,
    content_budget: &mut usize,
    budget_exhausted: &mut bool,
    legacy_truncated: &mut bool,
) -> io::Result<()> {
    if *budget_exhausted || *legacy_truncated {
        return Ok(());
    }
    if depth > limits.max_depth {
        record_truncation(inventory, root, dir, TraversalLimit::Depth);
        return Ok(());
    }
    if *visited_entries >= limits.max_total_entries {
        record_truncation(inventory, root, dir, TraversalLimit::TotalEntries);
        *budget_exhausted = true;
        return Ok(());
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)?.take(limits.max_entries_per_directory + 1) {
        entries.push(entry?);
    }
    if entries.len() > limits.max_entries_per_directory {
        record_truncation(inventory, root, dir, TraversalLimit::EntriesPerDirectory);
        return Ok(());
    }
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if *budget_exhausted || *legacy_truncated {
            return Ok(());
        }
        if *visited_entries >= limits.max_total_entries {
            record_truncation(inventory, root, dir, TraversalLimit::TotalEntries);
            *budget_exhausted = true;
            return Ok(());
        }
        if source_files.len() >= limits.max_files {
            record_truncation(inventory, root, dir, TraversalLimit::FileCount);
            *legacy_truncated = true;
            return Ok(());
        }
        *visited_entries += 1;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() || windows_reparse(&metadata) {
            continue;
        }
        if metadata.is_dir() {
            let name = entry.file_name();
            if LEGACY_IGNORED_DIRS
                .iter()
                .any(|ignored| name.to_string_lossy() == *ignored)
            {
                continue;
            }
            scan_legacy_directory(
                root,
                &path,
                depth + 1,
                source_files,
                counts,
                visited_entries,
                inventory,
                limits,
                content_budget,
                budget_exhausted,
                legacy_truncated,
            )?;
        } else if metadata.is_file() {
            let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
                continue;
            };
            if let Some(language) = legacy_language(extension) {
                let detection = language_for_extension(extension);
                if let Err(reason) = inspect_text_candidate(&path, content_budget) {
                    if inventory.files.len() >= limits.max_files {
                        record_truncation(inventory, root, dir, TraversalLimit::FileCount);
                        *legacy_truncated = true;
                        return Ok(());
                    }
                    record_unverified_candidate(root, &path, &detection, reason, inventory);
                    continue;
                }
                source_files.push(relative(root, &path));
                *counts.entry(language.into()).or_default() += 1;
                if source_files.len() >= limits.max_files {
                    record_truncation(inventory, root, dir, TraversalLimit::FileCount);
                    *legacy_truncated = true;
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

fn scan(
    root: &Path,
    dir: &Path,
    depth: usize,
    inventory: &mut RepositoryInventory,
    legacy: &mut Vec<String>,
    counts: &mut BTreeMap<String, usize>,
    visited_entries: &mut usize,
    budget_exhausted: &mut bool,
    content_budget: &mut usize,
    legacy_truncated: &mut bool,
    limits: TraversalLimits,
) -> io::Result<()> {
    if *budget_exhausted {
        return Ok(());
    }
    if depth > limits.max_depth {
        record_truncation(inventory, root, dir, TraversalLimit::Depth);
        return Ok(());
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)?.take(limits.max_entries_per_directory + 1) {
        entries.push(entry?);
    }
    if entries.len() > limits.max_entries_per_directory {
        record_truncation(inventory, root, dir, TraversalLimit::EntriesPerDirectory);
        return Ok(());
    }
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if *budget_exhausted {
            return Ok(());
        }
        let path = entry.path();
        if *visited_entries >= limits.max_total_entries {
            record_truncation(inventory, root, dir, TraversalLimit::TotalEntries);
            *budget_exhausted = true;
            return Ok(());
        }
        *visited_entries += 1;
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() || windows_reparse(&meta) {
            inventory.excluded_paths.push(ExcludedPath {
                path: relative(root, &path),
                is_directory: meta.is_dir(),
                reason: if windows_reparse(&meta) {
                    ExclusionReason::ReparsePoint
                } else {
                    ExclusionReason::Symlink
                },
            });
            continue;
        }
        if meta.is_dir() {
            if let Some((_, reason)) = IGNORED_DIRS
                .iter()
                .find(|(n, _)| name.eq_ignore_ascii_case(n))
            {
                inventory.excluded_paths.push(ExcludedPath {
                    path: relative(root, &path),
                    is_directory: true,
                    reason: *reason,
                });
                if !LEGACY_IGNORED_DIRS.iter().any(|ignored| name == *ignored) {
                    scan_legacy_directory(
                        root,
                        &path,
                        depth + 1,
                        legacy,
                        counts,
                        visited_entries,
                        inventory,
                        limits,
                        content_budget,
                        budget_exhausted,
                        legacy_truncated,
                    )?;
                }
                continue;
            }
            scan(
                root,
                &path,
                depth + 1,
                inventory,
                legacy,
                counts,
                visited_entries,
                budget_exhausted,
                content_budget,
                legacy_truncated,
                limits,
            )?;
        } else if meta.is_file() {
            if inventory.files.len() >= limits.max_files {
                record_truncation(inventory, root, dir, TraversalLimit::FileCount);
                *budget_exhausted = true;
                return Ok(());
            }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            let language = language_for_extension(ext);
            let relative_path = relative(root, &path);
            let (mut role, mut evidence) = role_for(&relative_path, &language);
            ecosystem_evidence(root, &path, &mut inventory.ecosystems, content_budget);
            if !matches!(language, LanguageDetection::Unknown) {
                let sample = match inspect_text_candidate(&path, content_budget) {
                    Ok(sample) => sample,
                    Err(reason) => {
                        record_unverified_candidate(root, &path, &language, reason, inventory);
                        continue;
                    }
                };
                let text = String::from_utf8_lossy(&sample).to_ascii_lowercase();
                if text.contains("code generated") && text.contains("do not edit") {
                    role = FileRole::Generated;
                    evidence.push(DetectionEvidence::ContentMarker(
                        "generated code / do not edit".into(),
                    ));
                }
            }
            if let Some(old) = legacy_language(ext) {
                if !*legacy_truncated {
                    if legacy.len() >= limits.max_files {
                        record_truncation(inventory, root, dir, TraversalLimit::FileCount);
                        *legacy_truncated = true;
                    } else {
                        legacy.push(relative_path.clone());
                        *counts.entry(old.into()).or_default() += 1;
                        if legacy.len() >= limits.max_files {
                            record_truncation(inventory, root, dir, TraversalLimit::FileCount);
                            *legacy_truncated = true;
                        }
                    }
                }
            }
            inventory.files.push(FileInventoryRecord {
                path: relative_path,
                language,
                role,
                evidence,
                exclusion: None,
            });
        }
    }
    Ok(())
}

/// Inspect a local repository with deterministic, bounded, non-following traversal.
pub fn inspect_local(path: &Path) -> io::Result<RepositoryInfo> {
    inspect_local_with_limits(path, TraversalLimits::default(), MAX_CONTENT_SAMPLE_BYTES)
}

fn inspect_local_with_limits(
    path: &Path,
    limits: TraversalLimits,
    mut content_budget: usize,
) -> io::Result<RepositoryInfo> {
    let root = path.canonicalize()?;
    let mut entries = fs::read_dir(&root)?
        .take(limits.max_entries_per_directory + 1)
        .map(|e| e.map(|v| v.file_name().to_string_lossy().into_owned()))
        .collect::<io::Result<Vec<_>>>()?;
    entries.sort();
    let is_git_repository = root.join(".git").exists();
    let known_markers = [
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "requirements.txt",
        "go.mod",
        "pom.xml",
        "build.gradle",
        "README.md",
    ];
    let project_markers = known_markers
        .iter()
        .filter(|m| root.join(m).is_file())
        .map(|m| (*m).to_string())
        .collect();
    let mut inventory = RepositoryInventory::default();
    let mut source_files = Vec::new();
    let mut legacy_counts = BTreeMap::new();
    let mut visited_entries = 0;
    entries.truncate(limits.max_entries_per_directory);
    let mut budget_exhausted = false;
    let mut legacy_truncated = false;
    scan(
        &root,
        &root,
        0,
        &mut inventory,
        &mut source_files,
        &mut legacy_counts,
        &mut visited_entries,
        &mut budget_exhausted,
        &mut content_budget,
        &mut legacy_truncated,
        limits,
    )?;
    source_files.sort();
    inventory.files.sort_by(|a, b| a.path.cmp(&b.path));
    inventory.excluded_paths.sort_by(|a, b| a.path.cmp(&b.path));
    inventory
        .traversal_warnings
        .sort_by(|a, b| (&a.path, a.limit).cmp(&(&b.path, b.limit)));
    inventory
        .ecosystems
        .sort_by(|a, b| (&a.manifest_path, a.ecosystem).cmp(&(&b.manifest_path, b.ecosystem)));
    let mut counts = BTreeMap::<LanguageId, (usize, usize, usize)>::new();
    for file in &inventory.files {
        match &file.language {
            LanguageDetection::Detected(id) if file.exclusion.is_none() => {
                counts.entry(*id).or_default().0 += 1
            }
            LanguageDetection::Detected(_) => {}
            LanguageDetection::Ambiguous(ids) if file.exclusion.is_none() => {
                for id in ids {
                    counts.entry(*id).or_default().1 += 1;
                }
            }
            LanguageDetection::Ambiguous(_) => {}
            LanguageDetection::Unverified(languages) => {
                for language in languages {
                    counts.entry(*language).or_default().2 += 1;
                }
            }
            LanguageDetection::Unknown => {}
        }
    }
    inventory.language_counts = counts
        .into_iter()
        .map(
            |(language, (files, ambiguous_files, unverified_files))| LanguageFileCount {
                language,
                files,
                ambiguous_files,
                unverified_files,
            },
        )
        .collect();
    Ok(RepositoryInfo {
        root,
        is_git_repository,
        entries,
        project_markers,
        source_files,
        language_counts: legacy_counts.into_iter().collect(),
        inventory,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "hecate_inventory_{}_{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn put(&self, path: &str, contents: &str) {
            let full = self.0.join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, contents).unwrap();
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_path_conventions_ignore_checkout_ancestors() {
        let f = Fixture::new();
        for path in TEST_PATHS
            .iter()
            .copied()
            .chain(["src/cache.rs", "src/contest.rs"])
        {
            f.put(&format!("tests/project/{path}"), "");
        }
        let info = inspect_local(&f.0.join("tests/project")).unwrap();
        for path in TEST_PATHS
            .iter()
            .copied()
            .chain(["src/cache.rs", "src/contest.rs"])
        {
            let record = info
                .inventory
                .files
                .iter()
                .find(|r| r.path == path)
                .unwrap();
            assert_eq!(
                record.role,
                if TEST_PATHS.contains(&path) {
                    FileRole::Test
                } else {
                    FileRole::Source
                },
                "{path}"
            );
        }
    }

    #[test]
    fn detects_every_catalog_extension_and_keeps_unknown_extensions() {
        let cases = [
            ("a.rs", LanguageId::Rust),
            ("a.c", LanguageId::C),
            ("a.cpp", LanguageId::Cpp),
            ("a.cc", LanguageId::Cpp),
            ("a.cxx", LanguageId::Cpp),
            ("a.hpp", LanguageId::Cpp),
            ("a.hh", LanguageId::Cpp),
            ("a.hxx", LanguageId::Cpp),
            ("a.java", LanguageId::Java),
            ("a.py", LanguageId::Python),
            ("a.pyi", LanguageId::Python),
            ("a.js", LanguageId::JavaScript),
            ("a.jsx", LanguageId::JavaScript),
            ("a.mjs", LanguageId::JavaScript),
            ("a.cjs", LanguageId::JavaScript),
            ("a.ts", LanguageId::TypeScript),
            ("a.tsx", LanguageId::TypeScript),
            ("a.mts", LanguageId::TypeScript),
            ("a.cts", LanguageId::TypeScript),
            ("a.go", LanguageId::Go),
            ("a.cs", LanguageId::CSharp),
            ("a.php", LanguageId::Php),
            ("a.rb", LanguageId::Ruby),
            ("a.kt", LanguageId::Kotlin),
            ("a.kts", LanguageId::Kotlin),
            ("a.swift", LanguageId::Swift),
            ("a.dart", LanguageId::Dart),
            ("a.sh", LanguageId::Shell),
            ("a.bash", LanguageId::Shell),
            ("a.zsh", LanguageId::Shell),
            ("a.lua", LanguageId::Lua),
            ("a.scala", LanguageId::Scala),
            ("a.r", LanguageId::R),
            ("a.R", LanguageId::R),
        ];
        for (file, id) in cases {
            assert_eq!(
                language_for_extension(Path::new(file).extension().unwrap().to_str().unwrap()),
                LanguageDetection::Detected(id),
                "{file}"
            );
        }
        assert_eq!(
            language_for_extension("h"),
            LanguageDetection::Ambiguous(vec![LanguageId::C, LanguageId::Cpp])
        );
        assert_eq!(
            language_for_extension("unknown"),
            LanguageDetection::Unknown
        );
        let fixture = Fixture::new();
        fixture.put("unknown.xyz", "data");
        let info = inspect_local(&fixture.0).unwrap();
        assert!(
            info.inventory
                .files
                .iter()
                .any(|f| f.path == "unknown.xyz" && f.language == LanguageDetection::Unknown)
        );
    }

    #[test]
    fn classifies_roles_conservatively_and_marks_generated_files() {
        let fixture = Fixture::new();
        fixture.put("src/lib.rs", "pub fn ok() {}\n");
        fixture.put("tests/readme.txt", "plain text\n");
        fixture.put("docs/guide.md", "# Guide\n");
        fixture.put("build.rs", "fn main() {}\n");
        fixture.put("src/api.h", "void run();\n");
        fixture.put("src/message.pb.go", "// generated\n");
        fixture.put("src/autogen.py", "# Code generated by tool. DO NOT EDIT.\n");
        let info = inspect_local(&fixture.0).unwrap();
        let role = |name: &str| {
            info.inventory
                .files
                .iter()
                .find(|f| f.path == name)
                .unwrap()
                .role
        };
        assert_eq!(role("src/lib.rs"), FileRole::Source);
        assert_eq!(role("tests/readme.txt"), FileRole::Unknown);
        assert_eq!(role("docs/guide.md"), FileRole::Documentation);
        assert_eq!(role("build.rs"), FileRole::Build);
        assert_eq!(role("src/api.h"), FileRole::Header);
        assert_eq!(role("src/message.pb.go"), FileRole::Generated);
        assert_eq!(role("src/autogen.py"), FileRole::Generated);
    }

    #[test]
    fn detects_nested_multi_ecosystem_manifests_and_excluded_paths() {
        let fixture = Fixture::new();
        fixture.put("Cargo.toml", "[package]\n");
        fixture.put("services/web/package.json", "{}\n");
        fixture.put("services/web/pnpm-lock.yaml", "lockfileVersion: '9'\n");
        fixture.put("services/api/pyproject.toml", "[tool.poetry]\nname='api'\n");
        fixture.put("services/api/requirements.txt", "requests\n");
        fixture.put("vendor/pkg/file.go", "package pkg\n");
        fixture.put("target/debug/generated.rs", "fn ignored() {}\n");
        fixture.put("bin/legacy.rs", "fn still_in_legacy_analysis() {}\n");
        fixture.put("generated/keep.rs", "fn retained() {}\n");
        let info = inspect_local(&fixture.0).unwrap();
        let ecosystems: Vec<_> = info
            .inventory
            .ecosystems
            .iter()
            .map(|e| (e.ecosystem, e.manifest_path.as_str()))
            .collect();
        assert!(ecosystems.contains(&(EcosystemId::Cargo, "Cargo.toml")));
        assert!(ecosystems.contains(&(EcosystemId::NodeJs, "services/web/package.json")));
        assert!(ecosystems.contains(&(EcosystemId::Pnpm, "services/web/pnpm-lock.yaml")));
        assert!(ecosystems.contains(&(EcosystemId::Poetry, "services/api/pyproject.toml")));
        assert!(ecosystems.contains(&(EcosystemId::Pip, "services/api/requirements.txt")));
        assert!(
            info.inventory
                .excluded_paths
                .iter()
                .any(|p| p.path == "vendor" && p.reason == ExclusionReason::DependencyVendor)
        );
        assert!(
            info.inventory
                .excluded_paths
                .iter()
                .any(|p| p.path == "target" && p.reason == ExclusionReason::BuildOutput)
        );
        assert!(
            info.inventory
                .files
                .iter()
                .any(|f| f.path == "generated/keep.rs")
        );
        assert!(
            !info
                .inventory
                .files
                .iter()
                .any(|f| f.path.starts_with("target/"))
        );
        assert!(info.source_files.iter().any(|path| path == "bin/legacy.rs"));
        assert!(
            !info
                .inventory
                .files
                .iter()
                .any(|file| file.path == "bin/legacy.rs")
        );
    }

    #[test]
    fn recognizes_remaining_ecosystem_manifest_and_lockfile_evidence() {
        let fixture = Fixture::new();
        for path in [
            "c/CMakeLists.txt",
            "cpp/Makefile",
            "java/pom.xml",
            "gradle/build.gradle.kts",
            "js/package-lock.json",
            "js/yarn.lock",
            "python/uv.lock",
            "go/go.mod",
            "dotnet/app.csproj",
            "php/composer.json",
            "ruby/Gemfile",
            "swift/Package.swift",
        ] {
            fixture.put(path, "manifest evidence\n");
        }
        fixture.put(
            "dart/pubspec.yaml",
            "name: sample\nflutter:\n  uses-material-design: true\n",
        );
        let info = inspect_local(&fixture.0).unwrap();
        let detected: Vec<_> = info
            .inventory
            .ecosystems
            .iter()
            .map(|evidence| evidence.ecosystem)
            .collect();
        for ecosystem in [
            EcosystemId::CMake,
            EcosystemId::Make,
            EcosystemId::Maven,
            EcosystemId::Gradle,
            EcosystemId::Npm,
            EcosystemId::Yarn,
            EcosystemId::Uv,
            EcosystemId::GoModules,
            EcosystemId::DotNet,
            EcosystemId::Composer,
            EcosystemId::Bundler,
            EcosystemId::SwiftPackageManager,
            EcosystemId::Dart,
            EcosystemId::Flutter,
        ] {
            assert!(detected.contains(&ecosystem), "{ecosystem:?}");
        }
    }

    #[test]
    fn ordering_is_deterministic_and_legacy_rust_inputs_are_unchanged() {
        let fixture = Fixture::new();
        fixture.put("z.rs", "fn z() {}\n");
        fixture.put("a.rs", "fn a() {}\n");
        fixture.put("new.mts", "export {};\n");
        fixture.put("header.h", "int x;\n");
        let first = inspect_local(&fixture.0).unwrap();
        let second = inspect_local(&fixture.0).unwrap();
        assert_eq!(first.source_files, vec!["a.rs", "header.h", "z.rs"]);
        assert_eq!(first.source_files, second.source_files);
        assert_eq!(
            first
                .inventory
                .files
                .iter()
                .map(|f| &f.path)
                .collect::<Vec<_>>(),
            second
                .inventory
                .files
                .iter()
                .map(|f| &f.path)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            first.inventory.language_counts,
            second.inventory.language_counts
        );
        assert_eq!(
            first.inventory.traversal_warnings,
            second.inventory.traversal_warnings
        );
        assert_eq!(
            first
                .inventory
                .language_counts
                .iter()
                .find(|c| c.language == LanguageId::Rust)
                .unwrap()
                .files,
            2
        );

        let limited_fixture = Fixture::new();
        limited_fixture.put("a.rs", "fn a() {}\n");
        limited_fixture.put("b.rs", "fn b() {}\n");
        let limits = TraversalLimits {
            max_entries_per_directory: 1,
            ..TraversalLimits::default()
        };
        let limited_first =
            inspect_local_with_limits(&limited_fixture.0, limits, MAX_CONTENT_SAMPLE_BYTES)
                .unwrap();
        let limited_second =
            inspect_local_with_limits(&limited_fixture.0, limits, MAX_CONTENT_SAMPLE_BYTES)
                .unwrap();
        assert_eq!(
            limited_first.inventory.traversal_warnings,
            limited_second.inventory.traversal_warnings
        );
        assert_eq!(limited_first.inventory.traversal_warnings.len(), 1);
        assert_eq!(
            limited_first.inventory.traversal_warnings[0].limit,
            TraversalLimit::EntriesPerDirectory
        );
    }

    #[test]
    fn content_budget_exhaustion_keeps_binary_candidates_out_of_rust_inputs() {
        let fixture = Fixture::new();
        let source = fixture.0.join("src/main.rs");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, b"fn main() {}\0binary-tail").unwrap();
        fixture.put("bin/legacy.rs", "fn legacy_candidate() {}\n");

        let info = inspect_local_with_limits(&fixture.0, TraversalLimits::default(), 0).unwrap();

        assert!(info.source_files.is_empty());
        let unverified: Vec<_> = info
            .inventory
            .files
            .iter()
            .filter(|file| file.exclusion == Some(ExclusionReason::ContentInspectionLimit))
            .collect();
        assert_eq!(unverified.len(), 2);
        assert!(unverified.iter().all(|file| {
            file.language == LanguageDetection::Unverified(vec![LanguageId::Rust])
        }));
        let rust_count = info
            .inventory
            .language_counts
            .iter()
            .find(|count| count.language == LanguageId::Rust)
            .unwrap();
        assert_eq!(rust_count.files, 0);
        assert_eq!(rust_count.unverified_files, 2);
    }

    #[test]
    fn legacy_traversal_reports_depth_entry_file_and_total_limits() {
        let cases = [
            (
                TraversalLimit::Depth,
                "nested/deeper.rs",
                TraversalLimits {
                    max_depth: 0,
                    ..TraversalLimits::default()
                },
                false,
            ),
            (
                TraversalLimit::EntriesPerDirectory,
                "a.rs",
                TraversalLimits {
                    max_entries_per_directory: 1,
                    ..TraversalLimits::default()
                },
                true,
            ),
            (
                TraversalLimit::FileCount,
                "a.rs",
                TraversalLimits {
                    max_files: 0,
                    ..TraversalLimits::default()
                },
                false,
            ),
            (
                TraversalLimit::TotalEntries,
                "a.rs",
                TraversalLimits {
                    max_total_entries: 0,
                    ..TraversalLimits::default()
                },
                false,
            ),
        ];

        for (limit, path, limits, add_second_entry) in cases {
            let fixture = Fixture::new();
            fixture.put(path, "fn candidate() {}\n");
            if add_second_entry {
                fixture.put("b.rs", "fn another() {}\n");
            }
            let mut inventory = RepositoryInventory::default();
            let mut source_files = Vec::new();
            let mut counts = BTreeMap::new();
            let mut visited = 0;
            let mut content_budget = MAX_CONTENT_SAMPLE_BYTES;
            let mut budget_exhausted = false;
            let mut legacy_truncated = false;
            scan_legacy_directory(
                &fixture.0,
                &fixture.0,
                0,
                &mut source_files,
                &mut counts,
                &mut visited,
                &mut inventory,
                limits,
                &mut content_budget,
                &mut budget_exhausted,
                &mut legacy_truncated,
            )
            .unwrap();
            assert!(
                inventory
                    .traversal_warnings
                    .iter()
                    .any(|warning| warning.limit == limit),
                "missing {limit:?} truncation report"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_symlinks() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::new();
        let outside = Fixture::new();
        outside.put("secret.rs", "fn hidden() {}\n");
        symlink(&outside.0, fixture.0.join("linked")).unwrap();
        let info = inspect_local(&fixture.0).unwrap();
        assert!(
            info.inventory
                .excluded_paths
                .iter()
                .any(|p| p.path == "linked" && p.reason == ExclusionReason::Symlink)
        );
        assert!(info.inventory.files.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn does_not_follow_windows_reparse_point_links_when_creation_is_available() {
        use std::os::windows::fs::symlink_dir;
        let fixture = Fixture::new();
        let outside = Fixture::new();
        outside.put("secret.rs", "fn hidden() {}\n");
        let link = fixture.0.join("linked");
        if let Err(e) = symlink_dir(&outside.0, &link) {
            if e.raw_os_error() == Some(1314) {
                panic!("Directory symlink requires Developer Mode or symlink privilege: {e}");
            }
            panic!("Failed to create directory symlink: {e}");
        }
        let info = inspect_local(&fixture.0).unwrap();
        assert!(
            info.inventory
                .excluded_paths
                .iter()
                .any(|p| p.path == "linked" && p.reason == ExclusionReason::ReparsePoint)
        );
        assert!(info.inventory.files.is_empty());
    }
}
