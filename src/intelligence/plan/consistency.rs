//! Opt-in comparisons with immutable original-pass observations, not verified Git contents.
use super::intent::{BoundChangeIntent, IntentOperation, StatedEdit};
use super::*;
use crate::analysis::analyzer::{CapabilityStatus, capabilities_for};
use crate::analysis::structural::{
    ImportKind, LanguageImportDetails, LanguageRelationshipDetails, RelationshipKind,
    StructuralAnalysis,
};
use std::collections::BTreeMap;

const MAX_PATHS: usize = 64;
const MAX_FACTS: usize = 256;
const MAX_ENDPOINTS: usize = 256;
const MAX_TARGETS: usize = 16;
const MAX_CONTEXT_BYTES: usize = 2 * 1024 * 1024;
const MAX_CHECKS: usize = 32;
const FACTS_PER_CHECK: usize = 5;

fn path_valid(path: &str) -> Result<(), &'static str> {
    check_field(path)?;
    StatedEdit {
        path: path.into(),
        operation: IntentOperation::Modify,
        description: None,
    }
    .validate()
}

/// Source is exactly the accepted edit's path. Targets are comparison context, not edits.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RelationshipCheck {
    pub edit: StatedEdit,
    pub kind: RelationshipKind,
    pub target_path: String,
}
impl RelationshipCheck {
    pub(super) fn finding_subject(&self, binding: &OriginalPlanBinding) -> String {
        check_subject(
            b"hecate:relationship-check:v1",
            [
                self.edit.identity(binding),
                format!("{:?}", self.kind),
                self.target_path.clone(),
            ],
        )
    }

    fn validate(&self) -> Result<(), &'static str> {
        self.edit.validate()?;
        path_valid(&self.target_path)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Endpoint {
    id: StructuralId,
    path: String,
    language: LanguageId,
    range: Option<SourceRange>,
    parse_status: Option<ParseStatus>,
    import_resolution: Option<RelationshipResolution>,
}

/// Retained analyzer classification; it does not establish target correctness.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RelationshipResolution {
    Resolved,
    StandardLibrary,
    DeclaredDependency,
    ExternalCandidate,
    Unresolved,
    Ambiguous,
}

/// Preserve the original typed relationship discriminator, including unresolved module names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RelationshipDetail {
    RustContainment(String),
    RustModule {
        conventional: bool,
        name: String,
        context: Vec<String>,
    },
    RustImport {
        form: Option<RustImportForm>,
        context: Vec<String>,
    },
    PythonContainment(String),
    PythonImport,
}

