//! In-memory contribution review contracts. CLI consumers follow in later increments.
#![allow(dead_code)]

use crate::analysis::analyzer::LanguageId;
use crate::analysis::evidence_reporting::EvidenceUncertainty;
use crate::analysis::structural::{ParseStatus, SourceRange, StructuralId};
use crate::discovery::{
    ContributionOpportunity, StructuralEvidence, StructuralEvidenceAssessment,
    StructuralEvidenceBasis, StructuralEvidenceBasisKind,
};
use crate::github::{GitHubIssue, GitHubRepository};
use crate::inspection::LanguageDetection;
use sha2::{Digest, Sha256};
mod decision;
pub(crate) mod readiness;
pub(crate) use decision::{Outcome as DiscoverOutcome, discover};
pub mod opportunity;
pub(crate) mod patch;
pub mod plan;
use std::sync::Arc;

// A report describes one contribution, even when discovery returns many issues.
const MAX_EVIDENCE: usize = 256;
const MAX_FINDINGS: usize = 64;
const MAX_RECOMMENDATIONS: usize = 64;
const MAX_REFERENCES: usize = 64;
const MAX_UNCERTAINTIES: usize = 32;
const MAX_FIELD_BYTES: usize = 4096;

fn check_field(value: &str) -> Result<(), &'static str> {
    if value.len() > MAX_FIELD_BYTES || value.trim().is_empty() {
        return Err("missing or oversized provenance or subject field");
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ContributionSubject {
    repository: String,
    revision: String,
    issue_number: u64,
    updated_at: String,
    issue_text_sha256: [u8; 32],
}

impl ContributionSubject {
    pub fn new(repo: &GitHubRepository, issue: &GitHubIssue) -> Result<Self, &'static str> {
        for field in [&repo.url, &repo.commit, &issue.updated_at] {
            check_field(field)?;
        }
        // The source issue is fetched separately from the commit-pinned checkout.
        // Keep title/body boundaries even if two issue edits share a timestamp.
        let mut digest = Sha256::new();
        for field in [&issue.title, &issue.body] {
            digest.update((field.len() as u64).to_be_bytes());
            digest.update(field.as_bytes());
        }
        Ok(Self {
            repository: repo.url.clone(),
            revision: repo.commit.clone(),
            issue_number: issue.number,
            updated_at: issue.updated_at.clone(),
            issue_text_sha256: digest.finalize().into(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Observation {
    CargoReview(Arc<plan::cargo::CargoObservation>),
    CargoStatedEdit(Arc<plan::cargo::CargoStatedEdit>),
    LocalPatternReview {
        plan_sha256: [u8; 32],
        observation: plan::consistency::LocalPatternObservation,
    },
    RelationshipReview {
        plan_sha256: [u8; 32],
        observation: plan::consistency::RelationshipObservation,
    },
    ExactPathReference {
        reference: String,
        path: String,
        candidate_language: Option<LanguageId>,
        parse_status: Option<ParseStatus>,
    },
    PathInventory {
        path: String,
        detection: LanguageDetection,
    },
    IssueLabel {
        label: String,
    },
    // Discovery retained the identifier, but did not retain title/body attribution.
    IssueNamesIdentifier {
        identifier: String,
    },
    Declaration {
        identifier: String,
        language: LanguageId,
        path: String,
        declaration: StructuralId,
        range: SourceRange,
        parse_status: Option<ParseStatus>,
    },
    FilenameTokenOverlap {
        token: String,
        path: String,
        language: LanguageId,
    },
    /// A lookup in the retained plan can only describe what its metadata contains.
    PlanJustificationLookup {
        plan_sha256: [u8; 32],
        path: String,
        outcome: PlanLookupOutcome,
    },
    /// Zero-based positions in the exact stored artifact. A row citation alone
    /// establishes presence, including for purely heuristic candidates.
    PlanCandidate {
        plan_sha256: [u8; 32],
        path: String,
        candidate_index: usize,
        citation: PlanCitation,
        evidence_truncated: bool,
    },
    RecordedPlanScope {
        plan_sha256: [u8; 32],
        path: String,
        scope: plan::scope::RecordedScope,
    },
    ArtifactScope {
        plan_sha256: [u8; 32],
        path: String,
        scope: plan::scope::RecordedScope,
    },
    StatedEdit {
        plan_sha256: [u8; 32],
        edit: plan::intent::StatedEdit,
    },
    PlanLocationLookup {
        plan_sha256: [u8; 32],
        path: String,
        first_location_index: Option<usize>,
    },
    PatchOperation(Arc<patch::Operation>),
    PatchComparison(Arc<patch::correspondence::Comparison>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum OperationKind {
    Create,
    Replace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlanLookupOutcome {
    MissingFromRetainedCandidates,
    CandidatesTruncated,
    LegacyMetadataUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlanCitation {
    CandidateRow,

    ExactPathReference {
        evidence_index: usize,
        reference: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EvidenceRecord {
    subject: ContributionSubject,
    observation: Observation,
}

/// Structural value identity. Equality and ordering compare the complete record,
/// independent of allocation address, insertion order, or confidence in the producer.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EvidenceId(Arc<EvidenceRecord>);

impl EvidenceId {
    pub fn record(&self) -> &EvidenceRecord {
        &self.0
    }
}

impl EvidenceRecord {
    pub fn observation(&self) -> &Observation {
        &self.observation
    }
    pub fn subject(&self) -> &ContributionSubject {
        &self.subject
    }

    pub fn identify(
        subject: &ContributionSubject,
        mut observation: Observation,
    ) -> Result<EvidenceId, &'static str> {
        match &mut observation {
            Observation::PatchComparison(row) => {
                if row.subject() != subject {
                    return Err("patch comparison belongs to another contribution snapshot");
                }
                check_field(row.path())?;
            }
            Observation::PatchOperation(op) => {
                if op.subject() != subject {
                    return Err("patch operation belongs to another contribution snapshot");
                }
                check_field(op.path())?;
            }
            Observation::CargoReview(review) => {
                if review.subject() != subject {
                    return Err("Cargo observation belongs to another contribution snapshot");
                }
            }
            Observation::CargoStatedEdit(stated) => {
                if stated.subject() != subject {
                    return Err("Cargo edit belongs to another contribution snapshot");
                }
            }
            Observation::LocalPatternReview { observation, .. } => observation.validate()?,
            Observation::RelationshipReview { observation, .. } => observation.validate()?,
            Observation::ExactPathReference {
                reference, path, ..
            } => {
                check_field(reference)?;
                check_field(path)?;
            }
            Observation::PathInventory { path, detection } => {
                check_field(path)?;
                if let LanguageDetection::Ambiguous(candidates)
                | LanguageDetection::Unverified(candidates) = detection
                {
                    if candidates.len() > LanguageId::ALL.len() {
                        return Err("too many inventory language candidates");
                    }
                    candidates.sort_unstable();
                    candidates.dedup();
                }
            }
            Observation::IssueLabel { label } => check_field(label)?,
            Observation::IssueNamesIdentifier { identifier } => check_field(identifier)?,
            Observation::Declaration {
                identifier,
                path,
                declaration,
                ..
            } => {
                check_field(identifier)?;
                check_field(path)?;
                check_field(&declaration.0)?;
            }
            Observation::FilenameTokenOverlap { token, path, .. } => {
                check_field(token)?;
                check_field(path)?;
            }
            Observation::PlanCandidate { path, citation, .. } => {
                check_field(path)?;
                if let PlanCitation::ExactPathReference { reference, .. } = citation {
                    check_field(reference)?;
                }
            }
            Observation::StatedEdit { edit, .. } => edit.validate()?,
            Observation::ArtifactScope { path, .. }
            | Observation::PlanLocationLookup { path, .. }
            | Observation::RecordedPlanScope { path, .. }
            | Observation::PlanJustificationLookup { path, .. } => check_field(path)?,
        }
        Ok(EvidenceId(Arc::new(Self {
            subject: subject.clone(),
            observation,
        })))
    }

    /// Project one retained discovery basis. A declaration and the issue's text
    /// reference are separately citable facts. Multiple symbol rows may cite the same declaration.
    pub fn from_discovery(
        subject: &ContributionSubject,
        entry: &StructuralEvidence,
        basis: &StructuralEvidenceBasis,
    ) -> Result<Vec<EvidenceId>, &'static str> {
        if !entry.basis.contains(basis) {
            return Err("basis is absent from the source record");
        }
        let path = entry.file.as_ref().ok_or("missing source path")?;
        check_field(path)?;
        check_field(&basis.detail)?;
        match basis.kind {
            StructuralEvidenceBasisKind::ExactPathReference => Ok(vec![Self::identify(
                subject,
                Observation::ExactPathReference {
                    reference: basis.detail.clone(),
                    path: path.clone(),
                    candidate_language: entry.language,
                    parse_status: entry.parse_status,
                },
            )?]),
            StructuralEvidenceBasisKind::ExactIdentifierReference => {
                let language = entry.language.ok_or("missing source language")?;
                let declaration = entry
                    .declaration_id
                    .as_ref()
                    .ok_or("missing declaration identity")?;
                check_field(&declaration.0)?;
                Ok(vec![
                    Self::identify(
                        subject,
                        Observation::IssueNamesIdentifier {
                            identifier: basis.detail.clone(),
                        },
                    )?,
                    Self::identify(
                        subject,
                        Observation::Declaration {
                            identifier: basis.detail.clone(),
                            language,
                            path: path.clone(),
                            declaration: declaration.clone(),
                            range: entry.source_range.ok_or("missing declaration range")?,
                            parse_status: entry.parse_status,
                        },
                    )?,
                ])
            }
            StructuralEvidenceBasisKind::FileNameTokenOverlap => Ok(vec![Self::identify(
                subject,
                Observation::FilenameTokenOverlap {
                    token: basis.detail.clone(),
                    path: path.clone(),
                    language: entry.language.ok_or("missing source language")?,
                },
            )?]),
            _ => Err("unsupported discovery basis for this projection"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Opportunity,
    Plan,
    Patch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Claim {
    Patch(patch::correspondence::Assessment),
    CargoDeclaration,
    CargoLockfile,
    LocalPatternComparison,
    RelationshipComparison,
    IntentPathCorrespondence,
    IntentAlignmentToInvestigate,
    IdentifierNamed,
    CandidateRelevance,
    PlanJustificationUnavailable,
    PlanCandidateRecorded,
    PlanScopeLead,
    PlanPathReferenceRecorded,
    PathNamed,
    FilenameLead,
    LanguageAttribution,
    LabelRecorded,
}

/// Finding references are local to one report.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FindingId {
    pub claim: Claim,
    pub subject: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimSupport {
    DirectObservation,
    Inferred,
    Insufficient,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Impact {
    Unassessed,
    Localized,
    CrossFile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Uncertainty {
    Evidence(EvidenceUncertainty),
    LegacyMetadataUnavailable,
    InventoryUnavailable,
    InventoryIncomplete,
    RepositoryParseIncomplete,
    RepositoryExclusions,
    CoverageDetailsOmitted,
    LanguageUnverified,
    PlanMapTruncated(Option<crate::planning::PlanTruncationReason>),
    ReportOutputTruncated,
    OriginalReviewContextUnavailable,
    DiscoveryEvidenceTruncated,
    PathScopeUnavailable,
    PathParseStateUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContributionFinding {
    pub id: FindingId,
    pub support: ClaimSupport,
    pub impact: Impact,
    pub uncertainties: Vec<Uncertainty>,
    pub evidence: Vec<EvidenceId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReviewAction {
    Patch(patch::correspondence::Review),
    InvestigateWhichDeclarationIsRelevant,
    InvestigatePlanJustification,
    InspectReferencedLocation,
    InspectFilenameMatch,
    CheckLanguageUsage,
    VerifyCanonicalIssue,
    VerifyReportedFix,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Recommendation {
    pub action: ReviewAction,
    pub findings: Vec<FindingId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntelligenceReport {
    layer: Layer,
    subject: ContributionSubject,
    evidence: Vec<EvidenceId>,
    findings: Vec<ContributionFinding>,
    recommendations: Vec<Recommendation>,
    limitations: Vec<Uncertainty>,
}

fn canonicalize<T: Ord>(items: &mut [T], limit: usize) -> Result<(), &'static str> {
    if items.len() > limit {
        return Err("report collection limit exceeded");
    }
    items.sort_unstable();
    if items.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err("duplicate report entry");
    }
    Ok(())
}

impl IntelligenceReport {
    /// Normalize producer order once. Only immutable slices escape this boundary.
    pub fn new(
        layer: Layer,
        subject: ContributionSubject,
        mut evidence: Vec<EvidenceId>,
        mut findings: Vec<ContributionFinding>,
        mut recommendations: Vec<Recommendation>,
        mut limitations: Vec<Uncertainty>,
    ) -> Result<Self, &'static str> {
        canonicalize(&mut evidence, MAX_EVIDENCE)?;
        canonicalize(&mut limitations, MAX_UNCERTAINTIES)?;
        if findings.len() > MAX_FINDINGS || recommendations.len() > MAX_RECOMMENDATIONS {
            return Err("report collection limit exceeded");
        }
        if evidence.iter().any(|id| id.record().subject() != &subject) {
            return Err("evidence belongs to another contribution snapshot");
        }
        for finding in &mut findings {
            check_field(&finding.id.subject)?;
            canonicalize(&mut finding.evidence, MAX_REFERENCES)?;
            canonicalize(&mut finding.uncertainties, MAX_UNCERTAINTIES)?;
            if finding.evidence.is_empty() {
                return Err("finding needs retained evidence");
            }
            let mut cargo = matches!(
                finding.id.claim,
                Claim::CargoDeclaration | Claim::CargoLockfile
            );
            for id in &finding.evidence {
                let index = evidence
                    .binary_search(id)
                    .map_err(|_| "finding needs retained evidence")?;
                // Equal content can belong to a different acceptance. Require the sealed citation.
                let retained = match (
                    id.record().observation(),
                    evidence[index].record().observation(),
                ) {
                    (Observation::CargoReview(a), Observation::CargoReview(b)) => {
                        a.same_acceptance(b)
                    }
                    (Observation::CargoStatedEdit(a), Observation::CargoStatedEdit(b)) => {
                        a.same_acceptance(b)
                    }
                    _ => continue,
                };
                if !retained {
                    return Err("Cargo citation differs from retained evidence");
                }
                cargo = true;
            }
            if cargo {
                plan::cargo::validate_finding(layer, finding)?;
            }
        }
        findings.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        if findings.windows(2).any(|pair| pair[0].id == pair[1].id) {
            return Err("duplicate finding identity");
        }
        for advice in &mut recommendations {
            for id in advice.findings.iter().take(MAX_REFERENCES) {
                check_field(&id.subject)?;
            }
            canonicalize(&mut advice.findings, MAX_REFERENCES)?;
            if advice.findings.is_empty()
                || advice
                    .findings
                    .iter()
                    .any(|id| findings.binary_search_by(|f| f.id.cmp(id)).is_err())
            {
                return Err("recommendation needs retained findings");
            }
        }
        canonicalize(&mut recommendations, MAX_RECOMMENDATIONS)?;
        patch::check_origins(layer, &evidence, &findings, &recommendations, &limitations)?;
        Ok(Self {
            layer,
            subject,
            evidence,
            findings,
            recommendations,
            limitations,
        })
    }

    pub fn evidence(&self) -> &[EvidenceId] {
        &self.evidence
    }
    pub fn findings(&self) -> &[ContributionFinding] {
        &self.findings
    }
    pub fn recommendations(&self) -> &[Recommendation] {
        &self.recommendations
    }
    pub fn limitations(&self) -> &[Uncertainty] {
        &self.limitations
    }
}

#[cfg(test)]
mod tests;
