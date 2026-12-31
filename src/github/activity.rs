//! Read only same-repository endpoints. Never follow URLs in comments or timeline events.
use super::*;

#[cfg(test)]
pub(crate) fn mock_client(responses: Vec<(u16, Value)>) -> GitHubClient {
    let base = super::tests::mock_server(
        responses
            .into_iter()
            .map(|(status, data)| (status, data.to_string()))
            .collect(),
    );
    GitHubClient::with_config(base, PathBuf::new()).unwrap()
}
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

// GitHub supplies UTC timestamps. Only canonical values can establish ordering or a merge.
pub(crate) fn github_time(value: &str) -> Option<&str> {
    (value.len() == 20
        && value.ends_with('Z')
        && value.as_bytes()[10] == b'T'
        && value.parse::<toml::value::Datetime>().is_ok())
    .then_some(value)
}

#[derive(Deserialize)]
struct Details {
    #[serde(flatten)]
    issue: IssueResponse,
    state: String,
    assignees: Vec<User>,
    milestone: Option<Milestone>,
    user: Option<User>,
}

#[derive(Deserialize)]
struct Milestone {
    title: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct User {
    pub login: String,
    pub id: Option<u64>,
}

impl User {
    pub fn identified(&self) -> bool {
        !self.login.trim().is_empty()
            && !self.login.eq_ignore_ascii_case("ghost")
            && self.id != Some(0)
    }

    pub fn same_account(&self, other: &Self) -> bool {
        self.identified()
            && other.identified()
            && match (self.id, other.id) {
                (Some(a), Some(b)) => a == b,
                (None, None) => self.login.eq_ignore_ascii_case(&other.login),
                _ => false,
            }
    }
}

#[derive(Deserialize)]
pub(crate) struct Pull {
    pub number: u64,
    pub title: String,
    pub body: Option<String>,
    pub state: String,
    pub merged_at: Value,
    pub updated_at: String,
    pub html_url: String,
    pub user: Option<User>,
    #[serde(skip)]
    pub commits: Vec<Commit>,
    #[serde(skip)]
    pub files: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct Comment {
    pub html_url: String,
    pub created_at: Option<String>,
    pub user: Option<User>,
    pub author_association: String,
    pub body: String,
    pub updated_at: String,
}

impl Comment {
    pub fn issue_comment_id(&self, issue: &GitHubIssue) -> Option<u64> {
        let (url, id) = self.html_url.rsplit_once("#issuecomment-")?;
        if !url.eq_ignore_ascii_case(&issue.url) || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        id.parse().ok().filter(|&n| n > 0)
    }
}

#[derive(Deserialize)]
pub(crate) struct Commit {
    sha: Option<String>,
    pub html_url: String,
    pub author: Option<User>,
    pub commit: Message,
}
impl Commit {
    fn identity(&self) -> Option<&str> {
        let full = |s: &str| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit());
        let base = "https://github.com/";
        let url = self
            .html_url
            .split(['?', '#'])
            .next()?
            .trim_end_matches('/');
        let reference = url.split_at_checked(base.len()).and_then(|(origin, path)| {
            let mut parts = path.split('/');
            let (owner, repo, kind, id) =
                (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
            (origin.eq_ignore_ascii_case(base)
                && !owner.is_empty()
                && !repo.is_empty()
                && kind == "commit"
                && !id.is_empty()
                && parts.next().is_none())
            .then_some(id)
        });
        match self.sha.as_deref() {
            Some(id)
                if full(id)
                    && reference.is_none_or(|s| {
                        id.eq_ignore_ascii_case(s)
                            || (s.len() < 40
                                && id
                                    .get(..s.len())
                                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(s)))
                    }) =>
            {
                Some(id)
            }
            None => reference.filter(|s| full(s)),
            _ => None,
        }
    }

