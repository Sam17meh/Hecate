use super::*;
use github::activity::mock_client;
use serde_json::{Value, json};

fn pull(state: &str, body: &str) -> Value {
    json!({"number":9,"title":"Refresh handling","html_url":"https://github.com/example/project/pull/9",
        "state":state,"merged_at":null,"updated_at":"2026-09-01T00:00:00Z","body":body,"user":{"login":"dev"}})
}

fn search(items: Vec<Value>) -> (u16, Value) {
    (
        200,
        json!({"total_count":items.len(),"items":items,"incomplete_results":false}),
    )
}

fn collect(d: &application::DiscoveryReport, mut responses: Vec<(u16, Value)>) -> Activity {
    let index = if responses[1].1.as_array().is_some_and(|p| p.len() == 100) {
        4
    } else {
        3
    };
    responses.insert(index, search(vec![]));
    let mut a = open();
    mock_client(responses).collect_activity(
        &d.github_repository,
        &d.opportunities[0].issue,
        None,
        &mut a,
    );
    a
}

fn with_pull(d: &application::DiscoveryReport, pr: Value) -> Activity {
    let mut rows = vec![(200, json!([])); 7];
    rows[if pr["state"] == "open" { 1 } else { 2 }].1 = json!([pr]);
    let a = collect(d, rows);
    assert!(a.gaps.is_empty(), "{:?}", a.gaps);
    a
}

fn gate(d: &application::DiscoveryReport, a: &Activity, allowed: bool) {
    let result = investigate(d, d.opportunities[0].issue.number, a, |_, choices, _| {
        assert_eq!(
            choices[0].contains("Preview"),
            allowed,
            "{}",
            description(d, a)
        );
        assert!(choices[1].contains("technical details"));
        Ok(Some(0))
    })
    .unwrap();
    assert_eq!(result.is_some(), allowed);
}

