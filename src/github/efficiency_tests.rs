use super::*;
use crate::intelligence::{plan::PlanReview, readiness};
use serde_json::{Value, json};
use std::sync::mpsc;

fn counting_server(rows: Vec<(u16, String, Vec<u8>)>) -> (GitHubClient, mpsc::Receiver<String>) {
    let (tx, rx) = mpsc::channel();
    let base = tests::serve(rows, move |request| {
        tx.send(request.split_whitespace().nth(1).unwrap().to_owned())
            .unwrap();
    });
    (GitHubClient::with_config(base, PathBuf::new()).unwrap(), rx)
}

fn ok(value: Value) -> (u16, String, Vec<u8>) {
    (200, String::new(), value.to_string().into_bytes())
}

#[test]
fn representative_investigation_deduplicates_and_refreshes_on_resume() {
    let issue = json!({"number":1,"title":"Cache refresh returns stale entries","html_url":"https://github.com/example/project/issues/1","comments":1,"labels":[],"assignees":[],"created_at":"2026-01-01","updated_at":"2026-01-02","state":"open"});
    let pr = json!({"number":9,"title":"Refresh handling","body":"Fixes #1","state":"open","merged_at":null,"html_url":"https://github.com/example/project/pull/9","updated_at":"2026-01-03","pull_request":{}});
    let timeline = json!([{"event":"cross-referenced","source":{"issue":pr}},
        {"event":"commented","html_url":"https://github.com/example/project/issues/1#issuecomment-6","body":"Please review","updated_at":"2026-01-02","author_association":"MEMBER"}]);
    let mut rows = vec![
        ok(
            json!({"name":"project","html_url":"https://github.com/example/project","default_branch":"main"}),
        ),
        ok(json!({"sha":"abc"})),
        ok(issue.clone()),
        (200, String::new(), tests::fixture_archive()),
        ok(timeline),
        ok(json!([pr])),
        ok(json!([])),
        ok(json!({"total_count":1,"incomplete_results":false,"items":[pr]})),
        ok(json!([])),
        ok(json!([])),
        ok(json!([])),
    ];
    let mut closed = issue;
    closed["state"] = json!("closed");
    rows.push(ok(closed));
    let (mut client, rx) = counting_server(rows);
    let cache = std::env::temp_dir().join(format!(
        "hecate-count-{}-{}",
        std::process::id(),
        limits::now()
    ));
    fs::create_dir(&cache).unwrap();
    client.cache_dir = cache.clone();
    let (report, activity) =
        crate::application::guided_issue_with(&client, "example/project", 1).unwrap();
    let repo = &report.github_repository;
    assert!(activity.gaps.is_empty(), "{:?}", activity.gaps);
    assert_eq!(activity.comments.len(), 1);
    let review = PlanReview::generate(&report, 1).unwrap();
    let decision = readiness::decide(&review, &report.issues[0], &activity);
    assert_eq!(decision.pulls[0].work, readiness::Work::Active);
    assert!(decision.stop.is_some());
    assert_eq!(client.repository("example/project").unwrap(), *repo);
    assert_eq!(
        client.activity_issue(repo, 1).unwrap().1.state.as_deref(),
        Some("open")
    );
    let paths: Vec<_> = rx.try_iter().collect();
    assert_eq!(paths.len(), 11, "{paths:?}");
    assert_eq!(
        paths
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        11
    );
    assert_eq!(
        paths.iter().filter(|p| p.starts_with("/search/")).count(),
        1
    );
    assert!(
        !paths
            .iter()
            .any(|p| p.contains("/comments?") || p.ends_with("/pulls/9"))
    );
    let fresh = GitHubClient::with_config(client.api_base.clone(), cache.clone()).unwrap();
    fresh.source_checkout(repo).unwrap();
    assert_eq!(
        fresh.activity_issue(repo, 1).unwrap().1.state.as_deref(),
        Some("closed")
    );
    assert_eq!(
        rx.try_iter().collect::<Vec<_>>(),
        ["/repos/example/project/issues/1"]
    );
    fs::remove_dir_all(cache).unwrap();
}

#[test]
fn failed_issue_lookup_does_not_start_repository_wide_pagination() {
    for (code, expected) in [
        (403, "denied access"),
        (401, "denied access"),
        (404, "not found"),
        (500, "HTTP"),
        (200, "decode"),
    ] {
        let (client, rx) = counting_server(vec![
            ok(
                json!({"name":"project","html_url":"https://github.com/example/project","default_branch":"main"}),
            ),
            ok(json!({"sha":"abc"})),
            (code, String::new(), b"{}".to_vec()),
        ]);
        let error = crate::application::guided_issue_with(&client, "example/project", 1)
            .err()
            .unwrap();
        assert!(
            error.contains(expected) && !error.contains("rate limit"),
            "{error}"
        );
        assert_eq!(rx.try_iter().count(), 3);
    }
}

#[test]
fn core_exhaustion_stops_network_but_preserves_cache_and_search() {
    let (client,rx)=counting_server(vec![
        (200,"X-RateLimit-Resource: core\r\nX-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: 4102444800\r\n".into(),b"42".to_vec()),
        (200,"X-RateLimit-Resource: search\r\nX-RateLimit-Remaining: 5\r\n".into(),b"7".to_vec())]);
    let url = format!("{}/repos/a/b", client.api_base);
    assert_eq!(client.json::<u64>(&url).unwrap(), 42);
    assert_eq!(client.json::<u64>(&url).unwrap(), 42);
    assert!(
        client
            .json_with_limit::<u64>(&url, 1)
            .unwrap_err()
            .contains("exceeds")
    );
    assert!(
        client
            .json::<u64>(&format!("{url}/other"))
            .unwrap_err()
            .contains("core rate limit")
    );
    assert_eq!(
        client
            .json::<u64>(&format!("{}/search/issues", client.api_base))
            .unwrap(),
        7
    );
    assert_eq!(
        client.limits.lock().unwrap().remaining(),
        (Some(0), Some(5))
    );
    assert_eq!(rx.try_iter().count(), 2);
}