    // Each activity sample is bounded. Missing IDs only match the very same observation.
    pub fn record_once<'a>(&'a self, seen: &mut Vec<&'a Self>) -> bool {
        let id = self.identity();
        if seen.iter().any(|&c| {
            std::ptr::eq(c, self)
                || id
                    .zip(c.identity())
                    .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        }) {
            return false;
        }
        seen.push(self);
        true
    }
}

#[derive(Deserialize)]
pub(crate) struct Message {
    pub message: String,
    pub author: Option<Author>,
}
#[derive(Deserialize)]
pub(crate) struct Author {
    pub date: String,
}

#[derive(Deserialize)]
struct Changed {
    filename: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Related {
    pub number: u64,
    pub html_url: String,
    pub title: String,
    pub state: String,
    pub updated_at: String,
    pub user: Option<User>,
    pull_request: Option<Value>,
    body: Option<String>,
}

#[derive(Deserialize)]
struct Search {
    incomplete_results: bool,
    total_count: u64,
    items: Vec<Related>,
}

#[derive(Default)]
pub(crate) struct Activity {
    pub state: Option<String>,
    pub author: Option<String>,
    pub assignees: Vec<String>,
    pub milestone: Option<String>,
    pub pulls: BTreeMap<u64, Pull>,
    pub search_query: Option<String>,
    pub search_total: Option<u64>,
    pub search_pages: usize,
    pub search_hits: BTreeMap<u64, Related>,
    pub unresolved: BTreeMap<u64, Related>,
    pub enriched: BTreeSet<u64>,
    pub linked: BTreeSet<u64>,
    pub related: Vec<Related>,
    pub comments: Vec<Comment>,
    pub commits: Vec<Commit>,
    pub history_path: Option<String>,
    pub area_commits: Vec<Commit>,
    pub recovery: Option<String>,
    pub checked: BTreeSet<&'static str>,
    pub missing: BTreeSet<&'static str>,
    pub quotas: (Option<u64>, Option<u64>),
    pub gaps: BTreeSet<&'static str>,
}

impl Activity {
    fn remember(&mut self, hint: Related) {
        if self
            .unresolved
            .get(&hint.number)
            .is_none_or(|old| old.updated_at < hint.updated_at)
        {
            self.unresolved.insert(hint.number, hint);
        }
    }

    pub fn unavailable() -> Self {
        Self {
            gaps: BTreeSet::from(["issue details unavailable"]),
            ..Self::default()
        }
    }
}

pub(crate) fn mentions_issue(issue: &GitHubIssue, text: &str) -> bool {
    let short = format!("#{}", issue.number);
    let repo = issue
        .url
        .trim_start_matches("https://github.com/")
        .split("/issues/")
        .next()
        .unwrap_or("");
    let qualified = format!("{repo}{short}");
    let lower = text.to_ascii_lowercase();
    [
        short,
        qualified.to_ascii_lowercase(),
        issue.url.to_ascii_lowercase(),
    ]
    .iter()
    .any(|reference| {
        !reference.is_empty()
            && lower.match_indices(reference).any(|(i, _)| {
                !lower[..i].ends_with(|c: char| {
                    c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.')
                }) && !lower[i + reference.len()..]
                    .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            })
    })
}

struct Requests<'a> {
    client: &'a GitHubClient,
    base: String,
    remaining: u64,
    calls: usize,
    started: std::time::Instant,
    checked: BTreeSet<&'static str>,
    missing: BTreeSet<&'static str>,
    recovery: Option<Error>,
}

