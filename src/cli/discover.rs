//! Guided Discover is confined to the interactive home menu.
mod explanation;

use super::{
    DISPLAYED_OPPORTUNITY_LIMIT, advisory, bounded_report_text, coverage_text, detail_field,
    render_opportunity_intelligence, structural_discovery_evidence_lines,
};
use crate::analysis::evidence_reporting::EvidenceCoverageSummary;
use crate::application::DiscoveryReport;
use crate::intelligence::plan::GuidedOpportunity;
use crate::terminal::{escape::single_line, menu, presentation};
use std::fmt::Write;

struct Entry<'a> {
    selected: GuidedOpportunity<'a>,
    advisory: advisory::DiscoverAdvisory,
}

impl<'a> Entry<'a> {
    fn new(selected: GuidedOpportunity<'a>) -> Self {
        let advisory = advisory::discover_advisory(selected.assessment());
        Self { selected, advisory }
    }

    fn summary(&self) -> String {
        let op = self.selected.member();
        let issue = &op.issue;
        let mut text = format!(
            "#{}  {}\n{}\n",
            issue.number,
            detail_field(&issue.title),
            detail_field(&issue.url)
        );
        if issue.body.trim().is_empty() {
            text.push_str("No issue description provided.\n");
        } else {
            let body = bounded_report_text(&issue.body, 280);
            let _ = writeln!(
                text,
                "{}",
                detail_field(&body.split_whitespace().collect::<Vec<_>>().join(" "))
            );
        }
        let _ = writeln!(
            text,
            "Updated {}  |  {} comments  |  Active work unknown",
            detail_field(&issue.updated_at),
            issue.comments
        );
        let _ = writeln!(
            text,
            "Ranking score {}/100 (heuristic, not a probability)\n\n{}",
            op.ranking.score, self.advisory.text
        );
        self.explain_rank(&mut text);
        if let Some(lead) = op.matches.first() {
            let _ = write!(text, "\nFirst heuristic lead: {}", detail_field(&lead.file));
            if let Some(line) = lead.line {
                let _ = write!(text, ":{line}");
            }
        } else {
            text.push_str("\nNo legacy code match. Other evidence may still be available.");
        }
        let _ = write!(
            text,
            "\nStructural records: {}",
            op.structural_evidence.len()
        );
        if op.structural_evidence_truncated {
            text.push_str(" (collection truncated)");
        }
        if let Some(path) = op
            .structural_evidence
            .iter()
            .find_map(|e| e.file.as_deref())
        {
            let _ = write!(text, "\nFirst structural location: {}", detail_field(path));
        }
        if let Ok(report) = self.selected.assessment() {
            if !report.limitations().is_empty()
                || report
                    .findings()
                    .iter()
                    .any(|f| !f.uncertainties.is_empty())
            {
                text.push_str("\nLimits or uncertainties recorded. See Evidence.");
            }
        }
        text
    }

    fn evidence(&self) -> String {
        let op = self.selected.member();
        let mut text = format!("#{}  Ranking rationale\n", op.issue.number);
        for reason in &op.ranking.rationale {
            let _ = writeln!(text, "  {}", detail_field(reason));
        }
        text.push('\n');
        match self.selected.assessment() {
            Ok(report) => text.push_str(&render_opportunity_intelligence(report, true)),
            Err(_) => text.push_str("Opportunity assessment unavailable for this issue."),
        }
        text
    }

    fn write_matches(&self, text: &mut String) {
        for m in &self.selected.member().matches {
            let _ = write!(text, "  {}", detail_field(&m.file));
            if let Some(line) = m.line {
                let _ = write!(text, ":{line}");
            }
            if let Some(symbol) = &m.symbol {
                let _ = write!(text, "  {}", detail_field(symbol));
            }
            let _ = writeln!(text, "  (relevance {})", m.relevance);
            for reason in &m.evidence {
                let _ = writeln!(text, "    {}", detail_field(reason));
            }
        }
    }