#[test]
fn fd_1266_recent_reopened_pull_wins_over_stale_issue_and_keyword_matches() {
    let mut d = discovery();
    let repo = &mut d.github_repository;
    repo.owner = "sharkdp".into();
    repo.name = "fd".into();
    repo.url = "https://github.com/sharkdp/fd".into();
    let issue = json!({"number":1266,"title":"[BUG] Hidden files are wrongly listed if negated in .gitignore",
        "body":"Negating a hidden file in .gitignore still lists it.","html_url":"https://github.com/sharkdp/fd/issues/1266",
        "state":"open","user":{"login":"reporter"},"created_at":"2020-01-01T00:00:00Z","updated_at":"2021-01-01T00:00:00Z",
        "comments":0,"assignees":[],"labels":[{"name":"bug"}],"milestone":{"title":"Next"}});
    let pr = json!({"number":2097,"title":"fix: do not list hidden files negated in .gitignore without --hidden","body":null,
        "state":"open","merged_at":null,"user":{"login":"contributor"},"updated_at":"2026-12-12T12:00:00Z",
        "html_url":"https://github.com/sharkdp/fd/pull/2097"});
    let timeline = json!([{"event":"cross-referenced","source":{"issue":{
        "number":2097,"title":pr["title"],"state":"closed","updated_at":"2022-01-01T00:00:00Z","html_url":pr["html_url"],"pull_request":{}}}}]);
    let client = mock_client(vec![
        (200, issue),
        (200, timeline),
        (200, json!([pr.clone()])),
        (200, json!([])),
        search(vec![]),
        (200, json!([])),
        (200, json!([])),
        (200, json!([])),
        (200, json!([])),
    ]);
    let (issue, mut a) = client.activity_issue(repo, 1266).unwrap();
    client.collect_activity(repo, &issue, None, &mut a);
    assert_eq!(
        a.search_query.as_deref(),
        Some("repo:sharkdp/fd is:pr in:title gitignore OR negated OR hidden")
    );
    assert!(a.linked.contains(&2097) && a.gaps.is_empty());
    assert_eq!(a.milestone.as_deref(), Some("Next"));
    assert!(a.pulls[&2097].updated_at > issue.updated_at);
    d.issues = vec![issue.clone()];
    let op = &mut d.opportunities[0];
    op.issue = issue;
    op.structural_evidence.clear();
    op.matches = ["src/filter/owner.rs", "scripts/version-bump.sh"]
        .into_iter()
        .map(|file| crate::discovery::CodeMatch {
            file: file.into(),
            symbol: None,
            line: None,
            relevance: 99,
            evidence: vec!["IGNORE".into(), "filename overlap".into()],
        })
        .collect();
    let text = description(&d, &a);
    assert!(
        text.contains("Open pull request #2097")
            && text.contains("avoid duplicate")
            && text.contains("Only words"),
        "{text}"
    );
    for noise in [
        "owner.rs",
        "version-bump",
        "Preview",
        "generate",
        "Opportunity/F",
        "Negating a hidden",
    ] {
        assert!(!text.contains(noise));
    }
    gate(&d, &a, false);
    gate(&d, &open(), false);
    // Neither a closing keyword nor a timeline event is necessary for this title.
    let title_only = with_pull(&d, pr.clone());
    assert!(description(&d, &title_only).contains("Open pull request #2097"));
    let mut explicit = pr.clone();
    explicit["title"] = json!("Adjust traversal");
    explicit["body"] = json!("Fixes issue #1266");
    assert!(description(&d, &with_pull(&d, explicit)).contains("explicitly addresses"));

    let page = |state: &str, start: u64, count: u64| {
        Value::Array((start..start+count).map(|n| json!({
            "state":state,"title":"Maintenance","number":n,"body":null,"merged_at":null,
            "updated_at":"2026-01-01T00:00:00Z","html_url":format!("https://github.com/sharkdp/fd/pull/{n}")
        })).collect())
    };
    let mut hit = pr.clone();
    hit["pull_request"] = json!({});
    let mut rows = vec![
        (200, json!([])),
        (200, page("open", 1, 67)),
        (200, page("closed", 68, 100)),
        search(vec![hit]),
        (200, pr),
        (200, json!([])),
        (200, json!([])),
        (200, json!([])),
        (200, json!([])),
    ];
    for missing in [false, true] {
        if missing {
            rows[4] = (404, json!({}));
        }
        let mut a = open();
        mock_client(rows.clone()).collect_activity(
            &d.github_repository,
            &d.issues[0],
            None,
            &mut a,
        );
        assert!(a.search_hits.contains_key(&2097));
        assert_eq!(a.pulls.len(), if missing { 167 } else { 168 });
        let text = description(&d, &a);
        assert!(
            text.contains("/pull/2097") && !text.contains("no matching pull request"),
            "{text}"
        );
        assert_eq!(text.contains("Open pull request #2097"), !missing);
        assert_eq!(text.contains("Could not verify"), missing);
        gate(&d, &a, false);
    }
}

#[test]
fn same_problem_without_reference_and_issue_links_stop_only_competing_work() {
    let d = readiness::credible_fixture();
    for body in [
        "Fixes #1",
        "This PR fixes #1.",
        "Fix stale cache entries during refresh",
        "Closes https://github.com/example/project/issues/1",
        "Resolves example/project#1",
        "Fix cache refresh returns stale entries",
    ] {
        let a = with_pull(&d, pull("open", body));
        gate(&d, &a, false);
        assert!(description(&d, &a).contains("Open pull request #9"));
    }
    for body in [
        "Fixes #10",
        "Fixes another/project#1",
        "Does not fix #1",
        "Document cache refresh options",
        "Fix documentation for stale cache refresh entries",
        "See #1 for background",
    ] {
        gate(&d, &with_pull(&d, pull("open", body)), true);
    }
    let mut closed = pull("closed", "Fixes #1");
    let a = with_pull(&d, closed.clone());
    assert!(description(&d, &a).contains("Closed without merging"));
    gate(&d, &a, true);
    closed["merged_at"] = json!("2026-08-29T00:00:00Z");
    let a = with_pull(&d, closed);
    assert!(description(&d, &a).contains("Merged pull request"));
    gate(&d, &a, false);
}