impl Requests<'_> {
    fn fetch<T: serde::de::DeserializeOwned>(&mut self, path: &str) -> Result<T, &'static str> {
        self.fetch_url(&format!("{}/{path}", self.base))
    }

    fn fetch_url<T: serde::de::DeserializeOwned>(&mut self, url: &str) -> Result<T, &'static str> {
        let kind = if let Some(path) = url.strip_prefix(&self.base) {
            Self::stage(path)
        } else {
            "title search"
        };
        let result = self.read(url);
        if result.is_ok() {
            self.checked.insert(kind);
        } else {
            self.missing.insert(kind);
        }
        result
    }

    fn stage(path: &str) -> &'static str {
        match path
            .split('?')
            .next()
            .unwrap_or_default()
            .rsplit('/')
            .next()
            .unwrap_or_default()
        {
            "timeline" => "timeline",
            "comments" => "comments",
            "pulls" if path.contains("state=open") => "open PRs",
            "pulls" => "closed PRs",
            "files" => "changed files",
            "commits" if path.starts_with("/pulls/") => "PR commits",
            "commits" if path.contains("&path=") => "file history",
            "commits" => "recent commits",
            _ => "PR details",
        }
    }

    fn read<T: serde::de::DeserializeOwned>(&mut self, url: &str) -> Result<T, &'static str> {
        if self.calls >= 20
            || self.remaining == 0
            || self.started.elapsed() >= Duration::from_secs(60)
        {
            return Err("activity request limit reached");
        }
        self.calls += 1;
        let limit = self.remaining.min(MAX_GITHUB_JSON_RESPONSE_BYTES);
        let (value, bytes) = self
            .client
            .json_with_limit(url, limit)
            .map_err(|e| match e {
                Error::AuthenticationRejected
                | Error::AnonymousDenied
                | Error::PermissionDenied
                | Error::PrimaryLimit { .. }
                | Error::TemporaryRestriction(_)
                | Error::SecondaryLimit(_) => {
                    if matches!(
                        e,
                        Error::AuthenticationRejected
                            | Error::AnonymousDenied
                            | Error::PermissionDenied
                    ) {
                        self.calls = 20;
                    }
                    // A request pause takes precedence over an earlier individual failure.
                    self.recovery = Some(e);
                    "GitHub requests paused"
                }
                _ => {
                    self.remaining -= limit;
                    let gap = match e {
                        Error::InvalidResponse => "unreadable GitHub response",
                        Error::TooLarge(_) => "activity response limit reached",
                        Error::NotFound => "GitHub resource not found",
                        Error::UnexpectedRedirect => "unexpected GitHub redirect",
                        Error::Timeout => "GitHub request timed out",
                        Error::Incomplete => "incomplete GitHub response",
                        Error::Network => "GitHub connection failed",
                        Error::Http(500..=599) => "GitHub server failure",
                        _ => "GitHub request failed or response incomplete",
                    };
                    self.recovery.get_or_insert(e);
                    gap
                }
            })?;
        self.remaining -= bytes;
        Ok(value)
    }

    fn search_pulls(&mut self, repo: &GitHubRepository, issue: &GitHubIssue, a: &mut Activity) {
        let terms = crate::discovery::problem_terms(&issue.title);
        let mut keys: Vec<_> = terms.iter().map(String::as_str).collect();
        keys.sort_by_key(|t| std::cmp::Reverse(t.len()));
        if keys.len() < 2 {
            return;
        }
        keys.truncate(3);
        let query = format!(
            "repo:{}/{} is:pr in:title {}",
            repo.owner,
            repo.name,
            keys.join(" OR ")
        );
        a.search_query = Some(query.clone());
        let endpoint = format!(
            "{}/search/issues",
            self.client.api_base.trim_end_matches('/')
        );
        for page in ["1", "2"] {
            let Ok(url) = reqwest::Url::parse_with_params(
                &endpoint,
                [("q", query.as_str()), ("per_page", "100"), ("page", page)],
            ) else {
                a.gaps.insert("could not encode pull request search");
                return;
            };
            let search = match self.fetch_url::<Search>(url.as_str()) {
                Ok(search) => search,
                Err(e) => {
                    a.gaps.insert(if e == "unreadable GitHub response" {
                        "unreadable pull request search"
                    } else {
                        e
                    });
                    return;
                }
            };
            a.search_pages += 1;
            let total = *a.search_total.get_or_insert(search.total_count);
            let count = search.items.len();
            if search.incomplete_results || total != search.total_count || count > 100 {
                a.gaps.insert("pull request search incomplete");
            }
            for mut hit in search.items.into_iter().take(100) {
                if hit.number == 0
                    || hit.pull_request.is_none()
                    || hit.updated_at.is_empty()
                    || hit.title.trim().is_empty()
                    || !matches!(hit.state.as_str(), "open" | "closed")
                    || !hit
                        .html_url
                        .eq_ignore_ascii_case(&format!("{}/pull/{}", repo.url, hit.number))
                {
                    a.gaps.insert("unreadable pull request search");
                    continue;
                }
                let body = hit.body.take();
                // One shared word alone should not consume the limited PR detail budget.
                if a.linked.contains(&hit.number)
                    || a.pulls.contains_key(&hit.number)
                    || [&hit.title, body.as_deref().unwrap_or_default()]
                        .iter()
                        .any(|text| {
                            mentions_issue(issue, text)
                                || crate::discovery::problem_terms(text)
                                    .intersection(&terms)
                                    .count()
                                    >= 2
                        })
                {
                    a.remember(Related {
                        body,
                        ..hit.clone()
                    });
                }
                if a.search_hits.insert(hit.number, hit).is_some() {
                    a.gaps
                        .insert("pull request search changed during pagination");
                }
            }
            if count < 100 || a.search_hits.len() as u64 >= total {
                break;
            }
        }
        if a.search_total != Some(a.search_hits.len() as u64) {
            a.gaps.insert("pull request search incomplete");
        }
    }

    fn pages<T: serde::de::DeserializeOwned>(
        &mut self,
        path: &str,
        limit: usize,
        gaps: &mut BTreeSet<&'static str>,
    ) -> Vec<T> {
        let mut rows = Vec::new();
        for page in 1..=limit {
            match self.fetch::<Vec<T>>(&format!("{path}per_page=100&page={page}")) {
                Ok(mut batch) => {
                    let len = batch.len();
                    batch.truncate(100);
                    rows.extend(batch);
                    if len < 100 {
                        return rows;
                    }
                }
                Err(e) => {
                    gaps.insert(e);
                    return rows;
                }
            }
        }
        self.missing.insert(Self::stage(path));
        gaps.insert("activity pagination limit reached");
        rows
    }
}