/// The leading path qualifier in one Rust `use` declaration. Aliases and globs
/// are outside this comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RustImportForm {
    Crate,
    SelfModule,
    ParentModule,
    Bare,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RustModuleLayout {
    SiblingFile,
    ModuleDirectory,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LocalPattern {
    RustSiblingModuleLayout {
        module_context: Vec<String>,
        module_name: String,
        proposed_path: String,
    },
    RustImportForm {
        module_context: Vec<String>,
        proposed: RustImportForm,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalPatternCheck {
    pub edit: StatedEdit,
    pub pattern: LocalPattern,
}

impl LocalPatternCheck {
    pub(super) fn finding_subject(&self, binding: &OriginalPlanBinding) -> String {
        check_subject(
            b"hecate:local-pattern-check:v1",
            [self.edit.identity(binding), format!("{:?}", self.pattern)],
        )
    }

    fn validate(&self) -> Result<(), &'static str> {
        self.edit.validate()?;
        let context = match &self.pattern {
            LocalPattern::RustSiblingModuleLayout {
                module_context,
                module_name,
                proposed_path,
            } => {
                path_valid(proposed_path)?;
                if module_name.is_empty()
                    || module_name.contains(['/', '\\'])
                    || check_field(module_name).is_err()
                {
                    return Err("invalid module name");
                }
                module_context
            }
            LocalPattern::RustImportForm { module_context, .. } => module_context,
        };
        if context.len() > 64 || context.iter().any(|s| check_field(s).is_err()) {
            return Err("invalid local pattern context");
        }
        Ok(())
    }
}

// Keep the producer's length-delimited encoding identical at admission.
fn check_subject(domain: &[u8], parts: impl IntoIterator<Item = String>) -> String {
    let mut hash = Sha256::new();
    hash.update(domain);
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

fn import_form(spelling: &str) -> Option<RustImportForm> {
    let head = spelling.split("::").next()?.trim();
    match head {
        "crate" => Some(RustImportForm::Crate),
        "self" => Some(RustImportForm::SelfModule),
        "super" => Some(RustImportForm::ParentModule),
        _ if head.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && head.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>
        {
            Some(RustImportForm::Bare)
        }
        _ => None,
    }
}

fn import_detail(a: &StructuralAnalysis, source: &Endpoint) -> Option<RelationshipDetail> {
    let first = a.imports.iter().find(|i| i.id == source.id)?;
    let LanguageImportDetails::Rust(owner) = &first.details else {
        return None;
    };
    let context = &owner.module_context;
    if context.len() > 64 || context.iter().any(|part| check_field(part).is_err()) {
        return None;
    }
    let mut form = import_form(&first.spelling);
    if path_valid(&owner.crate_root).is_err() {
        form = None;
    }
    for i in a.imports.iter().filter(|i| i.file == source.path) {
        let LanguageImportDetails::Rust(details) = &i.details else {
            return None;
        };
        if details.module_context != *context {
            if i.id == source.id {
                return None;
            }
            continue;
        }
        if i.parent_scope.is_none()
            || i.parent_scope != first.parent_scope
            || details.crate_root != owner.crate_root
            || i.language != LanguageId::Rust
            || i.kind != ImportKind::Use
        {
            form = None;
        }
        if i.id == source.id
            && (details.alias.is_some()
                || details.is_glob
                || i.spelling != first.spelling
                || i.range.start_line == 0)
        {
            form = None;
        }
    }
    Some(RelationshipDetail::RustImport {
        form,
        context: context.clone(),
    })
}

fn module_layout(
    source: &str,
    context: &[String],
    name: &str,
    target: &str,
) -> Option<RustModuleLayout> {
    let (parent, filename) = source.rsplit_once('/').unwrap_or(("", source));
    let stem = filename.strip_suffix(".rs")?;
    let mut root = if parent.is_empty() {
        String::new()
    } else {
        format!("{parent}/")
    };
    if !matches!(stem, "lib" | "main" | "mod") {
        root.push_str(stem);
        root.push('/');
    }
    for part in context {
        root.push_str(part);
        root.push('/');
    }
    if target == format!("{root}{name}.rs") {
        Some(RustModuleLayout::SiblingFile)
    } else if target == format!("{root}{name}/mod.rs") {
        Some(RustModuleLayout::ModuleDirectory)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LocalPatternOutcome {
    Unavailable,
    InsufficientExamples,
    ConflictingExamples,
    MatchesLocalExamples,
    DiffersFromLocalExamples,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LocalPatternObservation {
    Check(LocalPatternCheck),
    Comparison {
        check: LocalPatternCheck,
        outcome: LocalPatternOutcome,
        examples: usize,
        omitted: usize,
    },
    Fact(RelationshipFact),
}

impl LocalPatternObservation {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Check(c) => c.validate(),
            Self::Comparison {
                check,
                examples,
                omitted,
                ..
            } => {
                check.validate()?;
                if *examples > MAX_FACTS || *omitted > *examples {
                    return Err("invalid local pattern bounds");
                }
                Ok(())
            }
            Self::Fact(f) => f.validate(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RelationshipFact {
    source: Endpoint,
    kind: RelationshipKind,
    target: Option<Endpoint>,
    candidates: Vec<Endpoint>,
    target_path: Option<String>,
    detail: RelationshipDetail,
}
impl RelationshipFact {
    fn validate(&self) -> Result<(), &'static str> {
        if self.candidates.len() > MAX_TARGETS {
            return Err("too many relationship targets");
        }
        for e in std::iter::once(&self.source)
            .chain(self.target.iter())
            .chain(&self.candidates)
        {
            path_valid(&e.path)?;
            check_field(&e.id.0)?;
        }
        if let Some(p) = &self.target_path {
            path_valid(p)?;
        }
        match &self.detail {
            RelationshipDetail::RustContainment(s) | RelationshipDetail::PythonContainment(s) => {
                check_field(s)?
            }
            RelationshipDetail::RustModule { name, context, .. } => {
                check_field(name)?;
                if context.len() > 64 {
                    return Err("module context too deep");
                }
                for part in context {
                    check_field(part)?;
                }
            }
            RelationshipDetail::RustImport { context, .. } => {
                if context.len() > 64 {
                    return Err("module context too deep");
                }
                for part in context {
                    check_field(part)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn matches(&self, check: &RelationshipCheck) -> bool {
        self.kind == check.kind
            && (self.target_path.as_ref() == Some(&check.target_path)
                || self
                    .target
                    .as_ref()
                    .is_some_and(|e| e.path == check.target_path)
                || self.candidates.iter().any(|e| e.path == check.target_path))
    }
    fn unresolved(&self) -> bool {
        self.target.is_none()
            || self.candidates.len() > 1
            || matches!(
                self.source.import_resolution,
                Some(
                    RelationshipResolution::Unresolved
                        | RelationshipResolution::Ambiguous
                        | RelationshipResolution::ExternalCandidate
                )
            )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AnalysisAvailability {
    CompleteRetainedModel,
    Incomplete,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PathCoverage {
    analysis: AnalysisAvailability,
    language_unverified: bool,
    parses: Vec<(LanguageId, ParseStatus)>,
    facts_omitted: bool,
    ambiguous_targets: bool,
    unresolved_targets: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LookupOutcome {
    ContextUnavailable,
    PathNotRetained,
    FactsOmitted,
    AnalysisUnavailable,
    /// No match in this path's complete retained model; not proof about repository contents.
    NoMatchingRelationship,
    MatchingObservations,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RelationshipObservation {
    Check(RelationshipCheck),
    Lookup {
        check: RelationshipCheck,
        coverage: Option<PathCoverage>,
        outcome: LookupOutcome,
        matching_facts: usize,
        citations_omitted: usize,
    },
    Fact(RelationshipFact),
}
impl RelationshipObservation {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Check(c) => c.validate(),
            Self::Lookup {
                check,
                coverage,
                matching_facts,
                citations_omitted,
                ..
            } => {
                check.validate()?;
                if *matching_facts > MAX_FACTS
                    || citations_omitted > matching_facts
                    || coverage
                        .as_ref()
                        .is_some_and(|c| c.parses.len() > 4 * LanguageId::ALL.len())
                {
                    return Err("invalid relationship lookup bounds");
                }
                Ok(())
            }
            Self::Fact(f) => f.validate(),
        }
    }
}

struct CapturedPath {
    coverage: PathCoverage,
    facts: Vec<RelationshipFact>,
    imports_unavailable: bool,
    glob_contexts: BTreeSet<Vec<String>>,
}
pub(super) struct ConsistencyContext {
    binding: OriginalPlanBinding,
    paths: BTreeMap<String, CapturedPath>,
    paths_omitted: bool,
    inventory_incomplete: bool,
    repository_exclusions: bool,
}

// Resolve identities against the original model only. Conflicting attribution is unavailable.
fn endpoint(a: &StructuralAnalysis, id: &StructuralId) -> Option<Endpoint> {
    let mut result = None;
    let mut conflict = false;
    let mut add = |path: &str, language, range, import_resolution| {
        if path_valid(path).is_err() || check_field(&id.0).is_err() {
            conflict = true;
            return;
        }
        let mut statuses = a
            .files
            .iter()
            .filter(|f| f.path == path && f.language == language)
            .map(|f| f.parse_status);
        let parse_status = statuses
            .next()
            .filter(|first| statuses.all(|s| s == *first));
        let e = Endpoint {
            id: id.clone(),
            path: path.into(),
            language,
            range,
            parse_status,
            import_resolution,
        };
        if result.as_ref().is_some_and(|previous| previous != &e) {
            conflict = true;
        }
        result = Some(e);
    };
    for f in a.files.iter().filter(|f| &f.id == id) {
        add(&f.path, f.language, None, None);
    }
    for s in a.scopes.iter().filter(|s| &s.id == id) {
        add(&s.file, s.language, s.range, None);
    }
    for d in a.declarations.iter().filter(|d| &d.id == id) {
        add(&d.file, d.language, Some(d.range), None);
    }
    for i in a.imports.iter().filter(|i| &i.id == id) {
        use crate::analysis::structural::ImportResolution as R;
        let resolution = match i.resolution {
            R::Resolved => RelationshipResolution::Resolved,
            R::StandardLibrary => RelationshipResolution::StandardLibrary,
            R::DeclaredDependency => RelationshipResolution::DeclaredDependency,
            R::ExternalCandidate => RelationshipResolution::ExternalCandidate,
            R::Unresolved => RelationshipResolution::Unresolved,
            R::Ambiguous => RelationshipResolution::Ambiguous,
        };
        add(&i.file, i.language, Some(i.range), Some(resolution));
    }
    if conflict { None } else { result }
}

// Follow the original resolver's selected edges back to the indexed crate root.
// A conventional child of a decoy inherits its parent's uncertain ownership.
fn conventional_owner(
    report: &DiscoveryReport,
    owner: &crate::analysis::module_index::ModuleRecord,
) -> bool {
    let mut file = &owner.file;
    let mut remaining = owner.module_path.as_slice();
    while !remaining.is_empty() {
        let mut incoming = report
            .analysis
            .dependency_graph
            .dependencies
            .iter()
            .filter(|d| &d.target == file);
        let Some(edge) = incoming.next() else {
            return false;
        };
        if !edge.conventional_layout
            || incoming.any(|d| {
                !d.conventional_layout
                    || d.source != edge.source
                    || d.module_context != edge.module_context
                    || d.module_name != edge.module_name
            })
        {
            return false;
        }
        let Some(parent) = remaining
            .strip_suffix(std::slice::from_ref(&edge.module_name))
            .and_then(|parts| parts.strip_suffix(edge.module_context.as_slice()))
        else {
            return false;
        };
        remaining = parent;
        file = &edge.source;
    }
    file == &owner.crate_root
}

impl ConsistencyContext {
    pub(super) fn capture(report: &DiscoveryReport, binding: &OriginalPlanBinding) -> Self {
        let a = &report.analysis.structural;
        let inventory = &report.analysis.repository.inventory;
        let mut paths = BTreeSet::new();
        let mut paths_omitted = false;
        for p in inventory
            .files
            .iter()
            .map(|f| &f.path)
            .chain(a.files.iter().map(|f| &f.path))
        {
            if path_valid(p).is_err() {
                paths_omitted = true;
                continue;
            }
            paths.insert(p.clone());
            if paths.len() > MAX_PATHS {
                paths.pop_last();
                paths_omitted = true;
            }
        }
        let unattributed = a
            .relationships
            .iter()
            .any(|r| endpoint(a, &r.source).is_none());
        let mut fact_budget = MAX_FACTS;
        let mut endpoint_budget = MAX_ENDPOINTS;
        // Reserve all path/coverage overhead before charging facts, including conservative
        // allocation overhead. The same cap also bounds the temporary selection set.
        let mut bytes = MAX_PATHS * (MAX_FIELD_BYTES + 2048);
        let mut retained = BTreeMap::new();
        for path in paths {
            let parses: BTreeSet<_> = a
                .files
                .iter()
                .filter(|f| f.path == path)
                .map(|f| (f.language, f.parse_status))
                .collect();
            // Only Rust's retained relationship model currently supports negative lookups.
            // This is not completeness of Rust semantics, macro expansion, or filesystem state.
            let rust_complete =
                parses.len() == 1 && parses.contains(&(LanguageId::Rust, ParseStatus::Complete));
            let attributed = inventory.files.iter().filter(|f| f.path == path).all(|f| {
                f.language == LanguageDetection::Detected(LanguageId::Rust) && f.exclusion.is_none()
            });
            let analysis = if rust_complete
                && attributed
                && !unattributed
                && !a
                    .diagnostics
                    .iter()
                    .any(|d| d.file == path || d.file.is_empty())
            {
                AnalysisAvailability::CompleteRetainedModel
            } else if parses.is_empty() && inventory.files.iter().any(|f| f.path == path && matches!(f.language, LanguageDetection::Detected(id) if capabilities_for(id).structural == CapabilityStatus::Unsupported)) {
                AnalysisAvailability::Unsupported
            } else {
                AnalysisAvailability::Incomplete
            };
            let mut coverage = PathCoverage {
                analysis,
                language_unverified: inventory.files.iter().any(|f| {
                    f.path == path && !matches!(f.language, LanguageDetection::Detected(_))
                }) || parses
                    .iter()
                    .map(|(l, _)| l)
                    .collect::<BTreeSet<_>>()
                    .len()
                    > 1,
                parses: parses.into_iter().collect(),
                facts_omitted: false,
                ambiguous_targets: false,
                unresolved_targets: false,
            };
            let mut owners = report
                .analysis
                .module_index
                .modules
                .iter()
                .filter(|m| m.file == path);
            let owner = owners.next();
            let mut imports_unavailable = report.analysis.imports.unsupported_groups.incomplete
                || owners.any(|m| Some(m) != owner)
                || owner.is_some_and(|m| !conventional_owner(report, m))
                || a.imports
                    .iter()
                    .filter(|i| i.file == path && i.language == LanguageId::Rust)
                    .any(|i| {
                        let LanguageImportDetails::Rust(details) = &i.details else {
                            return true;
                        };
                        owner.is_none_or(|m| m.crate_root != details.crate_root)
                            || !a.relationships.iter().any(|r| {
                                r.source == i.id && r.kind == RelationshipKind::ImportTarget
                            })
                    });
            let mut facts = BTreeSet::new();
            let mut selection_bytes = 0;
            // Once a key is omitted, later keys stay omitted even if they are smaller
            // in bytes. This keeps a canonical prefix independent of arrival order.
            let mut selection_cutoff: Option<RelationshipFact> = None;
            for r in &a.relationships {
                let Some(source) = endpoint(a, &r.source) else {
                    continue;
                };
                if source.path != path {
                    continue;
                }
                let mut candidate_ids = BTreeSet::new();
                for id in &r.target_candidates {
                    candidate_ids.insert(id);
                    if candidate_ids.len() > MAX_TARGETS {
                        break;
                    }
                }
                coverage.ambiguous_targets |= (r.target.is_none() && !candidate_ids.is_empty())
                    || candidate_ids.len() > 1
                    || source.import_resolution == Some(RelationshipResolution::Ambiguous);
                coverage.unresolved_targets |= r.target.is_none()
                    || matches!(
                        source.import_resolution,
                        Some(
                            RelationshipResolution::Unresolved
                                | RelationshipResolution::ExternalCandidate
                        )
                    );
                let valid_details = match &r.details {
                    LanguageRelationshipDetails::RustModuleDeclaration {
                        module_name,
                        module_context,
                    } => {
                        check_field(module_name).is_ok()
                            && module_context.len() <= 64
                            && module_context.iter().all(|s| check_field(s).is_ok())
                    }
                    LanguageRelationshipDetails::RustContainment { child_name }
                    | LanguageRelationshipDetails::PythonContainment { child_name } => {
                        check_field(child_name).is_ok()
                    }
                    _ => true,
                };
                if !valid_details
                    || r.target_path
                        .as_deref()
                        .is_some_and(|p| path_valid(p).is_err())
                {
                    coverage.facts_omitted = true;
                    continue;
                }
                let detail = match &r.details {
                    LanguageRelationshipDetails::RustContainment { child_name } => {
                        RelationshipDetail::RustContainment(child_name.clone())
                    }
                    LanguageRelationshipDetails::RustModuleDeclaration {
                        module_name,
                        module_context,
                    } => {
                        let mut declarations = report
                            .analysis
                            .dependency_graph
                            .dependencies
                            .iter()
                            .filter(|d| {
                                d.source == path
                                    && d.module_name == *module_name
                                    && d.module_context == *module_context
                            })
                            .peekable();
                        RelationshipDetail::RustModule {
                            conventional: declarations.peek().is_some()
                                && declarations.all(|d| {
                                    d.conventional_layout
                                        && Some(&d.target) == r.target_path.as_ref()
                                })
                                && a.files
                                    .iter()
                                    .any(|f| f.id == r.source && f.language == LanguageId::Rust)
                                && a.files.iter().any(|f| {
                                    Some(&f.id) == r.target.as_ref()
                                        && f.language == LanguageId::Rust
                                }),
                            name: module_name.clone(),
                            context: module_context.clone(),
                        }
                    }
                    LanguageRelationshipDetails::RustImport => {
                        let Some(detail) = import_detail(a, &source) else {
                            coverage.facts_omitted = true;
                            continue;
                        };
                        detail
                    }
                    LanguageRelationshipDetails::PythonContainment { child_name } => {
                        RelationshipDetail::PythonContainment(child_name.clone())
                    }
                    LanguageRelationshipDetails::PythonImport => RelationshipDetail::PythonImport,
                };
                // Omit oversized/partially attributable facts as a whole; never erase ambiguity.
                if candidate_ids.len() > MAX_TARGETS {
                    coverage.facts_omitted = true;
                    continue;
                }
                let target = r.target.as_ref().and_then(|id| endpoint(a, id));
                let candidates: Option<Vec<_>> = candidate_ids
                    .into_iter()
                    .map(|id| endpoint(a, id))
                    .collect();
                let Some(mut candidates) = candidates else {
                    coverage.facts_omitted = true;
                    continue;
                };
                if r.target.is_some() && target.is_none() {
                    coverage.facts_omitted = true;
                    continue;
                }
                candidates.sort();
                candidates.dedup();
                let fact = RelationshipFact {
                    source,
                    kind: r.kind,
                    target,
                    candidates,
                    target_path: r.target_path.clone(),
                    detail,
                };
                if fact.validate().is_err() {
                    coverage.facts_omitted = true;
                    continue;
                }
                if selection_cutoff
                    .as_ref()
                    .is_some_and(|cutoff| &fact >= cutoff)
                {
                    coverage.facts_omitted = true;
                    continue;
                }
                let charge = fact_charge(&fact);
                if facts.insert(fact) {
                    selection_bytes += charge;
                }
                while facts.len() > MAX_FACTS || selection_bytes > MAX_CONTEXT_BYTES - bytes {
                    let removed = facts.pop_last().expect("over budget selection");
                    selection_bytes -= fact_charge(&removed);
                    if selection_cutoff
                        .as_ref()
                        .is_none_or(|cutoff| &removed < cutoff)
                    {
                        selection_cutoff = Some(removed);
                    }
                    coverage.facts_omitted = true;
                }
            }
            let mut selected = Vec::new();
            for fact in facts {
                let endpoints = 1 + usize::from(fact.target.is_some()) + fact.candidates.len();
                // Charge owned payload and conservative allocation overhead before retention.
                let charge = fact_charge(&fact);
                if fact_budget == 0
                    || endpoint_budget < endpoints
                    || bytes + charge > MAX_CONTEXT_BYTES
                {
                    coverage.facts_omitted = true;
                    continue;
                }
                fact_budget -= 1;
                endpoint_budget -= endpoints;
                bytes += charge;
                selected.push(fact);
            }
            // Charge distinct unsupported contexts as a unit so input order cannot
            // decide which contexts survive an overflow.
            let mut glob_contexts = BTreeSet::new();
            let mut glob_bytes = 0;
            for glob in report
                .analysis
                .imports
                .unsupported_groups
                .records
                .iter()
                .filter(|g| g.source == path)
            {
                let context = &glob.module_context;
                if glob_contexts.contains(context) {
                    continue;
                }
                glob_bytes += 256 + context.iter().take(64).map(|s| s.len() + 96).sum::<usize>();
                if context.len() > 64
                    || context.iter().any(|part| check_field(part).is_err())
                    || glob_contexts.len() >= fact_budget
                    || bytes + glob_bytes > MAX_CONTEXT_BYTES
                {
                    imports_unavailable = true;
                    glob_contexts.clear();
                    glob_bytes = 0;
                    break;
                }
                glob_contexts.insert(context.clone());
            }
            bytes += glob_bytes;
            fact_budget -= glob_contexts.len();
            retained.insert(
                path,
                CapturedPath {
                    coverage,
                    facts: selected,
                    imports_unavailable,
                    glob_contexts,
                },
            );
        }
        Self {
            binding: binding.clone(),
            paths: retained,
            paths_omitted,
            inventory_incomplete: !inventory.traversal_warnings.is_empty(),
            repository_exclusions: !inventory.excluded_paths.is_empty(),
        }
    }
}

fn fact_charge(fact: &RelationshipFact) -> usize {
    let endpoints: usize = std::iter::once(&fact.source)
        .chain(fact.target.iter())
        .chain(&fact.candidates)
        .map(|e| std::mem::size_of::<Endpoint>() + e.id.0.len() + e.path.len() + 128)
        .sum();
    let detail = match &fact.detail {
        RelationshipDetail::RustContainment(s) | RelationshipDetail::PythonContainment(s) => {
            s.len()
        }
        RelationshipDetail::RustModule { name, context, .. } => {
            name.len()
                + context
                    .iter()
                    .map(|s| s.len() + std::mem::size_of::<String>() + 64)
                    .sum::<usize>()
        }
        RelationshipDetail::RustImport { context, .. } => context
            .iter()
            .map(|s| s.len() + std::mem::size_of::<String>() + 64)
            .sum(),
        _ => 0,
    };
    std::mem::size_of::<RelationshipFact>()
        + endpoints
        + detail
        + fact.target_path.as_ref().map_or(0, String::len)
        + 256
}

pub(crate) struct BoundConsistencyChecks<'a, 'b> {
    origin: &'a PlanInput,
    intent: &'b BoundChangeIntent<'a>,
    context: Option<&'a ConsistencyContext>,
    checks: Vec<RelationshipCheck>,
}

impl BoundConsistencyChecks<'_, '_> {
    pub(super) fn accepts(&self, intent: &BoundChangeIntent<'_>) -> bool {
        std::ptr::eq(self.intent, intent)
    }
}

impl PlanInput {
    pub(crate) fn bind_consistency_checks<'a, 'b>(
        &'a self,
        intent: &'b BoundChangeIntent<'a>,
        checks: &[RelationshipCheck],
    ) -> Result<BoundConsistencyChecks<'a, 'b>, &'static str> {
        if !std::ptr::eq(self, intent.origin()) {
            return Err("intent belongs to another plan input");
        }
        input_limitations(self)?;
        if self
            .consistency
            .as_ref()
            .is_some_and(|c| c.binding != self.binding)
        {
            return Err("relationship context binding mismatch");
        }
        if checks.len() > MAX_CHECKS {
            return Err("too many relationship checks");
        }
        for check in checks {
            check.validate()?;
            if !intent.edits().contains(&check.edit) {
                return Err("check must reference an accepted stated edit");
            }
        }
        let mut checks = checks.to_vec();
        canonicalize(&mut checks, MAX_CHECKS)?;
        Ok(BoundConsistencyChecks {
            origin: self,
            intent,
            context: self.consistency.as_ref(),
            checks,
        })
    }
}

pub(crate) fn evaluate_consistency(
    input: &PlanInput,
    intent: &BoundChangeIntent<'_>,
    bound: &BoundConsistencyChecks<'_, '_>,
) -> Result<IntelligenceReport, &'static str> {
    if !std::ptr::eq(input, bound.origin)
        || !bound.accepts(intent)
        || !std::ptr::eq(input, intent.origin())
    {
        return Err("consistency checks belong to another input or intent");
    }
    match (&input.consistency, bound.context) {
        (Some(a), Some(b)) if std::ptr::eq(a, b) && a.binding == input.binding => {}
        (None, None) => {}
        _ => return Err("relationship context substitution"),
    }
    let mut limitations = input_limitations(input)?;
    if bound.context.is_some_and(|c| c.paths_omitted) {
        limitations.insert(Uncertainty::CoverageDetailsOmitted);
    }
    if bound.context.is_some_and(|c| c.inventory_incomplete) {
        limitations.insert(Uncertainty::InventoryIncomplete);
    }
    if bound.context.is_some_and(|c| c.repository_exclusions) {
        limitations.insert(Uncertainty::RepositoryExclusions);
    }
    let binding = &input.binding;
    let identify = |observation| {
        EvidenceRecord::identify(
            &binding.subject,
            Observation::RelationshipReview {
                plan_sha256: binding.digest,
                observation,
            },
        )
    };
    let mut evidence = BTreeSet::new();
    let mut findings = Vec::new();
    let mut recommendations = Vec::new();
    for check in &bound.checks {
        let captured = bound.context.and_then(|c| c.paths.get(&check.edit.path));
        let matches: Vec<_> = captured
            .into_iter()
            .flat_map(|p| &p.facts)
            .filter(|f| f.matches(check))
            .collect();
        let outcome = if !matches.is_empty() {
            LookupOutcome::MatchingObservations
        } else {
            match (bound.context, captured) {
                (None, _) => LookupOutcome::ContextUnavailable,
                (_, None) => LookupOutcome::PathNotRetained,
                (_, Some(p)) if p.coverage.facts_omitted => LookupOutcome::FactsOmitted,
                (_, Some(p))
                    if p.coverage.analysis != AnalysisAvailability::CompleteRetainedModel
                        || p.facts
                            .iter()
                            .any(|f| f.kind == check.kind && f.unresolved()) =>
                {
                    LookupOutcome::AnalysisUnavailable
                }
                _ => LookupOutcome::NoMatchingRelationship,
            }
        };
        let omitted = matches.len().saturating_sub(FACTS_PER_CHECK);
        let mut citations = vec![
            EvidenceRecord::identify(
                &binding.subject,
                Observation::StatedEdit {
                    plan_sha256: binding.digest,
                    edit: check.edit.clone(),
                },
            )?,
            identify(RelationshipObservation::Check(check.clone()))?,
            identify(RelationshipObservation::Lookup {
                check: check.clone(),
                coverage: captured.map(|p| p.coverage.clone()),
                outcome,
                matching_facts: matches.len(),
                citations_omitted: omitted,
            })?,
        ];
        for fact in matches.iter().take(FACTS_PER_CHECK) {
            citations.push(identify(RelationshipObservation::Fact((*fact).clone()))?);
        }
        let mut uncertainties = BTreeSet::from([
            Uncertainty::Evidence(EvidenceUncertainty::CausalityUnverified),
            Uncertainty::Evidence(EvidenceUncertainty::StructuralCapabilityPartial),
        ]);
        match captured {
            None => {
                uncertainties.insert(Uncertainty::PathScopeUnavailable);
            }
            Some(p) => {
                if p.coverage.language_unverified {
                    uncertainties.insert(Uncertainty::LanguageUnverified);
                }
                if p.coverage.facts_omitted {
                    uncertainties.insert(Uncertainty::CoverageDetailsOmitted);
                }
                if p.coverage.analysis == AnalysisAvailability::Unsupported {
                    uncertainties.insert(Uncertainty::Evidence(
                        EvidenceUncertainty::UnsupportedLanguage,
                    ));
                }
                if p.coverage.analysis == AnalysisAvailability::Incomplete {
                    uncertainties.insert(Uncertainty::PathScopeUnavailable);
                }
                if p.coverage.ambiguous_targets {
                    uncertainties.insert(Uncertainty::Evidence(
                        EvidenceUncertainty::AmbiguousCandidates,
                    ));
                }
                if p.coverage.unresolved_targets {
                    uncertainties.insert(Uncertainty::Evidence(
                        EvidenceUncertainty::UnresolvedRelationship,
                    ));
                }
                for (_, status) in &p.coverage.parses {
                    let uncertainty = match status {
                        ParseStatus::Partial => Some(EvidenceUncertainty::PartialParse),
                        ParseStatus::Failed => Some(EvidenceUncertainty::ParseFailed),
                        ParseStatus::NotParsed => Some(EvidenceUncertainty::NotParsed),
                        ParseStatus::Complete => None,
                    };
                    if let Some(u) = uncertainty {
                        uncertainties.insert(Uncertainty::Evidence(u));
                    }
                }
            }
        }
        if matches
            .iter()
            .any(|f| f.candidates.len() > 1 || (f.target.is_none() && !f.candidates.is_empty()))
        {
            uncertainties.insert(Uncertainty::Evidence(
                EvidenceUncertainty::AmbiguousCandidates,
            ));
        }
        if matches
            .iter()
            .flat_map(|f| f.target.iter().chain(&f.candidates))
            .any(|e| e.parse_status != Some(ParseStatus::Complete))
        {
            uncertainties.insert(Uncertainty::Evidence(
                EvidenceUncertainty::TargetAnalysisUnavailable,
            ));
        }
        if captured.is_some_and(|p| {
            p.facts
                .iter()
                .any(|f| f.kind == check.kind && f.unresolved())
        }) {
            uncertainties.insert(Uncertainty::Evidence(
                EvidenceUncertainty::UnresolvedRelationship,
            ));
        }
        if omitted > 0 {
            uncertainties.insert(Uncertainty::ReportOutputTruncated);
            limitations.insert(Uncertainty::ReportOutputTruncated);
        }
        let id = FindingId {
            claim: Claim::RelationshipComparison,
            subject: check.finding_subject(binding),
        };
        recommendations.push(Recommendation {
            action: ReviewAction::InspectReferencedLocation,
            findings: vec![id.clone()],
        });
        findings.push(ContributionFinding {
            id,
            support: if matches!(
                outcome,
                LookupOutcome::MatchingObservations | LookupOutcome::NoMatchingRelationship
            ) {
                ClaimSupport::DirectObservation
            } else {
                ClaimSupport::Insufficient
            },
            impact: Impact::Unassessed,
            uncertainties: uncertainties.into_iter().collect(),
            evidence: citations.clone(),
        });
        evidence.extend(citations);
    }
    IntelligenceReport::new(
        Layer::Plan,
        binding.subject.clone(),
        evidence.into_iter().collect(),
        findings,
        recommendations,
        limitations.into_iter().collect(),
    )
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PatternValue {
    Module(RustModuleLayout),
    Import(RustImportForm),
}

pub(crate) struct BoundLocalPatternChecks<'a, 'b> {
    origin: &'a PlanInput,
    intent: &'b BoundChangeIntent<'a>,
    context: Option<&'a ConsistencyContext>,
    checks: Vec<LocalPatternCheck>,
}

impl BoundLocalPatternChecks<'_, '_> {
    pub(super) fn accepts(&self, intent: &BoundChangeIntent<'_>) -> bool {
        std::ptr::eq(self.intent, intent)
    }
}

impl PlanInput {
    pub(crate) fn bind_local_pattern_checks<'a, 'b>(
        &'a self,
        intent: &'b BoundChangeIntent<'a>,
        checks: &[LocalPatternCheck],
    ) -> Result<BoundLocalPatternChecks<'a, 'b>, &'static str> {
        if !std::ptr::eq(self, intent.origin()) {
            return Err("intent belongs to another plan input");
        }
        input_limitations(self)?;
        if self
            .consistency
            .as_ref()
            .is_some_and(|c| c.binding != self.binding)
        {
            return Err("local pattern context binding mismatch");
        }
        if checks.len() > MAX_CHECKS {
            return Err("too many local pattern checks");
        }
        for check in checks {
            check.validate()?;
            if !intent.edits().contains(&check.edit) {
                return Err("check must reference an accepted stated edit");
            }
        }
        let mut checks = checks.to_vec();
        canonicalize(&mut checks, MAX_CHECKS)?;
        Ok(BoundLocalPatternChecks {
            origin: self,
            intent,
            context: self.consistency.as_ref(),
            checks,
        })
    }
}

pub(crate) fn evaluate_local_patterns(
    input: &PlanInput,
    intent: &BoundChangeIntent<'_>,
    bound: &BoundLocalPatternChecks<'_, '_>,
) -> Result<IntelligenceReport, &'static str> {
    if !std::ptr::eq(input, bound.origin)
        || !bound.accepts(intent)
        || !std::ptr::eq(input, intent.origin())
    {
        return Err("local pattern checks belong to another input or intent");
    }
    match (&input.consistency, bound.context) {
        (Some(a), Some(b)) if std::ptr::eq(a, b) && a.binding == input.binding => {}
        (None, None) => {}
        _ => return Err("local pattern context substitution"),
    }
    let mut limitations = input_limitations(input)?;
    let context = bound.context;
    if context.is_some_and(|c| c.paths_omitted) {
        limitations.insert(Uncertainty::CoverageDetailsOmitted);
    }
    if context.is_some_and(|c| c.inventory_incomplete) {
        limitations.insert(Uncertainty::InventoryIncomplete);
    }
    if context.is_some_and(|c| c.repository_exclusions) {
        limitations.insert(Uncertainty::RepositoryExclusions);
    }
    let binding = &input.binding;
    let identify = |observation| {
        EvidenceRecord::identify(
            &binding.subject,
            Observation::LocalPatternReview {
                plan_sha256: binding.digest,
                observation,
            },
        )
    };
    let mut evidence = BTreeSet::new();
    let mut findings = Vec::new();
    let mut recommendations = Vec::new();
    for check in &bound.checks {
        let captured = context.and_then(|c| c.paths.get(&check.edit.path));
        let mut available = captured.is_some_and(|p| {
            p.coverage.analysis == AnalysisAvailability::CompleteRetainedModel
                && !p.coverage.facts_omitted
                && !p.coverage.language_unverified
                && match &check.pattern {
                    LocalPattern::RustImportForm { module_context, .. } => {
                        !p.imports_unavailable && !p.glob_contexts.contains(module_context)
                    }
                    LocalPattern::RustSiblingModuleLayout { .. } => true,
                }
        });
        available &= context.is_some_and(|c| !c.inventory_incomplete && !c.repository_exclusions);
        let proposed = match &check.pattern {
            LocalPattern::RustSiblingModuleLayout {
                module_context,
                module_name,
                proposed_path,
            } => module_layout(&check.edit.path, module_context, module_name, proposed_path)
                .map(PatternValue::Module),
            LocalPattern::RustImportForm { proposed, .. } => Some(PatternValue::Import(*proposed)),
        };
        available &= proposed.is_some();
        let mut examples: BTreeMap<String, (PatternValue, &RelationshipFact)> = BTreeMap::new();
        if let Some(path) = captured {
            for fact in &path.facts {
                if matches!(&check.pattern, LocalPattern::RustSiblingModuleLayout { .. })
                    && fact.kind == RelationshipKind::ModuleDependency
                    && !matches!(fact.detail, RelationshipDetail::RustModule { .. })
                    || matches!(&check.pattern, LocalPattern::RustImportForm { .. })
                        && fact.kind == RelationshipKind::ImportTarget
                        && !matches!(fact.detail, RelationshipDetail::RustImport { .. })
                {
                    available = false;
                }
                let projected = match (&check.pattern, &fact.detail) {
                    (
                        LocalPattern::RustSiblingModuleLayout { module_context, .. },
                        RelationshipDetail::RustModule {
                            name,
                            context,
                            conventional,
                        },
                    ) if fact.kind == RelationshipKind::ModuleDependency
                        && context == module_context =>
                    {
                        let value = fact
                            .target
                            .as_ref()
                            .filter(|e| {
                                *conventional
                                    && fact.candidates.iter().all(|c| c == *e)
                                    && e.parse_status == Some(ParseStatus::Complete)
                                    && fact.target_path.as_deref() == Some(e.path.as_str())
                            })
                            .and_then(|_| fact.target_path.as_deref())
                            .and_then(|p| module_layout(&check.edit.path, context, name, p))
                            .map(PatternValue::Module);
                        Some((name.clone(), value))
                    }
                    (
                        LocalPattern::RustImportForm { module_context, .. },
                        RelationshipDetail::RustImport { form, context },
                    ) if fact.kind == RelationshipKind::ImportTarget
                        && context == module_context =>
                    {
                        // shortcut: line-only ranges can merge separate declarations on one line; use byte-precise declaration ranges when available.
                        let key = fact.source.range.map(|r| r.start_line.to_string());
                        Some((key.unwrap_or_default(), form.map(PatternValue::Import)))
                    }
                    _ => None,
                };
                if let Some((key, value)) = projected {
                    if key.is_empty() || value.is_none() {
                        available = false;
                        continue;
                    }
                    let value = value.expect("checked above");
                    if examples.get(&key).is_some_and(|(prior, _)| *prior != value) {
                        available = false;
                    }
                    examples.entry(key).or_insert((value, fact));
                }
            }
        }
        let distinct: BTreeSet<_> = examples.values().map(|(v, _)| *v).collect();
        let outcome = if !available {
            LocalPatternOutcome::Unavailable
        } else if distinct.len() > 1 {
            LocalPatternOutcome::ConflictingExamples
        } else if examples.len() < 2 {
            LocalPatternOutcome::InsufficientExamples
        } else if distinct.contains(&proposed.expect("available proposal")) {
            LocalPatternOutcome::MatchesLocalExamples
        } else {
            LocalPatternOutcome::DiffersFromLocalExamples
        };
        let omitted = examples.len().saturating_sub(FACTS_PER_CHECK);
        let mut citations = vec![
            EvidenceRecord::identify(
                &binding.subject,
                Observation::StatedEdit {
                    plan_sha256: binding.digest,
                    edit: check.edit.clone(),
                },
            )?,
            identify(LocalPatternObservation::Check(check.clone()))?,
            identify(LocalPatternObservation::Comparison {
                check: check.clone(),
                outcome,
                examples: examples.len(),
                omitted,
            })?,
        ];
        let mut witnesses: Vec<_> = examples.values().take(FACTS_PER_CHECK).collect();
        if outcome == LocalPatternOutcome::ConflictingExamples {
            let first = witnesses[0].0;
            if witnesses.iter().all(|w| w.0 == first) {
                witnesses[FACTS_PER_CHECK - 1] = examples.values().find(|w| w.0 != first).unwrap();
            }
        }
        for (_, fact) in witnesses {
            citations.push(identify(LocalPatternObservation::Fact((*fact).clone()))?);
        }
        let mut uncertainties = BTreeSet::from([
            Uncertainty::Evidence(EvidenceUncertainty::CausalityUnverified),
            Uncertainty::Evidence(EvidenceUncertainty::StructuralCapabilityPartial),
        ]);
        if matches!(outcome, LocalPatternOutcome::Unavailable)
            && captured
                .is_none_or(|p| p.coverage.analysis != AnalysisAvailability::CompleteRetainedModel)
        {
            uncertainties.insert(Uncertainty::PathScopeUnavailable);
        }
        if captured.is_some_and(|p| p.coverage.facts_omitted)
            || context.is_some_and(|c| c.paths_omitted)
        {
            uncertainties.insert(Uncertainty::CoverageDetailsOmitted);
        }
        if omitted > 0 {
            uncertainties.insert(Uncertainty::ReportOutputTruncated);
            limitations.insert(Uncertainty::ReportOutputTruncated);
        }
        let id = FindingId {
            claim: Claim::LocalPatternComparison,
            subject: check.finding_subject(binding),
        };
        recommendations.push(Recommendation {
            action: ReviewAction::InspectReferencedLocation,
            findings: vec![id.clone()],
        });
        findings.push(ContributionFinding {
            id,
            support: if matches!(
                outcome,
                LocalPatternOutcome::MatchesLocalExamples
                    | LocalPatternOutcome::DiffersFromLocalExamples
            ) {
                ClaimSupport::DirectObservation
            } else {
                ClaimSupport::Insufficient
            },
            impact: Impact::Unassessed,
            uncertainties: uncertainties.into_iter().collect(),
            evidence: citations.clone(),
        });
        evidence.extend(citations);
    }
    IntelligenceReport::new(
        Layer::Plan,
        binding.subject.clone(),
        evidence.into_iter().collect(),
        findings,
        recommendations,
        limitations.into_iter().collect(),
    )
}

#[cfg(test)]
mod tests;
