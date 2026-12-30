use crate::analysis::analyzer::{CapabilityStatus, LanguageId, capabilities_for};
use crate::analysis::structural::{
    ImportKind, ImportResolution, LanguageRelationshipDetails, ParseStatus, RangePrecision,
    RelationshipKind, SourceRange, StructuralId, StructuralRelationship,
};
use crate::application::{DiscoveryReport, RepositoryAnalysis};
use crate::discovery::{
    ContributionOpportunity, StructuralEvidence, StructuralEvidenceAssessment,
    StructuralEvidenceBasisKind,
};
use crate::inspection::is_test_path;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

const MAX_DOCUMENTS: usize = 8;
const MAX_DOCUMENT_BYTES: u64 = 128 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedLocation {
    pub file: String,
    pub symbol: Option<String>,
    pub line: Option<usize>,
    pub evidence: Vec<String>,
    pub relationships: Vec<String>,
    pub test_gaps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedDocument {
    pub path: String,
    pub excerpt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContributionPlan {
    pub repository_url: String,
    pub issue_number: u64,
    pub issue_title: String,
    pub issue_url: String,
    pub labels: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub comments: u64,
    pub expected_outcome: String,
    pub interpretation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_body_sha256: Option<String>,
    pub locations: Vec<PlannedLocation>,
    pub documents: Vec<PlannedDocument>,
    pub steps: Vec<String>,
    pub test_recommendations: Vec<String>,
    pub validation_commands: Vec<String>,
    pub risks_and_assumptions: Vec<String>,
    pub unresolved_questions: Vec<String>,
    /// Supplemental candidate justifications. These are evidence summaries,
    /// not proposed edits or proof that a candidate must change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub change_justifications: Vec<ChangeJustification>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub change_justifications_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_justifications_truncation_reasons: Option<Vec<PlanTruncationReason>>,
    /// Identifies the change-map metadata rules used by this plan. Missing means
    /// a legacy schema-v1 plan that predates truncation-reason metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_justification_format: Option<PlanChangeJustificationFormat>,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeJustification {
    /// `None` means a relationship supplied an ID but no reliable file path.
    pub path: Option<String>,
    pub language: Option<LanguageId>,
    pub declaration_id: Option<String>,
    pub symbol_id: Option<String>,
    /// Human-readable symbol spelling when an input provides a name rather
    /// than a stable structural symbol identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol_name: Option<String>,
    /// Opaque relationship identity when it is not necessarily a declaration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relationship_target_id: Option<String>,
    pub line: Option<usize>,
    pub source_range: Option<PlanSourceRange>,
    pub roles: Vec<ChangeCandidateRole>,
    pub evidence: Vec<ChangeEvidence>,
    pub support: CandidateSupport,
    pub uncertainties: Vec<PlanUncertainty>,
    /// Per-candidate evidence cap was reached.
    pub evidence_truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeCandidateRole {
    DiscoveryMatch,
    StructuralFile,
    StructuralDeclaration,
    ExplicitRelationshipCandidate,
    TestPathCandidate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateSupport {
    DirectIssueReference,
    ExplicitRelationshipContext,
    Heuristic,
    Insufficient,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PlanSourceRange {
    pub start_line: usize,
    pub start_column: Option<usize>,
    pub start_byte: Option<usize>,
    pub end_line: usize,
    pub end_column: Option<usize>,
    pub end_byte: Option<usize>,
    pub precision: PlanRangePrecision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanRangePrecision {
    Lines,
    Exact,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "evidence_kind", rename_all = "snake_case")]
pub enum ChangeEvidence {
    IssueReference {
        reference: IssueReferenceKind,
        detail: String,
    },
    DiscoveryMatch {
        legacy_relevance: u8,
        detail: String,
    },
    Structural {
        assessment: PlanStructuralAssessment,
        parse_status: Option<PlanParseStatus>,
        capability: Option<PlanCapabilityStatus>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        declaration_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        symbol_id: Option<String>,
        basis: Vec<PlanStructuralBasis>,
        ambiguous_candidates: Vec<String>,
    },
    FilenameHeuristic {
        detail: String,
    },
    ExplicitImport {
        spelling: String,
        kind: PlanImportKind,
        resolution: PlanImportResolution,
        target_path: Option<String>,
        target_symbol: Option<String>,
        target_analysis: PlanTargetAnalysis,
    },
    ExplicitRelationship {
        kind: PlanRelationshipKind,
        source_id: String,
        target_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_declaration_id: Option<String>,
        target_candidates: Vec<String>,
        target_path: Option<String>,
        resolution: PlanRelationshipResolution,
        target_analysis: PlanTargetAnalysis,
        details: PlanRelationshipDetails,
    },
    RustTestGapSignal {
        symbol: String,
        line: usize,
        explanation: String,
    },
    TestPathHeuristic {
        test_path: String,
        related_source_path: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueReferenceKind {
    ExactPath,
    ExactIdentifier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStructuralAssessment {
    CompleteParse,
    ExactReference,
    Heuristic,
    Ambiguous,
    Partial,
    ParseFailed,
    NotParsed,
    InventoryOnly,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanParseStatus {
    Complete,
    Partial,
    Failed,
    NotParsed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanCapabilityStatus {
    Supported,
    Partial,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStructuralBasis {
    ExactPathReference,
    ExactIdentifierReference,
    FileNameTokenOverlap,
    ExplicitImport,
    ExplicitRelationship,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanImportResolution {
    Resolved,
    StandardLibrary,
    DeclaredDependency,
    ExternalCandidate,
    Unresolved,
    Ambiguous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanImportKind {
    Use,
    Include,
    Import,
    Require,
    Package,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanRelationshipKind {
    Contains,
    ModuleDependency,
    ImportTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlanRelationshipDetails {
    RustContainment {
        child_name: String,
    },
    RustModuleDeclaration {
        module_name: String,
        module_context: Vec<String>,
    },
    RustImport,
    PythonContainment {
        child_name: String,
    },
    PythonImport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanRelationshipResolution {
    RecordedTarget,
    AmbiguousCandidates,
    Unresolved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "availability", rename_all = "snake_case")]
pub enum PlanTargetAnalysis {
    Unknown,
    Known {
        parse_status: PlanParseStatus,
        capability: PlanCapabilityStatus,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanTruncationReason {
    UpstreamStructuralEvidence,
    CandidateLimit,
    RelationshipTargetLimit,
    TestCandidateLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanChangeJustificationFormat {
    TruncationReasonsV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanUncertainty {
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
    TestRelevanceUnverified,
    EvidenceTruncated,
    IssueTextFieldNotRecorded,
    NoSupportingEvidence,
    NoIssueLinkEvidence,
    TargetAnalysisUnavailable,
}

pub(crate) const MAX_CHANGE_JUSTIFICATIONS: usize = 128;
pub(crate) const MAX_CHANGE_EVIDENCE_PER_CANDIDATE: usize = 32;
const MAX_CHANGE_TEST_CANDIDATES: usize = 32;
const MAX_PLAN_TEXT_CHARS: usize = 512;
const MAX_PLAN_ID_CHARS: usize = 512;
pub(crate) const MAX_PLAN_PATH_BYTES: usize = 4096;
const MAX_RELATIONSHIP_TARGETS: usize = 16;
const MAX_RELATIONSHIP_CONTEXT_ITEMS: usize = 16;
const MAX_STRUCTURAL_CANDIDATES: usize = 32;

pub(crate) fn validate_change_justification(candidate: &ChangeJustification) -> Result<(), String> {
    if candidate.evidence.len() > MAX_CHANGE_EVIDENCE_PER_CANDIDATE {
        return Err("Stored plan exceeds the per-candidate evidence limit".into());
    }
    if candidate.roles.len() > 5 || candidate.uncertainties.len() > 32 {
        return Err("Stored plan exceeds a change-justification collection limit".into());
    }
    if candidate
        .path
        .as_deref()
        .is_some_and(|path| !is_safe_plan_path(path))
    {
        return Err("Stored plan contains an invalid change-justification path".into());
    }
    if candidate.line == Some(0) {
        return Err("Stored plan contains an invalid change-justification line".into());
    }
    if candidate
        .source_range
        .as_ref()
        .is_some_and(|range| !valid_plan_range(range))
    {
        return Err("Stored plan contains an invalid change-justification range".into());
    }
    if [
        candidate.relationship_target_id.as_deref(),
        candidate.declaration_id.as_deref(),
        candidate.symbol_id.as_deref(),
        candidate.symbol_name.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|id| id.is_empty() || id.chars().count() > MAX_PLAN_ID_CHARS)
    {
        return Err("Stored plan contains an invalid or oversized structural identifier".into());
    }
    if candidate
        .symbol_name
        .as_deref()
        .is_some_and(|name| name.trim().is_empty() || name.chars().count() > MAX_PLAN_ID_CHARS)
    {
        return Err("Stored plan contains an invalid or oversized symbol name".into());
    }

    let has_issue_reference = candidate.evidence.iter().any(|evidence| {
        matches!(evidence, ChangeEvidence::IssueReference { detail, .. } if !detail.trim().is_empty())
    });
    let has_relationship = candidate
        .evidence
        .iter()
        .any(|evidence| matches!(evidence, ChangeEvidence::ExplicitRelationship { .. }));
    let has_heuristic = candidate.evidence.iter().any(|evidence| {
        matches!(
            evidence,
            ChangeEvidence::DiscoveryMatch { .. }
                | ChangeEvidence::FilenameHeuristic { .. }
                | ChangeEvidence::TestPathHeuristic { .. }
        )
    });
    let expected_support = if has_issue_reference {
        CandidateSupport::DirectIssueReference
    } else if has_relationship {
        CandidateSupport::ExplicitRelationshipContext
    } else if has_heuristic {
        CandidateSupport::Heuristic
    } else {
        CandidateSupport::Insufficient
    };
    if candidate.support != expected_support {
        return Err(
            "Stored plan has a support classification inconsistent with its evidence".into(),
        );
    }
    if candidate.evidence.iter().any(|evidence| {
        matches!(
            evidence,
            ChangeEvidence::IssueReference {
                reference: IssueReferenceKind::ExactPath,
                ..
            }
        )
    }) && candidate.path.is_none()
    {
        return Err("Exact path reference is not attached to a candidate path".into());
    }
    if let Some(candidate_path) = candidate.path.as_deref() {
        let normalized = candidate_path.replace('\\', "/");
        if candidate.evidence.iter().any(|evidence| {
            matches!(
                evidence,
                ChangeEvidence::IssueReference { reference: IssueReferenceKind::ExactPath, detail }
                    if detail.replace('\\', "/") != normalized
            )
        }) {
            return Err("Exact issue path reference does not match its candidate path".into());
        }
    }
    if candidate.support == CandidateSupport::Insufficient
        && !candidate
            .uncertainties
            .contains(&PlanUncertainty::NoIssueLinkEvidence)
    {
        return Err("Insufficient candidate support must retain its issue-link uncertainty".into());
    }
    if candidate.evidence.is_empty()
        && !candidate
            .uncertainties
            .contains(&PlanUncertainty::NoSupportingEvidence)
    {
        return Err("Candidate without evidence must be marked as unsupported".into());
    }

    for evidence in &candidate.evidence {
        validate_plan_evidence(evidence)?;
    }
    let truncation_uncertainty = candidate
        .uncertainties
        .contains(&PlanUncertainty::EvidenceTruncated);
    if candidate.evidence_truncated != truncation_uncertainty {
        return Err("Candidate evidence truncation flag and uncertainty disagree".into());
    }

    if let Some(declaration_id) = candidate.declaration_id.as_deref() {
        let declaration_is_identified = candidate.evidence.iter().any(|evidence| match evidence {
            ChangeEvidence::Structural {
                declaration_id: Some(recorded),
                ..
            } => recorded == declaration_id,
            ChangeEvidence::ExplicitRelationship {
                target_declaration_id: Some(recorded),
                ..
            } => recorded == declaration_id,
            _ => false,
        });
        if !declaration_is_identified {
            return Err("Candidate declaration ID is not identified by its evidence".into());
        }
    }

    validate_relationship_candidate_identity(candidate)?;
    if candidate.evidence.iter().any(|evidence| {
        matches!(
            evidence,
            ChangeEvidence::ExplicitImport {
                resolution: PlanImportResolution::Ambiguous,
                ..
            } | ChangeEvidence::ExplicitRelationship {
                resolution: PlanRelationshipResolution::AmbiguousCandidates,
                ..
            }
        )
    }) && !candidate
        .uncertainties
        .contains(&PlanUncertainty::AmbiguousCandidates)
    {
        return Err("Ambiguous evidence must retain its ambiguity uncertainty".into());
    }
    if candidate.evidence.iter().any(|evidence| {
        matches!(
            evidence,
            ChangeEvidence::ExplicitImport {
                resolution: PlanImportResolution::Unresolved,
                ..
            } | ChangeEvidence::ExplicitRelationship {
                resolution: PlanRelationshipResolution::Unresolved,
                ..
            }
        )
    }) && !candidate
        .uncertainties
        .contains(&PlanUncertainty::UnresolvedRelationship)
    {
        return Err("Unresolved evidence must retain its relationship uncertainty".into());
    }
    if let Some(target_id) = &candidate.relationship_target_id {
        let belongs_to_relationship = candidate.evidence.iter().any(|evidence| match evidence {
            ChangeEvidence::ExplicitRelationship {
                target_id: recorded,
                target_candidates,
                ..
            } => recorded.as_ref() == Some(target_id) || target_candidates.contains(target_id),
            _ => false,
        });
        if !belongs_to_relationship {
            return Err(
                "Relationship candidate ID is absent from its recorded relationship evidence"
                    .into(),
            );
        }
    }
    Ok(())
}

fn validate_relationship_candidate_identity(candidate: &ChangeJustification) -> Result<(), String> {
    let is_relationship_candidate = candidate
        .roles
        .contains(&ChangeCandidateRole::ExplicitRelationshipCandidate);
    if candidate.relationship_target_id.is_some() && !is_relationship_candidate {
        return Err("Relationship target ID is attached to a non-target candidate".into());
    }
    if !is_relationship_candidate {
        return Ok(());
    }

    let relationships: Vec<_> = candidate
        .evidence
        .iter()
        .filter_map(|evidence| match evidence {
            ChangeEvidence::ExplicitRelationship {
                target_id,
                target_declaration_id,
                target_candidates,
                target_path,
                ..
            } => Some((
                target_id,
                target_declaration_id,
                target_candidates,
                target_path,
            )),
            _ => None,
        })
        .collect();
    let imports: Vec<_> = candidate
        .evidence
        .iter()
        .filter_map(|evidence| match evidence {
            ChangeEvidence::ExplicitImport {
                target_path,
                target_symbol,
                ..
            } => Some((target_path, target_symbol)),
            _ => None,
        })
        .collect();

    let relationship_paths: BTreeSet<_> = relationships
        .iter()
        .filter_map(|(_, _, _, path)| path.as_deref())
        .collect();
    let relationship_declarations: BTreeSet<_> = relationships
        .iter()
        .filter_map(|(_, declaration, _, _)| declaration.as_deref())
        .collect();
    if relationship_paths.len() > 1 || relationship_declarations.len() > 1 {
        return Err("Relationship records contain conflicting target paths or declarations".into());
    }
    let import_paths: BTreeSet<_> = imports
        .iter()
        .filter_map(|(path, _)| path.as_deref())
        .collect();
    let import_symbols: BTreeSet<_> = imports
        .iter()
        .filter_map(|(_, symbol)| symbol.as_deref())
        .collect();
    if import_paths.len() > 1 || import_symbols.len() > 1 {
        return Err("Import records contain conflicting target paths or symbol names".into());
    }

    if relationships.is_empty() && imports.is_empty() {
        return Err("Relationship candidate has no explicit target evidence".into());
    }
    let target_analyses: Vec<_> = candidate
        .evidence
        .iter()
        .filter_map(|evidence| match evidence {
            ChangeEvidence::ExplicitImport {
                target_analysis, ..
            }
            | ChangeEvidence::ExplicitRelationship {
                target_analysis, ..
            } => Some(*target_analysis),
            _ => None,
        })
        .collect();
    for analysis in &target_analyses {
        let required_uncertainties = match analysis {
            PlanTargetAnalysis::Unknown => vec![PlanUncertainty::TargetAnalysisUnavailable],
            PlanTargetAnalysis::Known {
                parse_status,
                capability,
            } => {
                let mut required = Vec::new();
                match parse_status {
                    PlanParseStatus::Failed => required.push(PlanUncertainty::ParseFailed),
                    PlanParseStatus::NotParsed => required.push(PlanUncertainty::NotParsed),
                    PlanParseStatus::Partial => required.push(PlanUncertainty::PartialParse),
                    PlanParseStatus::Complete => {}
                }
                match capability {
                    PlanCapabilityStatus::Unsupported => {
                        required.push(PlanUncertainty::UnsupportedLanguage)
                    }
                    PlanCapabilityStatus::Partial => {
                        required.push(PlanUncertainty::StructuralCapabilityPartial)
                    }
                    PlanCapabilityStatus::Supported => {}
                }
                required
            }
        };
        if required_uncertainties
            .iter()
            .any(|required| !candidate.uncertainties.contains(required))
        {
            return Err("Target-analysis state is missing its corresponding uncertainty".into());
        }
    }
    if candidate
        .uncertainties
        .contains(&PlanUncertainty::TargetAnalysisUnavailable)
        && !target_analyses.contains(&PlanTargetAnalysis::Unknown)
    {
        return Err("Target-analysis-unavailable uncertainty has no unknown target record".into());
    }

    if let Some(candidate_target_id) = candidate.relationship_target_id.as_deref() {
        if relationships.is_empty()
            || relationships
                .iter()
                .any(|(target, declarations, candidates, _)| {
                    (target.as_deref() != Some(candidate_target_id)
                        && !candidates.iter().any(|id| id == candidate_target_id))
                        || declarations
                            .iter()
                            .any(|id| candidate.declaration_id.as_deref() != Some(id.as_str()))
                })
        {
            return Err("Relationship records conflict with the candidate target identity".into());
        }
    } else if !relationships.is_empty()
        && relationships.iter().any(|(target, _, candidates, path)| {
            target.is_some()
                || !candidates.is_empty()
                || path
                    .as_deref()
                    .is_some_and(|path| candidate.path.as_deref() != Some(path))
        })
    {
        return Err("Path-only relationship candidate conflicts with recorded targets".into());
    }

    if candidate.declaration_id.is_some()
        && candidate.relationship_target_id.is_some()
        && !relationships.iter().any(|(_, declarations, _, _)| {
            declarations
                .iter()
                .any(|id| Some(id.as_str()) == candidate.declaration_id.as_deref())
        })
    {
        return Err(
            "Relationship candidate declaration ID is not recorded by the target evidence".into(),
        );
    }
    if relationships.iter().any(|(_, _, _, path)| {
        path.as_deref()
            .zip(candidate.path.as_deref())
            .is_some_and(|(target, candidate)| target != candidate)
    }) {
        return Err("Relationship target path conflicts with candidate path".into());
    }
    if imports.iter().any(|(path, symbol)| {
        path.as_deref()
            .zip(candidate.path.as_deref())
            .is_some_and(|(target, candidate)| target != candidate)
            || symbol
                .as_deref()
                .zip(candidate.symbol_name.as_deref())
                .is_some_and(|(target, candidate)| target != candidate)
    }) {
        return Err("Import target metadata conflicts with candidate identity".into());
    }
    Ok(())
}

fn is_safe_plan_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PLAN_PATH_BYTES
        && !path.starts_with('/')
        && !path.starts_with('\\')
        && !path.contains('\\')
        && !path.contains(':')
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|component| !component.is_empty() && component != "." && component != "..")
}

fn valid_plan_range(range: &PlanSourceRange) -> bool {
    if range.start_line == 0 || range.end_line < range.start_line {
        return false;
    }
    match range.precision {
        PlanRangePrecision::Lines => {
            range.start_column.is_none()
                && range.start_byte.is_none()
                && range.end_column.is_none()
                && range.end_byte.is_none()
        }
        PlanRangePrecision::Exact => {
            let (Some(start_column), Some(start_byte), Some(end_column), Some(end_byte)) = (
                range.start_column,
                range.start_byte,
                range.end_column,
                range.end_byte,
            ) else {
                return false;
            };
            end_byte > start_byte
                && (range.end_line > range.start_line
                    || (end_column >= start_column
                        && end_byte - start_byte == end_column - start_column))
        }
    }
}

fn valid_parse_capability_pair(
    parse_status: Option<PlanParseStatus>,
    capability: Option<PlanCapabilityStatus>,
) -> bool {
    match (parse_status, capability) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(PlanParseStatus::NotParsed), Some(_)) => true,
        (Some(_), Some(PlanCapabilityStatus::Unsupported)) => false,
        (Some(_), Some(PlanCapabilityStatus::Supported | PlanCapabilityStatus::Partial)) => true,
    }
}

fn validate_target_analysis(target: PlanTargetAnalysis) -> Result<(), String> {
    match target {
        PlanTargetAnalysis::Unknown => Ok(()),
        PlanTargetAnalysis::Known {
            parse_status,
            capability,
        } if valid_parse_capability_pair(Some(parse_status), Some(capability)) => Ok(()),
        PlanTargetAnalysis::Known { .. } => Err(
            "Stored plan has an impossible target parse-status and capability combination".into(),
        ),
    }
}

fn validate_plan_evidence(evidence: &ChangeEvidence) -> Result<(), String> {
    match evidence {
        ChangeEvidence::IssueReference { detail, .. }
        | ChangeEvidence::DiscoveryMatch { detail, .. }
        | ChangeEvidence::FilenameHeuristic { detail } => {
            if detail.is_empty() || detail.chars().count() > MAX_PLAN_TEXT_CHARS {
                return Err("Stored plan has empty or oversized change evidence text".into());
            }
        }
        ChangeEvidence::Structural {
            assessment,
            parse_status,
            capability,
            declaration_id,
            symbol_id,
            basis,
            ambiguous_candidates,
        } => {
            if basis.len() > 8
                || ambiguous_candidates.len() > MAX_STRUCTURAL_CANDIDATES
                || ambiguous_candidates
                    .iter()
                    .any(|id| id.is_empty() || id.chars().count() > MAX_PLAN_ID_CHARS)
                || declaration_id
                    .as_deref()
                    .is_some_and(|id| id.is_empty() || id.chars().count() > MAX_PLAN_ID_CHARS)
                || symbol_id
                    .as_deref()
                    .is_some_and(|id| id.is_empty() || id.chars().count() > MAX_PLAN_ID_CHARS)
            {
                return Err("Stored plan exceeds structural evidence limits".into());
            }
            if !valid_parse_capability_pair(*parse_status, *capability) {
                return Err("Structural parse status and capability are inconsistent".into());
            }
            if *assessment == PlanStructuralAssessment::ExactReference
                && !basis.iter().any(|kind| {
                    matches!(
                        kind,
                        PlanStructuralBasis::ExactPathReference
                            | PlanStructuralBasis::ExactIdentifierReference
                    )
                })
            {
                return Err(
                    "Exact structural reference lacks exact issue-reference provenance".into(),
                );
            }
            if *assessment == PlanStructuralAssessment::CompleteParse
                && (*parse_status != Some(PlanParseStatus::Complete)
                    || *capability != Some(PlanCapabilityStatus::Supported))
            {
                return Err(
                    "Complete-parse assessment conflicts with parse or capability status".into(),
                );
            }
            if ambiguous_candidates.len() > 0 && *assessment != PlanStructuralAssessment::Ambiguous
            {
                return Err("Structural ambiguity candidates conflict with assessment".into());
            }
            if *assessment == PlanStructuralAssessment::ExactReference
                && (*parse_status != Some(PlanParseStatus::Complete)
                    || *capability != Some(PlanCapabilityStatus::Supported)
                    || !basis.iter().any(|kind| {
                        matches!(
                            kind,
                            PlanStructuralBasis::ExactPathReference
                                | PlanStructuralBasis::ExactIdentifierReference
                        )
                    }))
            {
                return Err("Exact structural reference conflicts with parse, capability, or issue provenance".into());
            }
            if *assessment == PlanStructuralAssessment::ParseFailed
                && *parse_status != Some(PlanParseStatus::Failed)
            {
                return Err("Failed-parse assessment conflicts with parse status".into());
            }
            if *assessment == PlanStructuralAssessment::NotParsed
                && *parse_status != Some(PlanParseStatus::NotParsed)
            {
                return Err("Not-parsed assessment conflicts with parse status".into());
            }
            if *assessment == PlanStructuralAssessment::Unsupported
                && *capability != Some(PlanCapabilityStatus::Unsupported)
            {
                return Err("Unsupported assessment conflicts with structural capability".into());
            }
            if *assessment == PlanStructuralAssessment::Partial
                && *parse_status != Some(PlanParseStatus::Partial)
                && !(*parse_status == Some(PlanParseStatus::Complete)
                    && *capability == Some(PlanCapabilityStatus::Partial))
            {
                return Err(
                    "Partial structural assessment conflicts with parse and capability status"
                        .into(),
                );
            }
            if *assessment == PlanStructuralAssessment::Heuristic
                && (*parse_status != Some(PlanParseStatus::Complete)
                    || *capability != Some(PlanCapabilityStatus::Supported))
            {
                return Err(
                    "Heuristic structural assessment conflicts with parse or capability status"
                        .into(),
                );
            }
            if *assessment == PlanStructuralAssessment::InventoryOnly && parse_status.is_some() {
                return Err("Inventory-only evidence cannot claim a parser status".into());
            }
            if *assessment == PlanStructuralAssessment::Ambiguous
                && *parse_status == Some(PlanParseStatus::Failed)
            {
                return Err(
                    "Ambiguous structural evidence cannot also claim a failed parse".into(),
                );
            }
        }
        ChangeEvidence::ExplicitImport {
            spelling,
            target_path,
            target_symbol,
            target_analysis,
            ..
        } => {
            if spelling.is_empty()
                || spelling.chars().count() > MAX_PLAN_TEXT_CHARS
                || target_path
                    .as_deref()
                    .is_some_and(|path| !is_safe_plan_path(path))
                || target_symbol
                    .as_deref()
                    .is_some_and(|symbol| symbol.chars().count() > MAX_PLAN_ID_CHARS)
            {
                return Err("Stored plan has malformed explicit import evidence".into());
            }
            validate_target_analysis(*target_analysis)?;
        }
        ChangeEvidence::ExplicitRelationship {
            source_id,
            target_id,
            target_declaration_id,
            target_candidates,
            target_path,
            resolution,
            target_analysis,
            details,
            ..
        } => {
            let resolution_consistent = match resolution {
                PlanRelationshipResolution::RecordedTarget => {
                    target_id.is_some()
                        && (target_candidates.is_empty()
                            || (target_candidates.len() == 1
                                && target_candidates.first() == target_id.as_ref()))
                }
                PlanRelationshipResolution::AmbiguousCandidates => {
                    target_id.is_none() && !target_candidates.is_empty()
                }
                PlanRelationshipResolution::Unresolved => {
                    target_id.is_none() && target_candidates.is_empty()
                }
            };
            if source_id.is_empty()
                || source_id.chars().count() > MAX_PLAN_ID_CHARS
                || !resolution_consistent
                || target_id
                    .as_deref()
                    .is_some_and(|id| id.is_empty() || id.chars().count() > MAX_PLAN_ID_CHARS)
                || target_declaration_id
                    .as_deref()
                    .is_some_and(|id| id.is_empty() || id.chars().count() > MAX_PLAN_ID_CHARS)
                || target_candidates.len() > MAX_RELATIONSHIP_TARGETS
                || target_candidates
                    .iter()
                    .any(|id| id.is_empty() || id.chars().count() > MAX_PLAN_ID_CHARS)
                || target_path
                    .as_deref()
                    .is_some_and(|path| !is_safe_plan_path(path))
            {
                return Err("Stored plan has internally inconsistent relationship evidence".into());
            }
            if let Some(declaration_id) = target_declaration_id {
                let declaration_is_explicit_target = target_id.as_deref() == Some(declaration_id);
                let declaration_is_explicit_candidate = target_candidates
                    .iter()
                    .any(|candidate| candidate == declaration_id);
                if (!declaration_is_explicit_target && !declaration_is_explicit_candidate)
                    || matches!(resolution, PlanRelationshipResolution::Unresolved)
                {
                    return Err(
                        "Relationship declaration identity conflicts with its target".into(),
                    );
                }
            }
            validate_target_analysis(*target_analysis)?;
            if let PlanRelationshipDetails::RustModuleDeclaration {
                module_name,
                module_context,
            } = details
            {
                if module_name.is_empty()
                    || module_name.chars().count() > MAX_PLAN_TEXT_CHARS
                    || module_context.len() > MAX_RELATIONSHIP_CONTEXT_ITEMS
                    || module_context
                        .iter()
                        .any(|item| item.chars().count() > MAX_PLAN_TEXT_CHARS)
                {
                    return Err("Stored plan exceeds relationship-detail limits".into());
                }
            }
            match details {
                PlanRelationshipDetails::RustContainment { child_name }
                | PlanRelationshipDetails::PythonContainment { child_name }
                    if child_name.is_empty()
                        || child_name.chars().count() > MAX_PLAN_TEXT_CHARS =>
                {
                    return Err("Stored plan exceeds relationship-detail limits".into());
                }
                _ => {}
            }
        }
        ChangeEvidence::RustTestGapSignal {
            symbol,
            line,
            explanation,
        } => {
            if symbol.is_empty()
                || symbol.chars().count() > MAX_PLAN_ID_CHARS
                || *line == 0
                || explanation.is_empty()
                || explanation.chars().count() > MAX_PLAN_TEXT_CHARS
            {
                return Err("Stored plan has malformed Rust test-gap evidence".into());
            }
        }
        ChangeEvidence::TestPathHeuristic {
            test_path,
            related_source_path,
        } => {
            if !is_safe_plan_path(test_path) || !is_safe_plan_path(related_source_path) {
                return Err("Stored plan has malformed test-path evidence".into());
            }
        }
    }
    Ok(())
}

pub fn plan_discovered_issue(
    report: &DiscoveryReport,
    issue_number: u64,
) -> Result<ContributionPlan, String> {
    plan_with_opportunity(report, issue_number).map(|(plan, _)| plan)
}

pub(crate) fn plan_with_opportunity(
    report: &DiscoveryReport,
    issue_number: u64,
) -> Result<(ContributionPlan, &ContributionOpportunity), String> {
    let index = opportunity_index(report, issue_number)?;
    Ok(plan_for_member(report, index))
}

pub(crate) fn opportunity_index(
    report: &DiscoveryReport,
    issue_number: u64,
) -> Result<usize, String> {
    report
        .opportunities
        .iter()
        .position(|candidate| candidate.issue.number == issue_number)
        .ok_or_else(|| {
            format!(
                "Issue #{issue_number} was not found among this repository's open issue candidates"
            )
        })
}

pub(crate) fn plan_for_member(
    report: &DiscoveryReport,
    index: usize,
) -> (ContributionPlan, &ContributionOpportunity) {
    let opportunity = &report.opportunities[index];
    (build_plan(report, opportunity), opportunity)
}

/// Uses retained analysis. Planning also reads local documents and checks manifests.
// Fresh plans lead with actions, followed by candidate notes in map order.
pub(crate) const PLAN_ACTION_COUNT: usize = 3;

pub(crate) fn issue_body_digest(body: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(body.as_bytes()))
}

fn build_plan(report: &DiscoveryReport, opportunity: &ContributionOpportunity) -> ContributionPlan {
    let issue = &opportunity.issue;
    let analysis = &report.analysis;
    let repository_url = &report.github_repository.url;
    let locations: Vec<_> = opportunity
        .matches
        .iter()
        .map(|matched| {
            let mut evidence = matched.evidence.clone();
            evidence.push(format!(
                "Discovery relevance is {}/100; this is a heuristic lead, not confirmation that this location contains the issue's cause.",
                matched.relevance
            ));
            let relationships = relationships_for(&matched.file, analysis);
            let test_gaps: Vec<_> = analysis
                .test_gaps
                .gaps
                .iter()
                .filter(|gap| gap.symbol.file == matched.file)
                .map(|gap| format!("{}:{} — {}", gap.symbol.name, gap.symbol.start_line, gap.explanation))
                .collect();
            PlannedLocation {
                file: matched.file.clone(),
                symbol: matched.symbol.clone(),
                line: matched.line,
                evidence,
                relationships,
                test_gaps,
            }
        })
        .collect();

    let documents = relevant_documents(&analysis.repository.root, &issue.title, &issue.body);
    // Check the original text so a truncation marker cannot count as reporter content.
    let title_only = issue.body.chars().all(|c| {
        c.is_whitespace()
            || c.is_control()
            || crate::terminal::escape::is_bidi_or_invisible_control(c)
    });
    let (body, limited) = if title_only {
        (String::new(), false)
    } else {
        bounded_text_with_flag(&issue.body, 700)
    };
    let expected_outcome = if title_only {
        "Only the issue title is available. Confirm the intended behavior and constraints before editing."
    } else if limited {
        "Only a description excerpt is shown. Review the full issue for additional requirements or constraints before editing."
    } else {
        "A description is available. Verify the intended behavior and constraints before editing."
    }.to_owned();
    let interpretation = if title_only {
        "Check the reporter's title against observed behavior before inferring a cause.".to_owned()
    } else {
        format!("Reporter description (unverified): {body}")
    };

    let relevant_test_files: Vec<_> = analysis
        .repository
        .source_files
        .iter()
        .filter(|path| {
            is_test_path(path)
                && locations
                    .iter()
                    .any(|location| related_test_path(path, &location.file))
        })
        .cloned()
        .collect();
    let (change_justifications, truncation_reasons) =
        build_change_justifications(opportunity, analysis, &relevant_test_files);
    let change_justifications_truncated = !truncation_reasons.is_empty();
    let (scope, scope_question) = investigation_scope(&change_justifications);
    let mut confirm = "Check the full issue for instructions and constraints. Agree on a concrete example and acceptance criteria before editing.".to_owned();
    if !documents.is_empty() {
        confirm.push_str(" Check the repository's contribution guidelines.");
    }
    let actions: [String; PLAN_ACTION_COUNT] = [
        confirm,
        scope,
        "If a change is justified, make the smallest change for the verified behavior. Widen scope only when necessary.".into(),
    ];
    let mut steps = Vec::from(actions);
    append_candidate_steps(&mut steps, &change_justifications);

    let mut test_recommendations =
        validation_guidance(report, &change_justifications, title_only, limited);

    let mut risks_and_assumptions = vec![
        "Verify the latest issue status, discussion, assignment and existing work before contributing.".to_string(),
    ];
    if change_justifications
        .iter()
        .any(|row| row.support == CandidateSupport::Heuristic)
    {
        risks_and_assumptions.push("A heuristic match can point to unrelated code.".into());
    }
    if let Some(note) = repository_coverage_note(&report.coverage) {
        let check = if !report.coverage.inventory_available {
            "Locate the project's test suites manually before assessing coverage."
        } else if report.coverage.inventory_truncated || report.coverage.traversal_warning_count > 0
        {
            "Check for additional test directories beyond the retained inventory."
        } else {
            "Check the project's test layout for cases the analyzers may miss."
        };
        test_recommendations.push(check.into());
        risks_and_assumptions.push(note);
    }
    let validation_commands = validation_commands(analysis, &mut test_recommendations);
    if change_justifications_truncated {
        risks_and_assumptions.push("Collection limits were reached. Additional candidates or evidence may have been omitted.".into());
    }
    if locations.is_empty() && !change_justifications.is_empty() {
        risks_and_assumptions.push(
            "No legacy location matched the issue. The other candidates remain unverified.".into(),
        );
    } else if locations.is_empty() {
        risks_and_assumptions
            .push("No candidates were retained. Relevant code may still exist.".to_string());
    }
    if !issue.labels.is_empty() {
        risks_and_assumptions.push("Labels alone cannot verify status, severity or effort.".into());
    }

    let mut unresolved_questions = vec![
        if title_only {
            "Does the title capture the intended observable result and any constraints?"
        } else {
            "What observable result would meet the request, and what exceptions, if any, apply?"
        }
        .to_owned(),
    ];
    if limited {
        unresolved_questions.push("Does the omitted text add requirements or exclusions?".into());
    }
    if let Some(question) = scope_question {
        unresolved_questions.push(question.into());
    }
    if issue.comments > 0 {
        unresolved_questions.push("Do the issue comments clarify or change the request?".into());
    }

    ContributionPlan {
        repository_url: repository_url.to_string(),
        issue_number: issue.number,
        issue_title: issue.title.clone(),
        issue_url: issue.url.clone(),
        labels: issue.labels.clone(),
        created_at: issue.created_at.clone(),
        updated_at: issue.updated_at.clone(),
        comments: issue.comments,
        expected_outcome,
        interpretation,
        issue_body_sha256: Some(issue_body_digest(&issue.body)),
        locations,
        documents,
        steps,
        test_recommendations,
        validation_commands,
        risks_and_assumptions,
        unresolved_questions,
        change_justifications,
        change_justifications_truncated,
        change_justifications_truncation_reasons: Some(truncation_reasons),
        change_justification_format: Some(PlanChangeJustificationFormat::TruncationReasonsV1),
    }
}

// A reference can also appear in an instruction to leave a file alone.
fn investigation_scope(rows: &[ChangeJustification]) -> (String, Option<&'static str>) {
    let references = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.support == CandidateSupport::DirectIssueReference);
    let referenced = references.clone().count();
    let competing = has_competing_candidates(rows);
    let mut scope = String::new();
    if referenced > 0 {
        scope.push_str("Start with the paths or identifiers named in the issue");
        let ambiguous = |row: &ChangeJustification| {
            row.uncertainties
                .contains(&PlanUncertainty::AmbiguousCandidates)
        };
        let show_alternatives = references.clone().any(|(_, row)| ambiguous(row));
        let examples = references.filter(|(_, row)| !show_alternatives || ambiguous(row));
        append_scope_examples(&mut scope, examples, referenced);
        scope.push_str(". References establish neither cause nor permission to edit.");
    }
    if referenced == 0 || competing {
        if !scope.is_empty() {
            scope.push(' ');
        }
        scope.push_str("The evidence cannot yet establish an implementation boundary. Try to reproduce the behavior and trace it manually.");
    } else {
        scope.push_str(" Verify how each relates to the behavior.");
    }
    if referenced < rows.len() {
        if referenced > 0 {
            scope.push_str(" Other leads provide supporting context only.");
        } else {
            scope.push_str(" Use leads only as supporting context");
            let examples = rows
                .iter()
                .enumerate()
                .filter(|(_, row)| row.support != CandidateSupport::Insufficient);
            append_scope_examples(&mut scope, examples, rows.len());
            scope.push('.');
        }
    }
    let question = if competing {
        scope.push_str(" Compare responsibilities and uses.");
        Some("Which competing declarations or targets, if any, are involved?")
    } else if rows.is_empty() {
        Some("Which user-visible path or subsystem reproduces the reported behavior?")
    } else if referenced != 1 {
        Some("Which leads can be linked to the reported behavior?")
    } else {
        None
    };
    (scope, question)
}

fn append_scope_examples<'a>(
    scope: &mut String,
    examples: impl Iterator<Item = (usize, &'a ChangeJustification)>,
    total: usize,
) {
    let mut shown = 0;
    for (index, row) in examples.take(2) {
        scope.push_str(if shown == 0 { " (" } else { ", " });
        scope.push_str(&format!("index {index} — {}", candidate_label(row)));
        shown += 1;
    }
    if shown > 0 {
        if total > shown {
            scope.push_str(&format!(", plus {} more in the map", total - shown));
        }
        scope.push(')');
    }
}

fn has_competing_candidates(rows: &[ChangeJustification]) -> bool {
    // Discovery flags ambiguity per language. Across languages require the same reference.
    rows.iter().enumerate().any(|(index, row)| {
        row.uncertainties
            .contains(&PlanUncertainty::AmbiguousCandidates)
            || (row.declaration_id.is_some()
                && row.evidence.iter().any(|item| {
                    matches!(
                        item,
                        ChangeEvidence::IssueReference {
                            reference: IssueReferenceKind::ExactIdentifier,
                            ..
                        }
                    ) && rows[index + 1..].iter().any(|other| {
                        other.declaration_id.is_some()
                            && (other.language != row.language
                                || other.path != row.path
                                || other.declaration_id != row.declaration_id)
                            && other.evidence.contains(item)
                    })
                }))
    })
}

fn repository_coverage_note(
    coverage: &crate::analysis::evidence_reporting::EvidenceCoverageSummary,
) -> Option<String> {
    let mut limits = Vec::new();
    if !coverage.inventory_available {
        limits.push("inventory unavailable");
    } else if coverage.inventory_truncated || coverage.traversal_warning_count > 0 {
        limits.push("incomplete inventory");
    }
    let languages = &coverage.languages;
    // The registry includes languages absent from the repository.
    let has_capability = |status| {
        languages.iter().any(|l| {
            l.capabilities.structural == status
                && (l.complete_parse_files > 0
                    || l.partial_parse_files > 0
                    || l.failed_parse_files > 0
                    || l.not_parsed_files > 0
                    || l.inventory_only_candidates > 0)
        })
    };
    if has_capability(CapabilityStatus::Partial) {
        limits.push("limited structural analysis for some languages");
    }
    if has_capability(CapabilityStatus::Unsupported) {
        limits.push("languages without structural support");
    }
    if languages.iter().any(|l| l.partial_parse_files > 0) {
        limits.push("partial parses");
    }
    if languages.iter().any(|l| l.failed_parse_files > 0) {
        limits.push("parse failures");
    }
    if languages.iter().any(|l| l.not_parsed_files > 0) {
        limits.push("files without parsing");
    }
    if languages.iter().any(|l| l.inventory_only_candidates > 0) {
        limits.push("inventory-only files");
    }
    if coverage.details_truncated {
        limits.push("some warning or exclusion examples omitted");
    }
    (!limits.is_empty())
        .then(|| format!("Repository coverage limits include {}.", limits.join(", ")))
}

// Use the same zero-based indices as the digest-bound plan citations.
const MAX_CANDIDATE_STEPS: usize = 8;

fn append_candidate_steps(steps: &mut Vec<String>, rows: &[ChangeJustification]) {
    for (index, row) in rows.iter().take(MAX_CANDIDATE_STEPS).enumerate() {
        steps.push(format!("Candidate index {index} — {}", candidate_step(row)));
    }
    if rows.len() > MAX_CANDIDATE_STEPS {
        let remaining = &rows[MAX_CANDIDATE_STEPS..];
        let references = if remaining
            .iter()
            .any(|row| row.support == CandidateSupport::DirectIssueReference)
        {
            " The omitted rows include issue references."
        } else {
            ""
        };
        let alternatives = if remaining.iter().any(|row| {
            row.uncertainties
                .contains(&PlanUncertainty::AmbiguousCandidates)
        }) {
            " Compare the omitted ambiguous candidates before choosing where to edit."
        } else {
            ""
        };
        steps.push(format!(
            "This summary omits {} of {} candidates. Map order does not indicate priority.{references}{alternatives}",
            remaining.len(), rows.len()
        ));
    }
}

fn candidate_field(value: &str) -> String {
    truncate_value(&crate::terminal::escape::single_line(value), 72).0
}

// PartialParse can also come from a complete parse with partial analyzer capability.
// A source row's imported target is not evidence about the source parser.
fn partial_analysis_note(row: &ChangeJustification) -> &'static str {
    for item in &row.evidence {
        match item {
            ChangeEvidence::Structural {
                parse_status: Some(PlanParseStatus::Partial),
                ..
            } => return "partial parse",
            ChangeEvidence::ExplicitImport {
                target_analysis,
                target_path,
                ..
            }
            | ChangeEvidence::ExplicitRelationship {
                target_analysis,
                target_path,
                ..
            } if row
                .roles
                .contains(&ChangeCandidateRole::ExplicitRelationshipCandidate)
                && (row.roles.len() == 1
                    || (target_path.is_some() && target_path == &row.path))
                && matches!(
                    target_analysis,
                    PlanTargetAnalysis::Known {
                        parse_status: PlanParseStatus::Partial,
                        ..
                    }
                ) =>
            {
                return "partial parse";
            }
            _ => {}
        }
    }
    if row
        .uncertainties
        .contains(&PlanUncertainty::StructuralCapabilityPartial)
    {
        "limited structural analysis"
    } else {
        "analysis limitation, precise cause unavailable"
    }
}

fn candidate_label(row: &ChangeJustification) -> String {
    let mut label = row
        .path
        .as_deref()
        .map(candidate_field)
        .unwrap_or_else(|| "path unknown".into());
    let line = row
        .line
        .or_else(|| row.source_range.as_ref().map(|r| r.start_line));
    if let Some(line) = line {
        label.push_str(&format!(":{line}"));
    }
    let identifier = row.evidence.iter().find_map(|item| match item {
        ChangeEvidence::IssueReference {
            reference: IssueReferenceKind::ExactIdentifier,
            detail,
        } => Some(detail),
        _ => None,
    });
    let fallback_id = if row.path.is_none() {
        row.relationship_target_id
            .as_ref()
            .or(row.declaration_id.as_ref())
            .or(row.symbol_id.as_ref())
    } else if line.is_none() {
        row.declaration_id.as_ref()
    } else {
        None
    };
    if let Some(name) = identifier.or(row.symbol_name.as_ref()).or(fallback_id) {
        label.push_str(&format!(" ({})", candidate_field(name)));
    }

    label
}

fn candidate_step(row: &ChangeJustification) -> String {
    let mut label = candidate_label(row);
    // A merged file row can contain imports with different resolutions.
    let mut imports = row.evidence.iter().filter_map(|item| match item {
        ChangeEvidence::ExplicitImport {
            spelling,
            resolution,
            ..
        } => Some((spelling, resolution)),
        _ => None,
    });
    for (spelling, resolution) in imports.by_ref().take(2) {
        let status = match resolution {
            PlanImportResolution::Resolved => "resolved import",
            PlanImportResolution::Unresolved => "unresolved import",
            PlanImportResolution::Ambiguous => "ambiguous import",
            PlanImportResolution::StandardLibrary => "standard library import",
            PlanImportResolution::DeclaredDependency => "declared dependency import",
            PlanImportResolution::ExternalCandidate => "possible external import",
        };
        label.push_str(&format!(" ({} — {status})", candidate_field(spelling)));
    }
    let mut omitted = 0;
    let mut unresolved = 0;
    for (_, resolution) in imports {
        omitted += 1;
        if *resolution == PlanImportResolution::Unresolved {
            unresolved += 1;
        }
    }
    if omitted > 0 {
        label.push_str(&format!(" (additional import records in map: {omitted}"));
        if unresolved > 0 {
            label.push_str(&format!(", unresolved: {unresolved}"));
        }
        label.push(')');
    }

    // Distinct, fixed phrases keep repeated observations bounded without copying evidence.
    let mut facts = Vec::new();
    let mut note = |fact| {
        if !facts.contains(&fact) {
            facts.push(fact);
        }
    };
    for item in &row.evidence {
        match item {
            ChangeEvidence::IssueReference { reference, .. } => note(match reference {
                IssueReferenceKind::ExactPath => "issue names this path",
                IssueReferenceKind::ExactIdentifier => "issue names this identifier",
            }),
            ChangeEvidence::DiscoveryMatch { .. } => note("heuristic discovery match"),
            ChangeEvidence::FilenameHeuristic { .. } => note("filename overlap"),
            ChangeEvidence::Structural { declaration_id, .. } => {
                if declaration_id.is_some() {
                    note("declaration recorded");
                } else if row.support == CandidateSupport::Insufficient {
                    note("structural record without an issue link");
                }
            }
            ChangeEvidence::ExplicitImport { .. } => {}
            ChangeEvidence::ExplicitRelationship {
                kind, resolution, ..
            } => {
                note(match kind {
                    PlanRelationshipKind::Contains => "containment record",
                    PlanRelationshipKind::ModuleDependency => "module dependency record",
                    PlanRelationshipKind::ImportTarget => "import relationship",
                });
                note(match resolution {
                    PlanRelationshipResolution::RecordedTarget => "target recorded",
                    PlanRelationshipResolution::AmbiguousCandidates => "multiple possible targets",
                    PlanRelationshipResolution::Unresolved => "target unresolved",
                });
            }
            ChangeEvidence::RustTestGapSignal { .. } => {
                note("possible direct-call test gap, indirect coverage may exist")
            }
            ChangeEvidence::TestPathHeuristic { .. } => {
                note("test filename match, coverage unverified")
            }
        }
    }
    for uncertainty in &row.uncertainties {
        match uncertainty {
            PlanUncertainty::InventoryOnly => note("inventory only"),
            PlanUncertainty::PartialParse => note(partial_analysis_note(row)),
            PlanUncertainty::ParseFailed => note("parse failed"),
            PlanUncertainty::NotParsed => note("not parsed"),
            PlanUncertainty::UnsupportedLanguage => note("unsupported language"),
            PlanUncertainty::StructuralCapabilityPartial => note("limited structural analysis"),
            PlanUncertainty::TargetAnalysisUnavailable => note("target analysis unavailable"),
            PlanUncertainty::NoSupportingEvidence => note("no supporting evidence retained"),
            PlanUncertainty::EvidenceTruncated => note("evidence may be incomplete"),
            _ => {}
        }
    }
    let inspect = if row
        .uncertainties
        .contains(&PlanUncertainty::AmbiguousCandidates)
    {
        "Ambiguous match. Compare declarations or targets before editing."
    } else if row.uncertainties.contains(&PlanUncertainty::InventoryOnly) {
        "Inspect the file to see whether it relates to the reported behavior."
    } else if row.roles.contains(&ChangeCandidateRole::TestPathCandidate) {
        "Check whether this file contains tests for the reported case."
    } else if row.evidence.iter().any(|item| {
        matches!(
            item,
            ChangeEvidence::ExplicitImport { .. } | ChangeEvidence::ExplicitRelationship { .. }
        )
    }) {
        "Check whether the reported behavior involves this connection."
    } else if row.support == CandidateSupport::Insufficient {
        "Establish a link to the issue before considering an edit."
    } else if row
        .roles
        .contains(&ChangeCandidateRole::StructuralDeclaration)
    {
        "Check the declaration and its uses against the reported behavior."
    } else {
        "Check whether this code handles the reported behavior."
    };
    if !facts.is_empty() {
        label.push_str(&format!(" — {}.", facts.join(", ")));
    }
    format!("{label} {inspect}")
}

type ChangeCandidateKey = (
    Option<LanguageId>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<usize>,
);

fn build_change_justifications(
    opportunity: &ContributionOpportunity,
    analysis: &RepositoryAnalysis,
    relevant_test_files: &[String],
) -> (Vec<ChangeJustification>, Vec<PlanTruncationReason>) {
    let mut candidates = BTreeMap::<ChangeCandidateKey, ChangeJustification>::new();
    let mut truncation_reasons = BTreeSet::new();
    if opportunity.structural_evidence_truncated {
        truncation_reasons.insert(PlanTruncationReason::UpstreamStructuralEvidence);
    }

    // Legacy matches remain heuristic here because CodeMatch stores explanatory
    // text rather than a typed exact-reference provenance.
    for matched in &opportunity.matches {
        let mut evidence_truncated = matched.evidence.len() > MAX_CHANGE_EVIDENCE_PER_CANDIDATE;
        let evidence: Vec<_> = matched
            .evidence
            .iter()
            .take(MAX_CHANGE_EVIDENCE_PER_CANDIDATE)
            .map(|detail| {
                let (detail, was_truncated) = bounded_text_with_flag(detail, 240);
                evidence_truncated |= was_truncated;
                ChangeEvidence::DiscoveryMatch {
                    legacy_relevance: matched.relevance,
                    detail,
                }
            })
            .collect();
        let (symbol_name, symbol_name_truncated) = matched
            .symbol
            .as_deref()
            .map(|symbol| truncate_value(symbol, MAX_PLAN_ID_CHARS))
            .map(|(name, was_truncated)| (Some(name), was_truncated))
            .unwrap_or((None, false));
        evidence_truncated |= symbol_name_truncated;
        let (file, path_truncated) = bounded_path(&matched.file);
        merge_candidate(
            &mut candidates,
            &mut truncation_reasons,
            ChangeJustification {
                path: file,
                language: Some(LanguageId::Rust),
                declaration_id: None,
                symbol_id: None,
                symbol_name,
                relationship_target_id: None,
                line: matched.line,
                source_range: None,
                roles: vec![ChangeCandidateRole::DiscoveryMatch],
                evidence,
                support: CandidateSupport::Heuristic,
                uncertainties: vec![
                    PlanUncertainty::HeuristicEvidence,
                    PlanUncertainty::CausalityUnverified,
                ],
                evidence_truncated: evidence_truncated || path_truncated,
            },
        );
    }

    // A production file can contain test-only Rust declarations.
    let test_ids: BTreeSet<_> = analysis.structural.declarations.iter()
        .filter(|d| matches!(&d.details, crate::analysis::structural::LanguageSymbolDetails::Rust(r) if r.is_test))
        .map(|d| &d.id)
        .collect();
    for structural in &opportunity.structural_evidence {
        let capability = structural
            .language
            .map(capabilities_for)
            .map(|capabilities| plan_capability(capabilities.structural));
        let structural_basis: Vec<_> = structural
            .basis
            .iter()
            .take(8)
            .map(|basis| match basis.kind {
                StructuralEvidenceBasisKind::ExactPathReference => {
                    PlanStructuralBasis::ExactPathReference
                }
                StructuralEvidenceBasisKind::ExactIdentifierReference => {
                    PlanStructuralBasis::ExactIdentifierReference
                }
                StructuralEvidenceBasisKind::FileNameTokenOverlap => {
                    PlanStructuralBasis::FileNameTokenOverlap
                }
                StructuralEvidenceBasisKind::ExplicitImport => PlanStructuralBasis::ExplicitImport,
                StructuralEvidenceBasisKind::ExplicitRelationship => {
                    PlanStructuralBasis::ExplicitRelationship
                }
            })
            .collect();
        let ambiguous_candidates: Vec<_> = structural
            .ambiguous_candidates
            .iter()
            .take(MAX_STRUCTURAL_CANDIDATES)
            .map(|id| truncate_value(&id.0, MAX_PLAN_ID_CHARS).0)
            .collect();
        let mut structural_truncated = structural.ambiguous_candidates.len()
            > MAX_STRUCTURAL_CANDIDATES
            || structural
                .ambiguous_candidates
                .iter()
                .take(MAX_STRUCTURAL_CANDIDATES)
                .any(|id| id.0.chars().count() > MAX_PLAN_ID_CHARS)
            || structural.basis.len() > 8
            || structural
                .basis
                .iter()
                .take(8)
                .any(|basis| match basis.kind {
                    StructuralEvidenceBasisKind::ExactPathReference => {
                        basis.detail.len() > MAX_PLAN_PATH_BYTES
                    }
                    StructuralEvidenceBasisKind::ExactIdentifierReference => {
                        basis.detail.chars().count() > MAX_PLAN_ID_CHARS
                    }
                    _ => basis.detail.chars().count() > 160,
                });
        let mut evidence = vec![ChangeEvidence::Structural {
            assessment: plan_structural_assessment(structural.assessment),
            parse_status: structural.parse_status.map(plan_parse_status),
            capability,
            declaration_id: structural
                .declaration_id
                .as_ref()
                .map(|id| truncate_value(&id.0, MAX_PLAN_ID_CHARS).0),
            symbol_id: structural
                .symbol_id
                .as_ref()
                .map(|id| truncate_value(&id.0, MAX_PLAN_ID_CHARS).0),
            basis: structural_basis.clone(),
            ambiguous_candidates,
        }];
        if let Some(relationship) = &structural.explicit_relationship {
            let target_id = relationship
                .target
                .as_ref()
                .filter(|_| relationship.target_candidates.is_empty());
            let target = relationship_target_info(analysis, relationship, target_id);
            let (relationship_evidence, relation_truncated) = plan_relationship_evidence(
                relationship,
                target.analysis,
                target.declaration_id.as_deref(),
            );
            structural_truncated |= relation_truncated;
            evidence.push(relationship_evidence);
        }
        let mut uncertainties = structural_uncertainties(structural);
        for basis in structural.basis.iter().take(8) {
            match basis.kind {
                StructuralEvidenceBasisKind::ExactPathReference => {
                    let (detail, was_truncated) =
                        truncate_value(&basis.detail, MAX_PLAN_PATH_BYTES);
                    structural_truncated |= was_truncated;
                    evidence.push(ChangeEvidence::IssueReference {
                        reference: IssueReferenceKind::ExactPath,
                        detail,
                    });
                    push_uncertainty(
                        &mut uncertainties,
                        PlanUncertainty::IssueTextFieldNotRecorded,
                    );
                }
                StructuralEvidenceBasisKind::ExactIdentifierReference => {
                    let (detail, was_truncated) = truncate_value(&basis.detail, MAX_PLAN_ID_CHARS);
                    structural_truncated |= was_truncated;
                    evidence.push(ChangeEvidence::IssueReference {
                        reference: IssueReferenceKind::ExactIdentifier,
                        detail,
                    });
                    push_uncertainty(
                        &mut uncertainties,
                        PlanUncertainty::IssueTextFieldNotRecorded,
                    );
                }
                StructuralEvidenceBasisKind::FileNameTokenOverlap => {
                    evidence.push(ChangeEvidence::FilenameHeuristic {
                        detail: bounded_text(&basis.detail, 160),
                    });
                }
                StructuralEvidenceBasisKind::ExplicitImport
                | StructuralEvidenceBasisKind::ExplicitRelationship => {}
            }
        }
        if structural.language.is_some() {
            push_uncertainty(&mut uncertainties, PlanUncertainty::CausalityUnverified);
        }

        let role = if structural.declaration_id.is_some() || structural.symbol_id.is_some() {
            ChangeCandidateRole::StructuralDeclaration
        } else {
            ChangeCandidateRole::StructuralFile
        };
        let (structural_path, structural_path_truncated) = structural
            .file
            .as_deref()
            .map(bounded_path)
            .unwrap_or((None, false));
        structural_truncated |= structural_path_truncated;
        merge_candidate(
            &mut candidates,
            &mut truncation_reasons,
            ChangeJustification {
                path: structural_path,
                language: structural.language,
                declaration_id: structural
                    .declaration_id
                    .as_ref()
                    .map(|id| truncate_value(&id.0, MAX_PLAN_ID_CHARS).0),
                symbol_id: structural
                    .symbol_id
                    .as_ref()
                    .map(|id| truncate_value(&id.0, MAX_PLAN_ID_CHARS).0),
                symbol_name: None,
                relationship_target_id: None,
                line: None,
                source_range: structural.source_range.map(plan_source_range),
                roles: if structural
                    .declaration_id
                    .as_ref()
                    .is_some_and(|id| test_ids.contains(id))
                {
                    vec![role, ChangeCandidateRole::TestPathCandidate]
                } else {
                    vec![role]
                },
                evidence,
                support: CandidateSupport::Insufficient,
                uncertainties,
                evidence_truncated: std::mem::take(&mut structural_truncated)
                    || structural
                        .declaration_id
                        .as_ref()
                        .is_some_and(|id| id.0.chars().count() > MAX_PLAN_ID_CHARS)
                    || structural
                        .symbol_id
                        .as_ref()
                        .is_some_and(|id| id.0.chars().count() > MAX_PLAN_ID_CHARS),
            },
        );

        if let Some(import) = &structural.explicit_import {
            let resolution = plan_import_resolution(import.resolution);
            let (spelling, spelling_truncated) = bounded_text_with_flag(&import.spelling, 200);
            let (import_target_path, import_path_truncated) = import
                .target_file
                .as_deref()
                .map(bounded_path)
                .unwrap_or((None, false));
            let (import_target_symbol, import_symbol_truncated) = import
                .target_symbol
                .as_deref()
                .map(|value| truncate_value(value, MAX_PLAN_ID_CHARS))
                .map(|(value, truncated)| (Some(value), truncated))
                .unwrap_or((None, false));
            let import_evidence_truncated =
                spelling_truncated || import_path_truncated || import_symbol_truncated;
            let (import_target_language, import_target_analysis) =
                target_analysis_for_unique_path(analysis, import.target_file.as_deref());
            let import_evidence = ChangeEvidence::ExplicitImport {
                spelling,
                kind: plan_import_kind(import.kind),
                resolution,
                target_path: import_target_path.clone(),
                target_symbol: import_target_symbol.clone(),
                target_analysis: import_target_analysis,
            };
            if let Some(path) = &structural.file {
                let mut source_uncertainties = structural_uncertainties(structural);
                for uncertainty in import_uncertainties(resolution) {
                    push_uncertainty(&mut source_uncertainties, uncertainty);
                }
                let (source_path, source_path_truncated) = bounded_path(path);
                merge_candidate(
                    &mut candidates,
                    &mut truncation_reasons,
                    ChangeJustification {
                        path: source_path,
                        language: Some(import.language),
                        declaration_id: None,
                        symbol_id: None,
                        symbol_name: None,
                        relationship_target_id: None,
                        line: None,
                        source_range: Some(plan_source_range(import.range)),
                        roles: vec![ChangeCandidateRole::StructuralFile],
                        evidence: vec![import_evidence.clone()],
                        support: CandidateSupport::Insufficient,
                        uncertainties: source_uncertainties,
                        evidence_truncated: import_evidence_truncated || source_path_truncated,
                    },
                );
            }
            if import.target_file.is_some() || import.target_symbol.is_some() {
                let mut uncertainties = target_analysis_uncertainties(import_target_analysis);
                for uncertainty in import_uncertainties(resolution) {
                    push_uncertainty(&mut uncertainties, uncertainty);
                }
                merge_candidate(
                    &mut candidates,
                    &mut truncation_reasons,
                    ChangeJustification {
                        path: import_target_path,
                        language: import_target_language,
                        declaration_id: None,
                        symbol_id: None,
                        symbol_name: import_target_symbol,
                        relationship_target_id: None,
                        line: None,
                        source_range: None,
                        roles: vec![ChangeCandidateRole::ExplicitRelationshipCandidate],
                        evidence: vec![import_evidence],
                        support: CandidateSupport::ExplicitRelationshipContext,
                        uncertainties,
                        evidence_truncated: import_evidence_truncated,
                    },
                );
            }
        }

        if let Some(relationship) = &structural.explicit_relationship {
            let (target_ids, target_ids_truncated) = bounded_relationship_ids(
                relationship
                    .target
                    .iter()
                    .chain(relationship.target_candidates.iter()),
            );
            if target_ids_truncated {
                truncation_reasons.insert(PlanTruncationReason::RelationshipTargetLimit);
            }
            let has_target_ids = !target_ids.is_empty();
            for target_id in target_ids {
                let target = relationship_target_info(analysis, relationship, Some(target_id));
                let mut uncertainties = target_analysis_uncertainties(target.analysis);
                for uncertainty in relationship_uncertainties(relationship) {
                    push_uncertainty(&mut uncertainties, uncertainty);
                }
                let (relationship_evidence, relationship_truncated) = plan_relationship_evidence(
                    relationship,
                    target.analysis,
                    target.declaration_id.as_deref(),
                );
                let id_truncated = target_id.0.chars().count() > MAX_PLAN_ID_CHARS;
                let candidate_truncated = target.truncated
                    || relationship_truncated
                    || target_ids_truncated
                    || id_truncated;
                merge_candidate(
                    &mut candidates,
                    &mut truncation_reasons,
                    ChangeJustification {
                        path: target.path,
                        language: target.language,
                        declaration_id: target.declaration_id,
                        symbol_id: None,
                        symbol_name: None,
                        relationship_target_id: Some(
                            truncate_value(&target_id.0, MAX_PLAN_ID_CHARS).0,
                        ),
                        line: None,
                        source_range: None,
                        roles: vec![ChangeCandidateRole::ExplicitRelationshipCandidate],
                        evidence: vec![relationship_evidence],
                        support: CandidateSupport::ExplicitRelationshipContext,
                        uncertainties,
                        evidence_truncated: candidate_truncated,
                    },
                );
            }
            if !has_target_ids && relationship.target_path.is_some() {
                let target = relationship_target_info(analysis, relationship, None);
                let (relationship_evidence, relation_truncated) =
                    plan_relationship_evidence(relationship, target.analysis, None);
                let mut uncertainties = target_analysis_uncertainties(target.analysis);
                for uncertainty in relationship_uncertainties(relationship) {
                    push_uncertainty(&mut uncertainties, uncertainty);
                }
                merge_candidate(
                    &mut candidates,
                    &mut truncation_reasons,
                    ChangeJustification {
                        path: target.path,
                        language: target.language,
                        declaration_id: None,
                        symbol_id: None,
                        symbol_name: None,
                        relationship_target_id: None,
                        line: None,
                        source_range: None,
                        roles: vec![ChangeCandidateRole::ExplicitRelationshipCandidate],
                        evidence: vec![relationship_evidence],
                        support: CandidateSupport::ExplicitRelationshipContext,
                        uncertainties,
                        evidence_truncated: relation_truncated || target.truncated,
                    },
                );
            }
        }
    }

    // Existing Rust test-gap analysis remains a separate kind of evidence.
    for matched in &opportunity.matches {
        for gap in analysis
            .test_gaps
            .gaps
            .iter()
            .filter(|gap| gap.symbol.file == matched.file)
        {
            let (path, path_truncated) = bounded_path(&gap.symbol.file);
            let (symbol, symbol_truncated) = truncate_value(&gap.symbol.name, MAX_PLAN_ID_CHARS);
            let (explanation, explanation_truncated) =
                bounded_text_with_flag(&gap.explanation, 240);
            let Some(path) = path else {
                continue;
            };
            merge_candidate(
                &mut candidates,
                &mut truncation_reasons,
                ChangeJustification {
                    path: Some(path),
                    language: Some(LanguageId::Rust),
                    declaration_id: None,
                    symbol_id: None,
                    symbol_name: Some(symbol.clone()),
                    relationship_target_id: None,
                    line: Some(gap.symbol.start_line),
                    source_range: None,
                    roles: vec![ChangeCandidateRole::DiscoveryMatch],
                    evidence: vec![ChangeEvidence::RustTestGapSignal {
                        symbol,
                        line: gap.symbol.start_line,
                        explanation,
                    }],
                    support: CandidateSupport::Insufficient,
                    uncertainties: vec![PlanUncertainty::CausalityUnverified],
                    evidence_truncated: path_truncated || symbol_truncated || explanation_truncated,
                },
            );
        }
    }

    // Filename-related test paths are retained only as unverified heuristic
    // candidates; no language-neutral test discovery is attempted here.
    let mut test_candidate_count = 0;
    for test_path in relevant_test_files {
        for matched in opportunity
            .matches
            .iter()
            .filter(|matched| related_test_path(test_path, &matched.file))
        {
            if test_candidate_count >= MAX_CHANGE_TEST_CANDIDATES {
                truncation_reasons.insert(PlanTruncationReason::TestCandidateLimit);
                break;
            }
            test_candidate_count += 1;
            let (safe_test_path, test_path_truncated) = bounded_path(test_path);
            let (safe_source_path, source_path_truncated) = bounded_path(&matched.file);
            let (Some(test_path), Some(related_source_path)) = (safe_test_path, safe_source_path)
            else {
                continue;
            };
            merge_candidate(
                &mut candidates,
                &mut truncation_reasons,
                ChangeJustification {
                    path: Some(test_path.clone()),
                    language: Some(LanguageId::Rust),
                    declaration_id: None,
                    symbol_id: None,
                    symbol_name: None,
                    relationship_target_id: None,
                    line: None,
                    source_range: None,
                    roles: vec![ChangeCandidateRole::TestPathCandidate],
                    evidence: vec![ChangeEvidence::TestPathHeuristic {
                        test_path,
                        related_source_path,
                    }],
                    support: CandidateSupport::Heuristic,
                    uncertainties: vec![
                        PlanUncertainty::HeuristicEvidence,
                        PlanUncertainty::TestRelevanceUnverified,
                    ],
                    evidence_truncated: test_path_truncated || source_path_truncated,
                },
            );
        }
    }

    let mut result: Vec<_> = candidates.into_values().collect();
    for candidate in &mut result {
        candidate.roles.sort();
        candidate.roles.dedup();
        candidate.evidence.sort();
        candidate.evidence.dedup();
        candidate.uncertainties.sort();
        candidate.uncertainties.dedup();
        candidate.support = candidate_support(candidate);
        if candidate.support == CandidateSupport::Insufficient {
            push_uncertainty(
                &mut candidate.uncertainties,
                PlanUncertainty::NoIssueLinkEvidence,
            );
        }
        if candidate.evidence.is_empty() {
            push_uncertainty(
                &mut candidate.uncertainties,
                PlanUncertainty::NoSupportingEvidence,
            );
            candidate.support = CandidateSupport::Insufficient;
        }
        if candidate.evidence_truncated {
            push_uncertainty(
                &mut candidate.uncertainties,
                PlanUncertainty::EvidenceTruncated,
            );
        }
    }
    (result, truncation_reasons.into_iter().collect())
}

fn merge_candidate(
    candidates: &mut BTreeMap<ChangeCandidateKey, ChangeJustification>,
    truncation_reasons: &mut BTreeSet<PlanTruncationReason>,
    mut incoming: ChangeJustification,
) {
    let key = (
        incoming.language,
        incoming.path.clone(),
        incoming.declaration_id.clone(),
        incoming.symbol_id.clone(),
        incoming.symbol_name.clone(),
        incoming.relationship_target_id.clone(),
        incoming.line,
    );
    if !candidates.contains_key(&key) && candidates.len() >= MAX_CHANGE_JUSTIFICATIONS {
        truncation_reasons.insert(PlanTruncationReason::CandidateLimit);
        return;
    }
    let candidate = candidates
        .entry(key)
        .or_insert_with(|| ChangeJustification {
            path: incoming.path.clone(),
            language: incoming.language,
            declaration_id: incoming.declaration_id.clone(),
            symbol_id: incoming.symbol_id.clone(),
            symbol_name: incoming.symbol_name.clone(),
            relationship_target_id: incoming.relationship_target_id.clone(),
            line: incoming.line,
            source_range: incoming.source_range.clone(),
            roles: Vec::new(),
            evidence: Vec::new(),
            support: CandidateSupport::Insufficient,
            uncertainties: Vec::new(),
            evidence_truncated: false,
        });
    if candidate.source_range.is_none() {
        candidate.source_range = incoming.source_range.take();
    }
    for role in incoming.roles {
        if !candidate.roles.contains(&role) {
            candidate.roles.push(role);
        }
    }
    for evidence in incoming.evidence {
        if candidate.evidence.contains(&evidence) {
            continue;
        }
        if candidate.evidence.len() >= MAX_CHANGE_EVIDENCE_PER_CANDIDATE {
            candidate.evidence_truncated = true;
            break;
        }
        candidate.evidence.push(evidence);
    }
    for uncertainty in incoming.uncertainties {
        push_uncertainty(&mut candidate.uncertainties, uncertainty);
    }
    candidate.evidence_truncated |= incoming.evidence_truncated;
}

fn candidate_support(candidate: &ChangeJustification) -> CandidateSupport {
    if candidate.evidence.iter().any(|evidence| {
        matches!(
            evidence,
            ChangeEvidence::IssueReference {
                reference: IssueReferenceKind::ExactPath | IssueReferenceKind::ExactIdentifier,
                ..
            }
        )
    }) {
        CandidateSupport::DirectIssueReference
    } else if candidate.evidence.iter().any(|evidence| {
        matches!(
            evidence,
            ChangeEvidence::ExplicitImport { .. } | ChangeEvidence::ExplicitRelationship { .. }
        )
    }) {
        CandidateSupport::ExplicitRelationshipContext
    } else if candidate.evidence.iter().any(|evidence| {
        matches!(
            evidence,
            ChangeEvidence::DiscoveryMatch { .. }
                | ChangeEvidence::FilenameHeuristic { .. }
                | ChangeEvidence::TestPathHeuristic { .. }
        )
    }) {
        CandidateSupport::Heuristic
    } else {
        CandidateSupport::Insufficient
    }
}

fn structural_uncertainties(evidence: &StructuralEvidence) -> Vec<PlanUncertainty> {
    let mut uncertainties = Vec::new();
    match evidence.assessment {
        StructuralEvidenceAssessment::ExactReference => {}
        StructuralEvidenceAssessment::CompleteParse => {}
        StructuralEvidenceAssessment::Heuristic => {
            push_uncertainty(&mut uncertainties, PlanUncertainty::HeuristicEvidence)
        }
        StructuralEvidenceAssessment::Ambiguous => {
            push_uncertainty(&mut uncertainties, PlanUncertainty::AmbiguousCandidates)
        }
        StructuralEvidenceAssessment::Partial => {
            push_uncertainty(&mut uncertainties, PlanUncertainty::PartialParse)
        }
        StructuralEvidenceAssessment::ParseFailed => {
            push_uncertainty(&mut uncertainties, PlanUncertainty::ParseFailed)
        }
        StructuralEvidenceAssessment::NotParsed => {
            push_uncertainty(&mut uncertainties, PlanUncertainty::NotParsed)
        }
        StructuralEvidenceAssessment::InventoryOnly => {
            push_uncertainty(&mut uncertainties, PlanUncertainty::InventoryOnly)
        }
        StructuralEvidenceAssessment::Unsupported => {
            push_uncertainty(&mut uncertainties, PlanUncertainty::UnsupportedLanguage)
        }
    }
    if evidence.parse_status == Some(ParseStatus::Partial) {
        push_uncertainty(&mut uncertainties, PlanUncertainty::PartialParse);
    } else if evidence.parse_status == Some(ParseStatus::Failed) {
        push_uncertainty(&mut uncertainties, PlanUncertainty::ParseFailed);
    } else if evidence.parse_status == Some(ParseStatus::NotParsed) {
        push_uncertainty(&mut uncertainties, PlanUncertainty::NotParsed);
    }
    if evidence
        .language
        .is_some_and(|language| capabilities_for(language).structural == CapabilityStatus::Partial)
    {
        push_uncertainty(
            &mut uncertainties,
            PlanUncertainty::StructuralCapabilityPartial,
        );
    }
    uncertainties
}

fn plan_source_range(range: SourceRange) -> PlanSourceRange {
    PlanSourceRange {
        start_line: range.start_line,
        start_column: range.start_column,
        start_byte: range.start_byte,
        end_line: range.end_line,
        end_column: range.end_column,
        end_byte: range.end_byte,
        precision: match range.precision {
            RangePrecision::Lines => PlanRangePrecision::Lines,
            RangePrecision::Exact => PlanRangePrecision::Exact,
        },
    }
}

fn plan_capability(status: CapabilityStatus) -> PlanCapabilityStatus {
    match status {
        CapabilityStatus::Supported => PlanCapabilityStatus::Supported,
        CapabilityStatus::Partial => PlanCapabilityStatus::Partial,
        CapabilityStatus::Unsupported => PlanCapabilityStatus::Unsupported,
    }
}

fn plan_parse_status(status: ParseStatus) -> PlanParseStatus {
    match status {
        ParseStatus::Complete => PlanParseStatus::Complete,
        ParseStatus::Partial => PlanParseStatus::Partial,
        ParseStatus::Failed => PlanParseStatus::Failed,
        ParseStatus::NotParsed => PlanParseStatus::NotParsed,
    }
}

fn plan_structural_assessment(
    assessment: StructuralEvidenceAssessment,
) -> PlanStructuralAssessment {
    match assessment {
        StructuralEvidenceAssessment::ExactReference => PlanStructuralAssessment::ExactReference,
        StructuralEvidenceAssessment::CompleteParse => PlanStructuralAssessment::CompleteParse,
        StructuralEvidenceAssessment::Heuristic => PlanStructuralAssessment::Heuristic,
        StructuralEvidenceAssessment::Ambiguous => PlanStructuralAssessment::Ambiguous,
        StructuralEvidenceAssessment::Partial => PlanStructuralAssessment::Partial,
        StructuralEvidenceAssessment::ParseFailed => PlanStructuralAssessment::ParseFailed,
        StructuralEvidenceAssessment::NotParsed => PlanStructuralAssessment::NotParsed,
        StructuralEvidenceAssessment::InventoryOnly => PlanStructuralAssessment::InventoryOnly,
        StructuralEvidenceAssessment::Unsupported => PlanStructuralAssessment::Unsupported,
    }
}

fn plan_import_resolution(resolution: ImportResolution) -> PlanImportResolution {
    match resolution {
        ImportResolution::Resolved => PlanImportResolution::Resolved,
        ImportResolution::StandardLibrary => PlanImportResolution::StandardLibrary,
        ImportResolution::DeclaredDependency => PlanImportResolution::DeclaredDependency,
        ImportResolution::ExternalCandidate => PlanImportResolution::ExternalCandidate,
        ImportResolution::Unresolved => PlanImportResolution::Unresolved,
        ImportResolution::Ambiguous => PlanImportResolution::Ambiguous,
    }
}

fn plan_import_kind(kind: ImportKind) -> PlanImportKind {
    match kind {
        ImportKind::Use => PlanImportKind::Use,
        ImportKind::Include => PlanImportKind::Include,
        ImportKind::Import => PlanImportKind::Import,
        ImportKind::Require => PlanImportKind::Require,
        ImportKind::Package => PlanImportKind::Package,
        ImportKind::Other => PlanImportKind::Other,
    }
}

fn plan_relationship_evidence(
    relationship: &StructuralRelationship,
    target_analysis: PlanTargetAnalysis,
    target_declaration_id: Option<&str>,
) -> (ChangeEvidence, bool) {
    let mut truncated = false;
    let resolution = if relationship.target.is_some() {
        PlanRelationshipResolution::RecordedTarget
    } else if !relationship.target_candidates.is_empty() {
        PlanRelationshipResolution::AmbiguousCandidates
    } else {
        PlanRelationshipResolution::Unresolved
    };
    let (target_candidate_refs, too_many_targets) =
        bounded_relationship_ids(relationship.target_candidates.iter());
    let target_candidates: Vec<_> = target_candidate_refs
        .iter()
        .map(|id| truncate_value(&id.0, MAX_PLAN_ID_CHARS).0)
        .collect();
    truncated |= too_many_targets
        || target_candidate_refs
            .iter()
            .any(|id| id.0.chars().count() > MAX_PLAN_ID_CHARS);

    let mut details_truncated = false;
    let details = match &relationship.details {
        LanguageRelationshipDetails::RustContainment { child_name } => {
            details_truncated = child_name.chars().count() > MAX_PLAN_TEXT_CHARS;
            PlanRelationshipDetails::RustContainment {
                child_name: bounded_text(child_name, MAX_PLAN_TEXT_CHARS),
            }
        }
        LanguageRelationshipDetails::RustModuleDeclaration {
            module_name,
            module_context,
        } => {
            let context: Vec<_> = module_context
                .iter()
                .take(MAX_RELATIONSHIP_CONTEXT_ITEMS)
                .map(|item| bounded_text(item, MAX_PLAN_TEXT_CHARS))
                .collect();
            details_truncated = module_context.len() > MAX_RELATIONSHIP_CONTEXT_ITEMS
                || module_context
                    .iter()
                    .any(|item| item.chars().count() > MAX_PLAN_TEXT_CHARS)
                || module_name.chars().count() > MAX_PLAN_TEXT_CHARS;
            PlanRelationshipDetails::RustModuleDeclaration {
                module_name: bounded_text(module_name, MAX_PLAN_TEXT_CHARS),
                module_context: context,
            }
        }
        LanguageRelationshipDetails::RustImport => PlanRelationshipDetails::RustImport,
        LanguageRelationshipDetails::PythonContainment { child_name } => {
            details_truncated = child_name.chars().count() > MAX_PLAN_TEXT_CHARS;
            PlanRelationshipDetails::PythonContainment {
                child_name: bounded_text(child_name, MAX_PLAN_TEXT_CHARS),
            }
        }
        LanguageRelationshipDetails::PythonImport => PlanRelationshipDetails::PythonImport,
    };
    truncated |= details_truncated
        || relationship.source.0.chars().count() > MAX_PLAN_ID_CHARS
        || relationship
            .target
            .as_ref()
            .is_some_and(|id| id.0.chars().count() > MAX_PLAN_ID_CHARS)
        || target_declaration_id.is_some_and(|id| id.chars().count() > MAX_PLAN_ID_CHARS)
        || relationship
            .target_path
            .as_ref()
            .is_some_and(|path| path.len() > MAX_PLAN_PATH_BYTES);
    (
        ChangeEvidence::ExplicitRelationship {
            kind: match relationship.kind {
                RelationshipKind::Contains => PlanRelationshipKind::Contains,
                RelationshipKind::ModuleDependency => PlanRelationshipKind::ModuleDependency,
                RelationshipKind::ImportTarget => PlanRelationshipKind::ImportTarget,
            },
            source_id: truncate_value(&relationship.source.0, MAX_PLAN_ID_CHARS).0,
            target_id: relationship
                .target
                .as_ref()
                .map(|id| truncate_value(&id.0, MAX_PLAN_ID_CHARS).0),
            target_declaration_id: target_declaration_id
                .map(|id| truncate_value(id, MAX_PLAN_ID_CHARS).0),
            target_candidates,
            target_path: relationship
                .target_path
                .as_ref()
                .and_then(|path| bounded_path(path).0),
            resolution,
            target_analysis,
            details,
        },
        truncated,
    )
}

fn bounded_relationship_ids<'a>(
    ids: impl IntoIterator<Item = &'a StructuralId>,
) -> (Vec<&'a StructuralId>, bool) {
    let mut bounded: Vec<_> = ids.into_iter().take(MAX_RELATIONSHIP_TARGETS + 1).collect();
    let truncated = bounded.len() > MAX_RELATIONSHIP_TARGETS;
    bounded.sort();
    bounded.dedup();
    bounded.truncate(MAX_RELATIONSHIP_TARGETS);
    (bounded, truncated)
}

#[derive(Debug)]
struct RelationshipTargetInfo {
    path: Option<String>,
    language: Option<LanguageId>,
    declaration_id: Option<String>,
    analysis: PlanTargetAnalysis,
    truncated: bool,
}

fn relationship_target_info(
    analysis: &RepositoryAnalysis,
    relationship: &StructuralRelationship,
    target_id: Option<&StructuralId>,
) -> RelationshipTargetInfo {
    let declaration = target_id.and_then(|id| {
        analysis
            .structural
            .declarations
            .iter()
            .find(|declaration| declaration.id == *id)
    });
    let target_file =
        target_id.and_then(|id| analysis.structural.files.iter().find(|file| file.id == *id));
    let path = declaration
        .map(|declaration| declaration.file.as_str())
        .or_else(|| target_file.map(|file| file.path.as_str()))
        .or(relationship.target_path.as_deref());
    let (path_language, path_analysis) = target_analysis_for_unique_path(analysis, path);
    let language = declaration
        .map(|declaration| declaration.language)
        .or_else(|| target_file.map(|file| file.language))
        .or(path_language);
    let target_analysis = if let Some(file) = target_file {
        PlanTargetAnalysis::Known {
            parse_status: plan_parse_status(file.parse_status),
            capability: plan_capability(capabilities_for(file.language).structural),
        }
    } else if let Some(declaration) = declaration {
        target_analysis_for_path(
            analysis,
            Some(declaration.language),
            Some(&declaration.file),
        )
    } else {
        path_analysis
    };
    let (path, path_truncated) = path.map(bounded_path).unwrap_or((None, false));
    RelationshipTargetInfo {
        path,
        language,
        declaration_id: declaration
            .map(|declaration| truncate_value(&declaration.id.0, MAX_PLAN_ID_CHARS).0),
        analysis: target_analysis,
        truncated: path_truncated
            || declaration
                .is_some_and(|declaration| declaration.id.0.chars().count() > MAX_PLAN_ID_CHARS),
    }
}

fn target_analysis_for_path(
    analysis: &RepositoryAnalysis,
    language: Option<LanguageId>,
    path: Option<&str>,
) -> PlanTargetAnalysis {
    let (Some(language), Some(path)) = (language, path) else {
        return PlanTargetAnalysis::Unknown;
    };
    let mut matching = analysis
        .structural
        .files
        .iter()
        .filter(|file| file.language == language && file.path == path);
    let Some(file) = matching.next() else {
        return PlanTargetAnalysis::Unknown;
    };
    if matching.next().is_some() {
        return PlanTargetAnalysis::Unknown;
    }
    PlanTargetAnalysis::Known {
        parse_status: plan_parse_status(file.parse_status),
        capability: plan_capability(capabilities_for(language).structural),
    }
}

fn target_analysis_for_unique_path(
    analysis: &RepositoryAnalysis,
    path: Option<&str>,
) -> (Option<LanguageId>, PlanTargetAnalysis) {
    let Some(path) = path else {
        return (None, PlanTargetAnalysis::Unknown);
    };
    let mut matching = analysis
        .structural
        .files
        .iter()
        .filter(|file| file.path == path);
    let Some(file) = matching.next() else {
        return (None, PlanTargetAnalysis::Unknown);
    };
    if matching.next().is_some() {
        return (None, PlanTargetAnalysis::Unknown);
    }
    (
        Some(file.language),
        PlanTargetAnalysis::Known {
            parse_status: plan_parse_status(file.parse_status),
            capability: plan_capability(capabilities_for(file.language).structural),
        },
    )
}

fn target_analysis_uncertainties(analysis: PlanTargetAnalysis) -> Vec<PlanUncertainty> {
    let mut uncertainties = Vec::new();
    match analysis {
        PlanTargetAnalysis::Unknown => push_uncertainty(
            &mut uncertainties,
            PlanUncertainty::TargetAnalysisUnavailable,
        ),
        PlanTargetAnalysis::Known {
            parse_status,
            capability,
        } => {
            match parse_status {
                PlanParseStatus::Partial => {
                    push_uncertainty(&mut uncertainties, PlanUncertainty::PartialParse)
                }
                PlanParseStatus::Failed => {
                    push_uncertainty(&mut uncertainties, PlanUncertainty::ParseFailed)
                }
                PlanParseStatus::NotParsed => {
                    push_uncertainty(&mut uncertainties, PlanUncertainty::NotParsed)
                }
                PlanParseStatus::Complete => {}
            }
            match capability {
                PlanCapabilityStatus::Unsupported => {
                    push_uncertainty(&mut uncertainties, PlanUncertainty::UnsupportedLanguage)
                }
                PlanCapabilityStatus::Partial => push_uncertainty(
                    &mut uncertainties,
                    PlanUncertainty::StructuralCapabilityPartial,
                ),
                PlanCapabilityStatus::Supported => {}
            }
        }
    }
    uncertainties
}

fn import_uncertainties(resolution: PlanImportResolution) -> Vec<PlanUncertainty> {
    match resolution {
        PlanImportResolution::Ambiguous => vec![PlanUncertainty::AmbiguousCandidates],
        PlanImportResolution::Unresolved => vec![PlanUncertainty::UnresolvedRelationship],
        _ => Vec::new(),
    }
}

fn relationship_uncertainties(relationship: &StructuralRelationship) -> Vec<PlanUncertainty> {
    if !relationship.target_candidates.is_empty() && relationship.target.is_none() {
        vec![PlanUncertainty::AmbiguousCandidates]
    } else if relationship.target.is_none() {
        vec![PlanUncertainty::UnresolvedRelationship]
    } else {
        Vec::new()
    }
}

fn push_uncertainty(uncertainties: &mut Vec<PlanUncertainty>, uncertainty: PlanUncertainty) {
    if !uncertainties.contains(&uncertainty) {
        uncertainties.push(uncertainty);
    }
}

fn relationships_for(file: &str, analysis: &RepositoryAnalysis) -> Vec<String> {
    let mut relationships = BTreeSet::new();
    for module in analysis
        .module_index
        .modules
        .iter()
        .filter(|module| module.file == file)
    {
        let path = if module.module_path.is_empty() {
            "crate root".to_string()
        } else {
            module.module_path.join("::")
        };
        relationships.insert(format!(
            "Indexed as Rust module `{path}` in crate `{}`.",
            module.crate_root
        ));
    }
    for import in analysis
        .imports
        .imports
        .iter()
        .filter(|import| import.source == file)
    {
        if let Some(target) = &import.target_file {
            relationships.insert(format!(
                "Imports `{}` at line {} from `{target}`.",
                import.path, import.line
            ));
        }
    }
    for import in analysis
        .imports
        .imports
        .iter()
        .filter(|import| import.target_file.as_deref() == Some(file))
    {
        relationships.insert(format!(
            "Imported by `{}` at line {} via `{}`.",
            import.source, import.line, import.path
        ));
    }
    for node in analysis
        .architecture
        .files
        .iter()
        .filter(|node| node.path == file)
    {
        for dependency in &node.dependencies {
            relationships.insert(format!("Architecture map lists dependency `{dependency}`."));
        }
    }
    relationships.into_iter().collect()
}

fn validation_guidance(
    report: &DiscoveryReport,
    rows: &[ChangeJustification],
    title_only: bool,
    limited: bool,
) -> Vec<String> {
    let analysis = &report.analysis;
    let mut checks = vec![if title_only {
        "Confirm the scenario and observable result behind the title before choosing assertions."
    } else if limited {
        "Read the full issue before choosing assertions. Check for constraints outside the excerpt."
    } else {
        "Use the same inputs before and after any change. Compare both outcomes with the agreed result."
    }.into()];

    // Only candidate order determines the summary. Inventory records can be permuted.
    let rust_files = &analysis.architecture.files;
    const MAX_TEST_LEADS: usize = 3;
    let mut paths = BTreeSet::new();
    let mut test_context = None;
    let mut gap = None;
    for (index, row) in rows.iter().enumerate() {
        let Some(path) = row.path.as_deref() else {
            continue;
        };
        let mut overlap = None;
        for evidence in &row.evidence {
            match evidence {
                ChangeEvidence::TestPathHeuristic {
                    related_source_path,
                    ..
                } => {
                    overlap.get_or_insert(related_source_path);
                }
                ChangeEvidence::RustTestGapSignal { symbol, line, .. } => {
                    gap.get_or_insert((index, symbol, line));
                }
                _ => {}
            }
        }
        if test_context.is_none() && path.ends_with(".rs") {
            test_context = rust_files
                .iter()
                .filter(|f| f.path == path)
                .flat_map(|f| &f.symbols)
                .filter(|s| s.is_test && s.kind == "function")
                .min_by_key(|s| (s.start_line, &s.name))
                .map(|s| (index, path, s));
        }
        if overlap.is_none() && !is_test_path(path) {
            continue;
        }
        if paths.insert(path) && paths.len() <= MAX_TEST_LEADS {
            let reason = if row.support == CandidateSupport::DirectIssueReference {
                "issue reference, test-like path".to_owned()
            } else if let Some(source) = overlap.filter(|source| source.as_str() != path) {
                format!("filename overlap with {}", candidate_field(source))
            } else {
                "test-like path".to_owned()
            };
            checks.push(format!(
                "Candidate index {index} — inspect {} ({reason}).",
                candidate_field(path)
            ));
        }
    }
    if paths.len() > MAX_TEST_LEADS {
        checks.push(format!(
            "{} additional test-path candidates in the justification map (distinct paths).",
            paths.len() - MAX_TEST_LEADS
        ));
    }
    if !paths.is_empty() {
        checks.push("Treat path matches as coverage only if you find assertions that exercise the reported case.".into());
    }
    if let Some((index, path, symbol)) = test_context {
        checks.push(format!("Same file as candidate index {index} — Rust test context in {}:{} includes {}. Check for assertions or a helper role before relying on it.", candidate_field(path), symbol.start_line, candidate_field(&symbol.name)));
    } else if paths.is_empty() {
        checks.push("No specific test identified from the retained leads. Look for existing cases at the behavior's entry point and in integration suites.".into());
    }
    if let Some((index, symbol, line)) = gap {
        checks.push(format!("Candidate index {index} — possible Rust direct-call gap for {} at line {line}. Check relevance and indirect or integration coverage first.", candidate_field(symbol)));
    }
    if !analysis.test_gaps.diagnostics.is_empty() {
        checks.push(
            "Review Rust test-analysis diagnostics. Read or parse failures can hide calls.".into(),
        );
    }
    if let Some(index) = rows.iter().position(|row| {
        row.evidence.iter().any(|e| {
            matches!(
                e,
                ChangeEvidence::ExplicitRelationship {
                    resolution: PlanRelationshipResolution::Unresolved,
                    ..
                } | ChangeEvidence::ExplicitImport {
                    resolution: PlanImportResolution::Unresolved,
                    ..
                }
            )
        })
    }) {
        checks.push(format!("Trace unresolved relationships (see candidate index {index}) before relying on coverage across that connection."));
    }
    checks.push("If coverage is missing and the issue permits it, consider a focused regression case. Check any diff for unrelated changes.".into());
    checks
}

fn validation_commands(analysis: &RepositoryAnalysis, checks: &mut Vec<String>) -> Vec<String> {
    let root_has = |name| {
        analysis
            .repository
            .project_markers
            .iter()
            .any(|m| m == name)
    };
    let mut commands = Vec::new();
    if root_has("Cargo.toml") {
        checks.push("Root Cargo.toml suggests formatting, compilation and test checks for the Rust project.".into());
        commands.extend(["cargo fmt --check", "cargo check", "cargo test"].map(String::from));
    }
    if root_has("go.mod") {
        checks.push("Root go.mod suggests checking the Go module's packages.".into());
        commands.push("go test ./...".into());
    }
    if root_has("package.json") {
        checks.push("Inspect root package.json scripts and the documented package manager before choosing JavaScript checks.".into());
    }
    if root_has("pyproject.toml") || root_has("requirements.txt") {
        checks.push("Python project files detected. Check the documented environment and test runner before choosing Python checks.".into());
    }
    if commands.is_empty() {
        checks.push("No standard command suggested. Check contributor documentation and CI for project-specific checks.".into());
    } else {
        checks.push("Suggested commands were not run. Review project instructions and code safety before running them.".into());
    }
    commands
}

fn relevant_documents(root: &Path, title: &str, body: &str) -> Vec<PlannedDocument> {
    use std::cmp::Reverse;
    use std::io::Read;
    let issue_terms = terms(&format!("{title} {body}"));
    let mut documents = BTreeMap::new();
    // Rank before eviction. Only retain the best excerpts, even for large docs trees.
    let mut consider = |relative: &Path| {
        let path = root.join(relative);
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            return;
        };
        if !metadata.is_file()
            || crate::workspace::is_reparse_file(&metadata)
            || metadata.len() > MAX_DOCUMENT_BYTES
        {
            return;
        }
        let mut content = String::new();
        let Ok(file) = fs::File::open(path) else {
            return;
        };
        if file
            .take(MAX_DOCUMENT_BYTES + 1)
            .read_to_string(&mut content)
            .is_err()
            || content.len() as u64 > MAX_DOCUMENT_BYTES
        {
            return;
        }
        let overlap = issue_terms.intersection(&terms(&content)).count();
        if overlap == 0
            && relative != Path::new("README.md")
            && relative != Path::new("CONTRIBUTING.md")
        {
            return;
        }
        let key = (
            Reverse(overlap),
            relative.to_string_lossy().replace('\\', "/"),
        );
        if documents.len() == MAX_DOCUMENTS
            && documents
                .last_key_value()
                .is_some_and(|(worst, _)| &key >= worst)
        {
            return;
        }
        let excerpt = if overlap == 0 {
            compact_text(&content, 240)
        } else {
            best_excerpt(&content, &issue_terms)
        };
        documents.insert(key, excerpt);
        if documents.len() > MAX_DOCUMENTS {
            documents.pop_last();
        }
    };
    for file in ["README.md", "CONTRIBUTING.md", "CONTRIBUTING"] {
        consider(Path::new(file));
    }
    let mut seen = BTreeSet::new();
    for directory in ["docs", "Docs"] {
        if let Ok(path) = root.join(directory).canonicalize()
            && seen.insert(path)
        {
            collect_markdown(root, Path::new(directory), 0, &mut consider);
        }
    }
    documents
        .into_iter()
        .map(|((_, path), excerpt)| PlannedDocument { path, excerpt })
        .collect()
}

fn collect_markdown(root: &Path, directory: &Path, depth: usize, consider: &mut impl FnMut(&Path)) {
    let dir = root.join(directory);
    if depth > 2
        || !fs::symlink_metadata(&dir)
            .is_ok_and(|m| m.is_dir() && !crate::workspace::is_reparse_file(&m))
    {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = directory.join(entry.file_name());
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            collect_markdown(root, &path, depth + 1, consider);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            consider(&path);
        }
    }
}

fn best_excerpt(content: &str, issue_terms: &BTreeSet<String>) -> String {
    let best = content
        .lines()
        .max_by_key(|line| terms(line).intersection(issue_terms).count())
        .unwrap_or(content);
    compact_text(best, 320)
}

fn terms(text: &str) -> BTreeSet<String> {
    text.split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|term| term.len() >= 4)
        .map(str::to_lowercase)
        .collect()
}

fn compact_text(text: &str, limit: usize) -> String {
    bounded_text(text, limit)
}

fn bounded_text(text: &str, limit: usize) -> String {
    bounded_text_with_flag(text, limit).0
}

fn bounded_text_with_flag(text: &str, limit: usize) -> (String, bool) {
    let mut output = String::new();
    let mut count = 0;
    let mut pending_space = false;
    let mut truncated = false;
    for character in text.chars() {
        if character.is_control() || character.is_whitespace() {
            pending_space |= !output.is_empty();
            continue;
        }
        if pending_space {
            if count >= limit {
                truncated = true;
                break;
            }
            output.push(' ');
            count += 1;
            pending_space = false;
        }
        if count >= limit {
            truncated = true;
            break;
        }
        output.push(character);
        count += 1;
    }
    if truncated {
        if count == limit && !output.is_empty() {
            output.pop();
        }
        output.push('…');
    }
    (output, truncated)
}

fn truncate_value(value: &str, limit: usize) -> (String, bool) {
    let mut characters = value.chars();
    let truncated: String = characters.by_ref().take(limit).collect();
    let was_truncated = characters.next().is_some();
    if was_truncated {
        let mut truncated: String = truncated.chars().take(limit.saturating_sub(1)).collect();
        truncated.push('…');
        (truncated, true)
    } else {
        (truncated, false)
    }
}

fn bounded_path(path: &str) -> (Option<String>, bool) {
    if !is_safe_plan_path(path) {
        (None, true)
    } else {
        (Some(path.to_owned()), false)
    }
}

fn related_test_path(test: &str, source: &str) -> bool {
    let source_stem = Path::new(source)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    let test_stem = Path::new(test)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    !source_stem.is_empty() && (test_stem == source_stem || test_stem.contains(source_stem))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::architecture::{ArchitectureMap, ArchitectureSummary};
    use crate::analysis::dependencies::DependencyGraph;
    use crate::analysis::import_resolution::ImportResolutionAnalysis;
    use crate::analysis::module_index::ModuleIndex;
    use crate::analysis::structural::{
        ImportKind, ImportResolution, LanguageImportDetails, LanguageRelationshipDetails,
        ParseStatus, RelationshipKind, SourceRange, StructuralId, StructuralImport,
        StructuralRelationship,
    };
    use crate::analysis::symbols::{Symbol, SymbolAnalysis};
    use crate::analysis::test_gaps::{TestGap, TestGapAnalysis};
    use crate::application::{DiscoveryReport, RepositoryAnalysis};
    use crate::discovery::{CodeMatch, ContributionOpportunity, OpportunityRanking};
    use crate::discovery::{
        StructuralEvidence, StructuralEvidenceBasis, StructuralEvidenceBasisKind,
    };
    use crate::github::{GitHubIssue, GitHubRepository};
    use crate::inspection::RepositoryInfo;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fixture(empty_body: bool, matches: Vec<CodeMatch>) -> (PathBuf, DiscoveryReport) {
        static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);
        let fixture_id = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "hecate-plan-test-{}-{fixture_id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(
            root.join("README.md"),
            "Cache refresh behavior and repository usage.",
        )
        .unwrap();
        fs::write(
            root.join("docs/cache.md"),
            "Cache refresh behavior should expire stale entries.",
        )
        .unwrap();
        let issue = GitHubIssue {
            number: 42,
            title: "refresh_cache expiration".into(),
            body: if empty_body {
                String::new()
            } else {
                "Cache refresh should expire stale entries.".into()
            },
            labels: vec!["bug".into()],
            url: "https://github.com/acme/project/issues/42".into(),
            comments: 2,
            created_at: "today".into(),
            updated_at: "today".into(),
        };
        let repository = GitHubRepository {
            id: None,
            owner: "acme".into(),
            name: "project".into(),
            default_branch: "main".into(),
            commit: "abc".into(),
            url: "https://github.com/acme/project".into(),
        };
        let ranking = OpportunityRanking {
            relevance: 90,
            impact: 72,
            confidence: 85,
            effort: 25,
            risk: 35,
            score: 80,
            rationale: vec![],
        };
        let analysis = RepositoryAnalysis {
            repository: RepositoryInfo {
                root: root.clone(),
                is_git_repository: true,
                entries: vec![],
                project_markers: vec!["Cargo.toml".into()],
                source_files: vec!["src/cache.rs".into(), "tests/cache_test.rs".into()],
                language_counts: vec![],
                inventory: crate::inspection::RepositoryInventory::default(),
            },
            module_index: ModuleIndex::default(),
            dependency_graph: DependencyGraph {
                dependencies: vec![],
                unresolved_modules: vec![],
                parse_errors: vec![],
            },
            symbols: SymbolAnalysis {
                symbols: vec![],
                diagnostics: vec![],
            },
            test_gaps: TestGapAnalysis::default(),
            imports: ImportResolutionAnalysis::default(),
            architecture: ArchitectureMap {
                files: vec![],
                summary: ArchitectureSummary::default(),
                diagnostics: vec![],
            },
            findings: vec![],
            structural: crate::analysis::structural::StructuralAnalysis::default(),
        };
        let opportunity = ContributionOpportunity {
            issue: issue.clone(),
            matches,
            ranking,
            structural_evidence: Vec::new(),
            structural_evidence_truncated: false,
        };
        let report = DiscoveryReport {
            github_repository: repository,
            coverage: crate::analysis::evidence_reporting::build_evidence_coverage(
                &analysis.structural_index(),
            )
            .into(),
            analysis,
            issues: vec![issue],
            opportunities: vec![opportunity],
        };
        (root, report)
    }

    fn structural_evidence(
        language: crate::analysis::analyzer::LanguageId,
        path: &str,
        declaration: Option<&str>,
        assessment: StructuralEvidenceAssessment,
        parse_status: Option<ParseStatus>,
        basis: StructuralEvidenceBasisKind,
    ) -> StructuralEvidence {
        StructuralEvidence {
            language: Some(language),
            file: Some(path.into()),
            declaration_id: declaration.map(|id| StructuralId(id.into())),
            symbol_id: declaration.map(|id| StructuralId(format!("symbol:{id}"))),
            source_range: Some(SourceRange::from_lines(4, 9).unwrap()),
            parse_status,
            basis: vec![StructuralEvidenceBasis {
                kind: basis,
                detail: match basis {
                    StructuralEvidenceBasisKind::ExactPathReference => path.into(),
                    StructuralEvidenceBasisKind::ExactIdentifierReference => {
                        declaration.unwrap_or("refresh_cache").into()
                    }
                    StructuralEvidenceBasisKind::FileNameTokenOverlap => "cache".into(),
                    StructuralEvidenceBasisKind::ExplicitImport => "cache_module".into(),
                    StructuralEvidenceBasisKind::ExplicitRelationship => "import_target".into(),
                },
            }],
            assessment,
            ambiguous_candidates: Vec::new(),
            explicit_import: None,
            explicit_relationship: None,
        }
    }

    fn cache_match_fixture() -> (PathBuf, DiscoveryReport) {
        fixture(
            false,
            vec![CodeMatch {
                file: "src/cache.rs".into(),
                symbol: Some("refresh_cache".into()),
                line: Some(12),
                relevance: 90,
                evidence: vec!["Issue title names the symbol.".into()],
            }],
        )
    }

    #[test]
    fn validation_commands_follow_retained_root_markers_without_copying_scripts() {
        let (root, _) = fixture(true, vec![]);
        let generate = || crate::intelligence::plan::tests::discovery_at(&root, "production");
        let empty = generate();
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test":"untrusted-script"}}"#,
        )
        .unwrap();
        fs::write(root.join("pyproject.toml"), "[project]\n").unwrap();
        let scripts = generate();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        fs::write(root.join("go.mod"), "module example.org/check\n").unwrap();
        let mixed = generate();
        // Planning the earlier snapshots must not pick up later manifests.
        for (report, has_scripts) in [(&empty, false), (&scripts, true)] {
            let plan = plan_discovered_issue(report, 1).unwrap();
            assert!(plan.validation_commands.is_empty());
            let checks = plan.test_recommendations.join(" ");
            assert!(checks.contains("No standard command suggested"));
            assert_eq!(checks.contains("package.json"), has_scripts);
            assert_eq!(checks.contains("Python project"), has_scripts);
            assert!(!checks.contains("untrusted-script"));
        }
        let review = crate::intelligence::plan::PlanReview::generate(&mixed, 1).unwrap();
        assert!(review.base().is_some());
        let plan = review.plan();
        assert_eq!(
            plan.validation_commands,
            [
                "cargo fmt --check",
                "cargo check",
                "cargo test",
                "go test ./..."
            ]
        );
        let checks = plan.test_recommendations.join(" ");
        assert!(checks.contains("Cargo.toml") && checks.contains("go.mod"));
        assert!(checks.contains("were not run") && !checks.contains("untrusted-script"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rust_test_context_is_a_lead_even_when_the_function_is_a_helper() {
        let (root, _) = fixture(true, vec![]);
        fs::create_dir(root.join("src")).unwrap();
        fs::write(
            root.join("src/lib.rs"),
            "pub fn refresh_cache() {}\n#[cfg(test)] mod tests {\nfn prepare_cache() {}\n}\n",
        )
        .unwrap();
        let d = crate::intelligence::plan::tests::discovery_at(&root, "src/lib.rs");
        let review = crate::intelligence::plan::PlanReview::generate(&d, 1).unwrap();
        let plan = review.plan();
        assert!(
            d.analysis
                .symbols
                .symbols
                .iter()
                .any(|s| s.is_test && s.name == "prepare_cache")
        );
        let checks = plan.test_recommendations.join(" ");
        assert!(
            checks.contains("Rust test context in src/lib.rs:3")
                && checks.contains("prepare_cache")
        );
        assert!(checks.contains("helper role") && !checks.contains("No specific test"));
        assert!(checks.contains("possible Rust direct-call gap") && checks.contains("indirect"));
        assert!(checks.contains("cases the analyzers may miss"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn structural_test_path_uses_inventory_without_claiming_coverage() {
        let (root, _) = fixture(true, vec![]);
        fs::write(root.join("test_settings.py"), "def refresh_cache(): pass\n").unwrap();
        let mut d = crate::intelligence::plan::tests::discovery_at(&root, "production");
        let plan = plan_discovered_issue(&d, 1).unwrap();
        assert!(plan.locations.is_empty());
        d.analysis.repository.inventory.files.reverse();
        assert_eq!(plan, plan_discovered_issue(&d, 1).unwrap());
        let index = plan
            .change_justifications
            .iter()
            .position(|row| {
                row.path.as_deref() == Some("test_settings.py")
                    && row.support == CandidateSupport::DirectIssueReference
            })
            .unwrap();
        let checks = plan.test_recommendations.join(" ");
        assert!(checks.contains(&format!(
            "Candidate index {index} — inspect test_settings.py (issue reference, test-like path)"
        )));
        assert!(checks.contains("only if you find assertions"));
        assert!(!checks.contains("Rust test context"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn test_path_conventions_produce_test_leads() {
        let (root, mut report) = cache_match_fixture();
        for &path in crate::inspection::TEST_PATHS {
            report.analysis.repository.source_files = vec![path.into(), "src/cache_prod.rs".into()];
            let plan = plan_discovered_issue(&report, 42).unwrap();
            let tests: Vec<_> = plan
                .change_justifications
                .iter()
                .filter(|r| r.roles.contains(&ChangeCandidateRole::TestPathCandidate))
                .filter_map(|r| r.path.as_deref())
                .collect();
            assert_eq!(tests, [path]);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn validation_limits_escaped_paths_without_changing_candidate_indices() {
        let (root, mut report) = cache_match_fixture();
        report.analysis.repository.source_files = (0..5)
            .map(|i| format!("tests/cache_\u{202e}{}_{i}.rs", "x".repeat(100)))
            .collect();
        let plan = plan_discovered_issue(&report, 42).unwrap();
        assert_eq!(plan, plan_discovered_issue(&report, 42).unwrap());
        let checks = plan.test_recommendations.join(" ");
        assert!(!checks.contains('\u{202e}') && checks.contains(r"\u{202e}"));
        assert!(!checks.contains(&"x".repeat(73)));
        assert!(checks.contains("2 additional test-path candidates"));
        let mut seen = 0;
        for (index, row) in plan.change_justifications.iter().enumerate() {
            if row.roles.contains(&ChangeCandidateRole::TestPathCandidate) {
                let path = row.path.as_deref().unwrap();
                assert!(path.contains('\u{202e}'));
                assert_eq!(
                    checks.contains(&format!(
                        "Candidate index {index} — inspect {}",
                        candidate_field(path)
                    )),
                    seen < 3
                );
                seen += 1;
            }
        }
        assert_eq!(seen, 5);
        assert!(!plan.change_justifications_truncated);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn documentation_candidates_rank_content_before_path_cutoff() {
        let (root, _) = fixture(false, vec![]);
        for i in 0..MAX_DOCUMENTS * 4 {
            fs::write(root.join(format!("docs/{i:02}.md")), "refresh").unwrap();
        }
        fs::write(root.join("docs/z.md"), "refresh timeout expiration").unwrap();
        let selected = relevant_documents(&root, "refresh timeout expiration", "");
        fs::remove_dir_all(root).unwrap();
        assert_eq!(selected.len(), MAX_DOCUMENTS);
        assert_eq!(selected[0].path, "docs/z.md");
    }

    #[test]
    fn documentation_candidates_are_ordered_before_the_cutoff() {
        let (root, _) = fixture(false, vec![]);
        for i in (0..MAX_DOCUMENTS * 4).rev() {
            fs::write(root.join(format!("docs/{i:02}.md")), "deterministic").unwrap();
        }
        let expected: Vec<_> = (0..MAX_DOCUMENTS)
            .map(|i| format!("docs/{i:02}.md"))
            .collect();
        for _ in 0..2 {
            let selected = relevant_documents(&root, "deterministic", "");
            assert_eq!(
                selected.iter().map(|d| d.path.clone()).collect::<Vec<_>>(),
                expected
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plans_selected_issue_with_documentation_tests_and_uncertainty() {
        let (root, mut report) = cache_match_fixture();
        report
            .analysis
            .module_index
            .modules
            .push(crate::analysis::module_index::ModuleRecord {
                crate_root: "src/lib.rs".into(),
                module_path: vec!["cache".into()],
                file: "src/cache.rs".into(),
            });
        report.analysis.test_gaps.gaps.push(TestGap {
            symbol: Symbol {
                name: "refresh_cache".into(),
                kind: "function".into(),
                file: "src/cache.rs".into(),
                start_line: 12,
                end_line: 18,
                scope: vec![],
                visibility: Some("pub".into()),
                is_test: false,
            },
            explanation: "No direct test call was detected.".into(),
        });
        let plan = plan_discovered_issue(&report, 42).unwrap();
        assert_eq!(plan.issue_number, 42);
        assert_eq!(plan.locations[0].symbol.as_deref(), Some("refresh_cache"));
        assert!(
            plan.documents
                .iter()
                .any(|document| document.path == "docs/cache.md")
        );
        let checks = plan.test_recommendations.join(" ");
        assert!(
            checks.contains("tests/cache_test.rs (filename overlap with src/cache.rs)")
                && checks.contains("only if")
        );
        assert!(checks.contains("possible Rust direct-call gap for refresh_cache at line 12"));
        assert!(checks.contains("indirect or integration coverage"));
        assert!(
            plan.locations[0]
                .relationships
                .iter()
                .any(|relationship| relationship.contains("module `cache`"))
        );
        assert!(
            plan.locations[0]
                .test_gaps
                .iter()
                .any(|signal| signal.contains("direct test call"))
        );
        assert!(
            plan.risks_and_assumptions
                .iter()
                .any(|risk| risk.contains("heuristic"))
        );
        assert!(
            plan.unresolved_questions
                .iter()
                .any(|question| question.contains("observable result"))
        );
        assert!(plan.change_justifications.iter().any(|candidate| {
            candidate
                .evidence
                .iter()
                .any(|evidence| matches!(evidence,
                    ChangeEvidence::RustTestGapSignal { symbol, line: 12, .. }
                    if symbol == "refresh_cache" && candidate.path.as_deref() == Some("src/cache.rs")
                ))
        }));
        assert!(plan.change_justifications.iter().any(|candidate| {
            candidate
                .roles
                .contains(&ChangeCandidateRole::TestPathCandidate)
                && candidate.support == CandidateSupport::Heuristic
                && matches!(candidate.evidence.as_slice(),
                    [ChangeEvidence::TestPathHeuristic { test_path, related_source_path }]
                    if test_path == "tests/cache_test.rs" && related_source_path == "src/cache.rs"
                )
                && candidate
                    .uncertainties
                    .contains(&PlanUncertainty::TestRelevanceUnverified)
        }));
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("refresh_cache") && s.contains("indirect coverage"))
        );
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("tests/cache_test.rs") && s.contains("coverage unverified"))
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn strong_legacy_match_with_incomplete_test_analysis_stays_heuristic() {
        let (root, mut report) = cache_match_fixture();
        report.analysis.repository.source_files[1] = "tests/unrelated.rs".into();
        report
            .analysis
            .test_gaps
            .diagnostics
            .push(crate::analysis::test_gaps::TestGapDiagnostic {
                file: "tests/unrelated.rs".into(),
                message: "Test calls skipped after parse failure.".into(),
            });
        let plan = plan_discovered_issue(&report, 42).unwrap();
        let [row] = plan.change_justifications.as_slice() else {
            panic!("expected only the legacy candidate");
        };
        assert_eq!(plan.locations.len(), 1);
        assert_eq!(row.path.as_ref(), Some(&plan.locations[0].file));
        assert_eq!(row.roles, [ChangeCandidateRole::DiscoveryMatch]);
        assert_eq!(row.support, CandidateSupport::Heuristic);
        assert!(
            row.uncertainties
                .contains(&PlanUncertainty::CausalityUnverified)
        );
        assert!(matches!(
            row.evidence.as_slice(),
            [ChangeEvidence::DiscoveryMatch {
                legacy_relevance: 90,
                ..
            }]
        ));
        assert!(plan.locations[0].test_gaps.is_empty());
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("src/cache.rs") && s.contains("heuristic discovery match"))
        );
        assert!(!plan.steps.iter().any(|s| s.contains("issue names")));
        // The diagnostic is currently exposed only in the validation narrative.
        assert!(
            plan.test_recommendations
                .iter()
                .any(|s| s.contains("diagnostics"))
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn candidate_steps_preserve_map_order_and_legacy_locations_with_inventory_only_evidence() {
        let (root, mut report) = cache_match_fixture();
        let legacy = plan_discovered_issue(&report, 42).unwrap();
        report.opportunities[0]
            .structural_evidence
            .push(structural_evidence(
                LanguageId::Python,
                "pkg/cache.py",
                None,
                StructuralEvidenceAssessment::InventoryOnly,
                None,
                StructuralEvidenceBasisKind::FileNameTokenOverlap,
            ));
        let (expected, _) = build_change_justifications(
            &report.opportunities[0],
            &report.analysis,
            &["tests/cache_test.rs".into()],
        );
        let plan = plan_discovered_issue(&report, 42).unwrap();
        assert_eq!(plan.locations, legacy.locations);
        assert_eq!(plan.change_justifications, expected);
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("cannot yet establish") && s.contains("supporting context"))
        );
        let steps: Vec<_> = plan
            .steps
            .iter()
            .filter(|s| s.starts_with("Candidate "))
            .collect();
        assert_eq!(steps.len(), expected.len());
        for (row, step) in expected.iter().zip(steps) {
            assert!(step.contains(row.path.as_ref().unwrap()));
            assert_eq!(row.support, CandidateSupport::Heuristic);
            assert!(!step.contains("issue names"));
            if row.uncertainties.contains(&PlanUncertainty::InventoryOnly) {
                assert!(step.contains("inventory only") && step.contains("filename overlap"));
            }
        }
        assert!(
            expected
                .iter()
                .any(|row| row.uncertainties.contains(&PlanUncertainty::InventoryOnly))
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn candidate_fields_bound_escaped_unicode_before_display() {
        let exact = "界".repeat(72);
        assert_eq!(candidate_field(&exact), exact);
        assert_eq!(
            candidate_field(&format!("{exact}x")),
            format!("{}…", "界".repeat(71))
        );
        let escapes = "\x1b".repeat(18);
        assert_eq!(candidate_field(&escapes), "\\x1b".repeat(18));
        let hostile = format!("{escapes}\n\u{202e}");
        let shown = candidate_field(&hostile);
        assert_eq!(shown.chars().count(), 72);
        assert_eq!(shown, candidate_field(&hostile));
        assert!(shown.ends_with('…'));
        assert!(!shown.chars().any(char::is_control));
    }

    #[test]
    fn matching_abbreviated_paths_keep_their_original_indices() {
        let (root, mut report) = fixture(false, vec![]);
        let prefix = format!("src/{}", "x".repeat(80));
        for suffix in ["b.py", "a.py"] {
            report.opportunities[0]
                .structural_evidence
                .push(structural_evidence(
                    LanguageId::Python,
                    &format!("{prefix}{suffix}"),
                    None,
                    StructuralEvidenceAssessment::ExactReference,
                    Some(ParseStatus::Complete),
                    StructuralEvidenceBasisKind::ExactPathReference,
                ));
        }
        let plan = plan_discovered_issue(&report, 42).unwrap();
        let [a, b] = plan.change_justifications.as_slice() else {
            panic!("expected two paths")
        };
        assert_ne!(a.path, b.path);
        let display = candidate_field(a.path.as_ref().unwrap());
        assert_eq!(display, candidate_field(b.path.as_ref().unwrap()));
        assert_eq!(display.chars().count(), 72);
        for (index, row) in plan.change_justifications.iter().enumerate() {
            assert!(row.evidence.contains(&ChangeEvidence::IssueReference {
                reference: IssueReferenceKind::ExactPath,
                detail: row.path.clone().unwrap(),
            }));
            assert!(
                plan.steps
                    .iter()
                    .any(|s| s.starts_with(&format!("Candidate index {index} — {display}")))
            );
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ambiguous_steps_keep_distinct_positions_and_bound_hostile_fields() {
        let (root, mut report) = fixture(false, vec![]);
        let name = format!("refresh_cache\n\x1b[2J\u{202e}{}", "x".repeat(300));
        let ids: Vec<_> = (0..=MAX_CANDIDATE_STEPS)
            .map(|i| StructuralId(format!("decl:{i}")))
            .collect();
        for (i, id) in ids.iter().enumerate().rev() {
            let mut entry = structural_evidence(
                LanguageId::Rust,
                "src/cache.rs",
                Some(&id.0),
                StructuralEvidenceAssessment::Ambiguous,
                Some(ParseStatus::Complete),
                StructuralEvidenceBasisKind::ExactIdentifierReference,
            );
            entry.basis[0].detail = name.clone();
            entry.ambiguous_candidates = ids.clone();
            entry.source_range = Some(SourceRange::from_lines(i + 1, i + 1).unwrap());
            report.opportunities[0].structural_evidence.push(entry);
        }
        let (expected, reasons) =
            build_change_justifications(&report.opportunities[0], &report.analysis, &[]);
        let plan = plan_discovered_issue(&report, 42).unwrap();
        assert_eq!(plan.change_justifications, expected);
        assert!(reasons.is_empty());
        assert_eq!(
            plan.change_justifications_truncation_reasons.as_ref(),
            Some(&reasons)
        );
        for (i, row) in plan.change_justifications.iter().enumerate() {
            assert_eq!(row.declaration_id.as_ref(), Some(&ids[i].0));
            assert_eq!(row.source_range.as_ref().unwrap().start_line, i + 1);
            assert!(
                row.uncertainties
                    .contains(&PlanUncertainty::AmbiguousCandidates)
            );
            assert!(!row.evidence_truncated);
            assert!(row.evidence.iter().any(|e| matches!(e,
                ChangeEvidence::Structural { ambiguous_candidates, .. }
                if ambiguous_candidates.contains(&ids[MAX_CANDIDATE_STEPS].0)
            )));
        }
        assert!(plan.locations.is_empty());
        assert!(!plan.change_justifications_truncated);
        assert_eq!(plan.change_justifications.len(), ids.len());
        let mut steps = Vec::new();
        append_candidate_steps(&mut steps, &plan.change_justifications);
        assert_eq!(steps.len(), MAX_CANDIDATE_STEPS + 1);
        assert!(
            plan.steps
                .windows(steps.len())
                .any(|window| window == steps)
        );
        for (index, step) in steps[..MAX_CANDIDATE_STEPS].iter().enumerate() {
            let row = &plan.change_justifications[index];
            assert_eq!(row.declaration_id.as_ref(), Some(&ids[index].0));
            assert!(step.starts_with(&format!("Candidate index {index} — ")));
            assert!(step.contains(&format!("src/cache.rs:{}", index + 1)));
            assert!(step.contains("Ambiguous") && step.contains("Compare"));
            assert!(step.contains("refresh_cache") && step.contains('…'));
            assert!(!step.contains('\u{202e}') && !step.chars().any(char::is_control));
            assert!(step.chars().count() < 350);
        }
        let notice = steps.last().unwrap();
        assert!(
            !plan
                .steps
                .iter()
                .any(|s| s.starts_with("Candidate index 8 "))
        );
        assert_eq!(
            plan.change_justifications[8].declaration_id.as_ref(),
            Some(&ids[8].0)
        );
        assert!(
            notice.contains("does not indicate priority") && notice.contains("omitted ambiguous")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn scope_considers_references_and_ambiguity_only_visible_in_the_full_map() {
        let (root, mut report) = fixture(false, vec![]);
        let opportunity = &mut report.opportunities[0];
        for index in 0..MAX_CANDIDATE_STEPS {
            opportunity.structural_evidence.push(structural_evidence(
                LanguageId::Python,
                &format!("pkg/cache_{index}.py"),
                None,
                StructuralEvidenceAssessment::Heuristic,
                Some(ParseStatus::Complete),
                StructuralEvidenceBasisKind::FileNameTokenOverlap,
            ));
        }
        let ids = [StructuralId("decl:a".into()), StructuralId("decl:b".into())];
        for id in &ids {
            let mut alternative = structural_evidence(
                LanguageId::Python,
                "pkg/worker.py",
                Some(&id.0),
                StructuralEvidenceAssessment::Ambiguous,
                Some(ParseStatus::Complete),
                StructuralEvidenceBasisKind::ExactIdentifierReference,
            );
            alternative.basis[0].detail = "refresh_cache".into();
            alternative.ambiguous_candidates = ids.to_vec();
            opportunity.structural_evidence.push(alternative);
        }
        let plan = plan_discovered_issue(&report, 42).unwrap();
        let (visible, omitted) = plan.change_justifications.split_at(MAX_CANDIDATE_STEPS);
        assert!(
            visible
                .iter()
                .all(|row| row.support == CandidateSupport::Heuristic)
        );
        assert_eq!(omitted.len(), 2);
        let actions = &plan.steps[..PLAN_ACTION_COUNT];
        assert!(actions[1].contains("index 8 —") && actions[1].contains("index 9 —"));
        assert!(!actions[1].contains("index 0 —"));
        for (row, id) in omitted.iter().zip(ids) {
            assert_eq!(row.declaration_id.as_ref(), Some(&id.0));
            assert!(
                row.uncertainties
                    .contains(&PlanUncertainty::AmbiguousCandidates)
            );
        }
        assert!(plan.steps.iter().any(|s| s.contains("Start with the paths")
            && s.contains("Compare responsibilities and uses")));
        assert!(
            plan.steps.iter().any(|s| s.contains("omits 2 of 10")
                && s.contains("omitted rows include issue references"))
        );
        assert!(!plan.change_justifications_truncated);
        assert!(
            !plan
                .risks_and_assumptions
                .iter()
                .any(|s| s.contains("Collection limits"))
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn detailed_title_and_unusable_body_preserve_the_reporters_words() {
        let (root, report) = fixture(true, vec![]);
        let mut issue = report.issues.into_iter().next().unwrap();
        issue.title = "Preserve the selected timezone when saving account settings".into();
        for body in [
            "",
            " \n\t ",
            "\x01\x07\x1b",
            "\u{202e} \u{2066}",
            &"\u{2066}".repeat(701),
        ] {
            issue.body = body.into();
            let d = crate::intelligence::plan::tests::discover_issue(&root, issue.clone());
            let plan = plan_discovered_issue(&d, 42).unwrap();
            assert_eq!(plan.issue_title, issue.title);
            assert!(plan.expected_outcome.contains("Only the issue title"));
            assert!(
                plan.expected_outcome
                    .contains("Confirm the intended behavior and constraints")
            );
            assert!(!plan.expected_outcome.contains("underspecified"));
            assert!(
                !plan
                    .unresolved_questions
                    .iter()
                    .any(|q| q.contains("omitted"))
            );
            assert!(
                plan.unresolved_questions
                    .iter()
                    .any(|q| q.contains("observable result"))
            );
            assert!(
                plan.steps
                    .iter()
                    .any(|s| s.contains("acceptance criteria before editing"))
            );
            assert!(!plan.interpretation.chars().any(char::is_control));
            assert!(plan.interpretation.contains("title"));
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn negative_test_path_retains_both_the_reference_and_filename_heuristic() {
        use crate::intelligence::plan::tests::{assert_no_direct_edit, discover_issue};

        let (root, report) = fixture(true, vec![]);
        fs::create_dir(root.join("src")).unwrap();
        fs::create_dir(root.join("tests")).unwrap();
        fs::write(root.join("src/lib.rs"), "mod cache;\n").unwrap();
        fs::write(root.join("src/cache.rs"), "pub fn load_entry() {}\n").unwrap();
        fs::write(root.join("tests/cache_test.rs"), "#[test] fn loads() {}\n").unwrap();
        let mut issue = report.issues.into_iter().next().unwrap();
        issue.title = "Investigate cache behavior".into();
        let generate = |body: &str| {
            let mut issue = issue.clone();
            issue.body = body.into();
            let d = discover_issue(&root, issue);
            let review = crate::intelligence::plan::PlanReview::generate(&d, 42).unwrap();
            assert!(review.base().is_some());
            review.into_plan()
        };
        let negative = generate("Do not modify src/cache.rs. Do not modify tests/cache_test.rs.");
        let neutral = generate("See src/cache.rs. See tests/cache_test.rs.");
        assert_eq!(
            negative.change_justifications,
            neutral.change_justifications
        );
        assert_eq!(negative.locations, neutral.locations);
        assert_eq!(negative.test_recommendations, neutral.test_recommendations);
        assert_eq!(negative.steps, neutral.steps);
        assert_eq!(negative.validation_commands, neutral.validation_commands);
        assert!(negative.steps[2].contains("If a change is justified"));
        assert!(
            negative
                .test_recommendations
                .iter()
                .any(|s| s.contains("coverage is missing and the issue permits it"))
        );
        assert_eq!(
            negative.interpretation,
            "Reporter description (unverified): Do not modify src/cache.rs. Do not modify tests/cache_test.rs."
        );
        for path in ["src/cache.rs", "tests/cache_test.rs"] {
            let instruction = format!("Do not modify {path}.");
            assert!(negative.interpretation.contains(&instruction));
            assert!(!neutral.interpretation.contains(&instruction));
            assert_no_direct_edit(&negative, path);
            assert_no_direct_edit(&neutral, path);
            assert!(
                negative
                    .change_justifications
                    .iter()
                    .any(|row| row.path.as_deref() == Some(path)
                        && row.evidence.contains(&ChangeEvidence::IssueReference {
                            reference: IssueReferenceKind::ExactPath,
                            detail: path.into(),
                        }))
            );
        }
        assert!(negative.change_justifications.iter().any(|row| {
            row.roles.contains(&ChangeCandidateRole::TestPathCandidate)
                && row
                    .uncertainties
                    .contains(&PlanUncertainty::TestRelevanceUnverified)
                && row.evidence.contains(&ChangeEvidence::TestPathHeuristic {
                    test_path: "tests/cache_test.rs".into(),
                    related_source_path: "src/cache.rs".into(),
                })
        }));
        let checks = negative.test_recommendations.join(" ");
        assert_eq!(checks.matches("inspect tests/cache_test.rs").count(), 1);
        assert!(
            checks.contains("tests/cache_test.rs (issue reference") && checks.contains("only if")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn independent_identifier_references_are_not_competing_declarations() {
        let (root, report) = fixture(true, vec![]);
        fs::write(root.join("reader.py"), "def load_settings(): pass\n").unwrap();
        fs::write(root.join("writer.py"), "def save_settings(): pass\n").unwrap();
        let mut issue = report.issues.into_iter().next().unwrap();
        issue.title = "Inspect load_settings and save_settings".into();
        let generate = |issue| {
            let d = crate::intelligence::plan::tests::discover_issue(&root, issue);
            let review = crate::intelligence::plan::PlanReview::generate(&d, 42).unwrap();
            assert!(review.base().is_some());
            review.into_plan()
        };
        let title_only = generate(issue.clone());
        issue.body = "Something seems wrong.".into();
        let vague = generate(issue);
        assert!(title_only.locations.is_empty());
        assert_eq!(title_only.locations, vague.locations);
        assert_eq!(
            title_only.change_justifications,
            vague.change_justifications
        );
        let rows = &title_only.change_justifications;
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[0].declaration_id, rows[1].declaration_id);
        for (row, (path, name)) in rows.iter().zip([
            ("reader.py", "load_settings"),
            ("writer.py", "save_settings"),
        ]) {
            assert_eq!(row.path.as_deref(), Some(path));
            assert!(row.declaration_id.is_some());
            assert_eq!(row.support, CandidateSupport::DirectIssueReference);
            assert!(row.evidence.contains(&ChangeEvidence::IssueReference {
                reference: IssueReferenceKind::ExactIdentifier,
                detail: name.into(),
            }));
            assert!(
                !row.uncertainties
                    .contains(&PlanUncertainty::AmbiguousCandidates)
            );
            assert!(row.evidence.iter().any(|e| matches!(e,
                ChangeEvidence::Structural { ambiguous_candidates, .. } if ambiguous_candidates.is_empty())));
        }
        for plan in [&title_only, &vague] {
            assert!(!plan.steps.iter().any(|s| s.contains("Compare")));
            assert!(
                !plan
                    .unresolved_questions
                    .iter()
                    .any(|q| q.contains("competing") || q.contains("Which user-visible path"))
            );
            assert!(
                plan.unresolved_questions
                    .iter()
                    .any(|q| q.contains("Which leads"))
            );
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn same_reference_across_languages_still_requires_comparison() {
        let (root, report) = fixture(true, vec![]);
        fs::write(root.join("reader.py"), "def load_settings(): pass\n").unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "pub fn load_settings() {}\n").unwrap();
        let mut issue = report.issues.into_iter().next().unwrap();
        issue.title = "Trace load_settings".into();
        let d = crate::intelligence::plan::tests::discover_issue(&root, issue);
        let plan = plan_discovered_issue(&d, 42).unwrap();
        let declarations: Vec<_> = plan
            .change_justifications
            .iter()
            .filter(|row| {
                row.declaration_id.is_some()
                    && row.evidence.contains(&ChangeEvidence::IssueReference {
                        reference: IssueReferenceKind::ExactIdentifier,
                        detail: "load_settings".into(),
                    })
            })
            .collect();
        assert_eq!(declarations.len(), 2);
        assert_ne!(declarations[0].language, declarations[1].language);
        assert!(plan.change_justifications.iter().all(|row| {
            !row.uncertainties
                .contains(&PlanUncertainty::AmbiguousCandidates)
        }));
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("Compare responsibilities")
                    && s.contains("cannot yet establish"))
        );
        assert!(
            plan.unresolved_questions
                .iter()
                .any(|q| q.contains("competing"))
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn broad_issue_retains_disconnected_references_without_inventing_a_relationship() {
        let (root, report) = fixture(false, vec![]);
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/billing.py"), "def invoice(): pass\n").unwrap();
        fs::write(root.join("src/theme.py"), "def palette(): pass\n").unwrap();
        let mut issue = report.issues.into_iter().next().unwrap();
        issue.title = "Improve the user experience".into();
        issue.body = "Review src/billing.py and src/theme.py throughout the project.".into();
        let d = crate::intelligence::plan::tests::discover_issue(&root, issue);
        let review = crate::intelligence::plan::PlanReview::generate(&d, 42).unwrap();
        let plan = review.plan();
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("Verify how each relates"))
        );
        assert!(
            !plan
                .steps
                .iter()
                .any(|s| s.contains("reported behavior involves this connection"))
        );
        let (expected, reasons) =
            build_change_justifications(&d.opportunities[0], &d.analysis, &[]);
        assert_eq!(plan.change_justifications, expected);
        assert!(reasons.is_empty());
        for path in ["src/billing.py", "src/theme.py"] {
            assert!(expected.iter().any(|row| {
                row.path.as_deref() == Some(path)
                    && row.support == CandidateSupport::DirectIssueReference
                    && row.evidence.contains(&ChangeEvidence::IssueReference {
                        reference: IssueReferenceKind::ExactPath,
                        detail: path.into(),
                    })
                    && row
                        .uncertainties
                        .contains(&PlanUncertainty::CausalityUnverified)
            }));
        }
        assert!(
            !expected
                .iter()
                .flat_map(|row| &row.evidence)
                .any(|e| matches!(
                    e,
                    ChangeEvidence::ExplicitImport { .. }
                        | ChangeEvidence::ExplicitRelationship { .. }
                ))
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unsupported_repository_language_qualifies_coverage_only_when_present() {
        let (root, _) = fixture(false, vec![]);
        let plan = || {
            let report = crate::intelligence::plan::tests::discovery_at(&root, "production");
            plan_discovered_issue(&report, 1).unwrap()
        };
        let before = plan();
        fs::write(root.join("unrelated.go"), "package unrelated\n").unwrap();
        let after = plan();
        assert!(
            after
                .test_recommendations
                .join(" ")
                .contains("cases the analyzers may miss")
        );
        assert_eq!(before.change_justifications, after.change_justifications);
        assert_eq!(before.steps, after.steps);
        assert!(
            !before
                .risks_and_assumptions
                .iter()
                .any(|s| s.contains("without structural support"))
        );
        assert!(
            after
                .risks_and_assumptions
                .iter()
                .any(|s| s.contains("Repository coverage")
                    && s.contains("without structural support"))
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn python_identifier_binds_without_a_legacy_location() {
        let (root, _) = fixture(false, vec![]);
        fs::write(root.join("worker.py"), "def refresh_cache():\n    pass\n").unwrap();
        let report = crate::intelligence::plan::tests::discovery_at(&root, "production");
        let review = crate::intelligence::plan::PlanReview::generate(&report, 1).unwrap();
        let plan = review.plan();
        assert!(plan.locations.is_empty());
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("identifiers named in the issue")
                    && s.contains("neither cause nor permission to edit"))
        );
        assert!(review.base().unwrap().findings().is_empty());
        let row = plan
            .change_justifications
            .iter()
            .find(|row| {
                row.roles
                    .contains(&ChangeCandidateRole::StructuralDeclaration)
            })
            .unwrap();
        assert_eq!(row.path.as_deref(), Some("worker.py"));
        assert_eq!(row.language, Some(LanguageId::Python));
        assert!(plan.steps.iter().any(|s| s.contains("worker.py")
            && s.contains("refresh_cache")
            && s.contains("issue names this identifier")
            && s.contains("declaration recorded")));
        assert!(!plan.steps.iter().any(|s| s.contains("did not identify")));
        assert!(
            !plan
                .risks_and_assumptions
                .iter()
                .any(|s| s.contains("No source files"))
        );
        assert!(
            !plan
                .test_recommendations
                .iter()
                .any(|s| s.contains("no code location"))
        );
        assert_eq!(row.support, CandidateSupport::DirectIssueReference);
        assert!(row.evidence.iter().any(|item| matches!(item,
            ChangeEvidence::IssueReference { reference: IssueReferenceKind::ExactIdentifier, detail }
                if detail == "refresh_cache"
        )));
        assert!(
            row.uncertainties
                .contains(&PlanUncertainty::CausalityUnverified)
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn merged_python_imports_keep_their_own_resolution() {
        let (root, _) = fixture(false, vec![]);
        fs::create_dir(root.join("pkg")).unwrap();
        fs::write(
            root.join("pkg/worker.py"),
            "import os.path\nfrom .module import thing\n",
        )
        .unwrap();
        let report = crate::intelligence::plan::tests::discovery_at(&root, "pkg/worker.py");
        let plan = plan_discovered_issue(&report, 1).unwrap();
        let (index, row) = plan
            .change_justifications
            .iter()
            .enumerate()
            .find(|(_, row)| {
                row.path.as_deref() == Some("pkg/worker.py")
                    && row
                        .evidence
                        .iter()
                        .filter(|e| matches!(e, ChangeEvidence::ExplicitImport { .. }))
                        .count()
                        == 2
            })
            .unwrap();
        let before = row.evidence.clone();
        let step = candidate_step(row);
        assert!(
            plan.steps
                .contains(&format!("Candidate index {index} — {step}"))
        );
        assert_eq!(step, candidate_step(row));
        for (name, status, description) in [
            (
                "os.path",
                PlanImportResolution::ExternalCandidate,
                "possible external import",
            ),
            (
                "thing",
                PlanImportResolution::Unresolved,
                "unresolved import",
            ),
        ] {
            let spelling = row
                .evidence
                .iter()
                .find_map(|e| match e {
                    ChangeEvidence::ExplicitImport {
                        spelling,
                        resolution,
                        target_path: None,
                        ..
                    } if *resolution == status && spelling.contains(name) => Some(spelling),
                    _ => None,
                })
                .unwrap();
            assert!(
                step.contains(&format!("({spelling} — {description})")),
                "{step}"
            );
        }
        assert!(!step.contains("— resolved import"));
        assert_eq!(row.evidence, before);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn merged_import_summary_bounds_pairs_and_keeps_target_analysis_separate() {
        let (root, mut report) = fixture(false, vec![]);
        for (name, resolution, target) in [
            ("a", ImportResolution::Resolved, Some("src/a.rs")),
            ("b", ImportResolution::Unresolved, None),
            ("c", ImportResolution::ExternalCandidate, None),
            ("d", ImportResolution::Unresolved, None),
        ] {
            let mut source = structural_evidence(
                LanguageId::Rust,
                "src/lib.rs",
                None,
                StructuralEvidenceAssessment::Partial,
                Some(ParseStatus::Complete),
                StructuralEvidenceBasisKind::ExplicitImport,
            );
            source.explicit_import = Some(StructuralImport {
                id: StructuralId(format!("import:{name}")),
                file: "src/lib.rs".into(),
                language: LanguageId::Rust,
                spelling: name.into(),
                kind: ImportKind::Use,
                range: SourceRange::from_lines(1, 1).unwrap(),
                parent_scope: None,
                resolution,
                target_file: target.map(str::to_owned),
                target_symbol: None,
                details: LanguageImportDetails::Rust(
                    crate::analysis::structural::RustImportDetails {
                        crate_root: "src/lib.rs".into(),
                        module_context: vec![],
                        alias: None,
                        is_glob: false,
                        cargo_dependency: None,
                    },
                ),
            });
            report.opportunities[0].structural_evidence.push(source);
        }
        let plan = plan_discovered_issue(&report, 42).unwrap();
        let row = plan
            .change_justifications
            .iter()
            .find(|row| row.path.as_deref() == Some("src/lib.rs"))
            .unwrap();
        let step = candidate_step(row);
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("supporting context") && s.contains("cannot yet establish"))
        );
        assert!(step.contains("Check whether the reported behavior involves this connection"));
        assert!(step.contains("(a — resolved import)"));
        assert!(step.contains("(b — unresolved import)"));
        assert!(
            !step.contains("(b — resolved import)") && !step.contains("(a — unresolved import)")
        );
        assert!(
            step.contains("additional import records in map: 2, unresolved: 1")
                && !step.contains("possible external import")
        );
        assert!(step.contains("limited structural analysis") && !step.contains("partial parse"));
        assert_eq!(
            row.evidence
                .iter()
                .filter(|e| matches!(e, ChangeEvidence::ExplicitImport { .. }))
                .count(),
            4
        );
        assert!(row.evidence.iter().any(|e| {
            matches!(e, ChangeEvidence::ExplicitImport {
                spelling, target_path: Some(path), ..
            } if spelling == "a" && path == "src/a.rs")
        }));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unresolved_relationship_keeps_only_its_source() {
        let (root, mut report) = fixture(false, vec![]);
        let mut source = structural_evidence(
            LanguageId::Python,
            "pkg/cache.py",
            None,
            StructuralEvidenceAssessment::Partial,
            Some(ParseStatus::Partial),
            StructuralEvidenceBasisKind::ExplicitRelationship,
        );
        source.explicit_relationship = Some(StructuralRelationship {
            source: StructuralId("import:unknown".into()),
            target: None,
            target_candidates: vec![],
            target_path: None,
            kind: RelationshipKind::ImportTarget,
            details: LanguageRelationshipDetails::PythonImport,
        });
        report.opportunities[0].structural_evidence.push(source);
        let plan = plan_discovered_issue(&report, 42).unwrap();
        let [row] = plan.change_justifications.as_slice() else {
            panic!("unresolved import must retain only its source");
        };
        assert!(
            plan.test_recommendations
                .join(" ")
                .contains("Trace unresolved relationships")
        );
        assert!(plan.locations.is_empty());
        assert_eq!(row.path.as_deref(), Some("pkg/cache.py"));
        assert_eq!(row.roles, [ChangeCandidateRole::StructuralFile]);
        assert_eq!(row.support, CandidateSupport::ExplicitRelationshipContext);
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("supporting context") && s.contains("cannot yet establish"))
        );
        assert!(row.uncertainties.contains(&PlanUncertainty::PartialParse));
        assert!(row.relationship_target_id.is_none());
        // Without a source parse witness, a partial target cannot explain the source limitation.
        let mut incomplete = row.clone();
        incomplete
            .evidence
            .retain(|e| !matches!(e, ChangeEvidence::Structural { .. }));
        let [
            ChangeEvidence::ExplicitRelationship {
                target_analysis, ..
            },
        ] = incomplete.evidence.as_mut_slice()
        else {
            panic!("expected one relationship");
        };
        *target_analysis = PlanTargetAnalysis::Known {
            parse_status: PlanParseStatus::Partial,
            capability: PlanCapabilityStatus::Supported,
        };
        let step = candidate_step(&incomplete);
        assert!(step.contains("precise cause unavailable") && !step.contains("partial parse"));
        assert!(plan.steps.iter().any(|s| s.contains("pkg/cache.py")
            && s.contains("target unresolved")
            && s.contains("partial parse")));
        assert!(row.evidence.iter().any(|item| matches!(item,
            ChangeEvidence::ExplicitRelationship {
                resolution: PlanRelationshipResolution::Unresolved,
                target_id: None, target_path: None, target_declaration_id: None,
                target_candidates, target_analysis: PlanTargetAnalysis::Unknown, ..
            } if target_candidates.is_empty()
        )));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn change_map_keeps_mixed_language_and_parse_relationship_evidence_distinct() {
        let (root, mut report) = fixture(
            true,
            vec![CodeMatch {
                file: "src/cache.rs".into(),
                symbol: Some("refresh_cache".into()),
                line: Some(4),
                relevance: 90,
                evidence: vec!["Issue text names the Rust symbol.".into()],
            }],
        );
        let rust_id = StructuralId("rust:refresh_cache".into());
        let mut rust = structural_evidence(
            crate::analysis::analyzer::LanguageId::Rust,
            "src/cache.rs",
            Some("rust:refresh_cache"),
            StructuralEvidenceAssessment::ExactReference,
            Some(ParseStatus::Complete),
            StructuralEvidenceBasisKind::ExactPathReference,
        );
        let candidate_a = StructuralId("candidate:a".into());
        let candidate_b = StructuralId("candidate:b".into());
        rust.explicit_relationship = Some(StructuralRelationship {
            source: rust_id.clone(),
            target: None,
            target_candidates: vec![candidate_a.clone(), candidate_b.clone()],
            target_path: None,
            kind: RelationshipKind::ImportTarget,
            details: LanguageRelationshipDetails::RustImport,
        });
        report.opportunities[0].structural_evidence.push(rust);

        let mut python = structural_evidence(
            crate::analysis::analyzer::LanguageId::Python,
            "pkg/cache.py",
            Some("python:refresh_cache"),
            StructuralEvidenceAssessment::Partial,
            Some(ParseStatus::Partial),
            StructuralEvidenceBasisKind::ExactIdentifierReference,
        );
        python.explicit_import = Some(StructuralImport {
            id: StructuralId("import:pkg/cache.py".into()),
            file: "pkg/cache.py".into(),
            language: crate::analysis::analyzer::LanguageId::Python,
            spelling: "cache_module".into(),
            kind: ImportKind::Import,
            range: SourceRange::from_lines(1, 1).unwrap(),
            parent_scope: None,
            resolution: ImportResolution::Unresolved,
            target_file: None,
            target_symbol: None,
            details: LanguageImportDetails::Python(Default::default()),
        });
        report.opportunities[0].structural_evidence.push(python);

        report.opportunities[0]
            .structural_evidence
            .push(structural_evidence(
                crate::analysis::analyzer::LanguageId::JavaScript,
                "web/cache.js",
                Some("js:refresh_cache"),
                StructuralEvidenceAssessment::Heuristic,
                Some(ParseStatus::Complete),
                StructuralEvidenceBasisKind::FileNameTokenOverlap,
            ));
        let mut go = structural_evidence(
            crate::analysis::analyzer::LanguageId::Go,
            "src/legacy.go",
            None,
            StructuralEvidenceAssessment::Unsupported,
            None,
            StructuralEvidenceBasisKind::ExactPathReference,
        );
        go.basis.clear();
        report.opportunities[0].structural_evidence.push(go);
        report.opportunities[0]
            .structural_evidence
            .push(structural_evidence(
                crate::analysis::analyzer::LanguageId::Python,
                "src/parse_failed.py",
                None,
                StructuralEvidenceAssessment::ParseFailed,
                Some(ParseStatus::Failed),
                StructuralEvidenceBasisKind::ExactPathReference,
            ));
        report.opportunities[0]
            .structural_evidence
            .push(structural_evidence(
                crate::analysis::analyzer::LanguageId::JavaScript,
                "src/not_parsed.js",
                None,
                StructuralEvidenceAssessment::NotParsed,
                Some(ParseStatus::NotParsed),
                StructuralEvidenceBasisKind::ExactPathReference,
            ));
        report.opportunities[0]
            .structural_evidence
            .push(structural_evidence(
                crate::analysis::analyzer::LanguageId::Python,
                "inventory/only.py",
                None,
                StructuralEvidenceAssessment::InventoryOnly,
                None,
                StructuralEvidenceBasisKind::FileNameTokenOverlap,
            ));

        let plan = plan_discovered_issue(&report, 42).unwrap();
        let legacy_match = plan
            .change_justifications
            .iter()
            .find(|candidate| {
                candidate.path.as_deref() == Some("src/cache.rs")
                    && candidate
                        .roles
                        .contains(&ChangeCandidateRole::DiscoveryMatch)
            })
            .unwrap();
        assert_eq!(legacy_match.symbol_id, None);
        assert_eq!(legacy_match.symbol_name.as_deref(), Some("refresh_cache"));
        let structural_candidate = plan
            .change_justifications
            .iter()
            .find(|candidate| candidate.declaration_id.as_deref() == Some("rust:refresh_cache"))
            .unwrap();
        assert_eq!(structural_candidate.language, Some(LanguageId::Rust));
        assert_eq!(structural_candidate.path.as_deref(), Some("src/cache.rs"));
        assert_eq!(
            structural_candidate.symbol_id.as_deref(),
            Some("symbol:rust:refresh_cache")
        );
        let find = |language, path: &str| {
            plan.change_justifications
                .iter()
                .find(|candidate| {
                    candidate.language == Some(language) && candidate.path.as_deref() == Some(path)
                })
                .unwrap()
        };
        assert!(plan.change_justifications.iter().any(|candidate| {
            candidate.language == Some(crate::analysis::analyzer::LanguageId::Rust)
                && candidate.path.as_deref() == Some("src/cache.rs")
                && candidate.support == CandidateSupport::DirectIssueReference
        }));
        assert!(plan.change_justifications.iter().any(|candidate| {
            candidate.path.as_deref() == Some("src/cache.rs") && candidate.source_range.is_some()
        }));
        let python_candidate = find(
            crate::analysis::analyzer::LanguageId::Python,
            "pkg/cache.py",
        );
        let import_step = candidate_step(python_candidate);
        assert!(import_step.contains("cache_module") && import_step.contains("unresolved import"));
        assert!(
            python_candidate
                .uncertainties
                .contains(&PlanUncertainty::PartialParse)
        );
        assert!(plan.change_justifications.iter().any(|candidate| {
            candidate.path.as_deref() == Some("pkg/cache.py")
                && candidate.evidence.iter().any(|evidence| {
                    matches!(
                        evidence,
                        ChangeEvidence::ExplicitImport {
                            resolution: PlanImportResolution::Unresolved,
                            target_path: None,
                            ..
                        }
                    )
                })
        }));
        let js_candidate = find(
            crate::analysis::analyzer::LanguageId::JavaScript,
            "web/cache.js",
        );
        assert_eq!(js_candidate.support, CandidateSupport::Heuristic);
        assert!(
            js_candidate
                .uncertainties
                .contains(&PlanUncertainty::StructuralCapabilityPartial)
        );
        let go_candidate = find(crate::analysis::analyzer::LanguageId::Go, "src/legacy.go");
        assert!(candidate_step(go_candidate).contains("unsupported language"));
        let failed = candidate_step(find(LanguageId::Python, "src/parse_failed.py"));
        assert!(failed.contains("parse failed") && !failed.contains("partial parse"));
        let skipped = candidate_step(find(LanguageId::JavaScript, "src/not_parsed.js"));
        assert!(skipped.contains("not parsed") && !skipped.contains("parse failed"));
        assert_eq!(go_candidate.support, CandidateSupport::Insufficient);
        assert!(
            go_candidate
                .uncertainties
                .contains(&PlanUncertainty::UnsupportedLanguage)
        );
        assert!(
            go_candidate
                .uncertainties
                .contains(&PlanUncertainty::NoIssueLinkEvidence)
        );
        let ambiguous_targets: Vec<_> = plan
            .change_justifications
            .iter()
            .filter(|candidate| {
                candidate.path.is_none()
                    && candidate.support == CandidateSupport::ExplicitRelationshipContext
                    && candidate
                        .uncertainties
                        .contains(&PlanUncertainty::AmbiguousCandidates)
            })
            .collect();
        assert_eq!(ambiguous_targets.len(), 2);
        let target_ids: BTreeSet<_> = ambiguous_targets
            .iter()
            .map(|candidate| candidate.relationship_target_id.as_deref().unwrap())
            .collect();
        assert_eq!(
            target_ids,
            [candidate_a.0.as_str(), candidate_b.0.as_str()].into()
        );
        assert!(
            ambiguous_targets
                .iter()
                .all(|candidate| candidate.declaration_id.is_none())
        );
        let ambiguous_relation = ambiguous_targets[0]
            .evidence
            .iter()
            .find_map(|evidence| match evidence {
                ChangeEvidence::ExplicitRelationship {
                    resolution,
                    target_candidates,
                    ..
                } => Some((*resolution, target_candidates)),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            ambiguous_relation.0,
            PlanRelationshipResolution::AmbiguousCandidates
        );
        assert_eq!(
            ambiguous_relation
                .1
                .iter()
                .cloned()
                .collect::<BTreeSet<_>>(),
            [candidate_a.0.clone(), candidate_b.0.clone()].into()
        );
        assert!(plan.change_justifications.iter().any(|candidate| {
            candidate.path.as_deref() == Some("src/parse_failed.py")
                && candidate
                    .uncertainties
                    .contains(&PlanUncertainty::ParseFailed)
        }));
        assert!(plan.change_justifications.iter().any(|candidate| {
            candidate.path.as_deref() == Some("src/not_parsed.js")
                && candidate
                    .uncertainties
                    .contains(&PlanUncertainty::NotParsed)
        }));
        assert!(plan.change_justifications.iter().any(|candidate| {
            candidate.path.as_deref() == Some("inventory/only.py")
                && candidate.support == CandidateSupport::Heuristic
                && candidate.declaration_id.is_none()
                && candidate.evidence.iter().any(|item| {
                    matches!(
                        item,
                        ChangeEvidence::Structural {
                            assessment: PlanStructuralAssessment::InventoryOnly,
                            parse_status: None,
                            ..
                        }
                    )
                })
                && candidate
                    .uncertainties
                    .contains(&PlanUncertainty::InventoryOnly)
        }));
        assert!(plan.change_justifications.iter().any(|candidate| {
            candidate
                .uncertainties
                .contains(&PlanUncertainty::IssueTextFieldNotRecorded)
        }));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn relationship_target_identity_and_parse_uncertainty_use_target_records() {
        use crate::analysis::structural::{
            DeclarationForm, LanguageSymbolDetails, SourceUnitKind, StructuralDeclaration,
            StructuralFile, SymbolKind,
        };
        let (root, mut report) = fixture(true, vec![]);
        let language = crate::analysis::analyzer::LanguageId::Python;
        let source_path = "pkg/source.py";
        let target_path = "pkg/target.py";
        let target_file_id = StructuralId("file:python:pkg/target.py".into());
        let declaration_id = StructuralId("decl:python:pkg/target.py:handler".into());
        report.analysis.structural.files = vec![
            StructuralFile {
                id: StructuralId("file:python:pkg/source.py".into()),
                path: source_path.into(),
                language,
                unit_kind: SourceUnitKind::PythonModule,
                parse_status: ParseStatus::Partial,
            },
            StructuralFile {
                id: target_file_id.clone(),
                path: target_path.into(),
                language,
                unit_kind: SourceUnitKind::PythonModule,
                parse_status: ParseStatus::Failed,
            },
            StructuralFile {
                id: StructuralId("file:javascript:web/target.js".into()),
                path: "web/target.js".into(),
                language: crate::analysis::analyzer::LanguageId::JavaScript,
                unit_kind: SourceUnitKind::JavaScriptModule,
                parse_status: ParseStatus::NotParsed,
            },
        ];
        report
            .analysis
            .structural
            .declarations
            .push(StructuralDeclaration {
                id: declaration_id.clone(),
                file: target_path.into(),
                language,
                name: "handler".into(),
                kind: SymbolKind::Function,
                form: DeclarationForm::Definition,
                range: SourceRange::from_lines(2, 4).unwrap(),
                parent_scope: None,
                details: LanguageSymbolDetails::Other(Default::default()),
            });
        let mut source = structural_evidence(
            language,
            source_path,
            None,
            StructuralEvidenceAssessment::Partial,
            Some(ParseStatus::Partial),
            StructuralEvidenceBasisKind::ExactPathReference,
        );
        source.explicit_relationship = Some(StructuralRelationship {
            source: StructuralId("import:source-to-target".into()),
            target: Some(declaration_id.clone()),
            target_candidates: vec![],
            target_path: Some(target_path.into()),
            kind: RelationshipKind::ImportTarget,
            details: LanguageRelationshipDetails::PythonImport,
        });
        report.opportunities[0].structural_evidence.push(source);

        let plan = plan_discovered_issue(&report, 42).unwrap();
        let source_candidate = plan
            .change_justifications
            .iter()
            .find(|candidate| candidate.path.as_deref() == Some(source_path))
            .unwrap();
        assert!(plan.steps.iter().any(|s| s.contains(source_path)
            && s.contains("issue names this path")
            && s.contains("partial parse")
            && s.contains("target recorded")));
        assert!(plan.steps.iter().any(|s| s.contains(target_path)
            && s.contains("import relationship")
            && s.contains("parse failed")
            && !s.contains("issue names")));
        assert!(
            source_candidate
                .uncertainties
                .contains(&PlanUncertainty::PartialParse)
        );
        let target_candidate = plan
            .change_justifications
            .iter()
            .find(|candidate| {
                candidate.relationship_target_id.as_deref() == Some(&declaration_id.0)
            })
            .unwrap();
        assert_eq!(target_candidate.path.as_deref(), Some(target_path));
        assert_eq!(
            target_candidate.support,
            CandidateSupport::ExplicitRelationshipContext
        );
        assert!(
            target_candidate
                .roles
                .contains(&ChangeCandidateRole::ExplicitRelationshipCandidate)
        );
        assert_eq!(
            target_candidate.declaration_id.as_deref(),
            Some(declaration_id.0.as_str())
        );
        assert_eq!(
            target_candidate.relationship_target_id.as_deref(),
            Some(declaration_id.0.as_str())
        );
        assert!(
            !target_candidate
                .uncertainties
                .contains(&PlanUncertainty::PartialParse)
        );
        assert!(
            target_candidate
                .uncertainties
                .contains(&PlanUncertainty::ParseFailed)
        );
        assert!(target_candidate.evidence.iter().any(|evidence| matches!(
            evidence,
            ChangeEvidence::ExplicitRelationship {
                resolution: PlanRelationshipResolution::RecordedTarget,
                target_analysis: PlanTargetAnalysis::Known {
                    parse_status: PlanParseStatus::Failed,
                    ..
                },
                ..
            }
        )));

        let mut file_target_source = structural_evidence(
            language,
            "pkg/module_source.py",
            None,
            StructuralEvidenceAssessment::CompleteParse,
            Some(ParseStatus::Complete),
            StructuralEvidenceBasisKind::ExactPathReference,
        );
        file_target_source.explicit_relationship = Some(StructuralRelationship {
            source: StructuralId("module:source".into()),
            target: Some(target_file_id.clone()),
            target_candidates: vec![],
            target_path: Some(target_path.into()),
            kind: RelationshipKind::ModuleDependency,
            details: LanguageRelationshipDetails::PythonImport,
        });
        report.opportunities[0]
            .structural_evidence
            .push(file_target_source);
        let plan = plan_discovered_issue(&report, 42).unwrap();
        let file_target = plan
            .change_justifications
            .iter()
            .find(|candidate| {
                candidate.relationship_target_id.as_deref() == Some(&target_file_id.0)
            })
            .unwrap();
        assert_eq!(file_target.path.as_deref(), Some(target_path));
        assert!(file_target.declaration_id.is_none());
        assert_eq!(file_target.language, Some(language));
        assert!(
            file_target
                .uncertainties
                .contains(&PlanUncertainty::ParseFailed)
        );

        let mut cross_language_source = structural_evidence(
            language,
            "pkg/cross_source.py",
            None,
            StructuralEvidenceAssessment::CompleteParse,
            Some(ParseStatus::Complete),
            StructuralEvidenceBasisKind::ExactPathReference,
        );
        cross_language_source.explicit_relationship = Some(StructuralRelationship {
            source: StructuralId("relation:cross-language".into()),
            target: Some(StructuralId("file:javascript:web/target.js".into())),
            target_candidates: vec![],
            target_path: Some("web/target.js".into()),
            kind: RelationshipKind::ModuleDependency,
            details: LanguageRelationshipDetails::PythonImport,
        });
        report.opportunities[0]
            .structural_evidence
            .push(cross_language_source);
        let plan = plan_discovered_issue(&report, 42).unwrap();
        let cross_language_target = plan
            .change_justifications
            .iter()
            .find(|candidate| {
                candidate.relationship_target_id.as_deref() == Some("file:javascript:web/target.js")
            })
            .unwrap();
        assert_eq!(
            cross_language_target.language,
            Some(crate::analysis::analyzer::LanguageId::JavaScript)
        );
        assert!(
            cross_language_target
                .uncertainties
                .contains(&PlanUncertainty::NotParsed)
        );

        let mut unknown = structural_evidence(
            language,
            "pkg/other.py",
            None,
            StructuralEvidenceAssessment::Partial,
            Some(ParseStatus::Partial),
            StructuralEvidenceBasisKind::ExactPathReference,
        );
        unknown.explicit_relationship = Some(StructuralRelationship {
            source: StructuralId("import:unknown-target".into()),
            target: Some(StructuralId("external:unindexed".into())),
            target_candidates: vec![],
            target_path: None,
            kind: RelationshipKind::ImportTarget,
            details: LanguageRelationshipDetails::PythonImport,
        });
        report.opportunities[0].structural_evidence.push(unknown);
        let plan = plan_discovered_issue(&report, 42).unwrap();
        let unknown_target = plan
            .change_justifications
            .iter()
            .find(|candidate| {
                candidate.relationship_target_id.as_deref() == Some("external:unindexed")
            })
            .unwrap();
        assert!(unknown_target.path.is_none());
        let unknown_step = candidate_step(unknown_target);
        assert!(unknown_step.contains("target analysis unavailable"));
        assert!(!unknown_step.contains("partial parse"));
        assert!(unknown_target.evidence.iter().any(|item| matches!(item,
            ChangeEvidence::ExplicitRelationship {
                resolution: PlanRelationshipResolution::RecordedTarget,
                target_id: Some(id), target_path: None, ..
            } if id == "external:unindexed"
        )));
        assert_eq!(unknown_target.language, None);
        assert!(unknown_target.declaration_id.is_none());
        assert!(
            unknown_target
                .uncertainties
                .contains(&PlanUncertainty::TargetAnalysisUnavailable)
        );
        assert!(
            !unknown_target
                .uncertainties
                .contains(&PlanUncertainty::PartialParse)
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn relationship_candidates_and_nested_details_are_bounded_deterministically() {
        let (root, mut report) = fixture(true, vec![]);
        let mut source = structural_evidence(
            crate::analysis::analyzer::LanguageId::Rust,
            "src/source.rs",
            None,
            StructuralEvidenceAssessment::CompleteParse,
            Some(ParseStatus::Complete),
            StructuralEvidenceBasisKind::ExactPathReference,
        );
        source.explicit_relationship = Some(StructuralRelationship {
            source: StructuralId("module:source".into()),
            target: None,
            target_candidates: (0..100)
                .map(|index| StructuralId(format!("module:{index:03}")))
                .collect(),
            target_path: None,
            kind: RelationshipKind::ImportTarget,
            details: LanguageRelationshipDetails::RustModuleDeclaration {
                module_name: "child".into(),
                module_context: (0..100).map(|index| format!("scope:{index:03}")).collect(),
            },
        });
        report.opportunities[0].structural_evidence.push(source);
        let first = plan_discovered_issue(&report, 42).unwrap();
        let second = plan_discovered_issue(&report, 42).unwrap();
        assert_eq!(first.change_justifications, second.change_justifications);
        assert!(first.change_justifications_truncated);
        let targets: Vec<_> = first
            .change_justifications
            .iter()
            .filter(|candidate| candidate.relationship_target_id.is_some())
            .collect();
        assert_eq!(targets.len(), MAX_RELATIONSHIP_TARGETS);
        assert!(targets.iter().all(|candidate| {
            candidate.declaration_id.is_none()
                && candidate.evidence_truncated
                && candidate
                    .uncertainties
                    .contains(&PlanUncertainty::EvidenceTruncated)
        }));
        let ids: Vec<_> = targets
            .iter()
            .map(|candidate| candidate.relationship_target_id.as_deref().unwrap())
            .collect();
        let expected_ids: Vec<_> = (0..MAX_RELATIONSHIP_TARGETS)
            .map(|index| format!("module:{index:03}"))
            .collect();
        let actual_ids: Vec<String> = ids.into_iter().map(str::to_owned).collect();
        assert_eq!(actual_ids, expected_ids);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn change_map_keeps_weak_candidates_and_justified_multifile_scope() {
        let (root, mut report) = fixture(false, vec![]);
        for (language, path) in [
            (LanguageId::Python, "src/cache.py"),
            (LanguageId::JavaScript, "web/cache.js"),
        ] {
            report.opportunities[0]
                .structural_evidence
                .push(structural_evidence(
                    language,
                    path,
                    None,
                    StructuralEvidenceAssessment::Heuristic,
                    Some(ParseStatus::Complete),
                    StructuralEvidenceBasisKind::FileNameTokenOverlap,
                ));
        }
        let plan = plan_discovered_issue(&report, 42).unwrap();
        assert_eq!(plan.change_justifications.len(), 2);
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("cannot yet establish") && s.contains("supporting context"))
        );
        for row in &plan.change_justifications {
            assert!(
                plan.steps
                    .iter()
                    .any(|s| s.contains(row.path.as_ref().unwrap())
                        && s.contains("filename overlap")
                        && !s.contains("issue names"))
            );
        }
        assert!(plan.change_justifications.iter().all(|candidate| {
            candidate.support == CandidateSupport::Heuristic
                && candidate.roles == [ChangeCandidateRole::StructuralFile]
                && candidate.evidence.iter().any(|item| {
                    matches!(item,
                        ChangeEvidence::FilenameHeuristic { detail } if detail == "cache"
                    )
                })
                && candidate
                    .uncertainties
                    .contains(&PlanUncertainty::HeuristicEvidence)
        }));
        assert!(plan.locations.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn change_map_is_deterministic_bounded_and_retained_for_title_only_issues() {
        let (root, mut report) = fixture(true, vec![]);
        for index in 0..300 {
            report.opportunities[0]
                .structural_evidence
                .push(structural_evidence(
                    crate::analysis::analyzer::LanguageId::Python,
                    &format!("src/module_{index:03}.py"),
                    Some(&format!("declaration_{index:03}")),
                    StructuralEvidenceAssessment::ExactReference,
                    Some(ParseStatus::Complete),
                    StructuralEvidenceBasisKind::ExactIdentifierReference,
                ));
        }
        report.opportunities[0].structural_evidence_truncated = true;
        let first = plan_discovered_issue(&report, 42).unwrap();
        let second = plan_discovered_issue(&report, 42).unwrap();
        assert!(first.change_justifications_truncated);
        assert!(
            first
                .risks_and_assumptions
                .iter()
                .any(|s| s.contains("Collection limits") && s.contains("may have been omitted"))
        );
        assert_eq!(first.change_justifications.len(), MAX_CHANGE_JUSTIFICATIONS);
        assert_eq!(first.steps, second.steps);
        assert!(first.steps.iter().any(|s| s.contains(&format!(
            "omits {} of {}",
            MAX_CHANGE_JUSTIFICATIONS - MAX_CANDIDATE_STEPS,
            MAX_CHANGE_JUSTIFICATIONS
        )) && s.contains("does not indicate priority")));
        assert_eq!(
            first.change_justifications_truncation_reasons.as_deref(),
            Some(
                [
                    PlanTruncationReason::UpstreamStructuralEvidence,
                    PlanTruncationReason::CandidateLimit
                ]
                .as_slice()
            )
        );
        assert!(
            first
                .change_justifications
                .iter()
                .all(|row| !row.evidence_truncated)
        );
        assert_eq!(first.change_justifications, second.change_justifications);
        assert!(first.issue_title.len() > 0);
        assert!(report.opportunities[0].issue.body.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn change_map_caps_evidence_per_candidate_and_marks_truncation() {
        let (root, mut report) = fixture(
            true,
            vec![CodeMatch {
                file: "src/cache.rs".into(),
                symbol: Some("refresh_cache".into()),
                line: Some(4),
                relevance: 90,
                evidence: (0..MAX_CHANGE_EVIDENCE_PER_CANDIDATE + 4)
                    .map(|index| format!("discovery basis {index}"))
                    .collect(),
            }],
        );
        let plan = plan_discovered_issue(&report, 42).unwrap();
        let candidate = plan
            .change_justifications
            .iter()
            .find(|candidate| {
                candidate.path.as_deref() == Some("src/cache.rs")
                    && candidate
                        .roles
                        .contains(&ChangeCandidateRole::DiscoveryMatch)
            })
            .unwrap();
        assert_eq!(candidate.evidence.len(), MAX_CHANGE_EVIDENCE_PER_CANDIDATE);
        assert!(candidate.evidence_truncated);
        assert!(!plan.change_justifications_truncated);
        assert!(
            plan.steps
                .iter()
                .any(|s| s.contains("evidence may be incomplete"))
        );
        assert!(
            plan.change_justifications_truncation_reasons
                .as_ref()
                .unwrap()
                .is_empty()
        );
        assert!(
            candidate
                .uncertainties
                .contains(&PlanUncertainty::EvidenceTruncated)
        );
        let _ = fs::remove_dir_all(root);
        report.opportunities.clear();
    }

    #[test]
    fn exact_path_reference_preserves_long_paths_and_spaces() {
        let (root, mut report) = fixture(true, vec![]);
        let path = format!("src/{} long name.py", "nested".repeat(30));
        report.opportunities[0]
            .structural_evidence
            .push(structural_evidence(
                crate::analysis::analyzer::LanguageId::Python,
                &path,
                None,
                StructuralEvidenceAssessment::ExactReference,
                Some(ParseStatus::Complete),
                StructuralEvidenceBasisKind::ExactPathReference,
            ));

        let plan = plan_discovered_issue(&report, 42).unwrap();
        let candidate = plan
            .change_justifications
            .iter()
            .find(|candidate| candidate.path.as_deref() == Some(path.as_str()))
            .unwrap();
        assert_eq!(candidate.support, CandidateSupport::DirectIssueReference);
        assert!(!candidate.evidence_truncated);
        assert!(candidate.evidence.iter().any(|evidence| matches!(
            evidence,
            ChangeEvidence::IssueReference {
                reference: IssueReferenceKind::ExactPath,
                detail
            } if detail == &path
        )));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reports_missing_issue_selection() {
        let (root, report) = fixture(false, vec![]);
        let error = plan_discovered_issue(&report, 404).unwrap_err();
        assert!(error.contains("Issue #404"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn produces_actionable_plan_when_evidence_is_insufficient() {
        let (root, report) = fixture(true, vec![]);
        let plan = plan_discovered_issue(&report, 42).unwrap();
        assert!(plan.locations.is_empty());
        assert!(plan.expected_outcome.contains("Only the issue title"));
        assert!(plan.change_justifications.is_empty());
        assert!(!plan.change_justifications_truncated);
        assert!(
            plan.unresolved_questions
                .iter()
                .any(|question| question.contains("Which user-visible path"))
        );
        assert!(plan.steps.iter().any(|step| step.contains("manually")));
        let _ = fs::remove_dir_all(root);
    }
}
