//! Start from one issue and keep the same review through workspace creation.
use super::*;
use crate::intelligence::plan::{
    PlanReview,
    advisory::{Assessment, Outcome, PlanAdvisory, Role},
};
use crate::intelligence::readiness::{self, Decision, Relevance, Work};
use github::activity::Activity;
use terminal::presentation::{information, section_title};

#[cfg(test)]
mod tests;

pub(super) fn start(repository: &str, number: u64) -> Result<(), String> {
    github::GitHubClient::parse_repository(repository).map_err(|_| "Use a public repository URL like https://github.com/owner/repo and a separate issue number. No workspace was created.")?;
    if number == 0 {
        return Err("Enter an issue number greater than zero. No workspace was created.".into());
    }
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err("Start needs an interactive terminal for your choices. Run without pipes or redirection, or use hecate plan for a read-only report. No workspace was created.".into());
    }
    section_title("1. Investigate the issue");
    information(&format!(
        "Checking issue #{number}, the code, pull requests, discussion and recent commits on GitHub..."
    ));
    let checked_at = std::time::Instant::now();
    let (report, review, activity) = application::guided_issue(repository, number)
        .map_err(|e| format!("{e} Readiness is unknown. No workspace was created."))?;
    let Some((review, detailed)) =
        investigate_review(&report, review, &activity, terminal::menu::choose)?
    else {
        return Ok(());
    };
    section_title("4. Preview your workspace");
    information(
        "A workspace is a separate local copy. Its branch keeps your work apart from the project's main version. You can stop after creating it.",
    );
    let (plan, input) = review.into_patch_input();
    let repo = &report.github_repository;
    let root = std::path::absolute(workspace::default_workspace_root())
        .map_err(|_| "Check HECATE_WORKSPACE_DIR. No workspace was created.")?;
    let path = workspace::workspace_destination(repo, number, &root).map_err(|e| {
        format!("Could not preview the workspace. Check HECATE_WORKSPACE_DIR and folder permissions. No workspace was created. {e}")
    })?.path;
    if std::fs::symlink_metadata(&path).is_ok() {
        safe_line!(
            "This destination already exists and will not be overwritten: {}",
            path.display()
        );
        information(
            "To continue here, the saved scope and revision must match today's review. For a new copy set HECATE_WORKSPACE_DIR to a different folder.",
        );
        if terminal::menu::choose(
            "Existing workspace",
            &["Resume with my saved receipt", "Stop"],
            1,
        )? == Some(0)
        {
            return super::resume_checked(&path, Some((&plan, &repo.commit, checked_at)), detailed);
        }
        information("Stopped. No workspace was created or changed.");
        return Ok(());
    }
    let Some(workspace) = prepare_reviewed_workspace(repo, &plan, input, Some(&root), Preparation::Guided)
        .map_err(|e| {
            format!("{e}. Preparation stopped. No patch was applied. Preserve any files left behind. Check Git and folder permissions before retrying.")
        })? else {
        return Ok(());
    };
    let prepared = PreparedContribution {
        workspace,
        plan,
        resumed: false,
        checked_at: Some(checked_at),
    };
    let receipt = prepared.workspace.receipt().map_err(|e| {
        format!("Workspace created but the receipt is unavailable. No patch was applied. Preserve the folder. {e}")
    })?;
    super::proposal_menu(&prepared, &receipt, detailed)
}

pub(super) fn same_scope(
    saved: &planning::ContributionPlan,
    current: &planning::ContributionPlan,
) -> bool {
    saved.repository_url == current.repository_url
        && saved.issue_url == current.issue_url
        && saved.issue_number == current.issue_number
        && saved.issue_title == current.issue_title
        && saved.issue_body_sha256.is_some()
        && saved.issue_body_sha256 == current.issue_body_sha256
        && saved.interpretation == current.interpretation
        && saved.locations == current.locations
        && saved.change_justifications == current.change_justifications
}

