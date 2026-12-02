//! Deterministic read-only queries over the shared structural result model.
//!
//! The index stores positions into borrowed structural records. It does not
//! copy syntax facts, read files, or resolve relationships. Analyzer
//! capability and each file's parse status remain separate coverage facts.
#![allow(dead_code)] // The query API is broader than its current report consumers.

use super::analyzer::{AnalyzerCapabilities, LanguageId, capabilities_for};
use super::structural::{
    StructuralAnalysis, StructuralDeclaration, StructuralDiagnostic, StructuralFile, StructuralId,
    StructuralImport, StructuralRelationship, StructuralScope, StructuralSymbol,
};
use crate::inspection::{
    ExcludedPath, FileInventoryRecord, LanguageDetection, RepositoryInventory, TraversalWarning,
};
use std::collections::{BTreeMap, BTreeSet};

/// An index over existing records. Its lifetime is tied to the structural
/// analysis; rebuild it after mutating or appending to that analysis.
#[derive(Debug)]
pub struct StructuralIndex<'a> {
    analysis: &'a StructuralAnalysis,
    inventory: Option<&'a RepositoryInventory>,
    capabilities: BTreeMap<LanguageId, AnalyzerCapabilities>,
    files_by_path: LanguagePathMap,
    languages_by_file_path: BTreeMap<String, BTreeSet<LanguageId>>,
    declarations_by_file: LanguagePathMap,
    declarations_by_name: LanguageNameMap,
    declarations_by_scope: BTreeMap<(LanguageId, StructuralId), Vec<usize>>,
    declarations_by_id: BTreeMap<StructuralId, Vec<usize>>,
    symbols_by_name: BTreeMap<String, Vec<usize>>,
    symbols_by_file: LanguagePathMap,
    symbols_by_declaration: BTreeMap<(LanguageId, StructuralId), Vec<usize>>,
    scopes_by_file: LanguagePathMap,
    scopes_by_id: BTreeMap<(LanguageId, StructuralId), Vec<usize>>,
    child_scopes: BTreeMap<(LanguageId, StructuralId), Vec<usize>>,
    root_scopes: BTreeMap<LanguageId, Vec<usize>>,
    imports_by_file: LanguagePathMap,
    relationships_by_source: BTreeMap<StructuralId, Vec<usize>>,
    relationships_by_target: BTreeMap<StructuralId, Vec<usize>>,
    relationships_by_target_path: BTreeMap<String, Vec<usize>>,
    diagnostics_by_file: BTreeMap<String, Vec<usize>>,
    diagnostics: Vec<StructuralIndexDiagnostic>,
}

type LanguagePathMap = BTreeMap<LanguageId, BTreeMap<String, Vec<usize>>>;
type LanguageNameMap = BTreeMap<LanguageId, BTreeMap<String, Vec<usize>>>;

impl<'a> StructuralIndex<'a> {
    /// Builds an index from structural records only. Repository exclusions and
    /// detected-but-unparsed candidates are available only when using
    /// [`with_inventory`](Self::with_inventory).
    pub fn new(analysis: &'a StructuralAnalysis) -> Self {
        Self::build(analysis, None)
    }

    /// Builds an index with bounded inventory records as separate coverage
    /// context. Inventory records are never presented as structural records.
    pub fn with_inventory(
        analysis: &'a StructuralAnalysis,
        inventory: &'a RepositoryInventory,
    ) -> Self {
        Self::build(analysis, Some(inventory))
    }

    fn build(analysis: &'a StructuralAnalysis, inventory: Option<&'a RepositoryInventory>) -> Self {
        let capabilities = LanguageId::ALL
            .iter()
            .copied()
            .map(|language| (language, capabilities_for(language)))
            .collect();
        let mut index = Self {
            analysis,
            inventory,
            capabilities,
            files_by_path: BTreeMap::new(),
            languages_by_file_path: BTreeMap::new(),
            declarations_by_file: BTreeMap::new(),
            declarations_by_name: BTreeMap::new(),
            declarations_by_scope: BTreeMap::new(),
            declarations_by_id: BTreeMap::new(),
            symbols_by_name: BTreeMap::new(),
            symbols_by_file: BTreeMap::new(),
            symbols_by_declaration: BTreeMap::new(),
            scopes_by_file: BTreeMap::new(),
            scopes_by_id: BTreeMap::new(),
            child_scopes: BTreeMap::new(),
            root_scopes: BTreeMap::new(),
            imports_by_file: BTreeMap::new(),
            relationships_by_source: BTreeMap::new(),
            relationships_by_target: BTreeMap::new(),
            relationships_by_target_path: BTreeMap::new(),
            diagnostics_by_file: BTreeMap::new(),
            diagnostics: Vec::new(),
        };
        index.build_lookups();
        index
    }

