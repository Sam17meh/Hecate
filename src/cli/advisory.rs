//! Presentation only. Decisions and grouping belong to the intelligence layer.
use super::{OPPORTUNITY_TEXT_DISPLAY_LIMIT, opportunity_action, opportunity_evidence};
use crate::intelligence::plan::{
    PlanReview,
    advisory::{Assessment, Cited, Kind, Outcome, PlanAdvisory, Question, Role, Source},
};
use crate::intelligence::{
    self, ClaimSupport, DiscoverOutcome, IntelligenceReport, Recommendation,
};
use crate::terminal::escape::single_line;
use std::fmt::Write;

const MAX_DISCOVER: usize = 900;

pub(super) fn discover(source: Result<&IntelligenceReport, &str>) -> String {
    discover_advisory(source).text
}

pub(super) struct DiscoverAdvisory {
    pub text: String,
    pub status: &'static str,
    // Index in the same immutable report that supplied the decision.
    pub selected: Option<usize>,
}

#[cfg(test)]
thread_local! {
    pub(super) static SELECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn discover_advisory(source: Result<&IntelligenceReport, &str>) -> DiscoverAdvisory {
    #[cfg(test)]
    SELECTIONS.set(SELECTIONS.get() + 1);
    use DiscoverOutcome::*;
    let (status, check) = match intelligence::discover(source) {
        Ok(PrioritizedNextAction(_, check)) => ("Review this first", Some(check)),
        Ok(InsufficientEvidence(check)) => ("Insufficient evidence", check),
        Ok(NoRecommendationAvailable) => ("No applicable recommendation was produced", None),
        Ok(RequiredAssessmentUnavailable(_)) => ("Required assessment unavailable", None),
        Err(_) => ("Decision unavailable for this report", None),
    };
    let mut result = DiscoverAdvisory {
        text: format!("   Review advisory — {status}."),
        status,
        selected: None,
    };
    let (Some(check), Ok(report)) = (check, source) else {
        return result;
    };
    result.selected = report
        .recommendations()
        .iter()
        .position(|r| std::ptr::eq(r, check));
    // A selected finding may be outside the detailed section's display window.
    // Cite the original member here, or omit the entire check without reranking.
    match cited_check(report, check, MAX_DISCOVER - result.text.chars().count()) {
        Some(block) => result.text.push_str(&block),
        None => result
            .text
            .push_str(" Selected check and citations omitted from display."),
    }
    result
}

fn field(value: &str) -> String {
    // Shorten the input, never a partial terminal escape.
    let mut limit = OPPORTUNITY_TEXT_DISPLAY_LIMIT;
    loop {
        let prefix: String = value.chars().take(limit).collect();
        let mut escaped = single_line(&prefix);
        if prefix.len() < value.len() {
            escaped.push('…');
        }
        if escaped.chars().count() <= OPPORTUNITY_TEXT_DISPLAY_LIMIT {
            return escaped;
        }
        limit /= 2;
    }
}

fn cited_check(
    report: &IntelligenceReport,
    check: &Recommendation,
    budget: usize,
) -> Option<String> {
    let mut block = format!("\n     {}.", opportunity_action(check.action)?);
    for id in &check.findings {
        let index = report.findings().binary_search_by(|f| f.id.cmp(id)).ok()?;
        let finding = &report.findings()[index];
        let support = support(finding.support);
        let evidence = opportunity_evidence(finding.evidence.first()?.record().observation())?;
        write!(
            block,
            "\n     Opportunity/F{} ({support}) {} — {}",
            index + 1,
            field(&finding.id.subject),
            field(&evidence)
        )
        .ok()?;
        if finding.evidence.len() > 1 {
            write!(block, " (1 of {} evidence items)", finding.evidence.len()).ok()?;
        }
        if block.chars().count() > budget {
            return None;
        }
    }
    Some(block)
}

pub(super) fn support(value: ClaimSupport) -> &'static str {
    match value {
        ClaimSupport::DirectObservation => "observed",
        ClaimSupport::Inferred => "inferred lead",
        ClaimSupport::Insufficient => "insufficient evidence",
    }
}