// Only successful checks in this process count. Never trust a saved timestamp.
pub(super) fn ensure_fresh(
    checked: &mut Option<std::time::Instant>,
    check: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(300);
    if checked.is_some_and(|start| start.elapsed() < MAX_AGE) {
        return Ok(());
    }
    *checked = None;
    let start = std::time::Instant::now();
    check()?;
    if start.elapsed() >= MAX_AGE {
        return Err("The GitHub check took too long to establish current readiness. Retry when access improves.".into());
    }
    *checked = Some(start);
    Ok(())
}

pub(super) fn refresh(prepared: &PreparedContribution, detailed: bool) -> Result<(), String> {
    information("Checking the current issue, revision and competing work on GitHub...");
    let plan = &prepared.plan;
    reassess(
        plan,
        &prepared.workspace.commit,
        detailed,
        application::guided_issue(&plan.repository_url, plan.issue_number),
    )
}

fn reassess(
    saved: &planning::ContributionPlan,
    commit: &str,
    detailed: bool,
    fresh: Result<application::GuidedIssue, String>,
) -> Result<(), String> {
    let stale = "The saved decision may be stale. Check GitHub access and retry resume. Your workspace is preserved. No patch was applied.";
    let (report, review, activity) = fresh.map_err(|e| format!("{e} {stale}"))?;
    let issue = &report.opportunities
        [planning::opportunity_index(&report, saved.issue_number).map_err(|_| stale)?]
    .issue;
    let decision = readiness::decide(&review, issue, &activity);
    if decision.stop.is_some() {
        println!("{}", summary(&review, &activity, &decision));
    }
    if detailed {
        details(&activity, &decision);
    }
    if activity.state.is_none() || !activity.gaps.is_empty() {
        return Err(stale.into());
    }
    if decision.stop.is_some() {
        return Err("The current review does not support continuing. Your workspace is preserved. Review the issue before retrying. No patch was applied.".into());
    }
    if report.github_repository.commit != commit || !same_scope(saved, review.plan()) {
        return Err("The project revision or issue scope changed. Keep this workspace and use Start with a different HECATE_WORKSPACE_DIR to review a fresh copy. No patch was applied.".into());
    }
    information("The current issue and revision still support the saved scope.");
    Ok(())
}

fn investigate_review(
    report: &application::DiscoveryReport,
    review: PlanReview,
    activity: &Activity,
    choose: impl FnOnce(&str, &[&str], usize) -> Result<Option<usize>, String>,
) -> Result<Option<(PlanReview, bool)>, String> {
    let issue = &report.opportunities
        [planning::opportunity_index(report, review.plan().issue_number)?]
    .issue;
    let decision = readiness::decide(&review, issue, activity);
    section_title("2. Is this worth pursuing?");
    println!("{}", summary(&review, activity, &decision));
    let allowed = decision.stop.is_none();
    if allowed {
        section_title("3. Review the plan");
        for line in brief_plan(review.plan()) {
            information(&line);
        }
    }
    let options = if allowed {
        [
            "Preview a local workspace",
            "Show technical details for the plan and patch",
            "Cancel",
        ]
    } else {
        ["Stop without changes", "Show technical details", "Cancel"]
    };
    let detailed = match choose("Next step", &options, 0)? {
        Some(0) => false,
        Some(1) => {
            details(activity, &decision);
            if allowed {
                print_review_with_summary(&review, advisory::prepare(&review));
            } else {
                section_title("Investigation hints only. No contribution is recommended.");
                for note in review.plan().steps.iter().skip(planning::PLAN_ACTION_COUNT) {
                    safe_line!("  {note}");
                }
                let advice = advisory::hints(&review);
                let detail =
                    plan_detail_text(review.base(), PLAN_SECTION_LIMIT - advice.chars().count());
                print_evidence(
                    review.plan(),
                    review.coverage(),
                    &format!("{advice}{detail}"),
                );
            }
            true
        }
        _ => {
            information("Cancelled. No workspace was created.");
            return Ok(None);
        }
    };
    if !allowed {
        information("Stopped before workspace creation. No patch was requested.");
        return Ok(None);
    }
    Ok(Some((review, detailed)))
}

