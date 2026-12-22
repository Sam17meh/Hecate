//! Advisory projection of a single already-ranked discovery result.
use super::*;
use crate::analysis::analyzer::{CapabilityStatus, capabilities_for};
use crate::analysis::evidence_reporting::EvidenceCoverageSummary;
use crate::inspection::RepositoryInventory;
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
struct Lead {
    evidence: BTreeSet<EvidenceId>,
    uncertainties: BTreeSet<Uncertainty>,
    ambiguous_identifier: bool,
    first_declaration: Option<(LanguageId, StructuralId)>,
}

#[derive(Default)]
struct Leads {
    by_id: BTreeMap<FindingId, Lead>,
    truncated: bool,
}

impl Leads {
    // Retain canonical prefixes at both levels, independent of producer order.
    fn add(&mut self, claim: Claim, name: &str, id: EvidenceId) -> Option<&mut Lead> {
        let key = FindingId {
            claim,
            subject: name.to_owned(),
        };
        let lead = self.by_id.entry(key.clone()).or_default();
        if let Observation::Declaration {
            language,
            declaration,
            ..
        } = id.record().observation()
        {
            let first = lead
                .first_declaration
                .get_or_insert_with(|| (*language, declaration.clone()));
            lead.ambiguous_identifier |= first.0 != *language || &first.1 != declaration;
        }
        lead.evidence.insert(id);
        if lead.evidence.len() > MAX_REFERENCES {
            lead.evidence.pop_last();
            lead.uncertainties.insert(Uncertainty::Evidence(
                EvidenceUncertainty::EvidenceTruncated,
            ));
            self.truncated = true;
        }
        if self.by_id.len() > MAX_FINDINGS {
            self.by_id.pop_last();
            self.truncated = true;
        }
        self.by_id.get_mut(&key)
    }
}

fn analysis_limits(lead: &mut Lead, entry: &StructuralEvidence) {
    use EvidenceUncertainty as U;
    let parse = match entry.parse_status {
        Some(ParseStatus::Partial) => Some(U::PartialParse),
        Some(ParseStatus::Failed) => Some(U::ParseFailed),
        Some(ParseStatus::NotParsed) => Some(U::NotParsed),
        _ => None,
    };
    let capability =
        entry
            .language
            .and_then(|language| match capabilities_for(language).structural {
                CapabilityStatus::Partial => Some(U::StructuralCapabilityPartial),
                CapabilityStatus::Unsupported => Some(U::UnsupportedLanguage),
                CapabilityStatus::Supported => None,
            });
    lead.uncertainties.extend(
        parse
            .into_iter()
            .chain(capability)
            .map(Uncertainty::Evidence),
    );
    if entry.assessment == StructuralEvidenceAssessment::InventoryOnly {
        lead.uncertainties
            .insert(Uncertainty::Evidence(U::InventoryOnly));
    }
}

fn project_entry(
    subject: &ContributionSubject,
    entry: &StructuralEvidence,
    leads: &mut Leads,
) -> Result<()> {
    for basis in &entry.basis {
        use StructuralEvidenceBasisKind as Basis;
        match basis.kind {
            Basis::ExactIdentifierReference => {
                let ids = EvidenceRecord::from_discovery(subject, entry, basis)?;
                for id in ids {
                    if matches!(
                        id.record().observation(),
                        Observation::IssueNamesIdentifier { .. }
                    ) {
                        leads.add(Claim::IdentifierNamed, &basis.detail, id.clone());
                    }
                    if let Some(lead) = leads.add(Claim::CandidateRelevance, &basis.detail, id) {
                        analysis_limits(lead, entry);
                        lead.ambiguous_identifier |=
                            entry.assessment == StructuralEvidenceAssessment::Ambiguous;
                    }
                }
            }
            Basis::ExactPathReference | Basis::FileNameTokenOverlap => {
                let path = entry.file.as_deref().ok_or("missing discovery path")?;
                let claim = if basis.kind == Basis::ExactPathReference {
                    Claim::PathNamed
                } else {
                    Claim::FilenameLead
                };
                for id in EvidenceRecord::from_discovery(subject, entry, basis)? {
                    if let Some(lead) = leads.add(claim, path, id) {
                        analysis_limits(lead, entry);
                        if entry.assessment == StructuralEvidenceAssessment::Ambiguous {
                            lead.uncertainties.insert(Uncertainty::Evidence(
                                EvidenceUncertainty::AmbiguousCandidates,
                            ));
                        }
                    }
                }
            }
            Basis::ExplicitImport | Basis::ExplicitRelationship => {}
        }
    }
    Ok(())
}

