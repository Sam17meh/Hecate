//! A preparation decision, separate from discovery ranking and edit permission.
use super::plan::{
    PlanReview,
    advisory::{Assessment, Outcome, Role},
};
use crate::discovery::meaningful_tokens;
use crate::github::{
    GitHubIssue,
    activity::{Activity, Comment, Pull, github_time, mentions_issue},
};
use crate::planning::{
    self, ChangeEvidence, ContributionPlan, IssueReferenceKind, PlanParseStatus,
    PlanStructuralBasis, PlanUncertainty,
};

#[cfg(test)]
pub(crate) fn credible_fixture() -> crate::application::DiscoveryReport {
    let mut issue = super::tests::issue(1, "Cache refresh returns stale entries");
    issue.body = "Calling `refresh_cache` returns stale entries instead of replacing them.".into();
    super::plan::tests::discover_issue(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/readiness"),
        issue,
    )
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
pub(crate) enum Relevance {
    Lexical,
    Lead,
    Implementation,
}

pub(crate) fn relevance(plan: &ContributionPlan, row: &planning::ChangeJustification) -> Relevance {
    let mut kind = Relevance::Lexical;
    let Some(path) = row.path.as_deref() else {
        return kind;
    };
    for evidence in &row.evidence {
        match evidence {
            ChangeEvidence::IssueReference { .. }
            | ChangeEvidence::ExplicitImport { .. }
            | ChangeEvidence::ExplicitRelationship { .. } => kind = Relevance::Lead,
            _ => {}
        }
    }
    // Limited language support and an incomplete parse of this particular file are different.
    let declared = row.evidence.iter().any(|e| matches!(e,
        ChangeEvidence::Structural {parse_status:Some(PlanParseStatus::Complete),
            declaration_id:Some(_), basis, ambiguous_candidates,..}
        if ambiguous_candidates.is_empty() && basis.contains(&PlanStructuralBasis::ExactIdentifierReference)));
    if !declared
        || crate::inspection::is_test_path(path)
        || row
            .roles
            .contains(&planning::ChangeCandidateRole::TestPathCandidate)
        || row.evidence_truncated
        || row
            .uncertainties
            .contains(&PlanUncertainty::AmbiguousCandidates)
        || row.source_range.is_none()
    {
        return kind;
    }
    // A quoted code name or call in a behavioral report must resolve to one declaration.
    for evidence in &row.evidence {
        let ChangeEvidence::IssueReference {
            reference: IssueReferenceKind::ExactIdentifier,
            detail: name,
        } = evidence
        else {
            continue;
        };
        if name.chars().all(|c| !c.is_ascii_lowercase()) {
            continue;
        }
        let quoted = format!("`{name}`");
        let call = format!("{name}(");
        let contextual = [&plan.issue_title, &plan.interpretation]
            .into_iter()
            .flat_map(|s| s.split(['.', '!', '?', ';', '\n']))
            .any(|s| {
                let lower = s.to_ascii_lowercase();
                if [
                    "unrelated",
                    "not involved",
                    "do not change",
                    "do not edit",
                    "not caused by",
                    "not responsible",
                ]
                .iter()
                .any(|label| lower.contains(label))
                {
                    return false;
                }
                (s.contains(&quoted)
                    || s.contains(&call)
                    || (plan.issue_title.contains(path) && s.split_whitespace().any(|w| w == name)))
                    && s.split(|c: char| !c.is_alphanumeric()).any(|w| {
                        matches!(
                            w.to_ascii_lowercase().as_str(),
                            "fails"
                                | "failed"
                                | "returns"
                                | "wrong"
                                | "wrongly"
                                | "incorrect"
                                | "expected"
                                | "instead"
                                | "should"
                                | "crash"
                                | "crashes"
                                | "panics"
                                | "ignores"
                                | "missing"
                                | "broken"
                                | "cannot"
                                | "unexpected"
                                | "incorrectly"
                        )
                    })
            });
        if contextual
            && !plan
                .change_justifications
                .iter()
                .any(|other| other.path != row.path && other.evidence.iter().any(|e| e == evidence))
        {
            return Relevance::Implementation;
        }
    }
    kind
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Work {
    Active,
    Merged,
    Previous,
    Reference,
}

pub(crate) struct Match<'a> {
    pub pull: &'a Pull,
    pub work: Work,
    pub reason: &'static str,
    pub commit: Option<&'a crate::github::activity::Commit>,
}

pub(crate) struct Decision<'a> {
    pub path: Option<&'a str>,
    pub multiple_paths: bool,
    pub pulls: Vec<Match<'a>>,
    pub stop: Option<&'static str>,
    pub comments: Vec<(&'a Comment, bool)>,
    pub hold: Option<(&'a Comment, bool)>,
    pub commits: Vec<&'a crate::github::activity::Commit>,
}

fn fixes(issue: &GitHubIssue, text: &str) -> bool {
    let short = format!("#{}", issue.number);
    let qualified = format!(
        "{}{}",
        issue
            .url
            .trim_start_matches("https://github.com/")
            .split("/issues/")
            .next()
            .unwrap_or(""),
        short
    );
    text.lines().any(|line| {
        let line = line.trim_start_matches([' ', '-', '*', '(']);
        let lower = line.to_ascii_lowercase();
        let line = [
            "this pr ",
            "this change ",
            "this pull request ",
            "this commit ",
        ]
        .iter()
        .find_map(|prefix| lower.strip_prefix(prefix))
        .unwrap_or(&lower);
        let mut words = line.split_whitespace();
        let Some(verb) = words.next() else {
            return false;
        };
        if !matches!(
            verb.trim_end_matches(':').to_ascii_lowercase().as_str(),
            "fix"
                | "fixes"
                | "fixed"
                | "close"
                | "closes"
                | "closed"
                | "resolve"
                | "resolves"
                | "resolved"
                | "addresses"
        ) {
            return false;
        }
        let mut word = words.next();
        if word == Some("issue") {
            word = words.next();
        }
        word.is_some_and(|word| {
            let word = word.trim_matches(['.', ',', ':', '(', ')', '<', '>']);
            word == short
                || word.eq_ignore_ascii_case(&qualified)
                || word.eq_ignore_ascii_case(&issue.url)
        })
    })
}

fn same_problem(issue: &GitHubIssue, text: &str) -> bool {
    problem_match(issue, text, false)
}

fn problem_match(issue: &GitHubIssue, text: &str, allow_partial: bool) -> bool {
    let title = issue.title.trim().to_ascii_lowercase();
    let text = text.to_ascii_lowercase();
    if title.len() < 12 || text.contains("unrelated") || text.contains("does not fix") {
        return false;
    }
    let specific = crate::discovery::problem_terms(&title);
    if specific.len() < 2 {
        return false;
    }
    text.lines().any(|line| {
        let line = line.trim();
        if [
            "documentation",
            "changelog",
            "release notes",
            "typo",
            "example only",
            "doesn't fix",
            "not related",
            "not a fix",
            "fix docs",
            "fix: docs",
        ]
        .iter()
        .any(|s| line.contains(s))
        {
            return false;
        }
        let verb = line
            .split(|c: char| !c.is_ascii_alphabetic())
            .next()
            .unwrap_or("");
        let action = matches!(
            verb,
            "fix"
                | "fixes"
                | "resolve"
                | "prevent"
                | "correct"
                | "handle"
                | "avoid"
                | "stop"
                | "respect"
        );
        let words = meaningful_tokens(line);
        let shared = specific.intersection(&words).count();
        if allow_partial {
            shared >= 2 && (action || shared == specific.len())
        } else {
            (line == title && meaningful_tokens(&title).len() >= 3)
                || (action && specific.len() >= 3 && shared == specific.len())
        }
    })
}

fn classify<'a>(
    issue: &GitHubIssue,
    pr: &'a Pull,
    linked: bool,
    path: Option<&str>,
) -> Option<Match<'a>> {
    let body = pr.body.as_deref().unwrap_or_default();
    let scope = path.is_some_and(|p| pr.files.iter().any(|file| file == p));
    let mentioned = mentions_issue(issue, &pr.title) || mentions_issue(issue, body);
    let mut commit = None;
    let reason = if fixes(issue, &pr.title) || fixes(issue, body) {
        "explicitly addresses this issue"
    } else if let Some(c) = pr.commits.iter().find(|c| fixes(issue, &c.commit.message)) {
        commit = Some(c);
        "includes a commit explicitly addressing this issue"
    } else if [&pr.title, body].iter().any(|text| {
        let lower = text.to_ascii_lowercase();
        ["does not ", "doesn't ", "will not ", "won't "]
            .iter()
            .any(|prefix| {
                lower
                    .split(prefix)
                    .skip(1)
                    .any(|part| fixes(issue, part.lines().next().unwrap_or_default()))
            })
    }) {
        return Some(Match {
            pull: pr,
            work: Work::Reference,
            commit,
            reason: "the PR explicitly disclaims fixing this issue",
        });
    } else if same_problem(issue, &pr.title) || same_problem(issue, body) {
        "appears to describe the same problem"
    } else if let Some(c) = pr
        .commits
        .iter()
        .find(|c| same_problem(issue, &c.commit.message))
    {
        commit = Some(c);
        "includes a commit describing the same problem"
    } else if linked || mentioned || problem_match(issue, &pr.title, true) {
        return Some(Match {
            pull: pr,
            work: Work::Reference,
            commit,
            reason: if linked && scope {
                "cross-reference and shared file only, shared intent unconfirmed"
            } else if linked {
                "cross-reference only, shared intent unconfirmed"
            } else if mentioned {
                "issue mentioned, shared intent unconfirmed"
            } else {
                "similar wording only, shared intent unconfirmed"
            },
        });
    } else {
        return None;
    };
    let work = match (pr.state.as_str(), pr.merged_at.is_null()) {
        ("open", true) => Work::Active,
        ("closed", true) => Work::Previous,
        ("closed", false) if pr.merged_at.as_str().and_then(github_time).is_some() => Work::Merged,
        _ => Work::Reference,
    };
    Some(Match {
        pull: pr,
        work,
        reason,
        commit,
    })
}