    fn build_lookups(&mut self) {
        let mut file_ids = BTreeSet::new();
        for (position, file) in self.analysis.files.iter().enumerate() {
            self.files_by_path
                .entry(file.language)
                .or_default()
                .entry(file.path.clone())
                .or_default()
                .push(position);
            self.languages_by_file_path
                .entry(file.path.clone())
                .or_default()
                .insert(file.language);
            if !file_ids.insert((file.language, file.id.clone())) {
                self.diagnostics.push(StructuralIndexDiagnostic {
                    kind: StructuralIndexIssue::DuplicateFileId,
                    record_id: file.id.clone(),
                });
            }
        }

        let mut declaration_ids = BTreeSet::new();
        for (position, declaration) in self.analysis.declarations.iter().enumerate() {
            self.declarations_by_file
                .entry(declaration.language)
                .or_default()
                .entry(declaration.file.clone())
                .or_default()
                .push(position);
            self.declarations_by_name
                .entry(declaration.language)
                .or_default()
                .entry(declaration.name.clone())
                .or_default()
                .push(position);
            self.declarations_by_id
                .entry(declaration.id.clone())
                .or_default()
                .push(position);
            if let Some(parent) = &declaration.parent_scope {
                self.declarations_by_scope
                    .entry((declaration.language, parent.clone()))
                    .or_default()
                    .push(position);
            }
            if !declaration_ids.insert(declaration.id.clone()) {
                self.diagnostics.push(StructuralIndexDiagnostic {
                    kind: StructuralIndexIssue::DuplicateDeclarationId,
                    record_id: declaration.id.clone(),
                });
            }
        }

        let mut symbols_seen = BTreeSet::new();
        for (position, symbol) in self.analysis.symbols.iter().enumerate() {
            self.symbols_by_name
                .entry(symbol.name.clone())
                .or_default()
                .push(position);
            match self.declarations_by_id.get(&symbol.declaration) {
                None => self.diagnostics.push(StructuralIndexDiagnostic {
                    kind: StructuralIndexIssue::MissingSymbolDeclaration,
                    record_id: symbol.id.clone(),
                }),
                Some(declaration_positions) => {
                    if declaration_positions.len() != 1 {
                        self.diagnostics.push(StructuralIndexDiagnostic {
                            kind: StructuralIndexIssue::AmbiguousSymbolDeclaration,
                            record_id: symbol.id.clone(),
                        });
                        continue;
                    }
                    let declaration = &self.analysis.declarations[declaration_positions[0]];
                    if symbols_seen.insert((declaration.language, position)) {
                        self.symbols_by_declaration
                            .entry((declaration.language, symbol.declaration.clone()))
                            .or_default()
                            .push(position);
                        self.symbols_by_file
                            .entry(declaration.language)
                            .or_default()
                            .entry(declaration.file.clone())
                            .or_default()
                            .push(position);
                    }
                }
            }
        }

        let mut scope_ids = BTreeSet::new();
        for (position, scope) in self.analysis.scopes.iter().enumerate() {
            self.scopes_by_file
                .entry(scope.language)
                .or_default()
                .entry(scope.file.clone())
                .or_default()
                .push(position);
            self.scopes_by_id
                .entry((scope.language, scope.id.clone()))
                .or_default()
                .push(position);
            if let Some(parent) = &scope.parent {
                self.child_scopes
                    .entry((scope.language, parent.clone()))
                    .or_default()
                    .push(position);
            } else {
                self.root_scopes
                    .entry(scope.language)
                    .or_default()
                    .push(position);
            }
            if !scope_ids.insert((scope.language, scope.id.clone())) {
                self.diagnostics.push(StructuralIndexDiagnostic {
                    kind: StructuralIndexIssue::DuplicateScopeId,
                    record_id: scope.id.clone(),
                });
            }
        }

        let mut import_ids = BTreeSet::new();
        for (position, import) in self.analysis.imports.iter().enumerate() {
            self.imports_by_file
                .entry(import.language)
                .or_default()
                .entry(import.file.clone())
                .or_default()
                .push(position);
            if !import_ids.insert((import.language, import.id.clone())) {
                self.diagnostics.push(StructuralIndexDiagnostic {
                    kind: StructuralIndexIssue::DuplicateImportId,
                    record_id: import.id.clone(),
                });
            }
        }

        for (position, relationship) in self.analysis.relationships.iter().enumerate() {
            self.relationships_by_source
                .entry(relationship.source.clone())
                .or_default()
                .push(position);
            if let Some(target) = &relationship.target {
                self.relationships_by_target
                    .entry(target.clone())
                    .or_default()
                    .push(position);
            }
            let mut indexed_targets = BTreeSet::new();
            if let Some(target) = &relationship.target {
                indexed_targets.insert(target);
            }
            indexed_targets.extend(relationship.target_candidates.iter());
            for candidate in indexed_targets {
                self.relationships_by_target
                    .entry(candidate.clone())
                    .or_default()
                    .push(position);
            }
            if let Some(target_path) = &relationship.target_path {
                self.relationships_by_target_path
                    .entry(target_path.clone())
                    .or_default()
                    .push(position);
            }
        }

        for (position, diagnostic) in self.analysis.diagnostics.iter().enumerate() {
            self.diagnostics_by_file
                .entry(diagnostic.file.clone())
                .or_default()
                .push(position);
        }
        self.diagnostics.sort_by(|left, right| {
            (left.kind, &left.record_id).cmp(&(right.kind, &right.record_id))
        });
    }

    pub fn capability(&self, language: LanguageId) -> AnalyzerCapabilities {
        self.capabilities
            .get(&language)
            .copied()
            .unwrap_or(AnalyzerCapabilities::UNSUPPORTED)
    }

    /// Returns structural and inventory coverage separately. Inventory-only
    /// paths remain candidates with no structural record; excluded paths are
    /// exposed as repository-level information without assigning them a
    /// language the inventory did not establish.
    pub fn coverage(&self, language: LanguageId) -> LanguageCoverage<'a> {
        let mut files = BTreeMap::<String, FileCoverageBuilder<'a>>::new();
        if let Some(inventory) = self.inventory {
            for record in &inventory.files {
                if !detection_includes(&record.language, language) {
                    continue;
                }
                files
                    .entry(record.path.clone())
                    .or_default()
                    .inventory_records
                    .push(record);
            }
        }
        if let Some(paths) = self.files_by_path.get(&language) {
            for (path, positions) in paths {
                let entry = files.entry(path.clone()).or_default();
                entry.structural_files.extend(
                    positions
                        .iter()
                        .map(|position| &self.analysis.files[*position]),
                );
            }
        }