const MAX_PLAN: usize = 3_000;
const UNAVAILABLE: &str =
    "Review advisory unavailable — original Plan context could not be established.\n";

pub(super) fn plan(review: &PlanReview) -> String {
    review
        .with_advisory(summary)
        .unwrap_or_else(|| UNAVAILABLE.into())
}

pub(super) fn prepare(review: &PlanReview) -> String {
    review
        .with_prepare_advisory(summary)
        .unwrap_or_else(|| UNAVAILABLE.into())
}

fn source_status(source: &Assessment) -> String {
    use intelligence::Uncertainty::*;
    match source {
        Assessment::NotRequested => "not requested".into(),
        Assessment::Unavailable(_) => "unavailable".into(),
        Assessment::Available(report) => {
            let mut status = match report.findings().len() {
                1 => "available (1 finding)".to_owned(),
                count => format!("available ({count} findings)"),
            };
            for limit in report.limitations() {
                let label = match limit {
                    Evidence(value) => super::evidence_uncertainty_label(*value),
                    InventoryUnavailable => "inventory unavailable",
                    InventoryIncomplete => "inventory incomplete",
                    RepositoryParseIncomplete => "incomplete parsing",
                    RepositoryExclusions => "excluded paths",
                    CoverageDetailsOmitted => "coverage details omitted",
                    DiscoveryEvidenceTruncated => "discovery evidence truncated",
                    PlanMapTruncated(_) => "plan map truncated",
                    ReportOutputTruncated => "report truncated",
                    _ => "limited coverage",
                };
                let _ = write!(status, ", {label}");
            }
            field(&status)
        }
    }
}

fn citation(c: &Cited<'_>) -> String {
    use intelligence::Observation;
    let role = match c.role {
        Source::Pair(role) => format!("{role:?}"),
        Source::PatchCorrespondence => "Patch".into(),
        other => format!("{other:?}"),
    };
    let target = c
        .finding
        .evidence
        .iter()
        .find_map(|id| match id.record().observation() {
            Observation::StatedEdit { edit, .. } if c.role == Source::Intent => {
                Some(format!("{:?} {}", edit.operation, field(&edit.path)))
            }
            Observation::PatchComparison(row) => {
                let mut text = field(row.path());
                for edit in row.edits() {
                    let _ = write!(text, " {:?}", edit.operation);
                }
                Some(text)
            }
            _ => None,
        })
        .unwrap_or_else(|| field(&c.finding.id.subject));
    format!("{role}/F{} {target}", c.ordinal)
}

