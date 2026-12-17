//! Presentation only. Approval still renders the complete validated preview.
use crate::analysis::evidence_reporting::{EvidenceUncertainty, evidence_uncertainty_label};
use crate::application::patch_review::ValidatedReview;
use crate::intelligence::patch::correspondence::{Assessment, Review, evaluate};
use crate::intelligence::plan::intent::IntentOperation;
use crate::intelligence::{Claim, Observation, ReviewAction, Uncertainty};
use crate::terminal::escape::single_line;
use std::fmt::Write;

const MAX_SECTION: usize = 12_000;

fn field(text: &str) -> String {
    let escaped = single_line(text);
    let mut chars = escaped.chars();
    let mut value: String = chars.by_ref().take(180).collect();
    if chars.next().is_some() {
        value.push_str("… [shortened]");
    }
    value
}

fn assessment(value: Assessment) -> &'static str {
    use Assessment::*;
    match value {
        Direct => "Direct correspondence — path and accepted operation kind match",
        Planned => "Planned location — the plan names this path without a matching edit kind",
        Indirect => "Indirect evidence — candidate relevance is inferred",
        KindMismatch => "Operation-kind mismatch — the stated edit conflicts with this operation",
        OutsideRecordedScope => "Outside recorded scope — no matching edit, location or candidate",
        UnableToAssess => "Unable to assess — evidence is insufficient or ambiguous",
        UnmatchedIntent => "Unmatched intent — no validated operation at this path",
        UntouchedLocation => "Untouched planned location — investigation may be sufficient",
        UntouchedCandidate => "Untouched candidate — this lead may be exploratory",
    }
}

fn advice(action: Review) -> &'static str {
    use Review::*;
    match action {
        InspectEditAgainstStatement => "Compare the diff with the stated change.",
        CheckOperationNecessityAtLocation => "Check why this file needs the edit.",
        VerifyCandidateRelevance => "Verify the link to the requested change.",
        ReconcileOperationKinds => "Reconcile the stated and proposed operation kinds.",
        ExplainAdditionalPath => "Check why this additional path is needed.",
        CheckMissingOrAmbiguousEvidence => "Inspect the missing or ambiguous evidence.",
        CheckWhetherEditWasDeferred => "Check whether the change was deferred.",
        CheckWhetherLocationRequiredAnEdit => "Check whether this location needed an edit.",
        CheckWhetherCandidateWasExploratory => "Check whether this candidate needs investigation.",
    }
}

fn limitation(value: Uncertainty) -> String {
    use Uncertainty::*;
    match value {
        Evidence(e) => evidence_uncertainty_label(e),
        DiscoveryEvidenceTruncated => "discovery evidence was truncated",
        PlanMapTruncated(reason) => {
            return match reason {
                Some(r) => format!("plan evidence was truncated ({r:?})"),
                None => "plan evidence was truncated".into(),
            };
        }
        ReportOutputTruncated => "finding limit reached, some untouched paths were omitted",
        CoverageDetailsOmitted => "path analysis details were omitted",
        LanguageUnverified => "language unverified",
        PathParseStateUnavailable => "parse state unavailable",
        PathScopeUnavailable => "some candidates lack reliable paths",
        LegacyMetadataUnavailable => "legacy plan metadata unavailable",
        OriginalReviewContextUnavailable => "original review context unavailable",
        InventoryUnavailable => "inventory unavailable",
        InventoryIncomplete => "inventory incomplete",
        RepositoryParseIncomplete => "repository parsing incomplete",
        RepositoryExclusions => "repository exclusions limit coverage",
    }
    .into()
}

