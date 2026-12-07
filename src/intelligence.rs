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
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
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
    PatchOperation {
        patch_sha256: [u8; 32],
        path: String,
        operation: OperationKind,
    },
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
        observation: Observation,
    ) -> Result<EvidenceId, &'static str> {
        match &observation {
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
            Observation::PlanJustificationLookup { path, .. }
            | Observation::PatchOperation { path, .. } => check_field(path)?,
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
        let language = entry.language.ok_or("missing source language")?;
        let path = entry.file.as_ref().ok_or("missing source path")?;
        check_field(path)?;
        check_field(&basis.detail)?;
        match basis.kind {
            StructuralEvidenceBasisKind::ExactIdentifierReference => {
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
                    language,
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
    IdentifierNamed,
    CandidateRelevance,
    PlanJustificationUnavailable,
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
    InvestigateWhichDeclarationIsRelevant,
    InvestigatePlanJustification,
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
            if finding.evidence.is_empty()
                || finding
                    .evidence
                    .iter()
                    .any(|id| evidence.binary_search(id).is_err())
            {
                return Err("finding needs retained evidence");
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

/// An issue mention can match several distinct declarations across languages.
/// Discovery can also record ambiguity before its evidence limit omits a declaration.
pub fn ambiguous_identifier_report(
    repo: &GitHubRepository,
    opportunity: &ContributionOpportunity,
    identifier: &str,
) -> Result<Option<IntelligenceReport>, &'static str> {
    check_field(identifier)?;
    let subject = ContributionSubject::new(repo, &opportunity.issue)?;
    let mut records = BTreeSet::new();
    let mut declaration_ids = BTreeSet::new();
    let mut ambiguous = false;
    let mut truncated = opportunity.structural_evidence_truncated;
    for entry in &opportunity.structural_evidence {
        let Some(basis) = entry.basis.iter().find(|basis| {
            basis.kind == StructuralEvidenceBasisKind::ExactIdentifierReference
                && basis.detail == identifier
        }) else {
            continue;
        };
        ambiguous |= entry.assessment == StructuralEvidenceAssessment::Ambiguous;
        for id in EvidenceRecord::from_discovery(&subject, entry, basis)? {
            records.insert(id);
            // Keep a deterministic prefix even when producers enumerate in a different order.
            if records.len() > MAX_REFERENCES {
                records.pop_last();
                truncated = true;
            }
        }
    }
    for id in &records {
        if let Observation::Declaration {
            declaration,
            language,
            ..
        } = id.record().observation()
        {
            declaration_ids.insert((*language, declaration));
        }
    }
    if declaration_ids.len() < 2 && !(ambiguous && truncated) {
        return Ok(None);
    }
    let mention = EvidenceRecord::identify(
        &subject,
        Observation::IssueNamesIdentifier {
            identifier: identifier.to_owned(),
        },
    )?;
    let records: Vec<_> = records.into_iter().collect();
    let relevance = FindingId {
        claim: Claim::CandidateRelevance,
        subject: identifier.to_owned(),
    };
    let findings = vec![
        ContributionFinding {
            id: FindingId {
                claim: Claim::IdentifierNamed,
                subject: identifier.to_owned(),
            },
            support: ClaimSupport::DirectObservation,
            impact: Impact::Unassessed,
            evidence: vec![mention],
            uncertainties: vec![Uncertainty::Evidence(
                EvidenceUncertainty::IssueTextFieldNotRecorded,
            )],
        },
        ContributionFinding {
            id: relevance.clone(),
            support: ClaimSupport::Inferred,
            impact: Impact::Unassessed,
            evidence: records.clone(),
            uncertainties: vec![
                Uncertainty::Evidence(EvidenceUncertainty::AmbiguousCandidates),
                Uncertainty::Evidence(EvidenceUncertainty::CausalityUnverified),
            ],
        },
    ];
    let recommendations = vec![Recommendation {
        action: ReviewAction::InvestigateWhichDeclarationIsRelevant,
        findings: vec![relevance],
    }];
    let limitations = if truncated {
        vec![Uncertainty::Evidence(
            EvidenceUncertainty::EvidenceTruncated,
        )]
    } else {
        vec![]
    };
    IntelligenceReport::new(
        Layer::Opportunity,
        subject,
        records,
        findings,
        recommendations,
        limitations,
    )
    .map(Some)
}

#[cfg(test)]
mod tests;