        let diagnostics: Vec<_> = self
            .analysis
            .diagnostics
            .iter()
            .filter(|diagnostic| {
                self.diagnostic_attribution(&diagnostic.file)
                    == DiagnosticAttribution::Unique(language)
            })
            .collect();
        let ambiguous_diagnostics: Vec<_> = self
            .analysis
            .diagnostics
            .iter()
            .filter(|diagnostic| {
                matches!(
                    self.diagnostic_attribution(&diagnostic.file),
                    DiagnosticAttribution::Ambiguous(ref languages)
                        if languages.contains(&language)
                )
            })
            .collect();
        let unassociated_diagnostics: Vec<_> = self
            .analysis
            .diagnostics
            .iter()
            .filter(|diagnostic| {
                self.diagnostic_attribution(&diagnostic.file) == DiagnosticAttribution::Unassociated
            })
            .collect();
        let files = files
            .into_iter()
            .map(|(path, builder)| FileCoverage {
                path,
                inventory_records: builder.inventory_records,
                structural_files: builder.structural_files,
            })
            .collect();
        LanguageCoverage {
            language,
            capabilities: self.capability(language),
            inventory_available: self.inventory.is_some(),
            files,
            diagnostics,
            ambiguous_diagnostics,
            unassociated_diagnostics,
            inventory_traversal_warnings: self
                .inventory
                .map(|inventory| inventory.traversal_warnings.iter().collect())
                .unwrap_or_default(),
            repository_exclusions_without_language: self
                .inventory
                .map(|inventory| inventory.excluded_paths.iter().collect())
                .unwrap_or_default(),
            inventory_file_exclusions_without_language: self
                .inventory
                .map(|inventory| {
                    inventory
                        .files
                        .iter()
                        .filter(|record| {
                            record.exclusion.is_some()
                                && !matches!(&record.language, LanguageDetection::Detected(_))
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    pub fn index_diagnostics(&self) -> &[StructuralIndexDiagnostic] {
        &self.diagnostics
    }

    pub fn files(&self, language: LanguageId, path: &str) -> StructuralQuery<'a, StructuralFile> {
        self.query(language, self.file_records(language, path))
    }

    /// Lightweight indexed lookup for bounded consumers that already retain
    /// capability/parse coverage separately. Unlike `files`, this does not
    /// rebuild the full language coverage view for every candidate query.
    pub fn file_records(&self, language: LanguageId, path: &str) -> Vec<&'a StructuralFile> {
        self.files_by_path
            .get(&language)
            .and_then(|records| records.get(path))
            .into_iter()
            .flatten()
            .map(|position| &self.analysis.files[*position])
            .collect()
    }

    pub fn files_for_language(&self, language: LanguageId) -> StructuralQuery<'a, StructuralFile> {
        self.query(
            language,
            self.files_by_path
                .get(&language)
                .into_iter()
                .flat_map(|paths| paths.values())
                .flatten()
                .map(|position| &self.analysis.files[*position])
                .collect(),
        )
    }

    pub fn declarations_named(
        &self,
        language: LanguageId,
        name: &str,
    ) -> StructuralQuery<'a, StructuralDeclaration> {
        self.query(
            language,
            self.declaration_records_named(language, name, usize::MAX).0,
        )
    }

    /// Returns at most `limit` indexed declarations and whether more matches
    /// were present. This form avoids constructing coverage for each lookup.
    pub fn declaration_records_named(
        &self,
        language: LanguageId,
        name: &str,
        limit: usize,
    ) -> (Vec<&'a StructuralDeclaration>, bool) {
        let positions = self
            .declarations_by_name
            .get(&language)
            .and_then(|records| records.get(name));
        let count = positions.map_or(0, Vec::len);
        let matches = positions
            .into_iter()
            .flatten()
            .take(limit)
            .map(|position| &self.analysis.declarations[*position])
            .collect();
        (matches, count > limit)
    }

    pub fn declarations_with_id(
        &self,
        language: LanguageId,
        id: &StructuralId,
    ) -> StructuralQuery<'a, StructuralDeclaration> {
        self.query(
            language,
            self.declaration_records_with_id(language, id, usize::MAX).0,
        )
    }

    pub fn declaration_records_with_id(
        &self,
        language: LanguageId,
        id: &StructuralId,
        limit: usize,
    ) -> (Vec<&'a StructuralDeclaration>, bool) {
        let mut matches = Vec::new();
        let mut count = 0;
        for position in self.declarations_by_id.get(id).into_iter().flatten() {
            if self.analysis.declarations[*position].language == language {
                count += 1;
                if matches.len() < limit {
                    matches.push(&self.analysis.declarations[*position]);
                }
            }
        }
        (matches, count > limit)
    }

    pub fn declaration_records_in_file(
        &self,
        language: LanguageId,
        path: &str,
        limit: usize,
    ) -> (Vec<&'a StructuralDeclaration>, bool) {
        let positions = self
            .declarations_by_file
            .get(&language)
            .and_then(|records| records.get(path));
        let count = positions.map_or(0, Vec::len);
        let matches = positions
            .into_iter()
            .flatten()
            .take(limit)
            .map(|position| &self.analysis.declarations[*position])
            .collect();
        (matches, count > limit)
    }

