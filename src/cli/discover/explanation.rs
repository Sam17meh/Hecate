//! Guided presentation only. The entry owns the decision and its original report.
use super::Entry;
use crate::analysis::evidence_reporting::EvidenceUncertainty;
use crate::cli::{
    OPPORTUNITY_EVIDENCE_DISPLAY_LIMIT, OPPORTUNITY_FINDING_DISPLAY_LIMIT, advisory, detail_field,
    opportunity_action, opportunity_evidence, opportunity_uncertainty,
};
use crate::intelligence::{Observation, ReviewAction, Uncertainty};
use std::fmt::Write;

impl Entry<'_> {
    pub(super) fn explain_rank(&self, text: &mut String) {
        let rank = &self.selected.member().ranking;
        let _ = write!(
            text,
            "\nRanking factors out of 100\n  Relevance {}   Impact {}   Confidence {}   Effort {}   Risk {}",
            rank.relevance, rank.impact, rank.confidence, rank.effort, rank.risk
        );
        text.push_str("\nConfidence reflects text matching. Structural evidence does not affect ranking.\nA match alone cannot establish the cause.");
    }

    pub(super) fn explanation(&self) -> String {
        let op = self.selected.member();
        let mut text = format!(
            "#{}  Ranking score {}/100",
            op.issue.number, op.ranking.score
        );
        self.explain_rank(&mut text);
        text.push_str("\nThe strongest match sets relevance. Labels inform estimated impact.\nLower effort and risk estimates favor a higher rank.\n");
        text.push_str("\nHeuristic locations\n");
        if op.matches.is_empty() {
            text.push_str("  No legacy code match. Structural evidence may still be available.\n");
        }
        self.write_matches(&mut text);
        let imports = op
            .structural_evidence
            .iter()
            .filter(|e| e.explicit_import.is_some())
            .count();
        let relationships = op
            .structural_evidence
            .iter()
            .filter(|e| e.explicit_relationship.is_some())
            .count();
        if op.structural_evidence.is_empty() {
            text.push_str("\nNo structural records retained. Missing evidence is neutral.\n");
        } else {
            let _ = writeln!(
                text,
                "\nStructural context: {} records, imports {imports}, relationships {relationships}.",
                op.structural_evidence.len()
            );
            text.push_str("  A recorded connection alone cannot establish relevance. See Code locations for individual records.\n");
        }
        if op.structural_evidence_truncated {
            text.push_str("  Structural evidence collection was truncated. Additional candidates may exist.\n");
        }
        let _ = writeln!(text, "\nNext investigation\n  {}.", self.advisory.status);
        let Ok(report) = self.selected.assessment() else {
            text.push_str(
                "  Opportunity assessment unavailable. Ranking and matches remain independent.\n",
            );
            return text;
        };
        Self::append_assessment(&mut text, report, &self.advisory);
        text
    }

    fn append_assessment(
        text: &mut String,
        report: &crate::intelligence::IntelligenceReport,
        advisory: &advisory::DiscoverAdvisory,
    ) {
        let selected = advisory
            .selected
            .map(|index| &report.recommendations()[index]);
        if let Some(check) = selected {
            let why = match check.action {
                ReviewAction::VerifyCanonicalIssue => {
                    "A duplicate label warrants checking which issue tracks the work."
                }
                ReviewAction::VerifyReportedFix => "A resolved label alone cannot confirm a fix.",
                ReviewAction::InvestigateWhichDeclarationIsRelevant => {
                    "Multiple candidates remain possible. Compare them with the behavior described in the issue."
                }
                ReviewAction::CheckLanguageUsage => {
                    "Language attribution is uncertain. Check how the project uses this path."
                }
                ReviewAction::InspectFilenameMatch => "Shared filename terms can be incidental.",
                ReviewAction::InspectReferencedLocation => {
                    "Check whether the referenced path or identifier participates in the reported behavior."
                }
                _ => unreachable!("Discover admits only opportunity actions"),
            };
            let _ = writeln!(
                text,
                "  {}. {why}",
                opportunity_action(check.action).unwrap()
            );
        }
        for limit in report.limitations() {
            let label = match limit {
                Uncertainty::Evidence(EvidenceUncertainty::EvidenceTruncated) => {
                    "Collection or assessment limits were reached. Additional evidence may have been omitted"
                }
                _ => opportunity_uncertainty(limit),
            };
            let _ = writeln!(text, "  Limit: {label}.");
        }
        if report.findings().is_empty() {
            text.push_str("  No supporting findings retained. Missing evidence is neutral.\n");
            return;
        }
        text.push_str("\nEvidence and uncertainty\n");
        let cited = |f: &crate::intelligence::ContributionFinding| {
            selected.is_some_and(|check| check.findings.contains(&f.id))
        };
        // Show every selected citation first, using the original report numbering.
        let findings = report.findings();
        let rows = findings.iter().enumerate();
        let mut shown = 0;
        let mut cited_shown = 0;
        for (index, finding) in rows.clone().filter(|(_, f)| cited(f)).chain(
            rows.filter(|(_, f)| !cited(f))
                .take(OPPORTUNITY_FINDING_DISPLAY_LIMIT),
        ) {
            let selected_row = cited(finding);
            let mut block = format!(
                "  Opportunity/F{}  {}{}  {}\n",
                index + 1,
                advisory::support(finding.support),
                if selected_row {
                    " (selected check)"
                } else {
                    ""
                },
                detail_field(&finding.id.subject)
            );
            for id in finding
                .evidence
                .iter()
                .take(OPPORTUNITY_EVIDENCE_DISPLAY_LIMIT)
            {
                let detail = match id.record().observation() {
                    Observation::Declaration {
                        language,
                        identifier,
                        path,
                        range,
                        ..
                    } => format!(
                        "{language:?} declaration {identifier} at {path}:{}-{}",
                        range.start_line, range.end_line
                    ),
                    other => opportunity_evidence(other)
                        .unwrap_or_else(|| "Evidence detail unavailable".into()),
                };
                let _ = writeln!(block, "    Recorded: {}", detail_field(&detail));
            }
            if finding.evidence.len() > OPPORTUNITY_EVIDENCE_DISPLAY_LIMIT {
                let _ = writeln!(
                    block,
                    "    {} evidence items omitted from display.",
                    finding.evidence.len() - OPPORTUNITY_EVIDENCE_DISPLAY_LIMIT
                );
            }
            for limit in &finding.uncertainties {
                let _ = writeln!(block, "    Uncertain: {}.", opportunity_uncertainty(limit));
            }
            // Reserve space for the omission notice and keep each citation intact.
            if text.chars().count() + block.chars().count() > 12_000 - 200 {
                break;
            }
            text.push_str(&block);
            shown += 1;
            cited_shown += usize::from(selected_row);
        }
        if shown < findings.len() {
            let omitted = selected.map_or(0, |r| r.findings.len()) - cited_shown;
            let _ = writeln!(
                text,
                "{} findings omitted from display, including {omitted} selected citations.",
                findings.len() - shown
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::DiscoveryReport;
    use crate::intelligence::plan::GuidedOpportunity;
    use crate::intelligence::{
        Claim, ClaimSupport, ContributionFinding, ContributionSubject, EvidenceRecord, FindingId,
        Impact, IntelligenceReport, Layer, Recommendation, plan::tests::discovery,
    };

    fn entry(d: &DiscoveryReport) -> Entry<'_> {
        Entry::new(GuidedOpportunity::displayed(d, 1).next().unwrap())
    }

    #[test]
    fn ambiguity_preserves_strong_textual_confidence_and_both_declarations() {
        let d = discovery();
        let e = entry(&d);
        let text = e.explanation();
        assert_eq!(text, e.explanation());
        assert_eq!(e.selected.member().ranking.confidence, 85);
        assert!(text.contains("Confidence 85"));
        assert!(text.contains("Multiple candidates remain possible"));
        assert!(text.contains("observed  refresh_cache"));
        assert!(text.contains("inferred lead (selected check)  refresh_cache"));
        for path in ["src/lib.rs:3", "src/other.rs:1"] {
            assert!(text.contains(&format!("declaration refresh_cache at {path}")));
        }
        assert!(text.contains("relationships 1"));
        assert!(text.contains("cannot establish relevance"));
    }

    #[test]
    fn competing_labels_keep_the_original_check_and_both_observations() {
        let mut d = discovery();
        d.opportunities[0].issue.labels = vec!["resolved".into(), "duplicate".into()];
        let text = entry(&d).explanation();
        assert!(text.contains("Verify the canonical issue"));
        assert!(text.contains("observed (selected check)  duplicate"));
        assert!(text.contains("observed  resolved"));
        assert!(!text.contains("Verify the reported fix"));
        assert!(!text.contains("contradict"));
    }

    #[test]
    fn unavailable_parsing_limits_the_finding_without_changing_rank() {
        let mut d = discovery();
        let rank = d.opportunities[0].ranking.clone();
        for record in &mut d.opportunities[0].structural_evidence {
            record.parse_status = Some(crate::analysis::structural::ParseStatus::NotParsed);
        }
        let text = entry(&d).explanation();
        assert!(text.contains("this file was not parsed"));
        assert!(!text.contains("assessment unavailable"));
        assert_eq!(rank, d.opportunities[0].ranking);
    }

    #[test]
    fn token_limit_does_not_prove_matching_evidence_was_lost() {
        let mut d = discovery();
        let a = &d.analysis;
        let discover = |issues: &[crate::github::GitHubIssue]| {
            crate::discovery::discover_opportunities_with_structural(
                issues,
                &a.repository,
                &a.module_index,
                &a.symbols,
                &a.imports,
                &a.architecture,
                &a.structural_index(),
            )
        };
        // Only "lib" matches. Plain body tokens sort after it and skip identifier lookup.
        d.issues[0].title = "lib".into();
        d.issues[0].body = (0..63)
            .map(|i| format!("zzunused{i:02}"))
            .collect::<Vec<_>>()
            .join(" ");
        let at_limit = discover(&d.issues);
        assert!(!at_limit[0].structural_evidence_truncated);
        assert!(!at_limit[0].structural_evidence.is_empty());

        d.issues[0].body.push_str(" zzunused63 zzunused64");
        d.opportunities = discover(&d.issues);
        let op = &d.opportunities[0];
        assert!(op.structural_evidence_truncated);
        assert_eq!(op.structural_evidence, at_limit[0].structural_evidence);
        let text = entry(&d).explanation();
        assert!(text.contains("Structural evidence collection was truncated."));
        assert!(text.contains(
            "Collection or assessment limits were reached. Additional evidence may have been omitted."
        ));
        assert!(!text.contains("excluded evidence"));
        assert!(!text.contains("omitted from display"));
    }

    #[test]
    fn empty_collection_limits_and_failure_are_distinct() {
        let mut d = discovery();
        d.opportunities[0].structural_evidence.clear();
        let empty = entry(&d).explanation();
        assert!(empty.contains("No supporting findings retained"));
        assert!(empty.contains("Confidence 85"));
        assert!(!empty.contains("assessment unavailable"));
        assert!(!empty.contains("omitted from display"));
        d.opportunities[0].structural_evidence_truncated = true;
        let truncated = entry(&d).explanation();
        assert!(truncated.contains("collection was truncated"));
        assert!(!truncated.contains("omitted from display"));
        d.opportunities[0].issue.updated_at.clear();
        let failed = entry(&d).explanation();
        assert!(failed.contains("Opportunity assessment unavailable"));
        assert!(!failed.contains("No supporting findings"));
        assert!(failed.contains("refresh_cache"));
    }

    #[test]
    fn selected_paths_outside_the_display_window_keep_all_original_citations() {
        let d = discovery();
        let opportunity = &d.opportunities[0];
        let subject = ContributionSubject::new(&d.github_repository, &opportunity.issue).unwrap();
        let mut evidence = Vec::new();
        let mut findings = Vec::new();
        for i in 0..10 {
            let path = format!("src/file{i}.rs");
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
        let check = Recommendation {
            action: ReviewAction::InspectReferencedLocation,
            findings: vec![findings[9].id.clone(), findings[7].id.clone()],
        };
        let report = IntelligenceReport::new(
            Layer::Opportunity,
            subject,
            evidence,
            findings,
            vec![check],
            vec![],
        )
        .unwrap();
        let advisory = advisory::discover_advisory(Ok(&report));
        let mut text = String::new();
        Entry::append_assessment(&mut text, &report, &advisory);
        for i in [7, 9] {
            assert!(text.contains(&format!("Opportunity/F{}  observed (selected check)  src/file{i}.rs\n    Recorded: issue reference src/file{i}.rs", i+1)));
        }
        assert!(text.contains("2 findings omitted from display, including 0 selected citations"));
        assert!(!text.contains("collection was truncated"));
    }

    #[test]
    fn hostile_match_and_finding_fields_stay_on_bounded_lines() {
        let mut d = discovery();
        let op = &mut d.opportunities[0];
        let hostile = format!("bad\nFake:\x1b]8;;link\x07\u{202e}{}", "x".repeat(2000));
        op.matches[0].file = hostile.clone();
        op.matches[0].symbol = Some(hostile.clone());
        op.matches[0].evidence = vec![hostile.clone()];
        for record in &mut op.structural_evidence {
            if record.declaration_id.is_some() {
                record.file = Some(hostile.clone());
            }
        }
        let text = entry(&d).explanation();
        assert!(text.contains("inferred lead (selected check)"));
        assert!(text.contains(r"bad\nFake:\x1b"));
        assert!(!text.contains(['\x1b', '\x07', '\u{202e}']));
        assert!(!text.contains("\nFake:"));
        assert!(!text.contains(&"x".repeat(181)));
        assert!(text.chars().count() <= 12_000);
    }
}