fn plan_check(view: &PlanAdvisory<'_>) -> Option<String> {
    use intelligence::{Claim, Observation, PlanCitation, PlanLookupOutcome};
    let (check, citations) = view.primary()?;
    let mut block = match check.action {
        intelligence::ReviewAction::Patch(action) => {
            format!("  {}\n", crate::contribution_cli::patch_advice(action))
        }
        action => format!("  {}.\n", opportunity_action(action)?),
    };
    for c in citations {
        let f = c.finding;
        // Prefer the original reference or scope witness over a generic row.
        let observation = f
            .evidence
            .iter()
            .map(|id| id.record().observation())
            .min_by_key(|o| {
                !matches!(
                    (f.id.claim, *o),
                    (
                        Claim::PlanPathReferenceRecorded,
                        Observation::PlanCandidate {
                            citation: PlanCitation::ExactPathReference { .. },
                            ..
                        }
                    ) | (Claim::PlanScopeLead, Observation::RecordedPlanScope { .. })
                        | (Claim::Patch(_), Observation::PatchComparison(_))
                        | (
                            Claim::IntentPathCorrespondence | Claim::IntentAlignmentToInvestigate,
                            Observation::StatedEdit { .. }
                        )
                )
            })?;
        let detail = match observation {
            Observation::PatchComparison(_) => {
                let Claim::Patch(category) = f.id.claim else {
                    return None;
                };
                crate::contribution_cli::patch_assessment(category).into()
            }
            Observation::StatedEdit { .. } => "accepted statement of intent".into(),
            Observation::PlanCandidate {
                candidate_index,
                citation,
                ..
            } => match citation {
                PlanCitation::ExactPathReference {
                    evidence_index,
                    reference,
                } => format!(
                    "candidate {candidate_index}, evidence {evidence_index}, recorded reference {reference}"
                ),
                PlanCitation::CandidateRow => format!("recorded candidate {candidate_index}"),
            },
            Observation::RecordedPlanScope { scope, .. } => match scope.witnesses.first_key_value()
            {
                Some((basis, (row, item))) => {
                    format!("{basis:?} lead at candidate {row}, evidence {item}")
                }
                None => "recorded scope without a retained witness".into(),
            },
            Observation::PlanJustificationLookup { outcome, .. } => match outcome {
                PlanLookupOutcome::MissingFromRetainedCandidates => "no row in the retained map",
                PlanLookupOutcome::CandidatesTruncated => "candidate lookup incomplete",
                PlanLookupOutcome::LegacyMetadataUnavailable => "lookup coverage unknown",
            }
            .into(),
            _ => opportunity_evidence(observation)?,
        };
        writeln!(
            block,
            "    {} ({}) — {}",
            citation(&c),
            support(f.support),
            field(&detail),
        )
        .ok()?;
        if f.evidence.len() > 1 {
            writeln!(
                block,
                "      Showing one of {} evidence items.",
                f.evidence.len()
            )
            .ok()?;
        }
        for uncertainty in &f.uncertainties {
            if let intelligence::Uncertainty::Evidence(value) = uncertainty {
                writeln!(
                    block,
                    "      Limit: {}",
                    super::evidence_uncertainty_label(*value)
                )
                .ok()?;
            }
        }
        if block.chars().count() > MAX_PLAN {
            break;
        }
    }
    Some(block)
}

pub(crate) fn summary(view: PlanAdvisory<'_>) -> String {
    render_summary(view, false)
}

pub(super) fn hints(review: &PlanReview) -> String {
    review
        .with_prepare_advisory(|view| render_summary(view, true))
        .unwrap_or_else(|| UNAVAILABLE.into())
}

