use super::*;
use crate::analysis::analyzer::{CapabilityStatus, capabilities_for};
use crate::planning::PlanUncertainty;
use std::collections::BTreeMap;

/// One witness per kind, indexed into the digest-bound candidate/evidence arrays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScopeBasis {
    IssuePath,
    IssueIdentifier,
    Structure,
    Relationship,
    Heuristic,
    TestSignal,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RecordedScope {
    pub(crate) witnesses: BTreeMap<ScopeBasis, (usize, usize)>,
    pub(crate) parses: BTreeSet<(LanguageId, ParseStatus)>,
    pub(crate) language: Option<LanguageDetection>,
    pub(crate) uncertainties: BTreeSet<PlanUncertainty>,
    // Candidate indices for two distinct declarations of the same issue identifier.
    pub(crate) competing: Option<(usize, usize)>,
}

impl RecordedScope {
    pub(super) fn artifact(path: &str, plan: &ContributionPlan) -> Self {
        let mut scope = Self {
            witnesses: BTreeMap::new(),
            parses: BTreeSet::new(),
            language: None,
            uncertainties: BTreeSet::new(),
            competing: None,
        };
        scope.record_candidates(path, plan);
        if scope.competing.is_some() {
            scope
                .uncertainties
                .insert(PlanUncertainty::AmbiguousCandidates);
        }
        scope
    }

    fn record_candidates(&mut self, path: &str, plan: &ContributionPlan) {
        for (index, row) in plan
            .change_justifications
            .iter()
            .enumerate()
            .filter(|(_, row)| row.path.as_deref() == Some(path))
        {
            self.uncertainties.extend(&row.uncertainties);
            for (position, item) in row.evidence.iter().enumerate() {
                let basis = match item {
                    ChangeEvidence::IssueReference {
                        reference: IssueReferenceKind::ExactPath,
                        ..
                    } => ScopeBasis::IssuePath,
                    ChangeEvidence::IssueReference { .. } => {
                        if self.competing.is_none() && row.declaration_id.is_some() {
                            let competing = plan.change_justifications.iter().position(|other| {
                                other.declaration_id.is_some()
                                    && (other.language != row.language
                                        || other.path != row.path
                                        || other.declaration_id != row.declaration_id)
                                    && other.evidence.contains(item)
                            });
                            self.competing = competing.map(|other| (index, other));
                        }
                        ScopeBasis::IssueIdentifier
                    }
                    ChangeEvidence::Structural { .. } => ScopeBasis::Structure,
                    ChangeEvidence::ExplicitRelationship { .. }
                    | ChangeEvidence::ExplicitImport { .. } => ScopeBasis::Relationship,
                    ChangeEvidence::DiscoveryMatch { .. }
                    | ChangeEvidence::FilenameHeuristic { .. }
                    | ChangeEvidence::TestPathHeuristic { .. } => ScopeBasis::Heuristic,
                    ChangeEvidence::RustTestGapSignal { .. } => ScopeBasis::TestSignal,
                };
                self.witnesses.entry(basis).or_insert((index, position));
            }
        }
    }
    pub(super) fn capture(path: &str, plan: &ContributionPlan, report: &DiscoveryReport) -> Self {
        let language = report
            .analysis
            .repository
            .inventory
            .files
            .iter()
            .find(|file| file.path == path)
            .map(|file| {
                let candidates = |ids: &[LanguageId]| {
                    LanguageId::ALL
                        .iter()
                        .copied()
                        .filter(|id| ids.contains(id))
                        .collect()
                };
                match &file.language {
                    LanguageDetection::Ambiguous(ids) => {
                        LanguageDetection::Ambiguous(candidates(ids))
                    }
                    LanguageDetection::Unverified(ids) => {
                        LanguageDetection::Unverified(candidates(ids))
                    }
                    other => other.clone(),
                }
            });
        let parses = report
            .analysis
            .structural
            .files
            .iter()
            .filter(|file| file.path == path)
            .map(|file| (file.language, file.parse_status))
            .collect();
        let mut scope = Self {
            parses,
            witnesses: BTreeMap::new(),
            language,
            uncertainties: BTreeSet::new(),
            competing: None,
        };
        scope.record_candidates(path, plan);
        if matches!(scope.language, Some(LanguageDetection::Ambiguous(_)))
            || scope.competing.is_some()
        {
            scope
                .uncertainties
                .insert(PlanUncertainty::AmbiguousCandidates);
        }
        if let Some(LanguageDetection::Detected(id)) = scope.language {
            if capabilities_for(id).structural == CapabilityStatus::Unsupported {
                scope
                    .uncertainties
                    .insert(PlanUncertainty::UnsupportedLanguage);
            }
        }
        scope
    }
}

pub(super) struct ReviewContext {
    pub(super) binding: OriginalPlanBinding,
    pub(super) paths: BTreeMap<String, RecordedScope>,
    pub(super) discovery_truncated: bool,
}

impl ReviewContext {
    pub(super) fn capture(
        plan: &ContributionPlan,
        report: &DiscoveryReport,
        binding: &OriginalPlanBinding,
        discovery_truncated: bool,
    ) -> Self {
        let mut paths = BTreeSet::new();
        for location in &plan.locations {
            paths.insert(location.file.as_str());
            if paths.len() > MAX_FINDINGS {
                paths.pop_last();
            }
        }
        Self {
            binding: binding.clone(),
            paths: paths
                .into_iter()
                .map(|path| (path.to_owned(), RecordedScope::capture(path, plan, report)))
                .collect(),
            discovery_truncated,
        }
    }
}