pub(super) fn has_path(plan: &planning::ContributionPlan) -> bool {
    !plan.locations.is_empty() || plan.change_justifications.iter().any(|c| c.path.is_some())
}

fn brief_plan(plan: &planning::ContributionPlan) -> Vec<String> {
    let mut lines = vec![format!(
        "Reported problem: {}",
        detail_field(&plan.issue_title)
    )];
    let path = match readiness::implementation_path(plan) {
        Ok(Some(path)) => path,
        Ok(None) => {
            lines.push("No confirmed link between the reported behavior and a code declaration. Ask for a failing example and the function used.".into());
            return lines;
        }
        Err(reason) => {
            lines.push(reason.into());
            return lines;
        }
    };
    let row = plan
        .change_justifications
        .iter()
        .find(|row| {
            row.path.as_deref() == Some(path)
                && readiness::relevance(plan, row) == Relevance::Implementation
        })
        .unwrap();
    let name = row
        .evidence
        .iter()
        .find_map(|e| match e {
            planning::ChangeEvidence::IssueReference {
                reference: planning::IssueReferenceKind::ExactIdentifier,
                detail,
            } => Some(detail_field(detail)),
            _ => None,
        })
        .unwrap_or_else(|| "the reported identifier".into());
    let location = row
        .source_range
        .as_ref()
        .map(|r| r.start_line)
        .or(row.line)
        .map_or_else(
            || detail_field(path),
            |line| format!("{}:{line}", detail_field(path)),
        );
    lines.push(format!("Inspect {name} in {location}. The report names code declared here. Trace its behavior against the report. We have not confirmed the cause."));
    if let Some(test) = plan
        .change_justifications
        .iter()
        .filter_map(|r| r.path.as_deref())
        .find(|p| crate::inspection::is_test_path(p))
    {
        lines.push(format!(
            "Check {} for a related test. Coverage of this case is unknown.",
            detail_field(test)
        ));
    } else {
        lines.push("No related test file was identified. Look for a test that exercises the reported behavior.".into());
    }
    lines.push(format!("Check the full report{} for a reproducible example. If it is missing, ask the reporter. Compare the same case before and after any change. {}",if plan.comments>0{" and comments"}else{""},detail_field(&plan.issue_url)));
    lines
}

pub(super) fn summary(review: &PlanReview, activity: &Activity, d: &Decision<'_>) -> String {
    render_summary(review, activity, d, Report::stdout().as_ref())
}