#[test]
fn incomplete_or_failed_checks_cannot_authorize_a_workspace() {
    let d = readiness::credible_fixture();
    let clear = collect(&d, vec![(200, json!([])); 5]);
    gate(&d, &clear, true);
    for response in [
        (429, json!({})),
        (500, json!({})),
        (200, json!([{"number":9}])),
    ] {
        let mut rows = vec![(200, json!([])); 5];
        rows[1] = response;
        let a = collect(&d, rows);
        let text = description(&d, &a);
        assert!(text.contains("could not be verified") && !text.contains("No clear competing"));
        gate(&d, &a, false);
    }
    let mut missing = vec![(200, json!([])); 5];
    missing[0].1 = json!([{"event":"cross-referenced"}]);
    gate(&d, &collect(&d, missing), false);
    gate(&d, &Activity::unavailable(), false);
}

#[test]
fn maintainer_hold_assignment_closed_issue_and_recent_commit_are_visible() {
    let mut d = readiness::credible_fixture();
    d.opportunities[0].issue.comments = 2;
    let comment = json!({"html_url":"https://github.com/example/project/issues/1#issuecomment-21",
        "body":"Please wait for the next release","author_association":"MEMBER","user":{"login":"alex"},"updated_at":"2026-11-11T11:11:11Z"});
    let mut noise = comment.clone();
    noise["body"] = json!("Thank you!");
    let mut rows = vec![(200, json!([])); 5];
    rows[3].1 = json!([comment, noise]);
    let a = collect(&d, rows);
    assert!(a.gaps.is_empty());
    assert!(description(&d, &a).contains("project team comment"));
    let review = PlanReview::generate(&d, 1).unwrap();
    assert_eq!(
        readiness::decide(&review, &d.opportunities[0].issue, &a)
            .comments
            .len(),
        1
    );
    gate(&d, &a, false);
    let mut a = open();
    a.assignees.push("alex".into());
    gate(&d, &a, false);
    a.assignees.clear();
    a.state = Some("closed".into());
    gate(&d, &a, false);
    let mut rows = vec![(200, json!([])); 5];
    rows[3].1 = json!([{"html_url":"https://github.com/example/project/commit/ab","commit":{"message":"Fixes #1"}}]);
    let a = collect(&readiness::credible_fixture(), rows);
    assert!(description(&d, &a).contains("recent change"));
    gate(&d, &a, false);
}

#[test]
fn commits_and_changed_files_can_corroborate_a_link_but_a_mention_alone_cannot() {
    let d = readiness::credible_fixture();
    let mut rows = vec![(200, json!([])); 7];
    rows[1].1 = json!([pull("open", "See #1")]);
    rows[3].1 = json!([{"html_url":"https://github.com/example/project/commit/ab","commit":{"message":"Fixes #1"}}]);
    let a = collect(&d, rows.clone());
    assert!(description(&d, &a).contains("a commit explicitly"));
    gate(&d, &a, false);
    rows[3].1 = json!([]);
    rows[4].1 = json!([{"filename":"src/cache.rs"}]);
    let mut a = collect(&d, rows);
    gate(&d, &a, true);
    a.linked.insert(9);
    gate(&d, &a, false);
}

#[test]
fn linked_pull_outside_recent_sample_and_area_commit_keep_their_sources() {
    let d = readiness::credible_fixture();
    let mut rows = vec![(200, json!([])); 9];
    let mut linked = pull("closed", "Fixes #1");
    linked["pull_request"] = json!({});
    rows[0].1 = json!([{"event":"cross-referenced","source":{"issue":linked}}]);
    rows[3].1 = pull("closed", "Fixes #1");
    rows[7].1 = json!([{"html_url":"https://github.com/example/project/commit/2","commit":{"message":"Fixes #1","author":{"date":"2026-09-01T00:00:00Z"}}}]);
    let mut a = open();
    rows.insert(3, search(vec![]));
    mock_client(rows).collect_activity(
        &d.github_repository,
        &d.issues[0],
        Some("src/cache.rs"),
        &mut a,
    );
    assert!(a.gaps.is_empty(), "{:?}", a.gaps);
    assert_eq!(a.history_path.as_deref(), Some("src/cache.rs"));
    assert!(a.linked.contains(&9));
    assert!(description(&d, &a).contains("commit/2"));
    gate(&d, &a, false);
}