fn render_summary(view: PlanAdvisory<'_>, blocked: bool) -> String {
    let (status, conflict) = match view.outcome() {
        Outcome::PrioritizedNextAction => ("Review this first", None),
        Outcome::InsufficientEvidence => ("Insufficient evidence", None),
        Outcome::NoRecommendationAvailable => ("No applicable recommendation was produced", None),
        Outcome::RequiredAssessmentUnavailable => ("Required assessment unavailable", None),
        Outcome::ContradictoryEvidence(r) => ("Unresolved conflict", Some(r)),
    };
    let mut out = format!("Review advisory — {status}.\n");
    let mut limits = format!(
        "  {}: {}. {}: {}.\n",
        if blocked {
            "Issue evidence"
        } else {
            "Opportunity"
        },
        source_status(view.source(Role::Opportunity)),
        if blocked {
            "Location evidence"
        } else {
            "Base Plan"
        },
        source_status(view.source(Role::BasePlan))
    );
    if view.is_contribute() {
        for (role, source) in view.sources() {
            if !matches!(role, Source::Pair(_)) {
                let _ = writeln!(limits, "  {role:?}: {}.", source_status(source));
            }
        }
    } else {
        limits.push_str("  Not requested: Intent, Relationships, LocalPatterns, Cargo.\n");
    }
    if view.is_prepare() && !blocked {
        limits.push_str("  Workspace creation still requires your confirmation.\n");
    }
    let coverage = view.coverage();
    if coverage.no_shared_identity + coverage.no_relation > 0 {
        let _ = writeln!(
            limits,
            "  Compared pairs: {} without established shared identity, {} with shared identity but no classified relation.",
            coverage.no_shared_identity, coverage.no_relation
        );
    }
    if !coverage.complete() {
        let _ = writeln!(
            limits,
            "  Incomplete analysis: {} of {} pairs examined.",
            coverage.examined, coverage.possible
        );
    }
    if coverage.omitted() > 0 {
        let _ = writeln!(
            limits,
            "  Retention omissions: {} conflicts, {} gaps, {} agreements, {} complementary.",
            coverage.omitted_conflicts,
            coverage.omitted_gaps,
            coverage.omitted_agreements,
            coverage.omitted_complementary
        );
    }
    // Reserve space for both display notices before adding indivisible units.
    let budget = MAX_PLAN - limits.chars().count() - 160;
    if let Some(check) = plan_check(&view) {
        if out.chars().count() + check.chars().count() <= budget {
            out.push_str(&check);
        } else {
            out.push_str("  Selected check and citations omitted from display.\n");
        }
    }
    let relations = view.relations();
    let mut shown = 0;
    for r in conflict
        .into_iter()
        .chain(
            relations
                .iter()
                .filter(|r| !conflict.is_some_and(|c| std::ptr::eq(c, *r))),
        )
        .take(6)
    {
        let Some((kind, question, left, right)) = view.relation(r) else {
            break;
        };
        let label = match kind {
            Kind::Agreement => "Agreement (may share evidence)",
            Kind::Complementary => "Complementary observations",
            Kind::InsufficientEvidence => "Insufficient evidence",
            Kind::ContradictoryEvidence => "Contradictory evidence",
            Kind::ConflictingRequirements => "Conflicting requirements",
        };
        let question = match question {
            Question::IssueReference => "issue reference",
            Question::OperationKind => "operation kind",
            Question::AcceptedEdit => "accepted edit",
            Question::PlanLocation => "plan location",
            Question::PlanCandidate => "plan candidate",
            Question::Finding => "finding",
            _ => "review question",
        };
        let mut line = format!("  {label} for {question}: {}", citation(&left));
        if let Some(right) = right {
            let _ = write!(line, " and {}", citation(&right));
        }
        if out.chars().count() + line.chars().count() + 1 > budget {
            break;
        }
        let _ = writeln!(out, "{line}");
        shown += 1;
    }
    if shown == 0 && conflict.is_some() {
        out.push_str("  Selected conflict detail omitted.\n");
    }
    if shown < relations.len() {
        let _ = writeln!(
            out,
            "  Display omitted {} retained relationship(s).",
            relations.len() - shown
        );
    }
    out + &limits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intelligence::{
        Claim, ContributionFinding, ContributionSubject, EvidenceRecord, FindingId, Impact, Layer,
        Observation, ReviewAction, opportunity, plan,
    };

    #[test]
    fn plan_groups_exact_references_and_keeps_base_when_opportunity_fails() {
        use crate::analysis::analyzer::LanguageId;
        use crate::discovery::StructuralEvidenceBasisKind::ExactPathReference;
        use crate::inspection::LanguageDetection;

        let mut d = plan::tests::discovery();
        let selected = &mut d.opportunities[0];
        selected.matches.retain(|m| m.file == "src/lib.rs");
        selected.structural_evidence.retain_mut(|row| {
            row.basis.retain(|b| b.kind == ExactPathReference);
            !row.basis.is_empty()
        });
        let review = PlanReview::generate(&d, 1).unwrap();
        let text = plan(&review);
        assert_eq!(text, plan(&review));
        assert_eq!(
            text,
            prepare(&review).replace(
                "  Workspace creation still requires your confirmation.\n",
                ""
            )
        );
        let (check, _) = text
            .split_once("Agreement (may share evidence)")
            .expect(&text);
        assert!(check.contains("BasePlan/F1"), "{text}");
        assert!(check.contains("Opportunity/F1"), "{text}");
        assert_eq!(check.matches("Inspect the referenced location").count(), 1);
        assert!(check.contains("recorded reference src/lib.rs"));
        assert!(text.chars().count() <= MAX_PLAN);

        let file = d
            .analysis
            .repository
            .inventory
            .files
            .iter_mut()
            .find(|f| f.path == "src/lib.rs")
            .unwrap();
        file.language =
            LanguageDetection::Ambiguous(vec![LanguageId::Rust; LanguageId::ALL.len() + 1]);
        let failed = PlanReview::generate(&d, 1).unwrap();
        let text = plan(&failed);
        assert!(text.contains("Opportunity: unavailable"), "{text}");
        assert!(text.contains("BasePlan/F1"));
        assert!(!text.contains("Opportunity/F"));
        assert!(failed.base().is_some());
        d.opportunities[0].structural_evidence.clear();
        let empty = plan(&PlanReview::generate(&d, 1).unwrap());
        assert!(empty.contains("Opportunity: available (0 findings)"));
        assert!(empty.contains("BasePlan/F1"));
    }

    #[test]
    fn ambiguous_discovery_keeps_the_original_diagnostic_check() {
        let d = plan::tests::discovery();
        let coverage = crate::analysis::evidence_reporting::build_evidence_coverage(
            &d.analysis.structural_index(),
        );
        let report = opportunity::evaluate(
            &d.github_repository,
            &d.opportunities[0],
            &d.analysis.repository.inventory,
            &coverage,
        )
        .unwrap();
        let text = discover(Ok(&report));
        assert!(text.contains("Insufficient evidence"), "{text}");
        assert!(text.contains("Investigate which declaration is relevant"));
        assert!(text.contains("Opportunity/F"));
        assert!(text.contains("refresh_cache"));
        assert_eq!(text, discover(Ok(&report)));
    }

    #[test]
    fn citations_use_original_membership_and_fit_as_one_escaped_unit() {
        let expanded = field(&"\u{1b}".repeat(200));
        assert!(expanded.chars().count() <= OPPORTUNITY_TEXT_DISPLAY_LIMIT);
        assert!(expanded.ends_with(r"\x1b…"));
        let d = plan::tests::discovery();
        let subject = ContributionSubject::new(&d.github_repository, &d.issues[0]).unwrap();
        let mut evidence = Vec::new();
        let mut findings = Vec::new();
        for i in (0..10).rev() {
            let path = format!("src/{i}\u{1b}[2J\n.rs");
            let record = EvidenceRecord::identify(
                &subject,
                Observation::ExactPathReference {
                    reference: path.clone(),
                    path: path.clone(),
                    candidate_language: None,
                    parse_status: None,
                },
            )
            .unwrap();
            evidence.push(record.clone());
            findings.push(ContributionFinding {
                id: FindingId {
                    claim: Claim::PathNamed,
                    subject: path,
                },
                support: ClaimSupport::DirectObservation,
                impact: Impact::Unassessed,
                evidence: vec![record],
                uncertainties: vec![],
            });
        }
        let render = |count| {
            let check = Recommendation {
                action: ReviewAction::InspectReferencedLocation,
                findings: findings.iter().take(count).map(|f| f.id.clone()).collect(),
            };
            let report = IntelligenceReport::new(
                Layer::Opportunity,
                subject.clone(),
                evidence.clone(),
                findings.clone(),
                vec![check],
                vec![],
            )
            .unwrap();
            discover(Ok(&report))
        };
        let text = render(2);
        assert!(text.contains(r"Opportunity/F9 (observed) src/8\x1b[2J\n.rs"));
        assert!(text.contains(r"Opportunity/F10 (observed) src/9\x1b[2J\n.rs"));
        assert_eq!(text.lines().count(), 4);
        assert!(!text.contains('\u{1b}'));
        assert!(text.chars().count() <= MAX_DISCOVER);
        let omitted = render(10);
        assert!(omitted.contains("citations omitted"));
        assert!(!omitted.contains("Opportunity/F"));
        assert!(!omitted.contains("Inspect the referenced location"));
    }
}