    fn locations(&self) -> String {
        let op = self.selected.member();
        let mut text = format!("#{}  Legacy match leads (heuristic)\n", op.issue.number);
        if op.matches.is_empty() {
            text.push_str("  No location matched the issue text.\n");
        }
        self.write_matches(&mut text);
        text.push_str("\nStructural context (adjacency alone does not establish relevance)\n");
        if op.structural_evidence.is_empty() {
            text.push_str("  No structural records retained.\n");
        }
        let mut shown = 0;
        let mut remaining = 12_000usize.saturating_sub(text.chars().count() + 160);
        for record in op.structural_evidence.iter().take(12) {
            let mut block = format!(
                "  {}\n",
                detail_field(record.file.as_deref().unwrap_or("Path unknown"))
            );
            if let Some(id) = &record.declaration_id {
                let _ = writeln!(block, "    Declaration: {}", detail_field(&id.0));
            }
            for line in structural_discovery_evidence_lines(record) {
                let _ = writeln!(block, "    {}", single_line(&line));
            }
            let Some(left) = remaining.checked_sub(block.chars().count()) else {
                break;
            };
            remaining = left;
            text.push_str(&block);
            shown += 1;
        }
        if op.structural_evidence.len() > shown {
            let _ = writeln!(
                text,
                "{} additional records omitted from display.",
                op.structural_evidence.len() - shown
            );
        }
        if op.structural_evidence_truncated {
            text.push_str("Structural evidence collection was truncated.");
        }
        text
    }
}

fn overview(report: &DiscoveryReport, coverage: &EvidenceCoverageSummary, shown: usize) -> String {
    let repo = &report.github_repository;
    let mut text = format!(
        "{}/{}  @ {}\n{} opportunities  |  {} shown in rank order\nInventory {}  |  Traversal warnings: {}",
        detail_field(&repo.owner),
        detail_field(&repo.name),
        detail_field(&repo.commit),
        report.opportunities.len(),
        shown,
        if !coverage.inventory_available {
            "unavailable"
        } else if coverage.inventory_truncated {
            "truncated"
        } else {
            "available"
        },
        coverage.traversal_warning_count,
    );
    if coverage.languages.iter().any(|l| {
        l.partial_parse_files > 0
            || l.failed_parse_files > 0
            || l.not_parsed_files > 0
            || l.inventory_only_candidates > 0
    }) {
        text.push_str("  |  Parsing incomplete");
    }
    if coverage.details_truncated {
        text.push_str("  |  Coverage details limited");
    }
    if shown == 0 {
        text.push_str("\nNo open issues were returned by GitHub.");
    } else {
        text.push_str(
            "\nThese are investigation leads. Check suitability and active work on GitHub.",
        );
    }
    text
}

pub(super) fn run(report: &DiscoveryReport) -> Result<(), String> {
    browse(
        report,
        crate::application::review_activity,
        |title, text, choices, current| {
            presentation::section_title(title);
            presentation::block(text);
            menu::choose("Navigate", choices, current)
        },
    )
}

