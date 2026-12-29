use crate::analysis::analyzer::{CapabilityStatus, LanguageId, capabilities_for};
use crate::analysis::architecture::ArchitectureMap;
use crate::analysis::import_resolution::ImportResolutionAnalysis;
use crate::analysis::module_index::ModuleIndex;
use crate::analysis::structural::{
    ParseStatus, SourceRange, StructuralId, StructuralImport, StructuralRelationship,
};
use crate::analysis::structural_index::StructuralIndex;
use crate::analysis::symbols::{Symbol, SymbolAnalysis};
use crate::github::GitHubIssue;
use crate::inspection::RepositoryInfo;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeMatch {
    pub file: String,
    pub symbol: Option<String>,
    pub line: Option<usize>,
    pub relevance: u8,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpportunityRanking {
    pub relevance: u8,
    pub impact: u8,
    pub confidence: u8,
    pub effort: u8,
    pub risk: u8,
    pub score: u8,
    pub rationale: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContributionOpportunity {
    pub issue: GitHubIssue,
    pub matches: Vec<CodeMatch>,
    pub ranking: OpportunityRanking,
    /// Supplemental syntax evidence. These records do not affect legacy
    /// matches or ranking. CLI reporting presents these as separate evidence.
    pub structural_evidence: Vec<StructuralEvidence>,
    /// True when evidence or candidate enumeration reached a configured bound.
    pub structural_evidence_truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StructuralEvidenceBasisKind {
    ExactPathReference,
    ExactIdentifierReference,
    FileNameTokenOverlap,
    ExplicitImport,
    ExplicitRelationship,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct StructuralEvidenceBasis {
    pub kind: StructuralEvidenceBasisKind,
    /// The literal issue text or the recorded syntax fact that supplied this
    /// evidence. This is provenance, not a causal claim.
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StructuralEvidenceAssessment {
    ExactReference,
    CompleteParse,
    Heuristic,
    Ambiguous,
    Partial,
    ParseFailed,
    NotParsed,
    InventoryOnly,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralEvidence {
    pub language: Option<LanguageId>,
    /// Exact repository-relative path as retained by the index/inventory.
    pub file: Option<String>,
    pub declaration_id: Option<StructuralId>,
    pub symbol_id: Option<StructuralId>,
    pub source_range: Option<SourceRange>,
    pub parse_status: Option<ParseStatus>,
    pub basis: Vec<StructuralEvidenceBasis>,
    pub assessment: StructuralEvidenceAssessment,
    /// Explicit candidates as recorded by an ambiguous relationship/import.
    pub ambiguous_candidates: Vec<StructuralId>,
    pub explicit_import: Option<StructuralImport>,
    pub explicit_relationship: Option<StructuralRelationship>,
}

const STRUCTURAL_IDENTIFIER_LIMIT: usize = 64;
const STRUCTURAL_CANDIDATE_LIMIT: usize = 256;
const STRUCTURAL_EVIDENCE_LIMIT: usize = 100;
const STRUCTURAL_PER_IDENTIFIER_LIMIT: usize = 32;
const STRUCTURAL_PER_FILE_RECORD_LIMIT: usize = 64;

pub fn discover_opportunities(
    issues: &[GitHubIssue],
    repository: &RepositoryInfo,
    modules: &ModuleIndex,
    symbols: &SymbolAnalysis,
    imports: &ImportResolutionAnalysis,
    architecture: &ArchitectureMap,
) -> Vec<ContributionOpportunity> {
    if issues.is_empty() {
        return Vec::new();
    }
    let inputs = DiscoveryInputs::new(repository, modules, &symbols.symbols, imports, architecture);
    let mut opportunities: Vec<_> = issues
        .iter()
        .map(|issue| {
            let matches = map_issue(issue, &inputs);
            let ranking = rank_opportunity(issue, &matches);
            ContributionOpportunity {
                issue: issue.clone(),
                matches,
                ranking,
                structural_evidence: Vec::new(),
                structural_evidence_truncated: false,
            }
        })
        .collect();
    opportunities.sort_by(|left, right| {
        right
            .ranking
            .score
            .cmp(&left.ranking.score)
            .then_with(|| right.ranking.relevance.cmp(&left.ranking.relevance))
            .then_with(|| left.issue.number.cmp(&right.issue.number))
    });
    opportunities
}

/// Supplements the legacy Rust-oriented discovery result with bounded,
/// language-aware evidence already present in the shared structural index.
/// It deliberately leaves `CodeMatch` and ranking calculations untouched.
pub fn discover_opportunities_with_structural(
    issues: &[GitHubIssue],
    repository: &RepositoryInfo,
    modules: &ModuleIndex,
    symbols: &SymbolAnalysis,
    imports: &ImportResolutionAnalysis,
    architecture: &ArchitectureMap,
    index: &StructuralIndex<'_>,
) -> Vec<ContributionOpportunity> {
    let mut opportunities =
        discover_opportunities(issues, repository, modules, symbols, imports, architecture);
    let coverage: BTreeMap<_, _> = LanguageId::ALL
        .iter()
        .copied()
        .map(|language| (language, index.coverage(language)))
        .collect();
    let path_catalog = build_structural_path_catalog(&coverage);
    for opportunity in &mut opportunities {
        let (evidence, truncated) =
            collect_structural_evidence(&opportunity.issue, index, &coverage, &path_catalog);
        opportunity.structural_evidence = evidence;
        opportunity.structural_evidence_truncated = truncated;
    }
    opportunities
}

type StructuralPathCatalog = BTreeMap<String, Vec<(LanguageId, String)>>;

fn build_structural_path_catalog(
    coverage: &BTreeMap<LanguageId, crate::analysis::structural_index::LanguageCoverage<'_>>,
) -> StructuralPathCatalog {
    let mut catalog = BTreeMap::<String, BTreeSet<(LanguageId, String)>>::new();
    for (language, language_coverage) in coverage {
        for file in &language_coverage.files {
            catalog
                .entry(file.path.replace('\\', "/"))
                .or_default()
                .insert((*language, file.path.clone()));
            let basename = file.path.rsplit(['/', '\\']).next().unwrap_or(&file.path);
            for token in meaningful_tokens(basename) {
                catalog
                    .entry(format!("token:{token}"))
                    .or_default()
                    .insert((*language, file.path.clone()));
            }
        }
    }
    catalog
        .into_iter()
        .map(|(key, candidates)| (key, candidates.into_iter().collect()))
        .collect()
}

fn collect_structural_evidence(
    issue: &GitHubIssue,
    index: &StructuralIndex<'_>,
    coverage: &BTreeMap<LanguageId, crate::analysis::structural_index::LanguageCoverage<'_>>,
    path_catalog: &StructuralPathCatalog,
) -> (Vec<StructuralEvidence>, bool) {
    let issue_text = format!("{}\n{}", issue.title, issue.body);
    let issue_tokens = meaningful_tokens(&issue_text.to_lowercase());
    let mut evidence = Vec::new();
    let mut truncated = false;
    let mut seen_files = BTreeSet::<(LanguageId, String, StructuralEvidenceBasisKind)>::new();

    // Look up issue path tokens and filename tokens against a catalog built
    // once per discovery batch instead of scanning all files for each issue.
    let mut path_candidates = Vec::<(LanguageId, String, StructuralEvidenceBasis)>::new();
    let mut path_tokens: BTreeSet<_> = issue_text
        .split_whitespace()
        .map(|token| trim_issue_path(token).replace('\\', "/"))
        .filter(|token| token.contains('/'))
        .collect();
    if path_tokens.len() > STRUCTURAL_IDENTIFIER_LIMIT {
        path_tokens = path_tokens
            .into_iter()
            .take(STRUCTURAL_IDENTIFIER_LIMIT)
            .collect();
        truncated = true;
    }
    for token in path_tokens {
        let remaining = STRUCTURAL_CANDIDATE_LIMIT.saturating_sub(path_candidates.len());
        if remaining == 0 {
            truncated = true;
            break;
        }
        if let Some(candidates) = path_catalog.get(&token) {
            truncated |= candidates.len() > remaining;
            for (language, path) in candidates.iter().take(remaining) {
                path_candidates.push((
                    *language,
                    path.clone(),
                    StructuralEvidenceBasis {
                        kind: StructuralEvidenceBasisKind::ExactPathReference,
                        detail: token.clone(),
                    },
                ));
            }
        }
    }
    if issue_tokens.len() > STRUCTURAL_IDENTIFIER_LIMIT {
        truncated = true;
    }
    for token in issue_tokens.into_iter().take(STRUCTURAL_IDENTIFIER_LIMIT) {
        let remaining = STRUCTURAL_CANDIDATE_LIMIT.saturating_sub(path_candidates.len());
        if remaining == 0 {
            truncated = true;
            break;
        }
        if let Some(candidates) = path_catalog.get(&format!("token:{token}")) {
            truncated |= candidates.len() > remaining;
            for (language, path) in candidates.iter().take(remaining) {
                path_candidates.push((
                    *language,
                    path.clone(),
                    StructuralEvidenceBasis {
                        kind: StructuralEvidenceBasisKind::FileNameTokenOverlap,
                        detail: token.clone(),
                    },
                ));
            }
        }
    }
    path_candidates.sort_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)));
    path_candidates.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1 && a.2 == b.2);
    if path_candidates.len() > STRUCTURAL_CANDIDATE_LIMIT {
        path_candidates.truncate(STRUCTURAL_CANDIDATE_LIMIT);
        truncated = true;
    }
    for (language, path, basis) in path_candidates {
        if evidence.len() >= STRUCTURAL_EVIDENCE_LIMIT {
            truncated = true;
            break;
        }
        if seen_files.insert((language, path.clone(), basis.kind)) {
            let exact = basis.kind == StructuralEvidenceBasisKind::ExactPathReference;
            append_file_evidence(
                &mut evidence,
                &mut truncated,
                language,
                &path,
                basis,
                index,
                coverage,
                exact,
            );
        }
    }

    // Identifier references are language-scoped lookups. A name match proves
    // the declaration is present in syntax; it does not prove issue causality.
    let (identifiers, identifiers_truncated) = issue_identifiers(issue);
    truncated |= identifiers_truncated;
    for identifier in identifiers {
        for language in LanguageId::ALL {
            if evidence.len() >= STRUCTURAL_EVIDENCE_LIMIT {
                truncated = true;
                break;
            }
            let (declarations, more) = index.declaration_records_named(
                *language,
                &identifier,
                STRUCTURAL_PER_IDENTIFIER_LIMIT,
            );
            truncated |= more;
            if declarations.is_empty() {
                continue;
            }
            let ambiguous = declarations.len() > 1 || more;
            for declaration in &declarations {
                let file = index
                    .file_records(*language, &declaration.file)
                    .first()
                    .copied();
                let status = file.map(|record| record.parse_status);
                let (symbols, more_symbols) = index.symbol_records_for_declaration(
                    *language,
                    &declaration.id,
                    STRUCTURAL_PER_FILE_RECORD_LIMIT,
                );
                truncated |= more_symbols;
                let mut assessment = status_assessment(
                    *language,
                    status,
                    coverage.get(language).map(|c| c.capabilities.structural),
                    ambiguous,
                );
                if assessment == StructuralEvidenceAssessment::CompleteParse {
                    assessment = StructuralEvidenceAssessment::ExactReference;
                }
                let mut basis = vec![StructuralEvidenceBasis {
                    kind: StructuralEvidenceBasisKind::ExactIdentifierReference,
                    detail: identifier.clone(),
                }];
                basis.sort();
                let symbol_ids: Vec<_> = if symbols.is_empty() {
                    vec![None]
                } else {
                    symbols
                        .iter()
                        .map(|symbol| Some(symbol.id.clone()))
                        .collect()
                };
                for symbol_id in symbol_ids {
                    push_evidence(
                        &mut evidence,
                        &mut truncated,
                        StructuralEvidence {
                            language: Some(*language),
                            file: Some(declaration.file.clone()),
                            declaration_id: Some(declaration.id.clone()),
                            symbol_id,
                            source_range: Some(declaration.range),
                            parse_status: status,
                            basis: basis.clone(),
                            assessment: if ambiguous {
                                StructuralEvidenceAssessment::Ambiguous
                            } else {
                                assessment
                            },
                            ambiguous_candidates: if ambiguous {
                                declarations
                                    .iter()
                                    .map(|candidate| candidate.id.clone())
                                    .collect()
                            } else {
                                Vec::new()
                            },
                            explicit_import: None,
                            explicit_relationship: None,
                        },
                    );
                }
            }
        }
        if evidence.len() >= STRUCTURAL_EVIDENCE_LIMIT {
            truncated = true;
            break;
        }
    }

    // For exact file references only, attach imports and explicit relationships
    // from the index. No target is synthesized from import spelling.
    let exact_files: Vec<_> = evidence
        .iter()
        .filter(|entry| {
            entry
                .basis
                .iter()
                .any(|basis| basis.kind == StructuralEvidenceBasisKind::ExactPathReference)
        })
        .filter_map(|entry| Some((entry.language?, entry.file.clone()?)))
        .collect();
    for (language, path) in exact_files {
        if evidence.len() >= STRUCTURAL_EVIDENCE_LIMIT {
            truncated = true;
            break;
        }
        let (imports, more_imports) =
            index.import_records_from(language, &path, STRUCTURAL_PER_FILE_RECORD_LIMIT);
        truncated |= more_imports;
        for import in imports {
            if evidence.len() >= STRUCTURAL_EVIDENCE_LIMIT {
                truncated = true;
                break;
            }
            let ambiguous =
                import.resolution == crate::analysis::structural::ImportResolution::Ambiguous;
            let parse_status = index
                .file_records(language, &path)
                .first()
                .map(|file| file.parse_status);
            let mut basis = vec![StructuralEvidenceBasis {
                kind: StructuralEvidenceBasisKind::ExplicitImport,
                detail: import.spelling.clone(),
            }];
            basis.sort();
            push_evidence(
                &mut evidence,
                &mut truncated,
                StructuralEvidence {
                    language: Some(language),
                    file: Some(path.clone()),
                    declaration_id: None,
                    symbol_id: None,
                    source_range: Some(import.range),
                    parse_status,
                    basis,
                    assessment: if ambiguous {
                        StructuralEvidenceAssessment::Ambiguous
                    } else {
                        status_assessment(
                            language,
                            parse_status,
                            coverage.get(&language).map(|c| c.capabilities.structural),
                            false,
                        )
                    },
                    ambiguous_candidates: Vec::new(),
                    explicit_import: Some(import.clone()),
                    explicit_relationship: None,
                },
            );
            let (relationships, more_relationships) =
                index.relationships_from_limited(&import.id, STRUCTURAL_PER_FILE_RECORD_LIMIT);
            truncated |= more_relationships;
            for relationship in relationships {
                if evidence.len() >= STRUCTURAL_EVIDENCE_LIMIT {
                    truncated = true;
                    break;
                }
                push_relationship_evidence(
                    &mut evidence,
                    &mut truncated,
                    language,
                    &path,
                    Some(import.range),
                    parse_status,
                    coverage.get(&language).map(|c| c.capabilities.structural),
                    relationship.clone(),
                );
            }
        }
        if let Some(file) = index.file_records(language, &path).first() {
            let (relationships, more_relationships) =
                index.relationships_from_limited(&file.id, STRUCTURAL_PER_FILE_RECORD_LIMIT);
            truncated |= more_relationships;
            for relationship in relationships {
                if evidence.len() >= STRUCTURAL_EVIDENCE_LIMIT {
                    truncated = true;
                    break;
                }
                push_relationship_evidence(
                    &mut evidence,
                    &mut truncated,
                    language,
                    &path,
                    None,
                    Some(file.parse_status),
                    coverage.get(&language).map(|c| c.capabilities.structural),
                    relationship.clone(),
                );
            }
        }
    }

    evidence.sort_by(|a, b| {
        (
            &a.language,
            &a.file,
            &a.declaration_id,
            &a.symbol_id,
            &a.basis,
            &a.assessment,
        )
            .cmp(&(
                &b.language,
                &b.file,
                &b.declaration_id,
                &b.symbol_id,
                &b.basis,
                &b.assessment,
            ))
    });
    evidence.dedup();
    if evidence.len() > STRUCTURAL_EVIDENCE_LIMIT {
        evidence.truncate(STRUCTURAL_EVIDENCE_LIMIT);
        truncated = true;
    }
    (evidence, truncated)
}

fn push_relationship_evidence(
    evidence: &mut Vec<StructuralEvidence>,
    truncated: &mut bool,
    language: LanguageId,
    path: &str,
    range: Option<SourceRange>,
    parse_status: Option<ParseStatus>,
    capability: Option<CapabilityStatus>,
    relationship: StructuralRelationship,
) {
    let ambiguous = relationship.target.is_none() && !relationship.target_candidates.is_empty();
    push_evidence(
        evidence,
        truncated,
        StructuralEvidence {
            language: Some(language),
            file: Some(path.to_string()),
            declaration_id: None,
            symbol_id: None,
            source_range: range,
            parse_status,
            basis: vec![StructuralEvidenceBasis {
                kind: StructuralEvidenceBasisKind::ExplicitRelationship,
                detail: format!("{:?}", relationship.kind),
            }],
            assessment: status_assessment(language, parse_status, capability, ambiguous),
            ambiguous_candidates: relationship.target_candidates.clone(),
            explicit_import: None,
            explicit_relationship: Some(relationship),
        },
    );
}

fn append_file_evidence(
    evidence: &mut Vec<StructuralEvidence>,
    truncated: &mut bool,
    language: LanguageId,
    path: &str,
    basis: StructuralEvidenceBasis,
    index: &StructuralIndex<'_>,
    coverage: &BTreeMap<LanguageId, crate::analysis::structural_index::LanguageCoverage<'_>>,
    exact: bool,
) {
    let files = index.file_records(language, path);
    if files.is_empty() {
        let capability = coverage.get(&language).map(|c| c.capabilities.structural);
        push_evidence(
            evidence,
            truncated,
            StructuralEvidence {
                language: Some(language),
                file: Some(path.to_string()),
                declaration_id: None,
                symbol_id: None,
                source_range: None,
                parse_status: None,
                basis: vec![basis],
                assessment: if capability == Some(CapabilityStatus::Unsupported) {
                    StructuralEvidenceAssessment::Unsupported
                } else {
                    StructuralEvidenceAssessment::InventoryOnly
                },
                ambiguous_candidates: Vec::new(),
                explicit_import: None,
                explicit_relationship: None,
            },
        );
        return;
    }
    let path_ambiguous = files.len() > 1;
    for file in files {
        let cap = coverage.get(&language).map(|c| c.capabilities.structural);
        let mut assessment =
            status_assessment(language, Some(file.parse_status), cap, path_ambiguous);
        if assessment == StructuralEvidenceAssessment::CompleteParse {
            assessment = if exact {
                StructuralEvidenceAssessment::ExactReference
            } else {
                StructuralEvidenceAssessment::Heuristic
            };
        }
        push_evidence(
            evidence,
            truncated,
            StructuralEvidence {
                language: Some(language),
                file: Some(file.path.clone()),
                declaration_id: None,
                symbol_id: None,
                source_range: None,
                parse_status: Some(file.parse_status),
                basis: vec![basis.clone()],
                assessment,
                ambiguous_candidates: Vec::new(),
                explicit_import: None,
                explicit_relationship: None,
            },
        );
        let (declarations, more) =
            index.declaration_records_in_file(language, path, STRUCTURAL_PER_FILE_RECORD_LIMIT);
        *truncated |= more;
        for declaration in declarations {
            let (symbols, more_symbols) = index.symbol_records_for_declaration(
                language,
                &declaration.id,
                STRUCTURAL_PER_FILE_RECORD_LIMIT,
            );
            *truncated |= more_symbols;
            if symbols.is_empty() {
                push_evidence(
                    evidence,
                    truncated,
                    StructuralEvidence {
                        language: Some(language),
                        file: Some(declaration.file.clone()),
                        declaration_id: Some(declaration.id.clone()),
                        symbol_id: None,
                        source_range: Some(declaration.range),
                        parse_status: Some(file.parse_status),
                        basis: vec![basis.clone()],
                        assessment,
                        ambiguous_candidates: Vec::new(),
                        explicit_import: None,
                        explicit_relationship: None,
                    },
                );
            } else {
                for symbol in symbols {
                    push_evidence(
                        evidence,
                        truncated,
                        StructuralEvidence {
                            language: Some(language),
                            file: Some(declaration.file.clone()),
                            declaration_id: Some(declaration.id.clone()),
                            symbol_id: Some(symbol.id.clone()),
                            source_range: Some(declaration.range),
                            parse_status: Some(file.parse_status),
                            basis: vec![basis.clone()],
                            assessment,
                            ambiguous_candidates: Vec::new(),
                            explicit_import: None,
                            explicit_relationship: None,
                        },
                    );
                }
            }
        }
    }
}

fn push_evidence(
    evidence: &mut Vec<StructuralEvidence>,
    truncated: &mut bool,
    item: StructuralEvidence,
) {
    if evidence.len() >= STRUCTURAL_EVIDENCE_LIMIT {
        *truncated = true;
    } else {
        evidence.push(item);
    }
}

fn status_assessment(
    language: LanguageId,
    status: Option<ParseStatus>,
    capability: Option<CapabilityStatus>,
    ambiguous: bool,
) -> StructuralEvidenceAssessment {
    if ambiguous {
        return StructuralEvidenceAssessment::Ambiguous;
    }
    if capability == Some(CapabilityStatus::Unsupported) {
        return StructuralEvidenceAssessment::Unsupported;
    }
    match status {
        Some(ParseStatus::Partial) => StructuralEvidenceAssessment::Partial,
        Some(ParseStatus::Failed) => StructuralEvidenceAssessment::ParseFailed,
        Some(ParseStatus::NotParsed) => StructuralEvidenceAssessment::NotParsed,
        Some(ParseStatus::Complete) if capability == Some(CapabilityStatus::Partial) => {
            StructuralEvidenceAssessment::Partial
        }
        Some(ParseStatus::Complete) => StructuralEvidenceAssessment::CompleteParse,
        None if capabilities_for(language).structural == CapabilityStatus::Unsupported => {
            StructuralEvidenceAssessment::Unsupported
        }
        None => StructuralEvidenceAssessment::InventoryOnly,
    }
}

fn issue_identifiers(issue: &GitHubIssue) -> (Vec<String>, bool) {
    let mut identifiers = BTreeSet::new();
    for fragment in
        std::iter::once(issue.title.as_str()).chain(issue.body.split('`').skip(1).step_by(2))
    {
        for identifier in fragment.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            if !identifier.is_empty()
                && identifier.len() <= 128
                && !is_generic_identifier(&identifier.to_lowercase())
            {
                identifiers.insert(identifier.to_string());
            }
        }
    }
    let mut values: Vec<_> = identifiers.into_iter().collect();
    let truncated = values.len() > STRUCTURAL_IDENTIFIER_LIMIT;
    if truncated {
        values.truncate(STRUCTURAL_IDENTIFIER_LIMIT);
    }
    (values, truncated)
}

fn trim_issue_path(token: &str) -> &str {
    token.trim_matches(|character: char| {
        matches!(
            character,
            '`' | '"'
                | '\''
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | ','
                | '.'
                | ':'
                | ';'
                | '!'
                | '?'
        )
    })
}

#[cfg(test)]
thread_local! { static INPUT_BUILDS: std::cell::Cell<usize> = const {std::cell::Cell::new(0)}; }

// Borrowed only for this discovery batch. Issue-specific matches never enter the index.
struct DiscoveryInputs<'a> {
    files: Vec<(&'a String, String, String, BTreeSet<String>)>,
    symbols: Vec<(&'a Symbol, String, BTreeSet<String>, bool)>,
    neighbors: BTreeMap<&'a str, BTreeSet<&'a str>>,
}

impl<'a> DiscoveryInputs<'a> {
    fn new(
        repository: &'a RepositoryInfo,
        modules: &'a ModuleIndex,
        symbols: &'a [Symbol],
        imports: &'a ImportResolutionAnalysis,
        architecture: &'a ArchitectureMap,
    ) -> Self {
        #[cfg(test)]
        INPUT_BUILDS.set(INPUT_BUILDS.get() + 1);
        let files = repository
            .source_files
            .iter()
            .map(|file| {
                let normalized = file.replace('\\', "/");
                let tokens = meaningful_tokens(normalized.rsplit('/').next().unwrap());
                (file, normalized.to_lowercase(), normalized, tokens)
            })
            .collect();
        let file_set: BTreeSet<_> = repository.source_files.iter().collect();
        let mut counts = BTreeMap::<String, usize>::new();
        for symbol in symbols {
            *counts.entry(symbol.name.to_lowercase()).or_default() += 1;
        }
        let symbols = symbols
            .iter()
            .filter(|s| file_set.contains(&s.file))
            .map(|symbol| {
                let name = symbol.name.to_lowercase();
                let tokens = meaningful_tokens(&symbol.name);
                let specific =
                    !is_generic_identifier(&name) && !tokens.is_empty() && counts[&name] <= 3;
                (symbol, name, tokens, specific)
            })
            .collect();
        let mut neighbors: BTreeMap<&str, BTreeSet<&str>> = modules
            .modules
            .iter()
            .map(|m| (m.file.as_str(), BTreeSet::new()))
            .collect();
        for edge in &imports.imports {
            if let Some(target) = &edge.target_file
                && let Some(paths) = neighbors.get_mut(edge.source.as_str())
            {
                paths.insert(target);
            }
        }
        let mut seen = BTreeSet::new();
        for node in &architecture.files {
            if let Some(paths) = neighbors.get_mut(node.path.as_str())
                && seen.insert(&node.path)
            {
                paths.extend(node.dependencies.iter().map(String::as_str));
            }
        }
        Self {
            files,
            symbols,
            neighbors,
        }
    }
}

fn map_issue(issue: &GitHubIssue, inputs: &DiscoveryInputs<'_>) -> Vec<CodeMatch> {
    let text = format!("{}\n{}", issue.title, issue.body).to_lowercase();
    let issue_tokens = meaningful_tokens(&text);
    let mut issue_identifiers = identifier_terms(&issue.title.to_lowercase());
    for code_span in issue.body.split('`').skip(1).step_by(2) {
        issue_identifiers.extend(identifier_terms(&code_span.to_lowercase()));
    }
    let mut by_file = BTreeMap::<String, CodeMatch>::new();
    let mut path_evidence = BTreeMap::<String, Vec<String>>::new();
    for &(file, ref lower, ref normalized, ref basename_tokens) in &inputs.files {
        let basename = normalized.rsplit('/').next().unwrap();
        let file_mentions = text.contains(lower);
        let file_overlap = token_overlap(&issue_tokens, basename_tokens);
        let mut evidence = Vec::new();
        let mut relevance = 0u8;
        if file_mentions {
            relevance = 70;
            evidence.push(format!(
                "Issue explicitly mentions the source path `{normalized}`."
            ));
        } else if file_overlap > 0 {
            relevance = (file_overlap * 18).min(36) as u8;
            evidence.push(format!(
                "Issue language overlaps with the file name `{basename}`."
            ));
        }
        if relevance > 0 {
            path_evidence.insert(file.clone(), evidence.clone());
            by_file.insert(
                file.clone(),
                CodeMatch {
                    file: file.clone(),
                    symbol: None,
                    line: None,
                    relevance,
                    evidence,
                },
            );
        }
    }

    for (symbol, normalized, tokens, specific) in &inputs.symbols {
        let exact = *specific && issue_identifiers.contains(normalized);
        let overlap = token_overlap(&issue_tokens, tokens);
        if !exact && overlap < 2 {
            continue;
        }
        let relevance = if exact {
            90
        } else {
            (48 + overlap * 8).min(72) as u8
        };
        let mut evidence = path_evidence.get(&symbol.file).cloned().unwrap_or_default();
        evidence.push(if exact {
            format!(
                "Issue text explicitly names the Rust {} `{}`.",
                symbol.kind, symbol.name
            )
        } else {
            format!(
                "Issue language overlaps with the Rust {} `{}`.",
                symbol.kind, symbol.name
            )
        });
        if by_file
            .get(&symbol.file)
            .is_some_and(|existing| existing.relevance > relevance)
        {
            continue;
        }
        by_file.insert(
            symbol.file.clone(),
            CodeMatch {
                file: symbol.file.clone(),
                symbol: Some(symbol.name.clone()),
                line: Some(symbol.start_line),
                relevance,
                evidence,
            },
        );
    }

    // Connected files are useful leads, but weaker than direct textual evidence.
    let neighbors: BTreeSet<_> = by_file
        .values()
        .filter(|m| m.relevance >= 48)
        .filter_map(|m| inputs.neighbors.get(m.file.as_str()))
        .flatten()
        .copied()
        .map(str::to_owned)
        .collect();
    for neighbor in neighbors {
        if by_file.contains_key(&neighbor) {
            continue;
        }
        by_file.insert(neighbor.clone(), CodeMatch {
            file: neighbor,
            symbol: None,
            line: None,
            relevance: 24,
            evidence: vec!["This file is connected to a directly matched module in the repository architecture.".to_string()],
        });
    }

    let mut matches: Vec<_> = by_file.into_values().collect();
    matches.sort_by(|left, right| {
        right
            .relevance
            .cmp(&left.relevance)
            .then(left.file.cmp(&right.file))
    });
    matches.truncate(5);
    matches
}

pub(crate) fn problem_terms(title: &str) -> BTreeSet<String> {
    let mut terms = meaningful_tokens(&title.to_ascii_lowercase());
    terms.retain(|t| {
        !matches!(
            t.as_str(),
            "bug"
                | "feature"
                | "request"
                | "enhancement"
                | "report"
                | "wrongly"
                | "incorrectly"
                | "listed"
                | "should"
                | "does"
                | "fix"
                | "returns"
                | "fails"
        )
    });
    terms
}

pub(crate) fn meaningful_tokens(value: &str) -> BTreeSet<String> {
    let mut tokens = BTreeSet::new();
    let mut current = String::new();
    let mut previous_lower = false;
    for character in value.chars() {
        if character.is_ascii_alphanumeric() {
            if character.is_ascii_uppercase() && previous_lower && !current.is_empty() {
                tokens.insert(std::mem::take(&mut current));
            }
            current.push(character.to_ascii_lowercase());
            previous_lower = character.is_ascii_lowercase() || character.is_ascii_digit();
        } else {
            if current.len() >= 3 {
                tokens.insert(std::mem::take(&mut current));
            } else {
                current.clear();
            }
            previous_lower = false;
        }
    }
    if current.len() >= 3 {
        tokens.insert(current);
    }
    tokens.retain(|token| {
        token.len() >= 3
            && !matches!(
                token.as_str(),
                "the"
                    | "and"
                    | "for"
                    | "with"
                    | "this"
                    | "that"
                    | "from"
                    | "into"
                    | "when"
                    | "then"
                    | "have"
                    | "has"
                    | "are"
                    | "was"
                    | "not"
                    | "but"
                    | "use"
                    | "new"
                    | "get"
                    | "set"
                    | "help"
                    | "name"
                    | "type"
                    | "value"
                    | "kind"
                    | "self"
                    | "some"
                    | "none"
                    | "true"
                    | "false"
                    | "command"
                    | "commands"
                    | "error"
                    | "result"
                    | "option"
                    | "options"
                    | "argument"
                    | "arguments"
                    | "usage"
                    | "output"
                    | "message"
                    | "path"
                    | "file"
                    | "files"
            )
    });
    tokens
}

fn token_overlap(issue_tokens: &BTreeSet<String>, candidates: &BTreeSet<String>) -> usize {
    candidates.intersection(issue_tokens).count()
}

fn identifier_terms(text: &str) -> BTreeSet<String> {
    text.split(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .filter(|term| !term.is_empty())
        .map(str::to_string)
        .collect()
}

fn is_generic_identifier(identifier: &str) -> bool {
    matches!(
        identifier,
        "get"
            | "set"
            | "new"
            | "help"
            | "name"
            | "type"
            | "value"
            | "kind"
            | "error"
            | "result"
            | "command"
            | "usage"
            | "option"
            | "argument"
            | "path"
            | "file"
            | "open"
            | "close"
            | "read"
            | "write"
            | "run"
            | "parse"
            | "build"
            | "default"
            | "clone"
            | "as_ref"
            | "to_string"
    )
}

fn rank_opportunity(issue: &GitHubIssue, matches: &[CodeMatch]) -> OpportunityRanking {
    let relevance = matches.first().map_or(0, |matched| matched.relevance);
    let label_text = issue.labels.join(" ").to_lowercase();
    let impact = if label_text.contains("security")
        || label_text.contains("critical")
        || label_text.contains("severity: high")
    {
        90
    } else if label_text.contains("bug")
        || label_text.contains("crash")
        || label_text.contains("regression")
    {
        72
    } else if label_text.contains("enhancement") || label_text.contains("feature") {
        58
    } else {
        45
    };
    let confidence = match relevance {
        80..=100 => 85,
        55..=79 => 68,
        25..=54 => 48,
        _ => 25,
    };
    let effort = if label_text.contains("good first issue")
        || label_text.contains("beginner")
        || label_text.contains("easy")
    {
        20
    } else if label_text.contains("hard")
        || label_text.contains("complex")
        || label_text.contains("large")
    {
        80
    } else {
        match matches.len() {
            0..=1 => 25,
            2..=3 => 40,
            4..=6 => 60,
            _ => 80,
        }
    };
    let risk = if label_text.contains("security") || label_text.contains("breaking") {
        70
    } else if relevance < 25 {
        55
    } else {
        35
    };
    let score = ((relevance as u16 * 40
        + impact as u16 * 25
        + confidence as u16 * 20
        + (100 - effort) as u16 * 10
        + (100 - risk) as u16 * 5)
        / 100) as u8;
    let rationale = vec![
        format!("Relevance {relevance}/100 from the strongest issue-to-code match."),
        format!("Impact {impact}/100 estimated from issue labels; no label is treated as proof."),
        format!(
            "Confidence {confidence}/100 reflects textual match strength; all mappings are heuristic."
        ),
        format!("Effort {effort}/100 estimated from mapped scope; lower is easier."),
        format!("Risk {risk}/100 estimated from labels and match strength."),
        format!(
            "Combined score {score}/100 weights relevance, impact, confidence, effort, and lower risk."
        ),
    ];
    OpportunityRanking {
        relevance,
        impact,
        confidence,
        effort,
        risk,
        score,
        rationale,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::analyzer::LanguageId;
    use crate::analysis::architecture::build_architecture_map;
    use crate::analysis::dependencies::DependencyGraph;
    use crate::analysis::import_resolution::ImportResolutionAnalysis;
    use crate::analysis::module_index::ModuleIndex;
    use crate::analysis::structural::{
        DeclarationForm, ImportKind, ImportResolution, LanguageImportDetails,
        LanguageRelationshipDetails, LanguageSymbolDetails, ParseStatus, RelationshipKind,
        SourceRange, SourceUnitKind, StructuralAnalysis, StructuralDeclaration, StructuralFile,
        StructuralId, StructuralImport, StructuralRelationship, StructuralSymbol, SymbolKind,
    };
    use crate::analysis::structural_index::StructuralIndex;
    use crate::analysis::symbols::{Symbol, SymbolAnalysis};
    use crate::github::GitHubIssue;
    use crate::inspection::{
        DetectionEvidence, FileInventoryRecord, FileRole, LanguageDetection, RepositoryInventory,
    };
    use std::path::PathBuf;

    fn issue(number: u64, title: &str, body: &str, labels: &[&str]) -> GitHubIssue {
        GitHubIssue {
            number,
            title: title.into(),
            body: body.into(),
            labels: labels.iter().map(|v| (*v).into()).collect(),
            url: String::new(),
            comments: 0,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn file(language: LanguageId, path: &str, parse_status: ParseStatus) -> StructuralFile {
        StructuralFile {
            id: StructuralId(format!("file:{language:?}:{path}")),
            path: path.into(),
            language,
            unit_kind: match language {
                LanguageId::Rust => SourceUnitKind::RustSourceFile,
                LanguageId::Python => SourceUnitKind::PythonModule,
                LanguageId::JavaScript => SourceUnitKind::JavaScriptModule,
                _ => SourceUnitKind::CSharpSourceFile,
            },
            parse_status,
        }
    }

    fn declaration(language: LanguageId, path: &str, name: &str) -> StructuralDeclaration {
        let id = StructuralId(format!("decl:{language:?}:{path}:{name}"));
        StructuralDeclaration {
            id,
            file: path.into(),
            language,
            name: name.into(),
            kind: SymbolKind::Function,
            form: DeclarationForm::Definition,
            range: SourceRange::from_lines(3, 8).unwrap(),
            parent_scope: None,
            details: LanguageSymbolDetails::Other(Default::default()),
        }
    }

    fn run_structural_discovery(
        issue: &GitHubIssue,
        structural: &StructuralAnalysis,
        inventory: &RepositoryInventory,
        source_files: Vec<String>,
    ) -> ContributionOpportunity {
        let repository = RepositoryInfo {
            root: PathBuf::new(),
            is_git_repository: true,
            entries: vec![],
            project_markers: vec![],
            source_files,
            language_counts: vec![],
            inventory: inventory.clone(),
        };
        let symbols = SymbolAnalysis {
            symbols: vec![],
            diagnostics: vec![],
        };
        let architecture = build_architecture_map(
            &repository,
            &DependencyGraph {
                dependencies: vec![],
                unresolved_modules: vec![],
                parse_errors: vec![],
            },
            &symbols,
        );
        let index = StructuralIndex::with_inventory(structural, &repository.inventory);
        discover_opportunities_with_structural(
            std::slice::from_ref(issue),
            &repository,
            &ModuleIndex::default(),
            &symbols,
            &ImportResolutionAnalysis::default(),
            &architecture,
            &index,
        )
        .remove(0)
    }

    fn inventory_file(path: &str, language: LanguageId) -> FileInventoryRecord {
        FileInventoryRecord {
            path: path.into(),
            language: LanguageDetection::Detected(language),
            role: FileRole::Source,
            evidence: vec![DetectionEvidence::Extension("test".into())],
            exclusion: None,
        }
    }

    #[test]
    fn parse_completeness_is_not_issue_reference_precision() {
        assert_eq!(
            status_assessment(
                LanguageId::Python,
                Some(ParseStatus::Complete),
                Some(CapabilityStatus::Supported),
                false,
            ),
            StructuralEvidenceAssessment::CompleteParse
        );
        assert_eq!(
            status_assessment(
                LanguageId::Python,
                Some(ParseStatus::Partial),
                Some(CapabilityStatus::Supported),
                false,
            ),
            StructuralEvidenceAssessment::Partial
        );
    }

    #[test]
    fn exact_path_reference_retains_partial_parse_assessment() {
        let path = "pkg/cache.py";
        let structural = StructuralAnalysis {
            files: vec![file(LanguageId::Python, path, ParseStatus::Partial)],
            ..Default::default()
        };
        let inventory = RepositoryInventory {
            files: vec![inventory_file(path, LanguageId::Python)],
            ..Default::default()
        };
        let opportunity = run_structural_discovery(
            &issue(99, "Review pkg/cache.py", "", &[]),
            &structural,
            &inventory,
            vec![],
        );
        assert!(opportunity.structural_evidence.iter().any(|evidence| {
            evidence.file.as_deref() == Some(path)
                && evidence.parse_status == Some(ParseStatus::Partial)
                && evidence.assessment == StructuralEvidenceAssessment::Partial
                && evidence
                    .basis
                    .iter()
                    .any(|basis| basis.kind == StructuralEvidenceBasisKind::ExactPathReference)
        }));
    }

    #[test]
    fn complete_file_parse_does_not_claim_an_exact_issue_reference() {
        let path = "pkg/cache.py";
        let structural = StructuralAnalysis {
            files: vec![file(LanguageId::Python, path, ParseStatus::Complete)],
            ..Default::default()
        };
        let inventory = RepositoryInventory {
            files: vec![inventory_file(path, LanguageId::Python)],
            ..Default::default()
        };
        let opportunity = run_structural_discovery(
            &issue(100, "Cache behavior needs review", "", &[]),
            &structural,
            &inventory,
            vec![],
        );
        assert!(opportunity.structural_evidence.iter().any(|evidence| {
            evidence.file.as_deref() == Some(path)
                && evidence.parse_status == Some(ParseStatus::Complete)
                && evidence.assessment == StructuralEvidenceAssessment::Heuristic
                && !evidence
                    .basis
                    .iter()
                    .any(|basis| basis.kind == StructuralEvidenceBasisKind::ExactPathReference)
        }));
    }

    #[test]
    fn structural_evidence_is_language_aware_bounded_and_does_not_change_rust_ranking() {
        let mut structural = StructuralAnalysis::default();
        let paths = [
            (LanguageId::Rust, "src/cache.rs"),
            (LanguageId::Python, "pkg/cache.py"),
            (LanguageId::JavaScript, "web/cache.js"),
        ];
        for (language, path) in paths {
            structural
                .files
                .push(file(language, path, ParseStatus::Complete));
            structural
                .declarations
                .push(declaration(language, path, "refresh_cache"));
            let declaration_id = structural.declarations.last().unwrap().id.clone();
            structural.symbols.push(StructuralSymbol {
                id: StructuralId(format!("sym:{language:?}:{path}:refresh_cache")),
                declaration: declaration_id,
                name: "refresh_cache".into(),
                qualified_name: "refresh_cache".into(),
                kind: SymbolKind::Function,
            });
        }
        let inventory = RepositoryInventory {
            files: paths
                .iter()
                .map(|(language, path)| inventory_file(path, *language))
                .collect(),
            ..Default::default()
        };
        let repo = RepositoryInfo {
            root: PathBuf::new(),
            is_git_repository: true,
            entries: vec![],
            project_markers: vec![],
            source_files: vec!["src/cache.rs".into()],
            language_counts: vec![],
            inventory: inventory.clone(),
        };
        let legacy_symbols = SymbolAnalysis {
            symbols: vec![Symbol {
                name: "refresh_cache".into(),
                kind: "function".into(),
                file: "src/cache.rs".into(),
                start_line: 3,
                end_line: 8,
                scope: vec![],
                visibility: Some("pub".into()),
                is_test: false,
            }],
            diagnostics: vec![],
        };
        let architecture = build_architecture_map(
            &repo,
            &DependencyGraph {
                dependencies: vec![],
                unresolved_modules: vec![],
                parse_errors: vec![],
            },
            &legacy_symbols,
        );
        let issue = issue(1, "refresh_cache fails", "", &[]);
        let legacy = discover_opportunities(
            &[issue.clone()],
            &repo,
            &ModuleIndex::default(),
            &legacy_symbols,
            &ImportResolutionAnalysis::default(),
            &architecture,
        );
        let index = StructuralIndex::with_inventory(&structural, &inventory);
        let enriched = discover_opportunities_with_structural(
            &[issue],
            &repo,
            &ModuleIndex::default(),
            &legacy_symbols,
            &ImportResolutionAnalysis::default(),
            &architecture,
            &index,
        );
        assert_eq!(enriched[0].matches, legacy[0].matches);
        assert_eq!(
            enriched[0].matches[0].symbol.as_deref(),
            Some("refresh_cache")
        );
        assert_eq!(enriched[0].ranking, legacy[0].ranking);
        let languages: BTreeSet<_> = enriched[0]
            .structural_evidence
            .iter()
            .filter_map(|e| e.language)
            .collect();
        assert_eq!(
            languages,
            [LanguageId::Rust, LanguageId::Python, LanguageId::JavaScript]
                .into_iter()
                .collect()
        );
        assert!(enriched[0].structural_evidence.iter().all(|e| {
            e.file
                .as_deref()
                .is_some_and(|p| ["src/cache.rs", "pkg/cache.py", "web/cache.js"].contains(&p))
        }));
        let declaration_ids: BTreeSet<_> = enriched[0]
            .structural_evidence
            .iter()
            .filter_map(|e| e.declaration_id.clone())
            .collect();
        assert_eq!(declaration_ids.len(), 3);
        assert!(enriched[0].structural_evidence.iter().any(|e| {
            e.basis
                .iter()
                .any(|b| b.kind == StructuralEvidenceBasisKind::ExactIdentifierReference)
        }));
        assert!(enriched[0].structural_evidence.iter().any(|e| {
            e.basis
                .iter()
                .any(|b| b.kind == StructuralEvidenceBasisKind::FileNameTokenOverlap)
        }));
    }

    #[test]
    fn exact_paths_retain_partial_failed_not_parsed_and_inventory_only_statuses() {
        let mut structural = StructuralAnalysis::default();
        for (language, path, status) in [
            (LanguageId::Rust, "src/partial.rs", ParseStatus::Partial),
            (LanguageId::Python, "src/failed.py", ParseStatus::Failed),
            (
                LanguageId::JavaScript,
                "src/skipped.js",
                ParseStatus::NotParsed,
            ),
        ] {
            structural.files.push(file(language, path, status));
        }
        let mut inventory = RepositoryInventory::default();
        for (language, path) in [
            (LanguageId::Rust, "src/partial.rs"),
            (LanguageId::Python, "src/failed.py"),
            (LanguageId::JavaScript, "src/skipped.js"),
            (LanguageId::Go, "src/go_only.go"),
            (LanguageId::Python, "src/inventory_only.py"),
        ] {
            inventory.files.push(inventory_file(path, language));
        }
        let result = run_structural_discovery(
            &issue(
                2,
                "Review src/partial.rs src/failed.py src/skipped.js src/go_only.go src/inventory_only.py",
                "",
                &[],
            ),
            &structural,
            &inventory,
            vec![],
        );
        let status = |path: &str| {
            result
                .structural_evidence
                .iter()
                .find(|e| e.file.as_deref() == Some(path))
                .unwrap()
        };
        assert_eq!(
            status("src/partial.rs").assessment,
            StructuralEvidenceAssessment::Partial
        );
        assert_eq!(
            status("src/partial.rs").parse_status,
            Some(ParseStatus::Partial)
        );
        assert_eq!(
            status("src/failed.py").assessment,
            StructuralEvidenceAssessment::ParseFailed
        );
        assert_eq!(
            status("src/skipped.js").assessment,
            StructuralEvidenceAssessment::NotParsed
        );
        assert_eq!(
            status("src/go_only.go").assessment,
            StructuralEvidenceAssessment::Unsupported
        );
        assert_eq!(
            status("src/inventory_only.py").assessment,
            StructuralEvidenceAssessment::InventoryOnly
        );
    }

    #[test]
    fn explicit_ambiguous_relationship_is_preserved_and_absent_relationship_is_not_invented() {
        let mut structural = StructuralAnalysis::default();
        let path = "pkg/app.py";
        structural
            .files
            .push(file(LanguageId::Python, path, ParseStatus::Complete));
        let import_id = StructuralId("import:pkg/app.py:pkg".into());
        let candidate_a = StructuralId("module:a".into());
        let candidate_b = StructuralId("module:b".into());
        structural.imports.push(StructuralImport {
            id: import_id.clone(),
            file: path.into(),
            language: LanguageId::Python,
            spelling: "pkg".into(),
            kind: ImportKind::Import,
            range: SourceRange::from_lines(1, 1).unwrap(),
            parent_scope: None,
            resolution: ImportResolution::Ambiguous,
            target_file: None,
            target_symbol: None,
            details: LanguageImportDetails::Python(Default::default()),
        });
        structural.relationships.push(StructuralRelationship {
            source: import_id,
            target: None,
            target_candidates: vec![candidate_a.clone(), candidate_b.clone()],
            target_path: None,
            kind: RelationshipKind::ImportTarget,
            details: LanguageRelationshipDetails::PythonImport,
        });
        let inventory = RepositoryInventory {
            files: vec![inventory_file(path, LanguageId::Python)],
            ..Default::default()
        };
        let result = run_structural_discovery(
            &issue(3, "pkg/app.py", "", &[]),
            &structural,
            &inventory,
            vec![],
        );
        let import = result
            .structural_evidence
            .iter()
            .find(|e| e.explicit_import.is_some())
            .unwrap();
        assert_eq!(import.explicit_import.as_ref().unwrap().target_file, None);
        let relationship = result
            .structural_evidence
            .iter()
            .find_map(|e| e.explicit_relationship.as_ref())
            .unwrap();
        assert_eq!(relationship.target, None);
        assert_eq!(
            relationship.target_candidates,
            vec![candidate_a, candidate_b]
        );

        let empty = StructuralAnalysis {
            files: vec![file(LanguageId::Python, path, ParseStatus::Complete)],
            ..Default::default()
        };
        let no_relationship =
            run_structural_discovery(&issue(4, "pkg/app.py", "", &[]), &empty, &inventory, vec![]);
        assert!(
            no_relationship
                .structural_evidence
                .iter()
                .all(|e| e.explicit_relationship.is_none())
        );
    }

    #[test]
    fn title_only_identifier_and_candidate_truncation_are_explicit_and_deterministic() {
        let mut structural = StructuralAnalysis::default();
        structural.files.push(file(
            LanguageId::Python,
            "src/cache.py",
            ParseStatus::Complete,
        ));
        for n in 0..40 {
            let mut declaration = declaration(LanguageId::Python, "src/cache.py", "refresh_cache");
            declaration.id = StructuralId(format!("decl:{n:03}"));
            structural.declarations.push(declaration);
        }
        let inventory = RepositoryInventory {
            files: vec![inventory_file("src/cache.py", LanguageId::Python)],
            ..Default::default()
        };
        let issue = issue(5, "refresh_cache", "", &[]);
        let first = run_structural_discovery(&issue, &structural, &inventory, vec![]);
        let second = run_structural_discovery(&issue, &structural, &inventory, vec![]);
        assert_eq!(first.structural_evidence, second.structural_evidence);
        assert!(first.structural_evidence_truncated);
        let distinct_declarations: BTreeSet<_> = first
            .structural_evidence
            .iter()
            .filter_map(|e| e.declaration_id.clone())
            .collect();
        assert!(distinct_declarations.len() <= STRUCTURAL_PER_FILE_RECORD_LIMIT);
        assert!(
            first
                .structural_evidence
                .iter()
                .any(|e| e.assessment == StructuralEvidenceAssessment::Ambiguous)
        );
    }

    #[test]
    fn maps_exact_symbol_and_ranks_direct_match_above_unmapped_issue() {
        INPUT_BUILDS.set(0);
        let repository = RepositoryInfo {
            root: PathBuf::new(),
            is_git_repository: true,
            entries: vec![],
            project_markers: vec![],
            source_files: vec!["src/cache.rs".into()],
            language_counts: vec![],
            inventory: crate::inspection::RepositoryInventory::default(),
        };
        let symbols = SymbolAnalysis {
            symbols: vec![Symbol {
                name: "refresh_cache".into(),
                kind: "function".into(),
                file: "src/cache.rs".into(),
                start_line: 8,
                end_line: 12,
                scope: vec![],
                visibility: Some("pub".into()),
                is_test: false,
            }],
            diagnostics: vec![],
        };
        let graph = DependencyGraph {
            dependencies: vec![],
            unresolved_modules: vec![],
            parse_errors: vec![],
        };
        let architecture = build_architecture_map(&repository, &graph, &symbols);
        let issues = vec![
            issue(2, "Update docs", "Please improve wording", &[]),
            issue(
                1,
                "refresh_cache can panic",
                "The refresh_cache path fails",
                &["bug"],
            ),
        ];
        let results = discover_opportunities(
            &issues,
            &repository,
            &ModuleIndex::default(),
            &symbols,
            &ImportResolutionAnalysis::default(),
            &architecture,
        );
        assert_eq!(INPUT_BUILDS.get(), 1);
        assert!(results[1].matches.is_empty());
        let mut other = repository.clone();
        other.source_files.clear();
        let next = discover_opportunities(
            &issues,
            &other,
            &ModuleIndex::default(),
            &symbols,
            &ImportResolutionAnalysis::default(),
            &architecture,
        );
        assert!(next.iter().all(|o| o.matches.is_empty()));
        assert_eq!(INPUT_BUILDS.get(), 2);
        // A batch must give each issue the same evidence and score as a fresh run.
        for result in &results {
            let single = discover_opportunities(
                std::slice::from_ref(&result.issue),
                &repository,
                &ModuleIndex::default(),
                &symbols,
                &ImportResolutionAnalysis::default(),
                &architecture,
            );
            assert_eq!(single.as_slice(), std::slice::from_ref(result));
        }
        assert_eq!(results[0].issue.number, 1);
        assert_eq!(
            results[0].matches[0].symbol.as_deref(),
            Some("refresh_cache")
        );
        assert!(
            results[0]
                .ranking
                .rationale
                .iter()
                .any(|line| line.contains("heuristic"))
        );
    }

    #[test]
    fn avoids_common_identifier_false_matches() {
        let repository = RepositoryInfo {
            root: PathBuf::new(),
            is_git_repository: true,
            entries: vec![],
            project_markers: vec![],
            source_files: vec!["src/service.rs".into()],
            language_counts: vec![],
            inventory: crate::inspection::RepositoryInventory::default(),
        };
        let symbols = SymbolAnalysis {
            symbols: vec!["get", "help", "new"]
                .into_iter()
                .map(|name| Symbol {
                    name: name.into(),
                    kind: "function".into(),
                    file: "src/service.rs".into(),
                    start_line: 1,
                    end_line: 1,
                    scope: vec![],
                    visibility: Some("pub".into()),
                    is_test: false,
                })
                .collect(),
            diagnostics: vec![],
        };
        let graph = DependencyGraph {
            dependencies: vec![],
            unresolved_modules: vec![],
            parse_errors: vec![],
        };
        let architecture = build_architecture_map(&repository, &graph, &symbols);
        let results = discover_opportunities(
            &[issue(
                1,
                "Help message does not get shown",
                "Call new to initialize",
                &[],
            )],
            &repository,
            &ModuleIndex::default(),
            &symbols,
            &ImportResolutionAnalysis::default(),
            &architecture,
        );
        assert!(results[0].matches.is_empty());
    }

    #[test]
    fn treats_prose_mentions_as_weaker_than_title_or_code_mentions() {
        let repository = RepositoryInfo {
            root: PathBuf::new(),
            is_git_repository: true,
            entries: vec![],
            project_markers: vec![],
            source_files: vec!["src/cache.rs".into()],
            language_counts: vec![],
            inventory: crate::inspection::RepositoryInventory::default(),
        };
        let symbols = SymbolAnalysis {
            symbols: vec![Symbol {
                name: "refresh_cache".into(),
                kind: "function".into(),
                file: "src/cache.rs".into(),
                start_line: 8,
                end_line: 12,
                scope: vec![],
                visibility: Some("pub".into()),
                is_test: false,
            }],
            diagnostics: vec![],
        };
        let graph = DependencyGraph {
            dependencies: vec![],
            unresolved_modules: vec![],
            parse_errors: vec![],
        };
        let architecture = build_architecture_map(&repository, &graph, &symbols);
        let results = discover_opportunities(
            &[issue(
                1,
                "Cache update behavior",
                "The refresh_cache function should handle expiration.",
                &[],
            )],
            &repository,
            &ModuleIndex::default(),
            &symbols,
            &ImportResolutionAnalysis::default(),
            &architecture,
        );
        assert_eq!(results[0].matches[0].relevance, 64);
        assert_eq!(results[0].matches[0].line, Some(8));
    }
}