    pub fn declarations_in_file(
        &self,
        language: LanguageId,
        path: &str,
    ) -> StructuralQuery<'a, StructuralDeclaration> {
        self.query(
            language,
            self.declarations_by_file
                .get(&language)
                .and_then(|records| records.get(path))
                .into_iter()
                .flatten()
                .map(|position| &self.analysis.declarations[*position])
                .collect(),
        )
    }

    pub fn declarations_in_scope(
        &self,
        language: LanguageId,
        scope: &StructuralId,
    ) -> StructuralQuery<'a, StructuralDeclaration> {
        self.query(
            language,
            self.declarations_by_scope
                .get(&(language, scope.clone()))
                .into_iter()
                .flatten()
                .map(|position| &self.analysis.declarations[*position])
                .collect(),
        )
    }

    pub fn symbols_named(
        &self,
        language: LanguageId,
        name: &str,
    ) -> StructuralQuery<'a, StructuralSymbol> {
        let matches = self
            .symbols_by_name
            .get(name)
            .into_iter()
            .flatten()
            .filter_map(|position| {
                let symbol = &self.analysis.symbols[*position];
                self.declarations_by_id
                    .get(&symbol.declaration)?
                    .first()
                    .filter(|_| {
                        self.declarations_by_id
                            .get(&symbol.declaration)
                            .is_some_and(|declarations| declarations.len() == 1)
                    })
                    .and_then(|declaration_position| {
                        (self.analysis.declarations[*declaration_position].language == language)
                            .then_some(symbol)
                    })
            })
            .collect();
        self.query(language, matches)
    }

    pub fn symbols_in_file(
        &self,
        language: LanguageId,
        path: &str,
    ) -> StructuralQuery<'a, StructuralSymbol> {
        self.query(
            language,
            self.symbols_by_file
                .get(&language)
                .and_then(|records| records.get(path))
                .into_iter()
                .flatten()
                .map(|position| &self.analysis.symbols[*position])
                .collect(),
        )
    }

    pub fn symbols_for_declaration(
        &self,
        language: LanguageId,
        declaration: &StructuralId,
    ) -> Vec<&'a StructuralSymbol> {
        self.symbols_by_declaration
            .get(&(language, declaration.clone()))
            .into_iter()
            .flatten()
            .map(|position| &self.analysis.symbols[*position])
            .collect()
    }

    pub fn symbol_records_for_declaration(
        &self,
        language: LanguageId,
        declaration: &StructuralId,
        limit: usize,
    ) -> (Vec<&'a StructuralSymbol>, bool) {
        let positions = self
            .symbols_by_declaration
            .get(&(language, declaration.clone()));
        let count = positions.map_or(0, Vec::len);
        let symbols = positions
            .into_iter()
            .flatten()
            .take(limit)
            .map(|position| &self.analysis.symbols[*position])
            .collect();
        (symbols, count > limit)
    }

    pub fn scopes_in_file(
        &self,
        language: LanguageId,
        path: &str,
    ) -> StructuralQuery<'a, StructuralScope> {
        self.query(
            language,
            self.scopes_by_file
                .get(&language)
                .and_then(|records| records.get(path))
                .into_iter()
                .flatten()
                .map(|position| &self.analysis.scopes[*position])
                .collect(),
        )
    }

    pub fn scopes_with_id(
        &self,
        language: LanguageId,
        id: &StructuralId,
    ) -> StructuralQuery<'a, StructuralScope> {
        self.query(
            language,
            self.scopes_by_id
                .get(&(language, id.clone()))
                .into_iter()
                .flatten()
                .map(|position| &self.analysis.scopes[*position])
                .collect(),
        )
    }

    pub fn child_scopes(
        &self,
        language: LanguageId,
        parent: &StructuralId,
    ) -> StructuralQuery<'a, StructuralScope> {
        self.query(
            language,
            self.child_scopes
                .get(&(language, parent.clone()))
                .into_iter()
                .flatten()
                .map(|position| &self.analysis.scopes[*position])
                .collect(),
        )
    }

    pub fn root_scopes(&self, language: LanguageId) -> StructuralQuery<'a, StructuralScope> {
        self.query(
            language,
            self.root_scopes
                .get(&language)
                .into_iter()
                .flatten()
                .map(|position| &self.analysis.scopes[*position])
                .collect(),
        )
    }

    /// Returns parent scopes in nearest-to-farthest order. The walk is bounded
    /// by the number of indexed scopes and reports missing, duplicate, or
    /// cyclic parent links instead of guessing.
    pub fn scope_ancestry(
        &self,
        language: LanguageId,
        scope_id: &StructuralId,
    ) -> ScopeAncestry<'a> {
        let coverage = self.coverage(language);
        let mut ancestry = ScopeAncestry {
            scope: None,
            ancestors: Vec::new(),
            termination: ScopeAncestryTermination::MissingScope,
            coverage,
        };
        let Some(start) = self.scopes_by_id.get(&(language, scope_id.clone())) else {
            return ancestry;
        };
        if start.len() != 1 {
            ancestry.termination = ScopeAncestryTermination::AmbiguousScopeId;
            return ancestry;
        }
        let mut current = &self.analysis.scopes[start[0]];
        ancestry.scope = Some(current);
        let mut visited = BTreeSet::from([current.id.clone()]);
        for _ in 0..self.analysis.scopes.len() {
            let Some(parent_id) = &current.parent else {
                ancestry.termination = ScopeAncestryTermination::Root;
                return ancestry;
            };
            let Some(parent_candidates) = self.scopes_by_id.get(&(language, parent_id.clone()))
            else {
                ancestry.termination = ScopeAncestryTermination::MissingParent;
                return ancestry;
            };
            if parent_candidates.len() != 1 {
                ancestry.termination = ScopeAncestryTermination::AmbiguousScopeId;
                return ancestry;
            }
            if !visited.insert(parent_id.clone()) {
                ancestry.termination = ScopeAncestryTermination::Cycle;
                return ancestry;
            }
            current = &self.analysis.scopes[parent_candidates[0]];
            ancestry.ancestors.push(current);
        }
        ancestry.termination = ScopeAncestryTermination::Cycle;
        ancestry
    }

    pub fn imports_from(
        &self,
        language: LanguageId,
        path: &str,
    ) -> StructuralQuery<'a, StructuralImport> {
        self.query(
            language,
            self.import_records_from(language, path, usize::MAX).0,
        )
    }

    pub fn import_records_from(
        &self,
        language: LanguageId,
        path: &str,
        limit: usize,
    ) -> (Vec<&'a StructuralImport>, bool) {
        let positions = self
            .imports_by_file
            .get(&language)
            .and_then(|records| records.get(path));
        let count = positions.map_or(0, Vec::len);
        let imports = positions
            .into_iter()
            .flatten()
            .take(limit)
            .map(|position| &self.analysis.imports[*position])
            .collect();
        (imports, count > limit)
    }

    pub fn relationships_from(&self, source: &StructuralId) -> Vec<&'a StructuralRelationship> {
        self.relationships_by_source
            .get(source)
            .into_iter()
            .flatten()
            .map(|position| &self.analysis.relationships[*position])
            .collect()
    }

    pub fn relationships_from_limited(
        &self,
        source: &StructuralId,
        limit: usize,
    ) -> (Vec<&'a StructuralRelationship>, bool) {
        let positions = self.relationships_by_source.get(source);
        let count = positions.map_or(0, Vec::len);
        let relationships = positions
            .into_iter()
            .flatten()
            .take(limit)
            .map(|position| &self.analysis.relationships[*position])
            .collect();
        (relationships, count > limit)
    }

    /// Includes direct targets and all explicitly recorded ambiguous target
    /// candidates. Returned relationship records retain their original fields.
    pub fn relationships_to(&self, target: &StructuralId) -> Vec<&'a StructuralRelationship> {
        self.relationships_by_target
            .get(target)
            .into_iter()
            .flatten()
            .map(|position| &self.analysis.relationships[*position])
            .collect()
    }

    pub fn relationships_to_path(&self, path: &str) -> Vec<&'a StructuralRelationship> {
        self.relationships_by_target_path
            .get(path)
            .into_iter()
            .flatten()
            .map(|position| &self.analysis.relationships[*position])
            .collect()
    }

    pub fn diagnostics_for_file(&self, path: &str) -> Vec<&'a StructuralDiagnostic> {
        self.diagnostics_by_file
            .get(path)
            .into_iter()
            .flatten()
            .map(|position| &self.analysis.diagnostics[*position])
            .collect()
    }

    /// Derives diagnostic language only when the exact path occurs in
    /// structural files for one language. Diagnostics without a structural
    /// file or with cross-language path collisions remain unattributed.
    pub fn diagnostic_attribution(&self, path: &str) -> DiagnosticAttribution {
        match self.languages_by_file_path.get(path) {
            None => DiagnosticAttribution::Unassociated,
            Some(languages) if languages.len() == 1 => {
                DiagnosticAttribution::Unique(*languages.first().expect("one language"))
            }
            Some(languages) => {
                DiagnosticAttribution::Ambiguous(languages.iter().copied().collect())
            }
        }
    }

    /// Returns diagnostics only if their path maps to a structural file for
    /// exactly the requested language. The attribution field explains why
    /// the result is empty when a path is ambiguous or has no file record.
    pub fn diagnostics_for_file_in_language(
        &self,
        language: LanguageId,
        path: &str,
    ) -> LanguageDiagnosticQuery<'a> {
        let attribution = self.diagnostic_attribution(path);
        let diagnostics = if attribution == DiagnosticAttribution::Unique(language) {
            self.diagnostics_for_file(path)
        } else {
            Vec::new()
        };
        LanguageDiagnosticQuery {
            language,
            path: path.to_owned(),
            diagnostics,
            attribution,
        }
    }

    fn query<T>(&self, language: LanguageId, matches: Vec<&'a T>) -> StructuralQuery<'a, T> {
        StructuralQuery {
            matches,
            coverage: self.coverage(language),
        }
    }
}