// Repeated declarations in one file still identify just one history target.
pub(crate) fn implementation_path(plan: &ContributionPlan) -> Result<Option<&str>, &'static str> {
    let mut paths = plan
        .change_justifications
        .iter()
        .filter(|row| relevance(plan, row) == Relevance::Implementation)
        .filter_map(|row| row.path.as_deref());
    let first = paths.next();
    if paths.any(|p| Some(p) != first) {
        return Err(
            "Several files may implement this behavior. Confirm the target before preparing a workspace.",
        );
    }
    Ok(first)
}

pub(crate) fn decide<'a>(
    review: &'a PlanReview,
    issue: &GitHubIssue,
    activity: &'a Activity,
) -> Decision<'a> {
    let plan = review.plan();
    let target = implementation_path(plan);
    let path = target.unwrap_or_default();
    let mut pulls: Vec<_> = activity
        .pulls
        .values()
        .filter_map(|pr| classify(issue, pr, activity.linked.contains(&pr.number), path))
        .collect();
    pulls.sort_by_key(|m| {
        (
            match m.work {
                Work::Active => 0,
                Work::Merged => 1,
                Work::Previous => 2,
                Work::Reference => 3,
            },
            std::cmp::Reverse(&m.pull.updated_at),
        )
    });
    let mut holds: Vec<(&Comment, bool, bool)> = Vec::new();
    let mut comments = Vec::new();
    let mut ordered: Vec<_> = activity.comments.iter().collect();
    ordered.sort_by_key(|c| &c.updated_at);
    for c in ordered {
        let team = matches!(
            c.author_association.as_str(),
            "OWNER" | "MEMBER" | "COLLABORATOR"
        );
        let body = c
            .body
            .trim()
            .to_ascii_lowercase()
            .replace('’', "'")
            .replace("i'm ", "i am ");
        let statement = body.trim_end_matches(['.', '!']);
        let statement = statement.strip_suffix(" issue").unwrap_or(statement);
        let withdrawal = matches!(
            statement,
            "i am no longer working on this"
                | "i am not working on this anymore"
                | "i can no longer work on this"
                | "i can't work on this anymore"
                | "i am stepping back"
                | "i withdraw my claim"
                | "i am stepping back from this"
                | "i am dropping this"
                | "i won't be working on this"
                | "i am stepping away from this"
                | "i won't be able to work on this"
                | "i am no longer working on this. someone else can take it"
                | "i am not working on this"
        );
        let invitation = matches!(
            statement,
            "this is open for contributions"
                | "this is open for contributions again"
                | "this issue is open for contributions"
                | "this issue is open for contributions again"
                | "this is up for grabs"
                | "this is up for grabs again"
                | "up for grabs"
                | "up for grabs again"
                | "anyone can take this"
                | "anyone can work on this"
                | "feel free to work on this"
                | "please go ahead and work on this"
                | "this is available again"
                | "this issue is available again"
                | "this issue is up for grabs again"
        );
        let reopened = team && invitation;
        let lifted = team && matches!(statement, "the hold is lifted" | "hold lifted");
        let personal = body.starts_with("i am already working on this");
        let decision = team
            && [
                "do not work on",
                "please wait",
                "please hold",
                "already fixed",
                "won't fix",
                "not accepting",
                "do not submit",
                "already implemented",
                "please don't",
            ]
            .iter()
            .any(|s| body.contains(s))
            || (team && !personal && body.contains("already working"));
        let claim = personal || body.contains("i am working on this");
        // A team member may claim the work and ask others to wait in one comment.
        if decision {
            holds.push((c, team, true));
        }
        if claim {
            holds.push((c, team, false));
        }
        // A later edit to an old release is not proof that a newer hold was lifted.
        if (withdrawal || reopened || lifted)
            && let Some(actor) = c.user.as_ref().filter(|u| u.identified())
            && let Some(release) = github_time(c.created_at.as_deref().unwrap_or(&c.updated_at))
            && github_time(&c.updated_at).is_some_and(|t| t >= release)
        {
            holds.retain(|(prior, _, directive)| {
                let same_actor = prior.user.as_ref().is_some_and(|u| u.same_account(actor));
                let superseded =
                    reopened || (lifted && *directive) || (withdrawal && !directive && same_actor);
                !superseded
                    // An older comment ID contradicts a later withdrawal inferred from edit time.
                    || prior.issue_comment_id(issue).zip(c.issue_comment_id(issue))
                        .is_none_or(|(old,new)| old >= new)
                    || github_time(&prior.updated_at).is_none_or(|t| t >= release)
            });
        }
        if decision
            || withdrawal
            || invitation
            || lifted
            || fixes(issue, &c.body)
            || body.contains("working on this")
            || body.contains("opened a pr")
            || (team
                && [
                    "please",
                    "fix",
                    "accept",
                    "assigned",
                    "reproduce",
                    "implement",
                    "solution",
                    "welcome",
                    "confirmed",
                ]
                .iter()
                .any(|s| body.contains(s)))
        {
            comments.push((c, team));
        }
    }
    let hold = holds.last().map(|&(c, team, _)| (c, team));
    let mut commits = Vec::new();
    for commit in activity
        .commits
        .iter()
        .chain(&activity.area_commits)
        .filter(|c| fixes(issue, &c.commit.message) || same_problem(issue, &c.commit.message))
    {
        commit.record_once(&mut commits);
    }
    let stop = if plan.issue_number != issue.number
        || plan.issue_url != issue.url
        || plan.updated_at != issue.updated_at
    {
        Some("The report and issue differ. Refresh the investigation before proceeding.")
    } else if pulls.iter().any(|m| m.work == Work::Active) {
        Some(
            "Another contributor appears to be working on this. Review the open pull request and offer help there to avoid duplicate work.",
        )
    } else if pulls.iter().any(|m| m.work == Work::Merged) {
        Some(
            "A matching change was merged. Check the latest version and report any remaining problem before proposing another fix.",
        )
    } else if activity.state.as_deref() == Some("closed") {
        Some("The issue is closed. Check the discussion for the reason before pursuing it.")
    } else if activity
        .history_path
        .as_deref()
        .is_some_and(|checked| Some(checked) != path)
    {
        Some(
            "File history was checked for a different location. Refresh the investigation before proceeding.",
        )
    } else if activity.state.as_deref() != Some("open") || !activity.gaps.is_empty() {
        Some("Readiness is unknown. Retry the check before continuing.")
    } else if hold.is_some()
        || !activity.assignees.is_empty()
        || !commits.is_empty()
        || issue.labels.iter().any(|l| {
            matches!(
                l.to_ascii_lowercase().as_str(),
                "duplicate" | "resolved" | "wontfix" | "invalid" | "in progress"
            )
        })
    {
        Some(
            "There may be existing work or a project decision. Check the discussion and confirm with the maintainers before proceeding.",
        )
    } else if let Err(reason) = target {
        Some(reason)
    } else if path.is_none() {
        Some("Pause here. Ask the reporter for a failing example and which function they used.")
    } else if plan.change_justifications_truncated
        || !review.coverage().inventory_available
        || review.coverage().inventory_truncated
        || review.coverage().traversal_warning_count > 0
        || !review
            .with_prepare_advisory(|v| {
                matches!(v.source(Role::Opportunity), Assessment::Available(_))
                    && !matches!(
                        v.outcome(),
                        Outcome::RequiredAssessmentUnavailable
                            | Outcome::ContradictoryEvidence(_)
                            | Outcome::InsufficientEvidence
                    )
            })
            .unwrap_or(false)
    {
        Some(
            "Important evidence is missing or conflicting. Check the technical details before trying again.",
        )
    } else {
        None
    };
    Decision {
        path,
        multiple_paths: target.is_err(),
        pulls,
        stop,
        comments,
        hold,
        commits,
    }
}