pub(super) fn render(review: &ValidatedReview<'_>) -> String {
    let mut out = String::from("PATCH INTELLIGENCE (advisory)\n");
    let Ok((patch, _, intent)) = review.inputs() else {
        out.push_str("Review unavailable — original plan binding missing or intent mismatched. Intent correspondence unavailable.\n");
        return out;
    };
    if intent.is_none() {
        out.push_str("Intent correspondence unavailable — no accepted change intent supplied.\n");
    }
    let Ok(report) = evaluate(review) else {
        out.push_str("Review unavailable — could not verify the original evidence.\n");
        return out;
    };
    if report.findings().is_empty() {
        out.push_str("Review unavailable — no correspondence findings to display.\n");
        return out;
    }
    out.push_str("Path and kind matches cannot establish correctness, causality or maintainer acceptance.\nUntouched paths may be investigation leads. Impact is unassessed.\n");
    let _ = writeln!(
        out,
        "Plan SHA-256: {} (zero-based plan indices)",
        patch.workspace().plan_sha256
    );
    for limit in report.limitations() {
        let _ = writeln!(out, "  Limit: {}", limitation(*limit));
    }

    // Reserve space for the omission notice. Keep conflicts and operations ahead of
    // untouched paths, and display complete findings before longer descriptions.
    let mut findings: Vec<_> = report.findings().iter().collect();
    findings.sort_by_key(|f| match f.id.claim {
        Claim::Patch(Assessment::KindMismatch) => 0,
        Claim::Patch(
            Assessment::UnmatchedIntent
            | Assessment::UntouchedCandidate
            | Assessment::UntouchedLocation,
        ) => 2,
        _ => 1,
    });
    let mut descriptions = Vec::new();
    let mut omitted = 0;
    let mut conflicts = 0;
    for (i, finding) in findings.iter().enumerate() {
        let Claim::Patch(category) = finding.id.claim else {
            continue;
        };
        let Some(row) = finding
            .evidence
            .iter()
            .find_map(|id| match id.record().observation() {
                Observation::PatchComparison(row) => Some(row),
                _ => None,
            })
        else {
            continue;
        };
        let number = i + 1;
        let mut block = format!(
            "\n  F{number} {} — {}\n",
            field(row.path()),
            assessment(category)
        );
        if let Some((index, change)) = patch
            .changes()
            .iter()
            .enumerate()
            .find(|(_, c)| c.path() == row.path())
        {
            let kind = if change.is_new_file() {
                "Create"
            } else {
                "Replace"
            };
            let _ = write!(block, "    Evidence: operation {} ({kind})", index + 1);
        } else {
            let _ = write!(
                block,
                "    Evidence: checked the full patch (operation count {})",
                patch.changes().len()
            );
        }
        for kind in [
            IntentOperation::Add,
            IntentOperation::Modify,
            IntentOperation::Delete,
        ] {
            if row.edits().iter().any(|e| e.operation == kind) {
                let _ = write!(block, ", accepted {kind:?}");
            }
        }
        if !row.contextual_edits().is_empty() {
            let _ = write!(
                block,
                ", {} description-only statement(s)",
                row.contextual_edits().len()
            );
        }
        if let Some(index) = row.location_index() {
            let _ = write!(block, ", plan location {index}");
        }
        if let Some(index) = row.candidate_index() {
            let _ = write!(block, ", candidate {index}");
        }
        block.push('\n');
        for (basis, (candidate, item)) in &row.scope().witnesses {
            let _ = writeln!(
                block,
                "    {basis:?} lead (candidate {candidate}, evidence {item})"
            );
        }
        for u in &finding.uncertainties {
            if !report.limitations().contains(u)
                && *u != Uncertainty::Evidence(EvidenceUncertainty::CausalityUnverified)
            {
                let _ = writeln!(block, "    Limit: {}", limitation(*u));
            }
        }
        if let Some(ReviewAction::Patch(action)) = report
            .recommendations()
            .iter()
            .find(|r| r.findings.contains(&finding.id))
            .map(|r| r.action)
        {
            let _ = writeln!(block, "    Review: {}", advice(action));
        }
        if out.chars().count() + block.chars().count() > MAX_SECTION - 180 {
            omitted += 1;
            conflicts += usize::from(category == Assessment::KindMismatch);
            continue;
        }
        out.push_str(&block);
        for edit in row.edits().iter().chain(row.contextual_edits()) {
            if let Some(text) = &edit.description {
                let label = match edit.operation {
                    IntentOperation::Unspecified => "Context only (Unspecified)",
                    IntentOperation::Add => "Add",
                    IntentOperation::Modify => "Modify",
                    IntentOperation::Delete => "Delete",
                };
                descriptions.push(format!("  F{number} {label}: {}\n", field(text)));
            }
        }
    }
    let mut hidden = 0;
    for line in descriptions {
        if out.chars().count() + line.chars().count() <= MAX_SECTION - 180 {
            out.push_str(&line);
        } else {
            hidden += 1;
        }
    }
    if omitted + hidden > 0 {
        let _ = writeln!(
            out,
            "  Display limit: {omitted} findings omitted (including {conflicts} kind conflicts), {hidden} additional descriptions omitted."
        );
    }
    out
}
