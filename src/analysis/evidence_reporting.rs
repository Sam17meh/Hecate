//! Shared terminology and bounded repository coverage summaries for reports.
//!
//! These types describe evidence provenance and analysis limits. They do not
//! decide whether an issue is valid or whether a candidate is semantically relevant.
#![allow(dead_code)] // Some shared report fields serve consumers added in later steps.

use super::analyzer::{AnalyzerCapabilities, CapabilityStatus, LanguageId};
use super::structural::ParseStatus;
use super::structural_index::{LanguageCoverage, StructuralIndex};
use crate::inspection::{ExclusionReason, LanguageDetection, TraversalLimit};
use std::collections::{BTreeSet, HashSet};

pub const STRUCTURAL_REPORT_LIMITATION: &str = "A complete parse reports parser status only; it does not establish full language or semantic understanding.";
const MAX_COVERAGE_LANGUAGES: usize = 32;
const MAX_COVERAGE_DETAILS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EvidenceSource {
    ExactIssuePathReference,
    ExactIssueIdentifierReference,
    LegacyHeuristicDiscoveryMatch,
    StructuralFile,
    StructuralDeclaration,
    ExplicitImport,
    ExplicitRelationship,
    RustTestGapSignal,
    FilenameTestPathHeuristic,
    StructuralFilenameTokenHeuristic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ObservedFact {
    IssueTextNamesPath,
    IssueTextNamesIdentifier,
    LegacyDiscoveryMatchRecorded,
    StructuralFileRecorded,
    DeclarationRecorded,
    ImportRecorded,
    RelationshipRecorded,
    RustTestGapSignalRecorded,
    TestPathNameOverlapObserved,
    FilenameTokenOverlapObserved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum IssueLink {
    ExactTextReference,
    HeuristicLead,
    RecordedContext,
    NoLinkEstablished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LanguageDetectionState {
    Established,
    Ambiguous,
    Unverified,
    Unknown,
    NotApplicable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StructuralAnalysisState {
    pub language: Option<LanguageId>,
    pub detection: LanguageDetectionState,
    pub capability: Option<CapabilityStatus>,
    pub parse_status: Option<ParseStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceAnalysisState {
    NotApplicable,
    Structural(StructuralAnalysisState),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EvidenceUncertainty {
    HeuristicEvidence,
    CausalityUnverified,
    AmbiguousCandidates,
    PartialParse,
    ParseFailed,
    NotParsed,
    InventoryOnly,
    UnsupportedLanguage,
    StructuralCapabilityPartial,
    UnresolvedRelationship,
    EvidenceTruncated,
    IssueTextFieldNotRecorded,
    TestRelevanceUnverified,
    TargetAnalysisUnavailable,
    DiagnosticAttributionAmbiguous,
    NoSupportingEvidence,
    NoIssueLinkEvidence,
}

/// A report-facing evidence atom. Its fields keep provenance, observation,
/// issue linkage, parser state, and uncertainty independent of one another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportEvidence {
    pub source: EvidenceSource,
    pub observed_fact: ObservedFact,
    pub issue_link: IssueLink,
    pub analysis: EvidenceAnalysisState,
    uncertainties: BTreeSet<EvidenceUncertainty>,
}

impl ReportEvidence {
    pub fn new(
        source: EvidenceSource,
        observed_fact: ObservedFact,
        issue_link: IssueLink,
        analysis: EvidenceAnalysisState,
        uncertainties: impl IntoIterator<Item = EvidenceUncertainty>,
    ) -> Self {
        Self {
            source,
            observed_fact,
            issue_link,
            analysis,
            uncertainties: uncertainties.into_iter().collect(),
        }
    }

    pub fn uncertainties(&self) -> impl Iterator<Item = EvidenceUncertainty> + '_ {
        self.uncertainties.iter().copied()
    }
}

/// Stable, plain-language terms shared by discovery and planning reports.
pub fn evidence_source_label(source: EvidenceSource) -> &'static str {
    match source {
        EvidenceSource::ExactIssuePathReference => "exact issue path reference",
        EvidenceSource::ExactIssueIdentifierReference => "exact issue identifier reference",
        EvidenceSource::LegacyHeuristicDiscoveryMatch => "legacy heuristic discovery match",
        EvidenceSource::StructuralFile => "structural file record",
        EvidenceSource::StructuralDeclaration => "structural declaration",
        EvidenceSource::ExplicitImport => "explicit import record",
        EvidenceSource::ExplicitRelationship => "explicit relationship record",
        EvidenceSource::RustTestGapSignal => "Rust test-gap signal",
        EvidenceSource::FilenameTestPathHeuristic => "filename-based test-path heuristic",
        EvidenceSource::StructuralFilenameTokenHeuristic => "structural filename-token heuristic",
    }
}

pub fn observed_fact_label(fact: ObservedFact) -> &'static str {
    match fact {
        ObservedFact::IssueTextNamesPath => "issue text names a path",
        ObservedFact::IssueTextNamesIdentifier => "issue text names an identifier",
        ObservedFact::LegacyDiscoveryMatchRecorded => "legacy discovery match was recorded",
        ObservedFact::StructuralFileRecorded => "structural file record exists",
        ObservedFact::DeclarationRecorded => "declaration is present in parsed syntax",
        ObservedFact::ImportRecorded => "import is present in parsed syntax",
        ObservedFact::RelationshipRecorded => "relationship is explicitly recorded",
        ObservedFact::RustTestGapSignalRecorded => "Rust test-gap analyzer emitted a signal",
        ObservedFact::TestPathNameOverlapObserved => "test-path name overlap was observed",
        ObservedFact::FilenameTokenOverlapObserved => "filename-token overlap was observed",
    }
}

pub fn issue_link_label(link: IssueLink) -> &'static str {
    match link {
        IssueLink::ExactTextReference => "exact text reference; relevance unverified",
        IssueLink::HeuristicLead => "heuristic lead; relevance unverified",
        IssueLink::RecordedContext => "recorded repository context; issue link unverified",
        IssueLink::NoLinkEstablished => "no issue link established",
    }
}

pub fn evidence_uncertainty_label(uncertainty: EvidenceUncertainty) -> &'static str {
    match uncertainty {
        EvidenceUncertainty::HeuristicEvidence => "some matching evidence is heuristic",
        EvidenceUncertainty::CausalityUnverified => {
            "syntax or reference evidence does not prove this candidate causes the issue"
        }
        EvidenceUncertainty::AmbiguousCandidates => {
            "multiple or ambiguous candidates were retained"
        }
        EvidenceUncertainty::PartialParse => "parse or language coverage is partial",
        EvidenceUncertainty::ParseFailed => "parsing failed for this file",
        EvidenceUncertainty::NotParsed => "this file was not parsed",
        EvidenceUncertainty::InventoryOnly => {
            "inventory detected this path, but no structural record was produced"
        }
        EvidenceUncertainty::UnsupportedLanguage => {
            "structural analysis is unsupported for this language"
        }
        EvidenceUncertainty::StructuralCapabilityPartial => {
            "the language structural analyzer has partial capability"
        }
        EvidenceUncertainty::UnresolvedRelationship => {
            "the recorded relationship has no resolved target"
        }
        EvidenceUncertainty::EvidenceTruncated => "some evidence was omitted by a configured limit",
        EvidenceUncertainty::IssueTextFieldNotRecorded => {
            "the issue text field containing the reference was not recorded"
        }
        EvidenceUncertainty::TestRelevanceUnverified => "test relevance is unverified",
        EvidenceUncertainty::TargetAnalysisUnavailable => "target analysis status is unavailable",
        EvidenceUncertainty::DiagnosticAttributionAmbiguous => {
            "diagnostic language attribution is ambiguous"
        }
        EvidenceUncertainty::NoSupportingEvidence => "no supporting evidence was recorded",
        EvidenceUncertainty::NoIssueLinkEvidence => "no issue link was established",
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CapabilityCounts {
    pub supported: usize,
    pub partial: usize,
    pub unsupported: usize,
}

impl CapabilityCounts {
    fn include(&mut self, status: CapabilityStatus) {
        match status {
            CapabilityStatus::Supported => self.supported += 1,
            CapabilityStatus::Partial => self.partial += 1,
            CapabilityStatus::Unsupported => self.unsupported += 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageCoverageSummary {
    pub language: LanguageId,
    pub capabilities: AnalyzerCapabilities,
    pub inventory_available: bool,
    /// Unique, confidently attributed inventory paths with this parser status.
    pub complete_parse_files: usize,
    pub partial_parse_files: usize,
    pub failed_parse_files: usize,
    pub not_parsed_files: usize,
    /// Confidently attributed, eligible inventory paths with no structural file.
    pub inventory_only_candidates: usize,
    pub ambiguous_language_candidates: usize,
    pub unverified_language_candidates: usize,
    pub excluded_files: usize,
    /// Structural paths for which inventory supplies no candidate record for
    /// this language. These are not included in inventory parse counts.
    pub structural_files_without_inventory_language_candidate: usize,
    /// Duplicate structural file records for a single language/path; not counted
    /// as a successful parse because the summary cannot choose between records.
    pub duplicate_structural_paths: usize,
    pub attributed_diagnostics: usize,
    pub ambiguous_diagnostics: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiagnosticCounts {
    pub attributed: usize,
    pub ambiguous: usize,
    pub unassociated: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraversalWarningSummary {
    pub path: String,
    pub limit: TraversalLimit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnattributedExclusionSummary {
    pub path: String,
    pub is_directory: bool,
    pub reason: ExclusionReason,
}

/// Bounded counts and examples. There is deliberately no overall coverage
/// percentage because the inventory is not a denominator for semantic relevance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceCoverageSummary {
    pub inventory_available: bool,
    pub inventory_truncated: bool,
    pub languages: Vec<LanguageCoverageSummary>,
    pub structural_capabilities: CapabilityCounts,
    pub repository_intelligence_capabilities: CapabilityCounts,
    pub diagnostics: DiagnosticCounts,
    /// Excluded inventory paths and files whose language is not established.
    pub repository_exclusions_without_language: usize,
    pub unattributed_exclusion_examples: Vec<UnattributedExclusionSummary>,
    pub traversal_warning_count: usize,
    pub traversal_warnings: Vec<TraversalWarningSummary>,
    /// True when bounded warning or exclusion examples omit additional records.
    pub details_truncated: bool,
}

pub fn build_evidence_coverage(index: &StructuralIndex<'_>) -> EvidenceCoverageSummary {
    let mut languages = Vec::new();
    let mut structural_capabilities = CapabilityCounts::default();
    let mut repository_intelligence_capabilities = CapabilityCounts::default();
    let mut attributed_ids = HashSet::new();
    let mut ambiguous_ids = HashSet::new();
    let mut unassociated_ids = HashSet::new();
    let mut inventory_available = false;
    let mut repository_exclusions_without_language = 0;
    let mut unattributed_exclusion_examples = Vec::new();
    let mut traversal_warnings = Vec::new();
    let mut details_truncated = false;
    let mut traversal_warning_count = 0;
    let mut repository_context_read = false;

    for language in LanguageId::ALL.iter().copied().take(MAX_COVERAGE_LANGUAGES) {
        let coverage = index.coverage(language);
        let language_summary = summarize_language(&coverage);
        structural_capabilities.include(language_summary.capabilities.structural);
        repository_intelligence_capabilities
            .include(language_summary.capabilities.repository_intelligence);
        languages.push(language_summary);
        attributed_ids.extend(
            coverage
                .diagnostics
                .iter()
                .map(|diagnostic| *diagnostic as *const _ as usize),
        );
        ambiguous_ids.extend(
            coverage
                .ambiguous_diagnostics
                .iter()
                .map(|diagnostic| *diagnostic as *const _ as usize),
        );
        unassociated_ids.extend(
            coverage
                .unassociated_diagnostics
                .iter()
                .map(|diagnostic| *diagnostic as *const _ as usize),
        );
        if !repository_context_read {
            inventory_available = coverage.inventory_available;
            repository_exclusions_without_language = coverage
                .repository_exclusions_without_language
                .len()
                .saturating_add(coverage.inventory_file_exclusions_without_language.len());
            details_truncated |= repository_exclusions_without_language > MAX_COVERAGE_DETAILS;
            unattributed_exclusion_examples = coverage
                .repository_exclusions_without_language
                .iter()
                .map(|excluded| UnattributedExclusionSummary {
                    path: excluded.path.clone(),
                    is_directory: excluded.is_directory,
                    reason: excluded.reason,
                })
                .chain(
                    coverage
                        .inventory_file_exclusions_without_language
                        .iter()
                        .filter_map(|record| {
                            record.exclusion.map(|reason| UnattributedExclusionSummary {
                                path: record.path.clone(),
                                is_directory: false,
                                reason,
                            })
                        }),
                )
                .take(MAX_COVERAGE_DETAILS)
                .collect();
            traversal_warning_count = coverage.inventory_traversal_warnings.len();
            details_truncated |= traversal_warning_count > MAX_COVERAGE_DETAILS;
            traversal_warnings = coverage
                .inventory_traversal_warnings
                .iter()
                .take(MAX_COVERAGE_DETAILS)
                .map(|warning| TraversalWarningSummary {
                    path: warning.path.clone(),
                    limit: warning.limit,
                })
                .collect();
            repository_context_read = true;
        }
    }
    EvidenceCoverageSummary {
        inventory_available,
        inventory_truncated: traversal_warning_count > 0,
        languages,
        structural_capabilities,
        repository_intelligence_capabilities,
        diagnostics: DiagnosticCounts {
            attributed: attributed_ids.len(),
            ambiguous: ambiguous_ids.len(),
            unassociated: unassociated_ids.len(),
        },
        repository_exclusions_without_language,
        unattributed_exclusion_examples,
        traversal_warning_count,
        traversal_warnings,
        details_truncated,
    }
}

fn summarize_language(coverage: &LanguageCoverage<'_>) -> LanguageCoverageSummary {
    let language = coverage.language;
    let mut summary = LanguageCoverageSummary {
        language,
        capabilities: coverage.capabilities,
        inventory_available: coverage.inventory_available,
        complete_parse_files: 0,
        partial_parse_files: 0,
        failed_parse_files: 0,
        not_parsed_files: 0,
        inventory_only_candidates: 0,
        ambiguous_language_candidates: 0,
        unverified_language_candidates: 0,
        excluded_files: 0,
        structural_files_without_inventory_language_candidate: 0,
        duplicate_structural_paths: 0,
        attributed_diagnostics: coverage.diagnostics.len(),
        ambiguous_diagnostics: coverage.ambiguous_diagnostics.len(),
    };

    for file in &coverage.files {
        if file.inventory_records.is_empty() {
            if !file.structural_files.is_empty() {
                summary.structural_files_without_inventory_language_candidate += 1;
            }
            continue;
        }

        let ambiguous = file
            .inventory_records
            .iter()
            .any(|record| matches!(record.language, LanguageDetection::Ambiguous(_)));
        let unverified = file
            .inventory_records
            .iter()
            .any(|record| matches!(record.language, LanguageDetection::Unverified(_)));
        let excluded = file
            .inventory_records
            .iter()
            .any(|record| record.exclusion.is_some());
        if ambiguous {
            summary.ambiguous_language_candidates += 1;
        }
        if unverified {
            summary.unverified_language_candidates += 1;
        }
        let language_established = file
            .inventory_records
            .iter()
            .all(|record| record.language == LanguageDetection::Detected(language));
        if !language_established || ambiguous || unverified {
            continue;
        }

        if excluded {
            summary.excluded_files += 1;
            continue;
        }

        match file.structural_files.as_slice() {
            [] => summary.inventory_only_candidates += 1,
            [structural] => match structural.parse_status {
                ParseStatus::Complete => summary.complete_parse_files += 1,
                ParseStatus::Partial => summary.partial_parse_files += 1,
                ParseStatus::Failed => summary.failed_parse_files += 1,
                ParseStatus::NotParsed => summary.not_parsed_files += 1,
            },
            _ => summary.duplicate_structural_paths += 1,
        }
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::analyzer::LanguageId;
    use crate::analysis::structural::{
        DiagnosticKind, DiagnosticStage, SourceUnitKind, StructuralAnalysis, StructuralDiagnostic,
        StructuralFile, StructuralId,
    };
    use crate::analysis::structural_index::StructuralIndex;
    use crate::inspection::{
        DetectionEvidence, ExcludedPath, FileInventoryRecord, FileRole, LanguageDetection,
        RepositoryInventory, TraversalWarning,
    };

    fn inventory_record(
        path: &str,
        language: LanguageDetection,
        exclusion: Option<ExclusionReason>,
    ) -> FileInventoryRecord {
        FileInventoryRecord {
            path: path.into(),
            language,
            role: FileRole::Source,
            evidence: vec![DetectionEvidence::Extension("fixture".into())],
            exclusion,
        }
    }

    fn structural_file(language: LanguageId, path: &str, status: ParseStatus) -> StructuralFile {
        StructuralFile {
            id: StructuralId(format!("file:{}:{path}", language.as_str())),
            path: path.into(),
            language,
            unit_kind: match language {
                LanguageId::Rust => SourceUnitKind::RustSourceFile,
                LanguageId::Python => SourceUnitKind::PythonModule,
                LanguageId::Java => SourceUnitKind::JavaCompilationUnit,
                LanguageId::C => SourceUnitKind::CHeader,
                LanguageId::Cpp => SourceUnitKind::CppHeader,
                LanguageId::JavaScript => SourceUnitKind::JavaScriptModule,
                LanguageId::TypeScript => SourceUnitKind::TypeScriptModule,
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
                LanguageId::Go => SourceUnitKind::GoSourceFile,
            },
            parse_status: status,
        }
    }

    #[test]
    fn report_evidence_keeps_provenance_link_analysis_and_uncertainty_separate() {
        let item = ReportEvidence::new(
            EvidenceSource::ExactIssuePathReference,
            ObservedFact::IssueTextNamesPath,
            IssueLink::ExactTextReference,
            EvidenceAnalysisState::Structural(StructuralAnalysisState {
                language: Some(LanguageId::Python),
                detection: LanguageDetectionState::Established,
                capability: Some(CapabilityStatus::Supported),
                parse_status: Some(ParseStatus::Partial),
            }),
            [
                EvidenceUncertainty::PartialParse,
                EvidenceUncertainty::CausalityUnverified,
            ],
        );
        assert_eq!(item.source, EvidenceSource::ExactIssuePathReference);
        assert_eq!(item.observed_fact, ObservedFact::IssueTextNamesPath);
        assert_eq!(item.issue_link, IssueLink::ExactTextReference);
        assert!(matches!(
            item.analysis,
            EvidenceAnalysisState::Structural(StructuralAnalysisState {
                capability: Some(CapabilityStatus::Supported),
                parse_status: Some(ParseStatus::Partial),
                ..
            })
        ));
        assert_eq!(item.uncertainties().count(), 2);
        assert!(STRUCTURAL_REPORT_LIMITATION.contains("does not establish"));
    }

    #[test]
    fn evidence_uncertainties_are_deduplicated_and_finitely_bounded_by_the_enum() {
        let item = ReportEvidence::new(
            EvidenceSource::LegacyHeuristicDiscoveryMatch,
            ObservedFact::LegacyDiscoveryMatchRecorded,
            IssueLink::HeuristicLead,
            EvidenceAnalysisState::NotApplicable,
            [
                EvidenceUncertainty::HeuristicEvidence,
                EvidenceUncertainty::HeuristicEvidence,
                EvidenceUncertainty::CausalityUnverified,
                EvidenceUncertainty::AmbiguousCandidates,
            ],
        );
        assert_eq!(item.uncertainties().count(), 3);
    }

    #[test]
    fn coverage_counts_inventory_parse_states_and_keeps_ambiguous_excluded_and_unverified_out() {
        let mut structural = StructuralAnalysis::default();
        for (language, path, status) in [
            (LanguageId::Rust, "src/complete.rs", ParseStatus::Complete),
            (LanguageId::Rust, "src/partial.rs", ParseStatus::Partial),
            (LanguageId::Rust, "src/failed.rs", ParseStatus::Failed),
            (
                LanguageId::Rust,
                "src/not-parsed.rs",
                ParseStatus::NotParsed,
            ),
            (LanguageId::Rust, "src/excluded.rs", ParseStatus::Complete),
            (LanguageId::Python, "pkg/partial.py", ParseStatus::Partial),
            (LanguageId::Java, "src/ambiguous.h", ParseStatus::Complete),
            (LanguageId::C, "src/ambiguous.h", ParseStatus::Complete),
            (LanguageId::C, "src/unverified.c", ParseStatus::Complete),
        ] {
            structural
                .files
                .push(structural_file(language, path, status));
        }
        structural.diagnostics.push(StructuralDiagnostic {
            file: "src/ambiguous.h".into(),
            range: None,
            stage: DiagnosticStage::TreeSitterParsing,
            kind: DiagnosticKind::Parse,
            message: "shared path diagnostic".into(),
        });
        structural.diagnostics.push(StructuralDiagnostic {
            file: "outside/inventory.rs".into(),
            range: None,
            stage: DiagnosticStage::TreeSitterParsing,
            kind: DiagnosticKind::Read,
            message: "no structural file".into(),
        });
        let inventory = RepositoryInventory {
            files: vec![
                inventory_record(
                    "src/complete.rs",
                    LanguageDetection::Detected(LanguageId::Rust),
                    None,
                ),
                inventory_record(
                    "src/partial.rs",
                    LanguageDetection::Detected(LanguageId::Rust),
                    None,
                ),
                inventory_record(
                    "src/failed.rs",
                    LanguageDetection::Detected(LanguageId::Rust),
                    None,
                ),
                inventory_record(
                    "src/not-parsed.rs",
                    LanguageDetection::Detected(LanguageId::Rust),
                    None,
                ),
                inventory_record(
                    "src/inventory-only.rs",
                    LanguageDetection::Detected(LanguageId::Rust),
                    None,
                ),
                inventory_record(
                    "src/excluded.rs",
                    LanguageDetection::Detected(LanguageId::Rust),
                    Some(ExclusionReason::BuildOutput),
                ),
                inventory_record(
                    "pkg/partial.py",
                    LanguageDetection::Detected(LanguageId::Python),
                    None,
                ),
                inventory_record(
                    "src/ambiguous.h",
                    LanguageDetection::Ambiguous(vec![LanguageId::C, LanguageId::Java]),
                    None,
                ),
                inventory_record(
                    "src/unverified.c",
                    LanguageDetection::Unverified(vec![LanguageId::C]),
                    None,
                ),
            ],
            excluded_paths: vec![ExcludedPath {
                path: "vendor".into(),
                is_directory: true,
                reason: ExclusionReason::DependencyVendor,
            }],
            traversal_warnings: vec![TraversalWarning {
                path: "src".into(),
                limit: TraversalLimit::FileCount,
            }],
            ..RepositoryInventory::default()
        };
        let index = StructuralIndex::with_inventory(&structural, &inventory);
        let summary = build_evidence_coverage(&index);
        let rust = summary
            .languages
            .iter()
            .find(|item| item.language == LanguageId::Rust)
            .unwrap();
        assert_eq!(rust.complete_parse_files, 1);
        assert_eq!(rust.partial_parse_files, 1);
        assert_eq!(rust.failed_parse_files, 1);
        assert_eq!(rust.not_parsed_files, 1);
        assert_eq!(rust.inventory_only_candidates, 1);
        assert_eq!(rust.excluded_files, 1);
        assert_eq!(rust.ambiguous_language_candidates, 0);
        assert_eq!(rust.unverified_language_candidates, 0);

        let c = summary
            .languages
            .iter()
            .find(|item| item.language == LanguageId::C)
            .unwrap();
        assert_eq!(c.ambiguous_language_candidates, 1);
        assert_eq!(c.unverified_language_candidates, 1);
        assert_eq!(c.complete_parse_files, 0);
        assert_eq!(c.structural_files_without_inventory_language_candidate, 0);
        let java = summary
            .languages
            .iter()
            .find(|item| item.language == LanguageId::Java)
            .unwrap();
        assert_eq!(java.ambiguous_language_candidates, 1);
        assert_eq!(java.complete_parse_files, 0);
        let python = summary
            .languages
            .iter()
            .find(|item| item.language == LanguageId::Python)
            .unwrap();
        assert_eq!(python.partial_parse_files, 1);
        assert_eq!(python.capabilities.structural, CapabilityStatus::Supported);
        assert_eq!(c.capabilities.structural, CapabilityStatus::Partial);

        let go = summary
            .languages
            .iter()
            .find(|item| item.language == LanguageId::Go)
            .unwrap();
        assert_eq!(go.capabilities.structural, CapabilityStatus::Unsupported);
        assert_eq!(go.inventory_only_candidates, 0);
        assert_eq!(summary.repository_exclusions_without_language, 1);
        assert_eq!(summary.traversal_warning_count, 1);
        assert!(summary.inventory_truncated);
        assert_eq!(summary.diagnostics.attributed, 0);
        assert_eq!(summary.diagnostics.ambiguous, 1);
        assert_eq!(summary.diagnostics.unassociated, 1);
        assert!(summary.structural_capabilities.partial > 0);
        assert!(summary.structural_capabilities.unsupported > 0);
    }

    #[test]
    fn excluded_files_without_established_language_stay_at_repository_level() {
        let structural = StructuralAnalysis {
            files: vec![
                structural_file(LanguageId::C, "src/ambiguous.h", ParseStatus::Complete),
                structural_file(LanguageId::Cpp, "src/ambiguous.h", ParseStatus::Complete),
                structural_file(LanguageId::C, "src/unverified.c", ParseStatus::Complete),
            ],
            ..StructuralAnalysis::default()
        };
        let inventory = RepositoryInventory {
            files: vec![
                inventory_record(
                    "src/ambiguous.h",
                    LanguageDetection::Ambiguous(vec![LanguageId::C, LanguageId::Cpp]),
                    Some(ExclusionReason::BinaryFile),
                ),
                inventory_record(
                    "src/unverified.c",
                    LanguageDetection::Unverified(vec![LanguageId::C]),
                    Some(ExclusionReason::ContentInspectionLimit),
                ),
                inventory_record(
                    "src/unknown.bin",
                    LanguageDetection::Unknown,
                    Some(ExclusionReason::UnreadableFile),
                ),
                inventory_record(
                    "src/excluded.rs",
                    LanguageDetection::Detected(LanguageId::Rust),
                    Some(ExclusionReason::BuildOutput),
                ),
            ],
            excluded_paths: vec![ExcludedPath {
                path: "vendor".into(),
                is_directory: true,
                reason: ExclusionReason::DependencyVendor,
            }],
            ..RepositoryInventory::default()
        };
        let index = StructuralIndex::with_inventory(&structural, &inventory);
        let summary = build_evidence_coverage(&index);
        let coverage = |language| {
            summary
                .languages
                .iter()
                .find(|item| item.language == language)
                .unwrap()
        };

        assert_eq!(coverage(LanguageId::C).ambiguous_language_candidates, 1);
        assert_eq!(coverage(LanguageId::C).unverified_language_candidates, 1);
        assert_eq!(coverage(LanguageId::C).excluded_files, 0);
        assert_eq!(coverage(LanguageId::C).complete_parse_files, 0);
        assert_eq!(coverage(LanguageId::Cpp).ambiguous_language_candidates, 1);
        assert_eq!(coverage(LanguageId::Cpp).excluded_files, 0);
        assert_eq!(coverage(LanguageId::Cpp).complete_parse_files, 0);
        assert_eq!(coverage(LanguageId::Rust).excluded_files, 1);
        assert_eq!(summary.repository_exclusions_without_language, 4);
        let unattributed_paths: BTreeSet<_> = summary
            .unattributed_exclusion_examples
            .iter()
            .map(|example| example.path.as_str())
            .collect();
        assert_eq!(unattributed_paths.len(), 4);
        assert!(unattributed_paths.contains("src/ambiguous.h"));
        assert!(unattributed_paths.contains("src/unverified.c"));
        assert!(unattributed_paths.contains("src/unknown.bin"));
        assert!(unattributed_paths.contains("vendor"));
    }

    #[test]
    fn coverage_is_deterministic_bounded_and_has_no_overall_percentage() {
        let mut inventory = RepositoryInventory::default();
        inventory.excluded_paths = (0..MAX_COVERAGE_DETAILS + 3)
            .map(|index| ExcludedPath {
                path: format!("unattributed/{index}"),
                is_directory: false,
                reason: ExclusionReason::UnreadableFile,
            })
            .collect();
        inventory.traversal_warnings = (0..MAX_COVERAGE_DETAILS + 2)
            .map(|index| TraversalWarning {
                path: format!("limited/{index}"),
                limit: TraversalLimit::TotalEntries,
            })
            .collect();
        let structural = StructuralAnalysis::default();
        let index = StructuralIndex::with_inventory(&structural, &inventory);
        let first = build_evidence_coverage(&index);
        let second = build_evidence_coverage(&index);
        assert_eq!(first, second);
        assert_eq!(
            first.languages.len(),
            LanguageId::ALL.len().min(MAX_COVERAGE_LANGUAGES)
        );
        assert_eq!(
            first.unattributed_exclusion_examples.len(),
            MAX_COVERAGE_DETAILS
        );
        assert_eq!(first.traversal_warnings.len(), MAX_COVERAGE_DETAILS);
        assert_eq!(
            first.repository_exclusions_without_language,
            MAX_COVERAGE_DETAILS + 3
        );
        assert_eq!(first.traversal_warning_count, MAX_COVERAGE_DETAILS + 2);
        assert!(first.details_truncated);
        assert!(first.inventory_truncated);
        let rendered_debug = format!("{first:?}");
        assert!(!rendered_debug.contains("coverage_percent"));
        assert!(!rendered_debug.contains("semantic_understanding: Supported"));
    }

    #[test]
    fn structural_records_without_inventory_language_candidates_are_not_inventory_parses() {
        let structural = StructuralAnalysis {
            files: vec![structural_file(
                LanguageId::Rust,
                "src/lib.rs",
                ParseStatus::Complete,
            )],
            ..StructuralAnalysis::default()
        };
        let index = StructuralIndex::new(&structural);
        let summary = build_evidence_coverage(&index);
        let rust = summary
            .languages
            .iter()
            .find(|item| item.language == LanguageId::Rust)
            .unwrap();
        assert!(!rust.inventory_available);
        assert_eq!(rust.complete_parse_files, 0);
        assert_eq!(
            rust.structural_files_without_inventory_language_candidate,
            1
        );

        let inventory = RepositoryInventory {
            files: vec![inventory_record(
                "src/lib.rs",
                LanguageDetection::Detected(LanguageId::Python),
                None,
            )],
            ..RepositoryInventory::default()
        };
        let index = StructuralIndex::with_inventory(&structural, &inventory);
        let summary = build_evidence_coverage(&index);
        let rust = summary
            .languages
            .iter()
            .find(|item| item.language == LanguageId::Rust)
            .unwrap();
        assert!(rust.inventory_available);
        assert_eq!(rust.complete_parse_files, 0);
        assert_eq!(
            rust.structural_files_without_inventory_language_candidate,
            1
        );
    }
}