#[cfg(test)]
#[test]
fn title_search_on_the_wire_uses_scoped_terms_and_fetches_the_second_page() {
    use serde_json::json;
    let mut fixture = crate::intelligence::readiness::credible_fixture();
    let repo = fixture.github_repository;
    let mut issue = fixture.issues.remove(0);
    issue.title = "[FEATURE REQUEST]: Hidden-files wrongly listed if negated in .gitignore!".into();
    let (send, receive) = std::sync::mpsc::channel();
    let hits = |range: std::ops::Range<u64>| {
        let items = range.map(|number| json!({
            "number": number, "state":"open","title": if number==101 {"fix(cli): hidden-files negated in .gitignore"} else {"hidden option"},
            "html_url":format!("{}/pull/{number}",repo.url), "pull_request":{},
            "updated_at":"2026-12-20T00:00:00Z"
        })).collect::<Vec<_>>();
        (
            200,
            json!({"total_count":101,"incomplete_results":false,"items":items})
                .to_string()
                .into_bytes(),
        )
    };
    let base = super::tests::inspect_requests(vec![hits(1..101), hits(101..102)], move |request| {
        let headers = request.to_ascii_lowercase();
        send.send((
            request.lines().next().unwrap().to_owned(),
            headers.contains("accept: application/vnd.github+json"),
            headers.contains("user-agent: hecate-repository-intelligence"),
        ))
        .unwrap();
    });
    let client = GitHubClient::with_config(base, PathBuf::new()).unwrap();
    let mut requests = Requests {
        client: &client,
        base: client.activity_base(&repo),
        remaining: 1024 * 1024,
        calls: 0,
        started: std::time::Instant::now(),
        checked: Default::default(),
        missing: Default::default(),
        recovery: None,
    };
    let mut activity = Activity::default();
    requests.search_pulls(&repo, &issue, &mut activity);
    assert!(activity.gaps.is_empty(), "{:?}", activity.gaps);
    assert_eq!(activity.search_hits.len(), 101);
    assert_eq!(activity.search_pages, 2);
    assert_eq!(
        activity.unresolved.keys().copied().collect::<Vec<_>>(),
        [101]
    );
    for page in 1..=2 {
        let (line, accept, agent) = receive.try_recv().unwrap();
        assert!(accept && agent);
        assert_eq!(
            line,
            format!(
                "GET /search/issues?q=repo%3Aexample%2Fproject+is%3Apr+in%3Atitle+gitignore+OR+negated+OR+hidden&per_page=100&page={page} HTTP/1.1"
            )
        );
    }
}