fn finding_action(id: &FindingId, lead: &mut Lead) -> (ClaimSupport, Option<ReviewAction>) {
    use ClaimSupport::{DirectObservation, Inferred};
    use EvidenceUncertainty as U;
    use ReviewAction::*;
    match id.claim {
        Claim::IdentifierNamed | Claim::PathNamed => {
            lead.uncertainties
                .insert(Uncertainty::Evidence(U::IssueTextFieldNotRecorded));
            if id.claim == Claim::PathNamed {
                lead.uncertainties
                    .insert(Uncertainty::Evidence(U::CausalityUnverified));
            }
            (
                DirectObservation,
                (id.claim == Claim::PathNamed).then_some(InspectReferencedLocation),
            )
        }
        Claim::CandidateRelevance => {
            lead.uncertainties
                .insert(Uncertainty::Evidence(U::CausalityUnverified));
            if lead.ambiguous_identifier {
                lead.uncertainties
                    .insert(Uncertainty::Evidence(U::AmbiguousCandidates));
                (Inferred, Some(InvestigateWhichDeclarationIsRelevant))
            } else {
                (Inferred, Some(InspectReferencedLocation))
            }
        }
        Claim::FilenameLead => {
            lead.uncertainties
                .insert(Uncertainty::Evidence(U::HeuristicEvidence));
            lead.uncertainties
                .insert(Uncertainty::Evidence(U::CausalityUnverified));
            (Inferred, Some(InspectFilenameMatch))
        }
        Claim::LanguageAttribution => (DirectObservation, Some(CheckLanguageUsage)),
        Claim::LabelRecorded if id.subject.eq_ignore_ascii_case("duplicate") => {
            (DirectObservation, Some(VerifyCanonicalIssue))
        }
        Claim::LabelRecorded => (DirectObservation, Some(VerifyReportedFix)),
        Claim::Patch(_)
        | Claim::CargoDeclaration
        | Claim::CargoLockfile
        | Claim::LocalPatternComparison
        | Claim::RelationshipComparison
        | Claim::IntentPathCorrespondence
        | Claim::IntentAlignmentToInvestigate
        | Claim::PlanJustificationUnavailable
        | Claim::PlanScopeLead
        | Claim::PlanCandidateRecorded
        | Claim::PlanPathReferenceRecorded => {
            unreachable!("opportunity evaluator emits only opportunity claims")
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static EVALUATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn evaluate(
    repo: &GitHubRepository,
    opportunity: &ContributionOpportunity,
    inventory: &RepositoryInventory,
    coverage: &EvidenceCoverageSummary,
) -> Result<IntelligenceReport> {
    #[cfg(test)]
    EVALUATIONS.set(EVALUATIONS.get() + 1);
    let subject = ContributionSubject::new(repo, &opportunity.issue)?;
    let mut leads = Leads::default();
    for entry in &opportunity.structural_evidence {
        project_entry(&subject, entry, &mut leads)?;
    }
    for label in &opportunity.issue.labels {
        if label.eq_ignore_ascii_case("duplicate") || label.eq_ignore_ascii_case("resolved") {
            let id = EvidenceRecord::identify(
                &subject,
                Observation::IssueLabel {
                    label: label.clone(),
                },
            )?;
            leads.add(Claim::LabelRecorded, label, id);
        }
    }
    // Only join inventory records to paths actually cited by the retained leads.
    let paths: BTreeSet<String> = leads
        .by_id
        .values()
        .flat_map(|lead| &lead.evidence)
        .filter_map(|id| match id.record().observation() {
            Observation::Declaration { path, .. }
            | Observation::ExactPathReference { path, .. }
            | Observation::FilenameTokenOverlap { path, .. } => Some(path.clone()),
            _ => None,
        })
        .collect();
    for record in &inventory.files {
        if !paths.contains(&record.path) {
            continue;
        }
        let observation = Observation::PathInventory {
            path: record.path.clone(),
            detection: record.language.clone(),
        };
        let id = EvidenceRecord::identify(&subject, observation)?;
        let key = FindingId {
            claim: Claim::PathNamed,
            subject: record.path.clone(),
        };
        if leads.by_id.contains_key(&key) {
            leads.add(key.claim, &key.subject, id.clone());
        }
        let uncertainty = match record.language {
            LanguageDetection::Ambiguous(_) => {
                Uncertainty::Evidence(EvidenceUncertainty::AmbiguousCandidates)
            }
            LanguageDetection::Unverified(_) => Uncertainty::LanguageUnverified,
            _ => continue,
        };
        if let Some(lead) = leads.add(Claim::LanguageAttribution, &record.path, id) {
            lead.uncertainties.insert(uncertainty);
        }
    }

    let mut evidence = BTreeSet::new();
    let mut findings = Vec::new();
    let mut recommendations = Vec::new();
    let mut truncated = leads.truncated || opportunity.structural_evidence_truncated;
    for (id, mut lead) in leads.by_id {
        // Keep a finding and all of its citations together at the report-wide limit.
        if evidence.len() + lead.evidence.difference(&evidence).count() > MAX_EVIDENCE {
            truncated = true;
            continue;
        }
        let (support, action) = finding_action(&id, &mut lead);
        if let Some(action) = action {
            recommendations.push(Recommendation {
                action,
                findings: vec![id.clone()],
            });
        }
        evidence.extend(lead.evidence.iter().cloned());
        findings.push(ContributionFinding {
            id,
            support,
            impact: Impact::Unassessed,
            evidence: lead.evidence.into_iter().collect(),
            uncertainties: lead.uncertainties.into_iter().collect(),
        });
    }
    let mut limitations = Vec::new();
    if evidence.is_empty() {
        limitations.push(Uncertainty::Evidence(
            EvidenceUncertainty::NoSupportingEvidence,
        ));
    }
    if truncated {
        limitations.push(Uncertainty::Evidence(
            EvidenceUncertainty::EvidenceTruncated,
        ));
    }
    if !coverage.inventory_available {
        limitations.push(Uncertainty::InventoryUnavailable);
    }
    if coverage.inventory_truncated || coverage.traversal_warning_count > 0 {
        limitations.push(Uncertainty::InventoryIncomplete);
    }
    if coverage.details_truncated {
        limitations.push(Uncertainty::CoverageDetailsOmitted);
    }
    if coverage.languages.iter().any(|l| {
        l.failed_parse_files > 0
            || l.partial_parse_files > 0
            || l.not_parsed_files > 0
            || l.inventory_only_candidates > 0
    }) {
        limitations.push(Uncertainty::RepositoryParseIncomplete);
    }
    if coverage.repository_exclusions_without_language > 0
        || coverage.languages.iter().any(|l| l.excluded_files > 0)
    {
        limitations.push(Uncertainty::RepositoryExclusions);
    }
    IntelligenceReport::new(
        Layer::Opportunity,
        subject,
        evidence.into_iter().collect(),
        findings,
        recommendations,
        limitations,
    )
}