fn detection_includes(detection: &LanguageDetection, language: LanguageId) -> bool {
    match detection {
        LanguageDetection::Detected(found) => *found == language,
        LanguageDetection::Ambiguous(candidates) | LanguageDetection::Unverified(candidates) => {
            candidates.contains(&language)
        }
        LanguageDetection::Unknown => false,
    }
}

#[derive(Debug, Default)]
struct FileCoverageBuilder<'a> {
    inventory_records: Vec<&'a FileInventoryRecord>,
    structural_files: Vec<&'a StructuralFile>,
}

/// Results from one language-scoped query plus independent completeness facts.
#[derive(Debug)]
pub struct StructuralQuery<'a, T> {
    pub matches: Vec<&'a T>,
    pub coverage: LanguageCoverage<'a>,
}

#[derive(Debug)]
pub struct LanguageCoverage<'a> {
    pub language: LanguageId,
    pub capabilities: AnalyzerCapabilities,
    pub inventory_available: bool,
    /// Includes inventory-only candidates, so a missing structural result is
    /// visible without presenting the candidate as an analyzed file.
    pub files: Vec<FileCoverage<'a>>,
    /// Structural diagnostics are path-scoped in the current shared model.
    pub diagnostics: Vec<&'a StructuralDiagnostic>,
    /// Diagnostics whose paths map to structural files in multiple languages.
    pub ambiguous_diagnostics: Vec<&'a StructuralDiagnostic>,
    /// Diagnostics whose paths have no structural file record. These are
    /// exposed separately because a path alone cannot establish language.
    pub unassociated_diagnostics: Vec<&'a StructuralDiagnostic>,
    /// Traversal warnings are retained even when the skipped path has no
    /// detected language and therefore cannot be attributed to one adapter.
    pub inventory_traversal_warnings: Vec<&'a TraversalWarning>,
    /// Inventory exclusions without language evidence cannot be attributed to
    /// this language and are returned separately.
    pub repository_exclusions_without_language: Vec<&'a ExcludedPath>,
    /// Excluded inventory files whose language remains ambiguous, unverified,
    /// or unknown. These are shared repository-level counts, not per-language.
    pub inventory_file_exclusions_without_language: Vec<&'a FileInventoryRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticAttribution {
    Unique(LanguageId),
    Ambiguous(Vec<LanguageId>),
    Unassociated,
}

#[derive(Debug)]
pub struct LanguageDiagnosticQuery<'a> {
    pub language: LanguageId,
    pub path: String,
    pub diagnostics: Vec<&'a StructuralDiagnostic>,
    pub attribution: DiagnosticAttribution,
}

#[derive(Debug)]
pub struct FileCoverage<'a> {
    pub path: String,
    pub inventory_records: Vec<&'a FileInventoryRecord>,
    pub structural_files: Vec<&'a StructuralFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeAncestryTermination {
    Root,
    MissingScope,
    MissingParent,
    AmbiguousScopeId,
    Cycle,
}