#[test]
fn primary_and_secondary_limits_honor_separate_deadlines() {
    let mut limits = limits::Limits::default();
    let mut h = reqwest::header::HeaderMap::new();
    h.insert("x-ratelimit-remaining", "0".parse().unwrap());
    h.insert("x-ratelimit-reset", "150".parse().unwrap());
    h.insert("retry-after", "20".parse().unwrap());
    assert!(
        limits
            .observe(true, 403, &h, "API rate limit exceeded", 100)
            .unwrap_err()
            .contains("50 seconds")
    );
    assert!(limits.check(false, 1, 100).is_ok());
    assert!(limits.check(true, 1, 149).is_err());
    assert!(limits.check(true, 1, 150).is_ok());
    h.clear();
    h.insert("retry-after", "12".parse().unwrap());
    assert!(
        limits
            .observe(false, 429, &h, "secondary rate limit", 200)
            .unwrap_err()
            .contains("12 seconds")
    );
    assert!(limits.check(true, 1, 211).is_err());
    assert!(limits.check(false, 1, 212).is_ok());
    h.clear();
    assert!(
        limits
            .observe(
                false,
                403,
                &h,
                "You have exceeded a secondary rate limit",
                300
            )
            .unwrap_err()
            .contains("60 seconds")
    );
}

#[test]
fn three_full_open_pages_stop_with_partial_evidence() {
    let d = readiness::credible_fixture();
    let page = |start: u64| {
        let rows = (start..start + 100)
            .map(|n| {
                json!({
                    "number":n,"title":"Other work",
                    "body":"Fixes #10 and https://github.com/example/project/issues/11",
                    "html_url":format!("https://github.com/example/project/pull/{n}"),
                    "state":"open","merged_at":null,"updated_at":"2026-01-01"
                })
            })
            .collect::<Vec<_>>();
        ok(json!(rows))
    };
    let (client, rx) = counting_server(vec![
        ok(json!([])),
        page(2),
        page(102),
        page(202),
        ok(json!([])),
        ok(json!({"total_count":0,"items":[],"incomplete_results":false})),
        ok(json!([])),
    ]);
    let mut a = activity::Activity {
        state: Some("open".into()),
        ..Default::default()
    };
    client.collect_activity(&d.github_repository, &d.issues[0], None, &mut a);
    assert_eq!(a.pulls.len(), 300);
    assert!(a.enriched.is_empty(), "Issue #1 must not match #10 or #11");
    assert!(a.gaps.contains("activity pagination limit reached"));
    let paths = rx.try_iter().collect::<Vec<_>>();
    assert_eq!(
        paths
            .iter()
            .filter(|s| s.contains("pulls?state=open"))
            .count(),
        3
    );
    assert_eq!(paths.len(), 7);
    assert!(
        readiness::decide(&PlanReview::generate(&d, 1).unwrap(), &d.issues[0], &a)
            .stop
            .is_some()
    );
}

#[test]
fn secondary_limit_stops_both_resources_after_one_request() {
    let (client, rx) = counting_server(vec![(
        403,
        "Retry-After: 120\r\nX-RateLimit-Remaining: 44\r\n".into(),
        br#"{"message":"Secondary rate limit exceeded"}"#.to_vec(),
    )]);
    for suffix in [
        "/repos/example/project",
        "/search/issues",
        "/repos/other/project",
    ] {
        let error = client
            .json::<Value>(&format!("{}{suffix}", client.api_base))
            .unwrap_err();
        assert!(
            error.contains("secondary rate limit") && error.contains("seconds"),
            "{error}"
        );
    }
    assert_eq!(rx.try_iter().count(), 1);
}

#[test]
fn search_exhaustion_does_not_consume_core_or_hide_the_reason() {
    let (client,rx)=counting_server(vec![(403,"X-RateLimit-Resource: search\r\nX-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: 4102444800\r\n".into(),b"{}".to_vec()),ok(json!(3))]);
    for page in 1..=2 {
        let error = client
            .json::<Value>(&format!("{}/search/issues?page={page}", client.api_base))
            .unwrap_err();
        assert!(error.contains("search rate limit"));
    }
    assert_eq!(
        client
            .json::<u64>(&format!("{}/repos/example/project", client.api_base))
            .unwrap(),
        3
    );
    assert_eq!(rx.try_iter().count(), 2);
}

#[test]
fn insufficient_core_quota_stops_before_activity_and_prevents_readiness() {
    let d = readiness::credible_fixture();
    let (client, rx) = counting_server(vec![(
        200,
        "X-RateLimit-Remaining: 3\r\n".into(),
        b"1".to_vec(),
    )]);
    client.json::<u64>(&client.api_base).unwrap();
    let mut a = activity::Activity {
        state: Some("open".into()),
        ..Default::default()
    };
    client.collect_activity(&d.github_repository, &d.issues[0], None, &mut a);
    let review = PlanReview::generate(&d, 1).unwrap();
    let decision = readiness::decide(&review, &d.issues[0], &a);
    assert!(decision.stop.is_some() && a.recovery.unwrap().contains("core rate limit"));
    assert_eq!(rx.try_iter().count(), 1);
}