fn browse(
    report: &DiscoveryReport,
    activity: impl Fn(
        &crate::github::GitHubRepository,
        &crate::github::GitHubIssue,
        &crate::intelligence::plan::PlanReview,
    ) -> crate::github::activity::Activity,
    mut select: impl FnMut(&str, &str, &[&str], usize) -> Result<Option<usize>, String>,
) -> Result<(), String> {
    let coverage = &report.coverage;
    let mut entries: Vec<_> = GuidedOpportunity::displayed(report, DISPLAYED_OPPORTUNITY_LIMIT)
        .map(Entry::new)
        .collect();
    let intro = overview(report, coverage, entries.len());
    let labels: Vec<_> = entries
        .iter()
        .enumerate()
        .map(|(rank, entry)| {
            let issue = &entry.selected.member().issue;
            format!(
                "{}. #{} {}",
                rank + 1,
                issue.number,
                bounded_report_text(&issue.title, 100)
            )
        })
        .collect();
    let mut choices: Vec<_> = labels.iter().map(String::as_str).collect();
    choices.extend(["Coverage", "Home"]);
    let mut current = 0;
    loop {
        let Some(index) = select("Discover", &intro, &choices, current)? else {
            return Ok(());
        };
        if index == entries.len() {
            let details = coverage_text(coverage, true)
                .iter()
                .map(|line| single_line(line))
                .collect::<Vec<_>>()
                .join("\n");
            select("Repository coverage", &details, &["Back to list"], 0)?;
            continue;
        }
        if index > entries.len() {
            return Ok(());
        }
        current = index;
        loop {
            let mut actions = vec!["Evidence", "Code locations"];
            if current + 1 < entries.len() {
                actions.push("Next issue");
            }
            if current > 0 {
                actions.push("Previous issue");
            }
            actions.extend(["Explain", "Review plan and prepare", "Back to list"]);
            let entry = &mut entries[current];
            let Some(action) = select("Opportunity", &entry.summary(), &actions, 0)? else {
                break;
            };
            match actions[action] {
                "Evidence" => {
                    select("Evidence", &entry.evidence(), &["Back to issue"], 0)?;
                }
                "Code locations" => {
                    select("Code locations", &entry.locations(), &["Back to issue"], 0)?;
                }
                "Explain" => {
                    select("Explain", &entry.explanation(), &["Back to issue"], 0)?;
                }
                "Review plan and prepare" => {
                    let issue = &entry.selected.member().issue;
                    let review = entry.selected.review();
                    let snapshot = activity(&report.github_repository, issue, review);
                    let decision = crate::intelligence::readiness::decide(review, issue, &snapshot);
                    println!("{}", super::guided::summary(review, &snapshot, &decision));
                    if decision.stop.is_some() {
                        presentation::information(
                            "Stopped before workspace creation. Use Start to inspect the evidence.",
                        );
                        continue;
                    }
                    super::print_review_with_summary(review, advisory::prepare(review));
                    if let Err(error) = super::prepare_reviewed_workspace(
                        &report.github_repository,
                        review.plan(),
                        None,
                        None,
                        super::Preparation::Only,
                    ) {
                        presentation::error(&error);
                    }
                }
                "Next issue" => current += 1,
                "Previous issue" => current -= 1,
                _ => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn browse(
        report: &DiscoveryReport,
        select: impl FnMut(&str, &str, &[&str], usize) -> Result<Option<usize>, String>,
    ) -> Result<(), String> {
        super::browse(
            report,
            |_, _, _| crate::github::activity::Activity {
                state: Some("open".into()),
                ..Default::default()
            },
            select,
        )
    }
    use crate::intelligence::{opportunity::EVALUATIONS, plan::tests::discovery};

    fn rank(d: &mut DiscoveryReport) {
        let a = &d.analysis;
        let index = a.structural_index();
        d.coverage = crate::analysis::evidence_reporting::build_evidence_coverage(&index).into();
        d.opportunities = crate::discovery::discover_opportunities_with_structural(
            &d.issues,
            &a.repository,
            &a.module_index,
            &a.symbols,
            &a.imports,
            &a.architecture,
            &index,
        );
    }

    #[test]
    fn guided_prepare_reviews_exact_selection_and_returns_after_refusal() {
        const CHILD: &str = "HECATE_TEST_GUIDED_PREVIEW";
        if std::env::var_os(CHILD).is_some() {
            let mut d = crate::intelligence::readiness::credible_fixture();
            let mut second = d.opportunities[0].clone();
            second.issue.labels = vec!["selected-row".into()];
            d.opportunities.push(second);
            let before = EVALUATIONS.get();
            let decisions = advisory::SELECTIONS.get();
            let mut visits = 0;
            browse(&d, |title, _, choices, current| {
                visits += 1;
                Ok(match visits {
                    1 => Some(1),
                    2 | 3 => {
                        assert_eq!(title, "Opportunity");
                        Some(
                            choices
                                .iter()
                                .position(|a| *a == "Review plan and prepare")
                                .unwrap(),
                        )
                    }
                    4 => Some(choices.iter().position(|a| *a == "Explain").unwrap()),
                    5 => {
                        assert_eq!(title, "Explain");
                        None
                    }
                    6 => None,
                    7 => {
                        assert_eq!(title, "Discover");
                        assert_eq!(current, 1);
                        None
                    }
                    _ => unreachable!(),
                })
            })
            .unwrap();
            assert_eq!(visits, 7);
            assert_eq!(EVALUATIONS.get() - before, 2);
            assert_eq!(advisory::SELECTIONS.get() - decisions, 2);
            return;
        }
        let root =
            std::env::temp_dir().join(format!("hecate-guided-refusal-{}", std::process::id()));
        assert!(!root.exists());
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "cli::discover::tests::guided_prepare_reviews_exact_selection_and_returns_after_refusal", "--nocapture"])
            .env(CHILD, "1")
            .env("HECATE_WORKSPACE_DIR", &root)
            .stdin(std::process::Stdio::null()).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(text.matches("Labels: selected-row").count(), 2);
        assert_eq!(
            text.matches("Cancelled. No workspace files were created.")
                .count(),
            2
        );
        assert!(!text.contains("Workspace created") && !root.exists());
    }

    #[test]
    fn reviewing_twice_reuses_the_plan_base_assessment_and_discover_decision() {
        let d = discovery();
        let before = EVALUATIONS.get();
        let decisions = advisory::SELECTIONS.get();
        let mut entry = Entry::new(GuidedOpportunity::displayed(&d, 1).next().unwrap());
        let original = (entry.summary(), entry.evidence(), entry.explanation());
        let review = entry.selected.review();
        let plan = std::ptr::from_ref(review.plan());
        let base = review.base().unwrap().findings().as_ptr();
        assert_eq!(
            original,
            (entry.summary(), entry.evidence(), entry.explanation())
        );
        let again = entry.selected.review();
        assert!(std::ptr::eq(plan, again.plan()));
        assert_eq!(base, again.base().unwrap().findings().as_ptr());
        assert_eq!(EVALUATIONS.get() - before, 1);
        assert_eq!(advisory::SELECTIONS.get() - decisions, 1);
    }

    #[test]
    fn browsing_reuses_the_ranked_ten_and_their_issue_specific_advice() {
        let mut d = discovery();
        d.issues = (1..=11)
            .rev()
            .map(|number| {
                let mut issue = d.issues[0].clone();
                issue.number = number;
                issue.url = format!("{}/issues/{number}", d.github_repository.url);
                issue.labels = vec![
                    if number % 2 == 0 {
                        "resolved"
                    } else {
                        "duplicate"
                    }
                    .into(),
                ];
                issue
            })
            .collect();
        rank(&mut d);
        let before = EVALUATIONS.get();
        let decisions = advisory::SELECTIONS.get();
        let mut steps = [
            ("Discover", Some(1)),
            ("Opportunity", Some(0)),
            ("Evidence", None),
            ("Opportunity", Some(4)),
            ("Explain", None),
            ("Opportunity", Some(2)),
            ("Opportunity", Some(0)),
            ("Evidence", Some(0)),
            ("Opportunity", Some(4)),
            ("Explain", Some(0)),
            ("Opportunity", Some(3)),
            ("Opportunity", Some(1)),
            ("Code locations", None),
            ("Opportunity", None),
            ("Discover", None),
        ]
        .into_iter();
        let mut position = 1;
        let mut visits = 0;
        let mut citation = String::new();
        browse(&d, |title, body, choices, current| {
            let (expected, selection) = steps.next().unwrap();
            assert_eq!(title, expected);
            assert_eq!(EVALUATIONS.get() - before, 10);
            assert_eq!(advisory::SELECTIONS.get() - decisions, 10);
            let op = &d.opportunities[position];
            let label = &op.issue.labels[0];
            match title {
                "Discover" => {
                    assert_eq!(current, visits);
                    visits += 1;
                    assert!(body.contains("11 opportunities"));
                    assert!(!body.contains("Review advisory"));
                    assert_eq!(choices.len(), 12);
                    for (rank, op) in d.opportunities.iter().take(10).enumerate() {
                        assert!(choices[rank].starts_with(&format!(
                            "{}. #{} ",
                            rank + 1,
                            op.issue.number
                        )));
                    }
                }
                "Opportunity" => {
                    assert!(body.starts_with(&format!("#{} ", op.issue.number)));
                    assert!(body.contains(&format!("Ranking score {}/100", op.ranking.score)));
                    citation = body
                        .split_whitespace()
                        .find(|s| s.starts_with("Opportunity/F"))
                        .unwrap()
                        .to_owned();
                    assert!(body.contains(&format!("issue carries label \"{label}\"")));
                    match selection.map(|i| choices[i]) {
                        Some("Next issue") => position += 1,
                        Some("Previous issue") => position -= 1,
                        _ => {}
                    }
                }
                "Evidence" => {
                    assert!(body.contains(&format!("{citation}  Observed: issue label {label}")));
                    assert!(body.contains(&op.ranking.rationale[0]));
                    assert!(body.contains("Uncertainty:"));
                }
                "Explain" => {
                    assert!(body.starts_with(&format!("#{} ", op.issue.number)));
                    assert!(
                        body.contains(&format!("{citation}  observed (selected check)  {label}"))
                    );
                    assert!(body.contains(&format!("issue carries label \"{label}\"")));
                }
                "Code locations" => {
                    assert!(body.contains("src/lib.rs"));
                    assert!(body.contains("Structural context"));
                }
                _ => unreachable!(),
            }
            Ok(selection)
        })
        .unwrap();
        assert_eq!(steps.len(), 0);
        assert_eq!(advisory::SELECTIONS.get() - decisions, 10);
        assert_eq!(EVALUATIONS.get() - before, 10);
        assert_eq!(position, 1);
        assert_eq!(visits, 2);
    }

    #[test]
    fn hostile_issue_and_coverage_fields_cannot_inject_layout() {
        use crate::inspection::{TraversalLimit, TraversalWarning};
        let mut d = discovery();
        let hostile = "bad\nWarning:\x1b]8;;link\x07\u{202e}";
        d.github_repository.name = hostile.into();
        d.issues[0].title = hostile.into();
        d.issues[0].body = String::new();
        d.analysis
            .repository
            .inventory
            .traversal_warnings
            .push(TraversalWarning {
                path: hostile.into(),
                limit: TraversalLimit::FileCount,
            });
        rank(&mut d);
        let mut steps = [Some(1), None, Some(0), Some(0), None, None, None].into_iter();
        browse(&d, |title, body, _, _| {
            assert!(!body.contains(['\x1b', '\x07', '\u{202e}']));
            assert!(!body.contains("\nWarning:"));
            match title {
                "Discover" => assert!(body.contains("Inventory truncated")),
                "Repository coverage" => assert!(body.contains(r"bad\nWarning:\x1b")),
                "Opportunity" => {
                    assert!(body.contains("No issue description"));
                    assert!(body.contains("No legacy code match"));
                    assert!(body.contains("Active work unknown"));
                }
                "Evidence" => {
                    assert!(body.contains("missing evidence is neutral"));
                    assert!(body.contains("Repository inventory is incomplete"));
                }
                _ => unreachable!(),
            }
            Ok(steps.next().unwrap())
        })
        .unwrap();
        assert_eq!(steps.len(), 0);
    }

    #[test]
    fn no_results_and_unavailable_assessments_remain_distinct() {
        let mut d = discovery();
        let start = EVALUATIONS.get();
        d.issues[0].updated_at.clear();
        rank(&mut d);
        let mut steps = [Some(0), Some(0), None, None, None].into_iter();
        browse(&d, |title, text, _, _| {
            match title {
                "Opportunity" => assert!(text.contains("Required assessment unavailable")),
                "Evidence" => assert!(text.contains("Opportunity assessment unavailable")),
                _ => {}
            }
            Ok(steps.next().unwrap())
        })
        .unwrap();
        assert_eq!(steps.len(), 0);
        d.issues.clear();
        rank(&mut d);
        browse(&d, |_, text, choices, _| {
            assert!(text.contains("No open issues"));
            assert_eq!(choices, ["Coverage", "Home"]);
            Ok(Some(1))
        })
        .unwrap();
        assert_eq!(EVALUATIONS.get() - start, 1);
    }
}