#[test]
fn partial_pagination_and_a_late_commit_do_not_disappear() {
    let d = readiness::credible_fixture();
    let mut rows = vec![(200, json!([])); 8];
    let mut page = Vec::new();
    for n in 10..110 {
        let mut pr = pull("open", "");
        pr["number"] = json!(n);
        pr["title"] = json!("Other work");
        pr["html_url"] = json!(format!("https://github.com/example/project/pull/{n}"));
        page.push(pr);
    }
    rows[1].1 = json!(page);
    rows[2].1 = json!([pull("open", "")]);
    rows[4].1 = json!([
        {"html_url":"https://github.com/example/project/commit/1","commit":{"message":"Cleanup"}},
        {"html_url":"https://github.com/example/project/commit/2","commit":{"message":"Fixes #1"}}
    ]);
    let a = collect(&d, rows.clone());
    assert!(a.gaps.is_empty(), "{:?}", a.gaps);
    let review = PlanReview::generate(&d, 1).unwrap();
    let decision = readiness::decide(&review, &d.issues[0], &a);
    assert!(decision.pulls[0].commit.unwrap().html_url.ends_with("/2"));
    gate(&d, &a, false);
    rows[2] = (503, json!({}));
    let a = collect(&d, rows);
    assert!(!a.gaps.is_empty() && a.pulls.len() == 100);
    gate(&d, &a, false);
}

#[test]
fn newer_timeline_lead_survives_stale_search_and_closed_list() {
    let d = readiness::credible_fixture();
    let mut stale = pull("closed", "Fixes #1");
    stale["pull_request"] = json!({});
    let mut recent = pull("open", "Fixes #1");
    recent["updated_at"] = json!("2026-12-26T01:02:03Z");
    recent["pull_request"] = json!({});
    let mut a = open();
    mock_client(vec![
        (
            200,
            json!([{"event":"cross-referenced","source":{"issue":recent}}]),
        ),
        (200, json!([])),
        (200, json!([stale])),
        search(vec![stale]),
        (200, recent),
        (200, json!([])),
        (200, json!([])),
        (200, json!([])),
        (200, json!([])),
    ])
    .collect_activity(&d.github_repository, &d.issues[0], None, &mut a);
    assert!(a.gaps.is_empty() && a.linked.contains(&9) && a.search_hits.contains_key(&9));
    assert!(description(&d, &a).contains("Open pull request #9"));
    gate(&d, &a, false);
}

#[test]
fn resume_checks_the_full_description_beyond_the_excerpt() {
    let long_report = || {
        let mut report = readiness::credible_fixture();
        report.opportunities[0]
            .issue
            .body
            .push_str(&" context".repeat(110));
        report.issues[0] = report.opportunities[0].issue.clone();
        report
    };
    let mut report = long_report();
    let commit = report.github_repository.commit.clone();
    let saved = &PlanReview::generate(&report, 1).unwrap().into_plan();
    assert!(reassess(saved, &commit, false, Ok((long_report(), open()))).is_ok());
    report.opportunities[0]
        .issue
        .body
        .push_str(" Keep the public API unchanged.");
    report.issues[0] = report.opportunities[0].issue.clone();
    let current = PlanReview::generate(&report, 1).unwrap();
    assert_eq!(saved.interpretation, current.plan().interpretation);
    assert_ne!(saved.issue_body_sha256, current.plan().issue_body_sha256);
    assert!(!same_scope(saved, current.plan()));
    assert!(
        reassess(saved, &commit, false, Ok((report, open())))
            .unwrap_err()
            .contains("scope changed")
    );
    let mut legacy = saved.clone();
    legacy.issue_body_sha256 = None;
    assert!(!same_scope(&legacy, &legacy));
}