impl GitHubClient {
    fn activity_base(&self, repo: &GitHubRepository) -> String {
        format!(
            "{}/repos/{}/{}",
            self.api_base.trim_end_matches('/'),
            repo.owner,
            repo.name
        )
    }

    pub(crate) fn activity_issue(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<(GitHubIssue, Activity), String> {
        let details: Details =
            self.json(&format!("{}/issues/{number}", self.activity_base(repo)))?;
        if details.issue.number != number
            || details.issue.pull_request.is_some()
            || !details
                .issue
                .html_url
                .eq_ignore_ascii_case(&format!("{}/issues/{number}", repo.url))
            || !matches!(details.state.as_str(), "open" | "closed")
        {
            return Err("Expected a GitHub issue in this repository".into());
        }
        Ok((
            details.issue.into(),
            Activity {
                state: Some(details.state),
                author: details.user.map(|u| u.login),
                assignees: details.assignees.into_iter().map(|u| u.login).collect(),
                milestone: details.milestone.map(|m| m.title),
                ..Activity::default()
            },
        ))
    }

    pub(crate) fn collect_activity(
        &self,
        repo: &GitHubRepository,
        issue: &GitHubIssue,
        path: Option<&str>,
        a: &mut Activity,
    ) {
        if issue.title.trim().is_empty() || issue.updated_at.trim().is_empty() {
            a.gaps.insert("missing issue title or update time");
        }
        let mut q = Requests {
            client: self,
            base: self.activity_base(repo),
            remaining: 32 * 1024 * 1024,
            calls: 0,
            started: std::time::Instant::now(),
            checked: Default::default(),
            missing: Default::default(),
            recovery: None,
        };
        // Timeline, both PR lists and recent history are the minimum core checks.
        if let Err(reason) = self
            .check_budget(false, 4 + u64::from(path.is_some()))
            .and_then(|_| {
                if crate::discovery::problem_terms(&issue.title).len() >= 2 {
                    self.check_budget(true, 1)
                } else {
                    Ok(())
                }
            })
        {
            a.gaps
                .insert("insufficient quota for the minimum activity checks");
            a.recovery = Some(reason.to_string());
            a.quotas = self.limits.lock().unwrap().remaining();
            a.missing.insert("activity");
            return;
        }
        let id = issue.number;
        let timeline = q.pages::<Value>(&format!("issues/{id}/timeline?"), 2, &mut a.gaps);
        let valid_comment = |c: &Comment, seen: &mut BTreeSet<u64>| {
            !c.updated_at.is_empty() && c.issue_comment_id(issue).is_some_and(|id| seen.insert(id))
        };
        let mut seen_comments = BTreeSet::new();
        let mut complete_comments = a.gaps.is_empty();
        for event in timeline {
            match event["event"].as_str() {
                Some("commented") => match serde_json::from_value::<Comment>(event) {
                    Ok(c) if valid_comment(&c, &mut seen_comments) => a.comments.push(c),
                    _ => complete_comments = false,
                },
                Some("comment_deleted") => complete_comments = false,
                Some("cross-referenced" | "connected") => {
                    let Ok(other) =
                        serde_json::from_value::<Related>(event["source"]["issue"].clone())
                    else {
                        a.gaps.insert("unreadable issue cross-reference");
                        continue;
                    };
                    if other.pull_request.is_some() {
                        if other
                            .html_url
                            .eq_ignore_ascii_case(&format!("{}/pull/{}", repo.url, other.number))
                        {
                            a.linked.insert(other.number);
                            a.remember(other);
                        } else {
                            a.related.push(other)
                        }
                    } else {
                        a.related.push(other)
                    }
                }
                None => {
                    a.gaps.insert("unreadable timeline event");
                }
                _ => {}
            }
        }
        let mut pulls = q.pages::<Pull>(
            "pulls?state=open&sort=updated&direction=desc&",
            3,
            &mut a.gaps,
        );
        if pulls.iter().any(|p| p.state != "open") {
            a.gaps
                .insert("open pull request list changed during the check");
        }
        // Recent closed work is a sample. Fetch older timeline-linked PRs individually below.
        match q.fetch::<Vec<Pull>>("pulls?state=closed&sort=updated&direction=desc&per_page=100") {
            Ok(rows) => {
                if rows.iter().any(|p| p.state != "closed") {
                    a.gaps
                        .insert("closed pull request list changed during the check");
                }
                pulls.extend(rows.into_iter().take(100))
            }
            Err(e) => {
                a.gaps.insert(e);
            }
        }
        for pull in pulls {
            if a.pulls
                .get(&pull.number)
                .is_some_and(|old| old.updated_at >= pull.updated_at)
            {
                a.gaps.insert("pull request changed during pagination");
                continue;
            }
            if a.pulls.insert(pull.number, pull).is_some() {
                a.gaps.insert("pull request changed during pagination");
            }
        }
        let before_search = a.gaps.len();
        q.search_pulls(repo, issue, a);
        if a.gaps.len() != before_search {
            q.missing.insert("title search");
        }
        if !complete_comments || a.comments.len() as u64 != issue.comments {
            a.comments = q.pages(&format!("issues/{id}/comments?"), 2, &mut a.gaps);
            seen_comments.clear();
            if !a
                .comments
                .iter()
                .all(|c| valid_comment(c, &mut seen_comments))
            {
                q.missing.insert("comments");
                a.gaps.insert("duplicate or unverifiable issue comments");
            }
        } else {
            q.checked.insert("comments");
        }
        if a.comments.len() as u64 != issue.comments {
            q.missing.insert("comments");
            a.gaps.insert("issue comment count changed");
        }

        // Rank both missing detail lookups and enrichment. A long list of search
        // hints must not spend the request budget ahead of direct references.
        let terms = crate::discovery::problem_terms(&issue.title);
        let rank = |n: u64, title: &str, body: Option<&str>, state: &str, updated: &str| {
            let direct =
                mentions_issue(issue, title) || body.is_some_and(|s| mentions_issue(issue, s));
            let overlap = crate::discovery::meaningful_tokens(title)
                .intersection(&terms)
                .count();
            (
                direct,
                a.linked.contains(&n),
                overlap,
                state == "open",
                updated.to_owned(),
                n,
            )
        };
        a.unresolved.retain(|n, hint| {
            if a.pulls.get(n).is_some_and(|p| {
                p.updated_at >= hint.updated_at
                    && (p.state == hint.state || p.updated_at > hint.updated_at)
            }) {
                return false;
            }
            // An outdated list entry must not outrank the current hint or be
            // classified as current if the detail lookup fails.
            a.pulls.remove(n);
            true
        });
        let listed = a.pulls.values().map(|p| {
            rank(
                p.number,
                &p.title,
                p.body.as_deref(),
                &p.state,
                &p.updated_at,
            )
        });
        let missing = a.unresolved.values().map(|p| {
            rank(
                p.number,
                &p.title,
                p.body.as_deref(),
                &p.state,
                &p.updated_at,
            )
        });
        let mut queue: BinaryHeap<_> = listed.chain(missing).collect();
        while let Some((direct, linked, overlap, _, _, n)) = queue.pop() {
            if let Some(hint) = a.unresolved.remove(&n) {
                match q.fetch::<Pull>(&format!("pulls/{n}")) {
                    Ok(pr)
                        if pr.number == n
                            && pr.updated_at >= hint.updated_at
                            && pr.html_url.eq_ignore_ascii_case(&hint.html_url) =>
                    {
                        // Recheck the current detail before spending an enrichment slot.
                        queue.push(rank(
                            n,
                            &pr.title,
                            pr.body.as_deref(),
                            &pr.state,
                            &pr.updated_at,
                        ));
                        a.pulls.insert(n, pr);
                        continue;
                    }
                    result => {
                        a.unresolved.insert(n, hint);
                        a.gaps
                            .insert(result.err().unwrap_or("inconsistent pull request detail"));
                        a.gaps.insert("referenced pull request unavailable");
                        continue;
                    }
                }
            }
            let pr = a.pulls.get_mut(&n).unwrap();
            if !pr
                .html_url
                .eq_ignore_ascii_case(&format!("{}/pull/{}", repo.url, n))
                || !matches!(pr.state.as_str(), "open" | "closed")
                || pr.updated_at.trim().is_empty()
                || pr.title.trim().is_empty()
                || n == 0
                || !(pr.merged_at.is_null()
                    || (pr.state == "closed"
                        && pr.merged_at.as_str().and_then(github_time).is_some()))
            {
                a.gaps.insert("inconsistent pull request metadata");
                a.pulls.remove(&n);
                continue;
            }
            if a.enriched.len() >= 3 {
                if direct || linked {
                    a.gaps
                        .insert("not all directly referenced pull requests received commit checks");
                    q.missing.insert("PR commits");
                }
                continue;
            }
            if !direct && !linked && overlap == 0 {
                continue;
            }
            a.enriched.insert(n);
            pr.commits = q.pages(&format!("pulls/{n}/commits?"), 1, &mut a.gaps);
            if path.is_some() || linked || direct {
                pr.files = q
                    .pages::<Changed>(&format!("pulls/{n}/files?"), 1, &mut a.gaps)
                    .into_iter()
                    .map(|f| f.filename)
                    .collect();
            }
        }
        match q.fetch::<Vec<Commit>>(&format!("commits?sha={}&per_page=30", repo.commit)) {
            Ok(rows) => a.commits = rows.into_iter().take(30).collect(),
            Err(e) => {
                a.gaps.insert(e);
            }
        }
        if let Some(path) = path {
            let Ok(url) = reqwest::Url::parse_with_params(
                &format!("{}/commits", q.base),
                [
                    ("sha", repo.commit.as_str()),
                    ("per_page", "10"),
                    ("path", path),
                ],
            ) else {
                a.gaps.insert("could not encode the file history request");
                return;
            };
            match q.fetch::<Vec<Commit>>(&format!("commits?{}", url.query().unwrap_or_default())) {
                Ok(rows) => {
                    a.history_path = Some(path.into());
                    a.area_commits = rows.into_iter().take(10).collect();
                }
                Err(e) => {
                    a.gaps.insert(e);
                }
            }
        }
        a.quotas = self.limits.lock().unwrap().remaining();
        a.recovery = q.recovery.map(|error| error.to_string());
        a.checked = q.checked;
        a.missing = q.missing;
    }
}