fn render_summary(
    review: &PlanReview,
    activity: &Activity,
    d: &Decision<'_>,
    report: Option<&Report>,
) -> String {
    let plan = review.plan();
    let title = format!(
        "#{}  {}  ({})",
        plan.issue_number,
        detail_field(&plan.issue_title),
        activity.state.as_deref().unwrap_or("state unknown")
    );
    let mut text = String::new();
    let finish = |activity_text: String, code: &str| {
        let next = d.stop.unwrap_or(
            "Worth investigating. Check the discussion before deciding to prepare a local copy.",
        );
        let Some(report) = report else {
            return format!("{title}\n{activity_text}{code}\n{next}");
        };
        let (mark, decision) = if d.stop.is_some() {
            (Mark::Error, "Stop here")
        } else {
            (Mark::Success, "Worth investigating")
        };
        let mut lines = vec![
            report.field(Mark::Info, "Issue", &title),
            report.field(mark, "Decision", decision),
        ];
        for (i, line) in activity_text.lines().enumerate() {
            let uncertain = !activity.gaps.is_empty()
                || activity.state.is_none()
                || d.pulls.iter().all(|m| m.work == Work::Reference);
            let mark = if uncertain {
                Mark::Uncertain
            } else {
                Mark::Finding
            };
            lines.push(if i == 0 {
                report.field(mark, "Activity", line.trim())
            } else {
                report.item(mark, "", line.trim(), 2)
            });
        }
        lines.push(report.field(
            if d.path.is_some() {
                Mark::Finding
            } else {
                Mark::Uncertain
            },
            "Code",
            code,
        ));
        lines.push(
            report.field(
                Mark::Next,
                "Next",
                d.stop
                    .unwrap_or("Check the discussion before deciding to prepare a local copy."),
            ),
        );
        lines.join("\n")
    };
    for m in d.pulls.iter().filter(|m| m.work != Work::Reference).take(2) {
        let state = match m.work {
            Work::Active => "Open",
            Work::Merged => "Merged",
            Work::Previous => "Closed without merging",
            Work::Reference => unreachable!(),
        };
        let _ = writeln!(
            text,
            "{state} pull request #{} | {}.\n  {}",
            m.pull.number,
            m.reason,
            detail_field(&m.pull.html_url)
        );
        if m.work == Work::Previous {
            text.push_str("This earlier attempt does not prove the problem was solved.\n");
        }
    }
    if let Some(reason) = &activity.recovery {
        let _ = writeln!(text, "{}", detail_field(reason));
    }
    if let Some(hint) = activity.unresolved.values().next() {
        let _ = writeln!(
            text,
            "Could not verify the current state of pull request #{}. Check {}",
            hint.number,
            detail_field(&hint.html_url)
        );
    }
    if let Some(m) = d.pulls.iter().find(|m| m.work == Work::Reference) {
        let _ = writeln!(
            text,
            "Possible match in {} pull request #{}. Its purpose is unclear. Check {}",
            detail_field(&m.pull.state),
            m.pull.number,
            detail_field(&m.pull.html_url)
        );
    }
    if activity.gaps.contains("GitHub resource not found") {
        text.push_str("GitHub could not find a requested record. Check that it is still public.\n");
    }
    if activity.gaps.contains("unreadable pull request search") {
        text.push_str("HECATE could not read GitHub's pull request search results.\n");
    } else if activity.gaps.contains("unreadable GitHub response") {
        text.push_str("HECATE could not read part of GitHub's response.\n");
    }
    if activity
        .gaps
        .contains("GitHub request failed or response incomplete")
    {
        text.push_str("A GitHub request failed. Check your connection and retry.\n");
    }
    if !activity.gaps.is_empty() || activity.state.is_none() {
        if !activity.missing.is_empty() {
            let _ = writeln!(
                text,
                "Checked the issue and code. Could not finish checking {}.",
                activity
                    .missing
                    .iter()
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        text.push_str("The check is incomplete. Competing work could not be verified.\n");
    } else if d.pulls.is_empty() && !d.commits.is_empty() && d.path.is_none() {
        text.push_str(
            "A recent change may already address this issue. Check the latest version.\n",
        );
    } else if d.pulls.is_empty() && d.commits.is_empty() {
        text.push_str("We found no matching pull request in the results GitHub returned. Other work may exist.\n");
    }
    if plan
        .labels
        .iter()
        .any(|l| l.eq_ignore_ascii_case("duplicate"))
    {
        text.push_str("A duplicate label suggests another issue may track this work.\n");
    }
    if d.path.is_none() {
        let code = if d.multiple_paths {
            "Several code locations fit. No single file was selected for history checks."
        } else if !has_path(plan) {
            "No file could be identified for a safe proposal.\n"
        } else if plan
            .change_justifications
            .iter()
            .any(|row| readiness::relevance(plan, row) == Relevance::Lead)
        {
            "The clues do not connect the reported behavior to a specific piece of code.\n"
        } else {
            "Only words or filenames matched. We could not identify where the behavior comes from.\n"
        };
        return finish(text, code.trim_end());
    }
    if let Some(user) = activity.assignees.first() {
        let _ = writeln!(
            text,
            "Already assigned to {}. Check with them first.",
            detail_field(user)
        );
    }
    if plan.labels.iter().any(|l| {
        matches!(
            l.to_ascii_lowercase().as_str(),
            "wontfix" | "invalid" | "in progress"
        )
    }) {
        text.push_str(
            "Project labels suggest the issue may be declined or in progress. Check its status.\n",
        );
    }
    if let Some((comment, team)) = d.hold.or_else(|| d.comments.last().copied()) {
        let _ = writeln!(
            text,
            "Review this {}comment before starting: {}",
            if team { "project team " } else { "" },
            detail_field(&comment.html_url)
        );
    }
    if let Some(commit) = d.commits.first() {
        let _ = writeln!(
            text,
            "A recent change may address this: {}",
            detail_field(&commit.html_url)
        );
    }
    let code = format!(
        "The report names code we located in {}. Check it first. The cause is still unconfirmed.",
        detail_field(d.path.unwrap_or_default())
    );
    if plan
        .labels
        .iter()
        .any(|l| l.eq_ignore_ascii_case("resolved"))
    {
        text.push_str("The issue is marked resolved. Verify the latest version.\n");
    }
    finish(text, &code)
}

pub(super) fn details(a: &Activity, d: &Decision<'_>) {
    section_title("GitHub activity and uncertainty");
    let quota = |n: Option<u64>| n.map_or_else(|| "unknown".to_string(), |v| v.to_string());
    let report = Report::stdout();
    let open = a.pulls.values().filter(|p| p.state == "open").count();
    if let Some(r) = &report {
        use Column::*;
        println!(
            "{}",
            r.table(
                [
                    ("GitHub activity", Text),
                    ("Count", Count),
                    ("Coverage", Text)
                ],
                &[
                    [
                        "Open PRs".into(),
                        open.to_string(),
                        "Open list and targeted lookups".into()
                    ],
                    [
                        "Closed PRs".into(),
                        (a.pulls.len() - open).to_string(),
                        "Recent sample and targeted lookups".into()
                    ],
                    [
                        "Comments".into(),
                        a.comments.len().to_string(),
                        "Issue discussion".into()
                    ],
                    [
                        "Commits".into(),
                        a.commits.len().to_string(),
                        "Recent history".into()
                    ],
                    [
                        "Search hits".into(),
                        a.search_hits.len().to_string(),
                        "Distinct records read".into()
                    ],
                    [
                        "Selected PRs".into(),
                        a.enriched.len().to_string(),
                        "Additional checks sampled".into()
                    ],
                ]
            )
        );
    }
    if let Some(r) = &report {
        println!(
            "\n{}",
            r.fields(&[
                (
                    "Requests left",
                    format!("Core {} / Search {}", quota(a.quotas.0), quota(a.quotas.1))
                ),
                (
                    "Evidence received",
                    a.checked.iter().copied().collect::<Vec<_>>().join(", ")
                ),
                (
                    "Issue author",
                    a.author.as_deref().unwrap_or("unknown").to_string()
                ),
                ("Assignees", detail_field(&a.assignees.join(", "))),
                (
                    "Milestone",
                    a.milestone
                        .as_deref()
                        .unwrap_or("none recorded")
                        .to_string()
                ),
            ])
        );
    } else {
        safe_line!(
            "Remaining requests | Core: {} | Search: {}",
            quota(a.quotas.0),
            quota(a.quotas.1)
        );
        safe_line!(
            "Evidence received: {}",
            a.checked.iter().copied().collect::<Vec<_>>().join(", ")
        );
        safe_line!(
            "Issue author: {} | Assignees: {} | Milestone: {}",
            a.author.as_deref().unwrap_or("unknown"),
            detail_field(&a.assignees.join(", ")),
            a.milestone.as_deref().unwrap_or("none recorded")
        );
        safe_line!(
            "Checked {} pull requests, {} comments and {} recent commits. Closed work and commit details are sampled.",
            a.pulls.len(),
            a.comments.len(),
            a.commits.len()
        );
    }
    if let Some(query) = &a.search_query {
        safe_line!(
            "GitHub title query: {} | Pages received: {} | Reported total: {}",
            detail_field(query),
            a.search_pages,
            a.search_total
                .map_or_else(|| "unknown".into(), |n| n.to_string())
        );
    } else {
        safe_line!("No separate title search was completed.");
    }
    if report.is_none() {
        safe_line!(
            "Open: {open} | Closed: {} | Distinct search records read: {} | PRs selected for additional checks: {}",
            a.pulls.len() - open,
            a.search_hits.len(),
            a.enriched.len()
        );
    }
    for r in a
        .search_hits
        .values()
        .filter(|r| !a.pulls.contains_key(&r.number) && !a.unresolved.contains_key(&r.number))
        .take(10)
    {
        safe_line!(
            "Search only | {} | updated {} | {}",
            detail_field(&r.title),
            detail_field(&r.updated_at),
            detail_field(&r.html_url)
        );
    }
    for r in a.unresolved.values().take(10) {
        if a.linked.contains(&r.number) {
            safe_line!("Issue timeline reference.");
        }
        if a.search_hits.contains_key(&r.number) {
            safe_line!("Repository title search result.");
        }
        safe_line!(
            "State unverified | {} | last reported {} at {} | {}",
            detail_field(&r.title),
            r.state,
            r.updated_at,
            detail_field(&r.html_url)
        );
    }
    for gap in &a.gaps {
        safe_line!("Limit: {gap}");
    }
    let user = |u: &Option<github::activity::User>| {
        u.as_ref()
            .map(|u| detail_field(&u.login))
            .unwrap_or_else(|| "unknown".into())
    };
    if let Some(r) = &report
        && !d.pulls.is_empty()
    {
        use Column::*;
        let rows: Vec<_> = d
            .pulls
            .iter()
            .take(20)
            .map(|m| {
                [
                    format!("#{}", m.pull.number),
                    format!("{:?}", m.work),
                    m.pull.state.clone(),
                    user(&m.pull.user),
                    detail_field(&m.pull.title),
                ]
            })
            .collect();
        println!(
            "\n{}",
            r.table(
                [
                    ("PR", Code),
                    ("Assessment", State),
                    ("State", Text),
                    ("Author", Code),
                    ("Title", Text)
                ],
                &rows
            )
        );
    }
    let mut shown = Vec::new();
    for m in d.pulls.iter().take(20) {
        let p = m.pull;
        if let Some(r) = &report {
            println!(
                "\n{}",
                r.item(Mark::Finding, &format!("#{}", p.number), m.reason, 0)
            );
            safe_line!("  Updated: {}", p.updated_at);
            safe_line!("  {}", p.html_url);
        } else {
            safe_line!(
                "PR #{} {:?} | {} | {} | updated {} | {} | {} | {}",
                p.number,
                m.work,
                detail_field(&p.title),
                user(&p.user),
                p.updated_at,
                p.state,
                m.reason,
                detail_field(&p.html_url)
            );
        }
        if let Some(date) = p.merged_at.as_str() {
            safe_line!("Merged: {date}");
        }
        if let Some(commit) = m.commit {
            if commit.record_once(&mut shown) {
                commit_detail(commit);
            } else {
                safe_line!(
                    "Also references the commit shown above at {}",
                    detail_field(&commit.html_url)
                );
            }
        }
        if a.search_hits.contains_key(&p.number) {
            safe_line!("Found by repository title search.");
        }
        if a.linked.contains(&p.number) {
            safe_line!("Linked by an issue timeline cross-reference.");
        }
        if let Some(path) = d.path.filter(|path| p.files.iter().any(|f| f == path)) {
            safe_line!("Also changes {path}");
        }
    }
    for (c, _) in d.comments.iter().rev().take(10) {
        safe_line!(
            "Issue comment | {} ({}) | {} | {} | {}",
            user(&c.user),
            c.author_association,
            c.updated_at,
            detail_field(&c.html_url),
            detail_field(&c.body)
        );
    }
    for c in &d.commits {
        if c.record_once(&mut shown) {
            commit_detail(c);
        }
    }
    if let Some(path) = &a.history_path {
        safe_line!("Recent history for {path}. File overlap alone does not establish a fix.");
        for c in &a.area_commits {
            if c.record_once(&mut shown) {
                commit_detail(c);
            } else {
                safe_line!("Also in this file's history: {}", detail_field(&c.html_url));
            }
        }
    }
    for r in a.related.iter().take(10) {
        safe_line!(
            "Cross-reference only | {} | {} | {} | {} | {}",
            detail_field(&r.title),
            r.state,
            user(&r.user),
            r.updated_at,
            detail_field(&r.html_url)
        );
    }
}
fn commit_detail(c: &github::activity::Commit) {
    safe_line!(
        "Commit | {} | {} | {} | {}",
        c.author.as_ref().map_or("unknown", |a| &a.login),
        c.commit.author.as_ref().map_or("unknown", |a| &a.date),
        detail_field(&c.html_url),
        detail_field(&c.commit.message)
    );
}

pub(crate) fn recommendation(view: PlanAdvisory<'_>) -> String {
    use crate::intelligence::ReviewAction::*;
    let action = view.primary().map(|(check, _)| check.action);
    let mut text = match view.outcome() {
        Outcome::ContradictoryEvidence(_) => "The evidence conflicts. Pause and compare the technical details with the issue before proceeding.",
        Outcome::RequiredAssessmentUnavailable => "We could not assess the evidence. Check the issue and files manually before proceeding.",
        Outcome::NoRecommendationAvailable => "We found no clear next step. Ask the maintainer what result they expect before investing time.",
        Outcome::InsufficientEvidence => "There is too little evidence to recommend an edit. Try to reproduce the reported behavior first.",
        Outcome::PrioritizedNextAction => match action {
            Some(VerifyCanonicalIssue | VerifyReportedFix) => "Check the issue status before spending time on a change.",
            Some(InvestigateWhichDeclarationIsRelevant) => "Several pieces of code share a name. Trace which one actually runs before choosing a file.",
            Some(CheckLanguageUsage) => "We are unsure how the project uses this file. Check its role before changing it.",
            Some(InspectFilenameMatch) => "A filename resembles the report. Names can be misleading, so read the file before deciding.",
            Some(Patch(action)) => contribution_cli::patch_advice(action),
            _ => "There is a lead worth checking. Compare it with the report before deciding what needs to change.",
        },
    }.to_owned();
    match action {
        Some(VerifyCanonicalIssue) => text.push_str("\nA duplicate label suggests another issue may track this work. Confirm which one to use with the maintainers."),
        Some(VerifyReportedFix) => text.push_str("\nA resolved label suggests this may already be fixed. Check the latest version to confirm."),
        _ => {}
    }
    if !view.coverage().complete() || view.coverage().omitted() > 0 {
        text.push_str("\nSome comparisons are missing. Review the files directly before deciding.");
    }
    if view.is_contribute()
        && !view.sources().iter().any(|(role, assessment)| {
            matches!(role, crate::intelligence::plan::advisory::Source::Intent)
                && matches!(assessment, Assessment::Available(_))
        })
    {
        text.push_str("\nWe have no separately confirmed list of intended edits. Check each change against the reporter's instructions.");
    }
    if !matches!(view.source(Role::Opportunity), Assessment::Available(_)) {
        text.push_str("\nWe could not assess this opportunity. Check with the maintainer that work is still needed.");
    }
    text
}