#[derive(Debug)]
pub struct ScopeAncestry<'a> {
    pub scope: Option<&'a StructuralScope>,
    /// Ancestors from the immediate parent toward the root.
    pub ancestors: Vec<&'a StructuralScope>,
    pub termination: ScopeAncestryTermination,
    pub coverage: LanguageCoverage<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StructuralIndexIssue {
    DuplicateFileId,
    DuplicateDeclarationId,
    DuplicateScopeId,
    DuplicateImportId,
    MissingSymbolDeclaration,
    AmbiguousSymbolDeclaration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralIndexDiagnostic {
    pub kind: StructuralIndexIssue,
    pub record_id: StructuralId,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::analyzer::CapabilityStatus;
    use crate::analysis::structural::{
        DeclarationForm, DiagnosticKind, DiagnosticStage, ImportKind, ImportResolution,
        JavaScriptSymbolDetails, LanguageImportDetails, LanguageRelationshipDetails,
        LanguageSymbolDetails, ParseStatus, RangePrecision, RelationshipKind, ScopeKind,
        SourceRange, SourceUnitKind, StructuralDeclaration, StructuralDiagnostic, StructuralImport,
        StructuralRelationship, StructuralSymbol, SymbolKind,
    };
    use crate::inspection::{
        DetectionEvidence, ExclusionReason, FileRole, LanguageFileCount, TraversalLimit,
        TraversalWarning,
    };

    fn range(line: usize) -> SourceRange {
        SourceRange {
            start_line: line,
            start_column: Some(0),
            start_byte: Some(line * 10),
            end_line: line,
            end_column: Some(5),
            end_byte: Some(line * 10 + 5),
            precision: RangePrecision::Exact,
        }
    }

    fn file(language: LanguageId, path: &str, parse_status: ParseStatus) -> StructuralFile {
        StructuralFile {
            id: StructuralId(format!("file:{}:{path}", language.as_str())),
            path: path.to_owned(),
            language,
            unit_kind: match language {
                LanguageId::JavaScript => SourceUnitKind::JavaScriptModule,
                LanguageId::Python => SourceUnitKind::PythonModule,
                _ => SourceUnitKind::RustSourceFile,
            },
            parse_status,
        }
    }

    fn declaration(
        language: LanguageId,
        path: &str,
        id: &str,
        name: &str,
        parent_scope: Option<&str>,
    ) -> StructuralDeclaration {
        StructuralDeclaration {
            id: StructuralId(id.to_owned()),
            file: path.to_owned(),
            language,
            name: name.to_owned(),
            kind: SymbolKind::Function,
            form: DeclarationForm::Definition,
            range: range(1),
            parent_scope: parent_scope.map(|id| StructuralId(id.to_owned())),
            details: LanguageSymbolDetails::JavaScript(JavaScriptSymbolDetails::default()),
        }
    }

    fn symbol(declaration: &str, name: &str) -> StructuralSymbol {
        StructuralSymbol {
            id: StructuralId(format!("symbol:{declaration}")),
            declaration: StructuralId(declaration.to_owned()),
            name: name.to_owned(),
            qualified_name: name.to_owned(),
            kind: SymbolKind::Function,
        }
    }

    fn import(
        language: LanguageId,
        path: &str,
        id: &str,
        resolution: ImportResolution,
        target_file: Option<&str>,
    ) -> StructuralImport {
        StructuralImport {
            id: StructuralId(id.to_owned()),
            file: path.to_owned(),
            language,
            spelling: "import item".to_owned(),
            kind: ImportKind::Import,
            range: range(1),
            parent_scope: None,
            resolution,
            target_file: target_file.map(str::to_owned),
            target_symbol: None,
            details: LanguageImportDetails::JavaScript(Default::default()),
        }
    }

    fn inventory(files: Vec<FileInventoryRecord>) -> RepositoryInventory {
        RepositoryInventory {
            files,
            language_counts: vec![LanguageFileCount {
                language: LanguageId::JavaScript,
                files: 1,
                ambiguous_files: 1,
                unverified_files: 1,
            }],
            ecosystems: Vec::new(),
            excluded_paths: vec![ExcludedPath {
                path: "vendor/unknown".to_owned(),
                is_directory: true,
                reason: ExclusionReason::DependencyVendor,
            }],
            traversal_warnings: vec![TraversalWarning {
                path: "src/skipped".to_owned(),
                limit: TraversalLimit::FileCount,
            }],
        }
    }

    #[test]
    fn empty_and_mixed_language_queries_are_deterministic_and_keep_exact_paths() {
        let empty = StructuralAnalysis::default();
        let empty_index = StructuralIndex::new(&empty);
        let empty_query = empty_index.declarations_named(LanguageId::Python, "missing");
        assert!(empty_query.matches.is_empty());
        assert_eq!(
            empty_query.coverage.capabilities.structural,
            CapabilityStatus::Supported
        );

        let path = "src/Space Dir/ExactName.js";
        let mut analysis = StructuralAnalysis::default();
        analysis.files = vec![
            file(LanguageId::JavaScript, path, ParseStatus::Complete),
            file(LanguageId::Python, path, ParseStatus::Partial),
        ];
        analysis.declarations = vec![
            declaration(LanguageId::JavaScript, path, "decl:js", "same", None),
            declaration(LanguageId::Python, path, "decl:py", "same", None),
        ];
        analysis.symbols = vec![symbol("decl:js", "same"), symbol("decl:py", "same")];

        let first = StructuralIndex::new(&analysis);
        let second = StructuralIndex::new(&analysis);
        assert_eq!(
            first
                .declarations_named(LanguageId::JavaScript, "same")
                .matches
                .iter()
                .map(|declaration| declaration.id.0.as_str())
                .collect::<Vec<_>>(),
            second
                .declarations_named(LanguageId::JavaScript, "same")
                .matches
                .iter()
                .map(|declaration| declaration.id.0.as_str())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            first.files(LanguageId::JavaScript, path).matches[0].path,
            path
        );
        assert_eq!(
            first
                .symbols_named(LanguageId::JavaScript, "same")
                .matches
                .len(),
            1
        );
        assert_eq!(
            first
                .symbols_named(LanguageId::Python, "same")
                .matches
                .len(),
            1
        );
        assert_eq!(
            first
                .declarations_named(LanguageId::JavaScript, "same")
                .matches[0]
                .range
                .precision,
            RangePrecision::Exact
        );
    }

    #[test]
    fn explicit_symbol_links_and_scope_ancestry_are_preserved_without_new_edges() {
        let path = "src/nested.js";
        let mut analysis = StructuralAnalysis::default();
        analysis
            .files
            .push(file(LanguageId::JavaScript, path, ParseStatus::Complete));
        analysis.scopes = vec![
            StructuralScope {
                id: StructuralId("scope:root".to_owned()),
                file: path.to_owned(),
                language: LanguageId::JavaScript,
                kind: ScopeKind::JavaScriptModule,
                name: "root".to_owned(),
                range: Some(range(1)),
                parent: None,
            },
            StructuralScope {
                id: StructuralId("scope:nested".to_owned()),
                file: path.to_owned(),
                language: LanguageId::JavaScript,
                kind: ScopeKind::Function,
                name: "nested".to_owned(),
                range: Some(range(2)),
                parent: Some(StructuralId("scope:root".to_owned())),
            },
        ];
        analysis.declarations.push(declaration(
            LanguageId::JavaScript,
            path,
            "decl:child",
            "child",
            Some("scope:nested"),
        ));
        analysis.symbols.push(symbol("decl:child", "child"));

        let index = StructuralIndex::new(&analysis);
        assert_eq!(
            index.symbols_for_declaration(
                LanguageId::JavaScript,
                &StructuralId("decl:child".to_owned()),
            )[0]
            .declaration,
            StructuralId("decl:child".to_owned())
        );
        assert_eq!(
            index
                .declarations_in_scope(LanguageId::JavaScript, &StructuralId("scope:nested".into()))
                .matches[0]
                .parent_scope,
            Some(StructuralId("scope:nested".to_owned()))
        );
        let ancestry = index.scope_ancestry(
            LanguageId::JavaScript,
            &StructuralId("scope:nested".to_owned()),
        );
        assert_eq!(ancestry.termination, ScopeAncestryTermination::Root);
        assert_eq!(ancestry.ancestors.len(), 1);
        assert_eq!(ancestry.ancestors[0].id.0, "scope:root");
        assert!(
            index
                .relationships_from(&StructuralId("scope:root".into()))
                .is_empty()
        );
    }

    #[test]
    fn duplicate_declaration_ids_do_not_assign_a_symbol_to_multiple_languages() {
        let mut analysis = StructuralAnalysis::default();
        analysis.declarations = vec![
            declaration(LanguageId::JavaScript, "a.js", "decl:collision", "f", None),
            declaration(LanguageId::Python, "a.py", "decl:collision", "f", None),
        ];
        analysis.symbols.push(symbol("decl:collision", "f"));

        let index = StructuralIndex::new(&analysis);
        assert_eq!(
            index
                .declarations_with_id(
                    LanguageId::JavaScript,
                    &StructuralId("decl:collision".into())
                )
                .matches
                .len(),
            1
        );
        assert!(
            index
                .symbols_named(LanguageId::JavaScript, "f")
                .matches
                .is_empty()
        );
        assert!(
            index
                .symbols_named(LanguageId::Python, "f")
                .matches
                .is_empty()
        );
        assert!(index.index_diagnostics().iter().any(|diagnostic| {
            diagnostic.kind == StructuralIndexIssue::AmbiguousSymbolDeclaration
        }));
    }

    #[test]
    fn imports_and_relationship_queries_preserve_only_explicit_resolution_evidence() {
        let mut analysis = StructuralAnalysis::default();
        analysis.files.push(file(
            LanguageId::JavaScript,
            "src/a.js",
            ParseStatus::Complete,
        ));
        analysis.imports = vec![
            import(
                LanguageId::JavaScript,
                "src/a.js",
                "imp:resolved",
                ImportResolution::Resolved,
                Some("src/b.js"),
            ),
            import(
                LanguageId::JavaScript,
                "src/a.js",
                "imp:unresolved",
                ImportResolution::Unresolved,
                None,
            ),
            import(
                LanguageId::JavaScript,
                "src/a.js",
                "imp:external",
                ImportResolution::ExternalCandidate,
                None,
            ),
        ];
        analysis.imports.push(import(
            LanguageId::Python,
            "src/py.py",
            "py-import:resolved",
            ImportResolution::Resolved,
            Some("src/py_dep.py"),
        ));
        analysis.relationships = vec![
            StructuralRelationship {
                source: StructuralId("py-import:resolved".to_owned()),
                target: Some(StructuralId("file:python:src/py_dep.py".to_owned())),
                target_candidates: Vec::new(),
                target_path: Some("src/py_dep.py".to_owned()),
                kind: RelationshipKind::ImportTarget,
                details: LanguageRelationshipDetails::PythonImport,
            },
            StructuralRelationship {
                source: StructuralId("py-import:ambiguous".to_owned()),
                target: None,
                target_candidates: vec![
                    StructuralId("decl:one".to_owned()),
                    StructuralId("decl:two".to_owned()),
                ],
                target_path: None,
                kind: RelationshipKind::ImportTarget,
                details: LanguageRelationshipDetails::PythonImport,
            },
        ];

        let index = StructuralIndex::new(&analysis);
        let imports = index.imports_from(LanguageId::JavaScript, "src/a.js");
        assert_eq!(imports.matches.len(), 3);
        assert_eq!(imports.matches[0].resolution, ImportResolution::Resolved);
        assert_eq!(imports.matches[0].target_file.as_deref(), Some("src/b.js"));
        assert_eq!(imports.matches[1].resolution, ImportResolution::Unresolved);
        assert_eq!(
            imports.matches[2].resolution,
            ImportResolution::ExternalCandidate
        );
        assert!(imports.matches[2].target_file.is_none());

        let ambiguous = index.relationships_from(&StructuralId("py-import:ambiguous".to_owned()));
        assert_eq!(ambiguous.len(), 1);
        assert!(ambiguous[0].target.is_none());
        assert_eq!(ambiguous[0].target_candidates.len(), 2);
        assert_eq!(
            index
                .relationships_to(&StructuralId("decl:one".to_owned()))
                .len(),
            1
        );
        assert_eq!(index.relationships_to_path("src/py_dep.py").len(), 1);
        assert!(
            index
                .relationships_from(&StructuralId("imp:external".to_owned()))
                .is_empty()
        );
    }

    #[test]
    fn diagnostic_paths_with_multiple_languages_are_not_attributed() {
        let path = "include/shared.h";
        let mut analysis = StructuralAnalysis::default();
        analysis.files = vec![
            file(LanguageId::C, path, ParseStatus::NotParsed),
            file(LanguageId::Cpp, path, ParseStatus::NotParsed),
        ];
        analysis.diagnostics = vec![
            StructuralDiagnostic {
                file: path.to_owned(),
                range: None,
                stage: DiagnosticStage::TreeSitterParsing,
                kind: DiagnosticKind::Other,
                message: "C adapter skipped ambiguous header".to_owned(),
            },
            StructuralDiagnostic {
                file: path.to_owned(),
                range: None,
                stage: DiagnosticStage::TreeSitterParsing,
                kind: DiagnosticKind::Other,
                message: "C++ adapter skipped ambiguous header".to_owned(),
            },
        ];

        let index = StructuralIndex::new(&analysis);
        let c_query = index.diagnostics_for_file_in_language(LanguageId::C, path);
        assert!(c_query.diagnostics.is_empty());
        assert_eq!(
            c_query.attribution,
            DiagnosticAttribution::Ambiguous(vec![LanguageId::C, LanguageId::Cpp])
        );
        let cpp_coverage = index.coverage(LanguageId::Cpp);
        assert!(cpp_coverage.diagnostics.is_empty());
        assert_eq!(cpp_coverage.ambiguous_diagnostics.len(), 2);
        assert_eq!(index.diagnostics_for_file(path).len(), 2);
    }

    #[test]
    fn diagnostics_without_structural_files_remain_unassociated() {
        let mut analysis = StructuralAnalysis::default();
        analysis.diagnostics.push(StructuralDiagnostic {
            file: "Cargo.toml".to_owned(),
            range: None,
            stage: DiagnosticStage::ImportResolution,
            kind: DiagnosticKind::Other,
            message: "manifest analysis warning".to_owned(),
        });
        let index = StructuralIndex::new(&analysis);

        let query = index.diagnostics_for_file_in_language(LanguageId::Rust, "Cargo.toml");
        assert!(query.diagnostics.is_empty());
        assert_eq!(query.attribution, DiagnosticAttribution::Unassociated);
        assert_eq!(
            index
                .coverage(LanguageId::Rust)
                .unassociated_diagnostics
                .len(),
            1
        );
        assert_eq!(index.diagnostics_for_file("Cargo.toml").len(), 1);
    }

    #[test]
    fn capabilities_parse_status_and_inventory_coverage_remain_separate() {
        let mut analysis = StructuralAnalysis::default();
        analysis.files = vec![
            file(
                LanguageId::JavaScript,
                "src/partial.js",
                ParseStatus::Partial,
            ),
            file(LanguageId::JavaScript, "src/failed.js", ParseStatus::Failed),
            file(
                LanguageId::JavaScript,
                "src/not-parsed.js",
                ParseStatus::NotParsed,
            ),
        ];
        analysis.diagnostics.push(StructuralDiagnostic {
            file: "src/partial.js".to_owned(),
            range: Some(range(1)),
            stage: DiagnosticStage::TreeSitterParsing,
            kind: DiagnosticKind::Parse,
            message: "recoverable syntax error".to_owned(),
        });
        let inventory = inventory(vec![
            FileInventoryRecord {
                path: "src/partial.js".to_owned(),
                language: LanguageDetection::Detected(LanguageId::JavaScript),
                role: FileRole::Source,
                evidence: vec![DetectionEvidence::Extension("js".to_owned())],
                exclusion: None,
            },
            FileInventoryRecord {
                path: "src/excluded.js".to_owned(),
                language: LanguageDetection::Detected(LanguageId::JavaScript),
                role: FileRole::Source,
                evidence: vec![DetectionEvidence::Extension("js".to_owned())],
                exclusion: Some(ExclusionReason::ContentInspectionLimit),
            },
            FileInventoryRecord {
                path: "include/shared.h".to_owned(),
                language: LanguageDetection::Ambiguous(vec![LanguageId::C, LanguageId::Cpp]),
                role: FileRole::Header,
                evidence: vec![DetectionEvidence::Extension("h".to_owned())],
                exclusion: None,
            },
            FileInventoryRecord {
                path: "src/unverified.js".to_owned(),
                language: LanguageDetection::Unverified(vec![LanguageId::JavaScript]),
                role: FileRole::Source,
                evidence: vec![DetectionEvidence::Extension("js".to_owned())],
                exclusion: Some(ExclusionReason::BinaryFile),
            },
            FileInventoryRecord {
                path: "src/main.go".to_owned(),
                language: LanguageDetection::Detected(LanguageId::Go),
                role: FileRole::Source,
                evidence: vec![DetectionEvidence::Extension("go".to_owned())],
                exclusion: None,
            },
        ]);
        let index = StructuralIndex::with_inventory(&analysis, &inventory);

        let partial = index.files(LanguageId::JavaScript, "src/partial.js");
        assert_eq!(
            partial.coverage.capabilities.structural,
            CapabilityStatus::Partial
        );
        assert_eq!(partial.matches[0].parse_status, ParseStatus::Partial);
        assert_eq!(partial.coverage.diagnostics.len(), 1);
        let diagnostic_query =
            index.diagnostics_for_file_in_language(LanguageId::JavaScript, "src/partial.js");
        assert_eq!(diagnostic_query.diagnostics.len(), 1);
        assert_eq!(
            diagnostic_query.attribution,
            DiagnosticAttribution::Unique(LanguageId::JavaScript)
        );
        assert!(partial.coverage.files.iter().any(|file| {
            file.path == "src/excluded.js"
                && file.structural_files.is_empty()
                && file.inventory_records[0].exclusion
                    == Some(ExclusionReason::ContentInspectionLimit)
        }));
        assert!(partial.coverage.files.iter().any(|file| {
            file.path == "src/unverified.js"
                && file.structural_files.is_empty()
                && matches!(
                    file.inventory_records[0].language,
                    LanguageDetection::Unverified(_)
                )
        }));
        let c_coverage = index.coverage(LanguageId::C);
        assert!(c_coverage.files.iter().any(|file| {
            file.path == "include/shared.h"
                && file.structural_files.is_empty()
                && matches!(
                    file.inventory_records[0].language,
                    LanguageDetection::Ambiguous(_)
                )
        }));
        assert_eq!(c_coverage.repository_exclusions_without_language.len(), 1);
        assert_eq!(
            c_coverage.repository_exclusions_without_language[0].path,
            "vendor/unknown"
        );
        assert_eq!(c_coverage.inventory_traversal_warnings.len(), 1);

        assert_eq!(
            index.capability(LanguageId::Rust).structural,
            CapabilityStatus::Partial
        );
        assert_eq!(
            index.capability(LanguageId::Python).structural,
            CapabilityStatus::Supported
        );
        let go = index.files(LanguageId::Go, "src/main.go");
        assert!(go.matches.is_empty());
        assert_eq!(
            go.coverage.capabilities.detection,
            CapabilityStatus::Supported
        );
        assert_eq!(
            go.coverage.capabilities.structural,
            CapabilityStatus::Unsupported
        );
        assert_eq!(
            go.coverage.capabilities.repository_intelligence,
            CapabilityStatus::Unsupported
        );
        assert!(go.coverage.files.iter().any(|file| {
            file.path == "src/main.go"
                && file.structural_files.is_empty()
                && file.inventory_records.len() == 1
        }));

        let coverage = index.coverage(LanguageId::JavaScript);
        let statuses: BTreeMap<_, _> = coverage
            .files
            .iter()
            .filter_map(|file| {
                file.structural_files
                    .first()
                    .map(|structural| (file.path.as_str(), structural.parse_status))
            })
            .collect();
        assert_eq!(statuses["src/partial.js"], ParseStatus::Partial);
        assert_eq!(statuses["src/failed.js"], ParseStatus::Failed);
        assert_eq!(statuses["src/not-parsed.js"], ParseStatus::NotParsed);
    }

    #[test]
    fn index_does_not_change_the_shared_model_or_create_containment_relationships() {
        let mut analysis = StructuralAnalysis::default();
        analysis.files.push(file(
            LanguageId::JavaScript,
            "src/a.js",
            ParseStatus::Complete,
        ));
        analysis.declarations.push(declaration(
            LanguageId::JavaScript,
            "src/a.js",
            "decl:a",
            "a",
            Some("scope:a"),
        ));
        let before = analysis.clone();
        let index = StructuralIndex::new(&analysis);
        assert_eq!(analysis, before);
        assert!(
            index
                .relationships_from(&StructuralId("scope:a".to_owned()))
                .is_empty()
        );
        assert_eq!(
            index
                .declarations_named(LanguageId::JavaScript, "a")
                .matches
                .len(),
            1
        );
    }
}