#[test]
fn rust_test_declarations_cannot_authorize_preparation() {
    let issue = readiness::credible_fixture().issues.remove(0);
    let root = workspace::tests::test_root();
    fs::create_dir_all(root.join("src")).unwrap();
    for (path, source, allowed) in [
        ("src/cache.rs", "#[test]\nfn refresh_cache() {}", false),
        (
            "src/cache.rs",
            "#[tokio::test] async fn refresh_cache() {}",
            false,
        ),
        (
            "src/cache.rs",
            "#[cfg(test)] mod checks { pub fn refresh_cache() {} }",
            false,
        ),
        (
            "src/cache.rs",
            "#[test] fn check() {} pub fn refresh_cache() {}",
            true,
        ),
        ("src/cache_test.rs", "pub fn refresh_cache() {}", false),
    ] {
        fs::write(root.join(path), source).unwrap();
        let report = crate::intelligence::plan::tests::discover_issue(&root, issue.clone());
        gate(&report, &open(), allowed);
        let file = report
            .analysis
            .architecture
            .files
            .iter()
            .find(|f| f.path == path)
            .unwrap();
        assert_eq!(file.is_test_file, path.ends_with("_test.rs"));
        assert_eq!(
            file.symbols
                .iter()
                .find(|s| s.name == "refresh_cache")
                .unwrap()
                .is_test,
            !allowed
        );
        fs::remove_file(root.join(path)).unwrap();
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn test_path_conventions_cannot_authorize_preparation() {
    let mut d = readiness::credible_fixture();
    gate(&d, &open(), true);
    for &path in crate::inspection::TEST_PATHS {
        for e in &mut d.opportunities[0].structural_evidence {
            e.file = Some(path.into());
        }
        let review = PlanReview::generate(&d, 1).unwrap();
        assert!(
            review
                .plan()
                .change_justifications
                .iter()
                .any(|r| r.path.as_deref() == Some(path))
        );
        assert!(
            readiness::decide(&review, &d.issues[0], &open())
                .path
                .is_none(),
            "{path}"
        );
        gate(&d, &open(), false);
    }
}

#[test]
fn stale_or_unavailable_reviews_cannot_authorize_resume() {
    let d = readiness::credible_fixture();
    let review = PlanReview::generate(&d, 1).unwrap();
    let saved = review.plan();
    let commit = &d.github_repository.commit;
    let check = |a| reassess(saved, commit, false, Ok((readiness::credible_fixture(), a)));
    assert!(
        reassess(saved, commit, false, Err("offline".into()))
            .unwrap_err()
            .contains("stale")
    );
    assert!(
        check(Activity::unavailable())
            .unwrap_err()
            .contains("stale")
    );
    let active = with_pull(&d, pull("open", "Fixes #1"));
    assert!(check(active).unwrap_err().contains("preserved"));
    assert!(check(with_pull(&d, pull("closed", "Fixes #1"))).is_ok());
    let mut refreshed = readiness::credible_fixture();
    refreshed.opportunities[0].issue.updated_at = "2026-12-25".into();
    refreshed.opportunities[0].issue.comments = 1;
    assert!(reassess(saved, commit, false, Ok((refreshed, open()))).is_ok());
    assert!(
        reassess(
            saved,
            "changed",
            false,
            Ok((readiness::credible_fixture(), open()))
        )
        .is_err()
    );
    let mut changed = saved.clone();
    changed.locations.clear();
    changed.change_justifications.clear();
    assert!(!same_scope(&changed, saved));
}

#[test]
fn independent_hits_require_evidence_and_preserve_uncertainty() {
    let d = readiness::credible_fixture();
    for (title, expected, allowed) in [
        (
            "fix(cli): stale-cache entries during refresh",
            "Open pull request #9",
            false,
        ),
        ("Fix stale-cache entries", "Possible match", true),
        (
            "Fix documentation for stale-cache entries",
            "no matching pull request",
            true,
        ),
        ("Document refresh options", "no matching pull request", true),
    ] {
        let mut pr = pull("open", "");
        pr["title"] = json!(title);
        pr["pull_request"] = json!({});
        let mut rows = vec![(200, json!([])); 6];
        rows[3] = search(vec![pr.clone()]);
        if title != "Document refresh options" {
            rows.insert(4, (200, pr));
            rows.extend(vec![(200, json!([])); 2]);
        }
        let mut a = open();
        mock_client(rows).collect_activity(&d.github_repository, &d.issues[0], None, &mut a);
        assert!(a.gaps.is_empty(), "{:?}", a.gaps);
        let text = description(&d, &a);
        assert!(text.contains(expected), "{text}");
        gate(&d, &a, allowed);
    }
}

#[test]
fn broken_search_responses_do_not_appear_empty() {
    let d = readiness::credible_fixture();
    let mut foreign = pull("open", "Fixes #1");
    foreign["pull_request"] = json!({});
    foreign["html_url"] = json!("https://github.com/other/project/pull/9");
    for (response, reason) in [
        ((200, json!({"items":null})), "could not read"),
        (search(vec![foreign]), "could not read"),
        ((503, json!({})), "request failed"),
        ((429, json!({})), "rate limit"),
    ] {
        let mut rows = vec![(200, json!([])); 6];
        rows[3] = response;
        let mut a = open();
        mock_client(rows).collect_activity(&d.github_repository, &d.issues[0], None, &mut a);
        let text = description(&d, &a);
        assert!(
            text.contains(reason) && !text.contains("no matching pull request"),
            "{text}"
        );
        gate(&d, &a, false);
    }
}

#[test]
fn search_limits_and_unconfirmed_links_are_distinct_from_no_matches() {
    let d = readiness::credible_fixture();
    for result in [
        (403, json!({})),
        (
            200,
            json!({"items":[],"total_count":0,"incomplete_results":true}),
        ),
        (
            200,
            json!({"items":[],"total_count":12,"incomplete_results":false}),
        ),
    ] {
        let mut rows = vec![(200, json!([])); 6];
        rows[3] = result;
        let mut a = open();
        mock_client(rows).collect_activity(&d.github_repository, &d.issues[0], None, &mut a);
        let text = description(&d, &a);
        assert!(text.contains("incomplete") && !text.contains("no matching pull request"));
        gate(&d, &a, false);
    }
    let mut a = with_pull(&d, pull("open", "Background only"));
    assert!(description(&d, &a).contains("no matching pull request"));
    a.linked.insert(9);
    let text = description(&d, &a);
    assert!(text.contains("purpose is unclear") && !text.contains("no matching pull request"));
    gate(&d, &a, true);
}

#[test]
fn incomplete_summary_names_failed_stage_and_hides_negative_claims() {
    let d = readiness::credible_fixture();
    let mut rows = vec![(200, json!([])); 5];
    rows[1] = (429, json!({"message":"Secondary rate limit exceeded"}));
    let a = collect(&d, rows);
    let text = description(&d, &a);
    assert!(
        text.contains("secondary rate limit")
            && text.contains("seconds")
            && text.contains("open PRs"),
        "{text}"
    );
    assert!(
        text.contains("Checked the issue and code") && !text.contains("no matching pull request")
    );
    gate(&d, &a, false);
}

#[test]
fn filename_path_and_ambiguous_declarations_are_investigation_only() {
    for title in ["Cache behavior", "Check src/cache.rs", "refresh_cache"] {
        let mut issue = discovery().issues.remove(0);
        issue.title = title.into();
        issue.body.clear();
        let d = crate::intelligence::plan::tests::discover_issue(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/readiness"),
            issue,
        );
        gate(&d, &open(), false);
    }
    let mut d = discovery();
    d.opportunities[0].issue.body = "`refresh_cache` fails".into();
    gate(&d, &open(), false);
}
