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
        ok(tests::public_repo("example", "project")),
        ok(json!({"sha":"a".repeat(40)})),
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
    rows.push(ok(tests::public_repo("example", "project")));
    rows.push(ok(closed));
    let (mut client, rx) = counting_server(rows);
    let cache = std::env::temp_dir().join(format!(
        "hecate-count-{}-{}",
        std::process::id(),
        limits::now()
    ));
    fs::create_dir(&cache).unwrap();
    client.cache_dir = cache.clone();
    let (report, review, activity) =
        crate::application::guided_issue_with(&client, "example/project", 1, None).unwrap();
    let repo = &report.github_repository;
    assert!(activity.gaps.is_empty(), "{:?}", activity.gaps);
    assert_eq!(activity.comments.len(), 1);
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
        ["/repos/example/project", "/repos/example/project/issues/1"]
    );
    fs::remove_dir_all(cache).unwrap();
}

#[test]
fn review_and_file_history_use_the_same_unique_implementation() {
    let mut issue = readiness::credible_fixture().issues.remove(0);
    let root = crate::workspace::tests::test_root();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/a.rs"), "pub fn unrelated() {}").unwrap();
    fs::write(
        root.join("src/cache.rs"),
        "pub fn refresh_cache() {} pub fn update_cache() {}",
    )
    .unwrap();
    fs::write(root.join("src/load.rs"), "pub fn load_cache() {}").unwrap();
    for (body, target, multiple) in [
        ("See src/a.rs.", None, false),
        (
            "See src/a.rs. Calling `refresh_cache` returns stale entries.",
            Some("src/cache.rs"),
            false,
        ),
        (
            "Calling `refresh_cache` fails. Calling `update_cache` fails.",
            Some("src/cache.rs"),
            false,
        ),
        (
            "Calling `refresh_cache` fails. Calling `load_cache` fails.",
            None,
            true,
        ),
    ] {
        issue.body = body.into();
        let d = crate::intelligence::plan::tests::discover_issue(&root, issue.clone());
        let review = PlanReview::generate(&d, 1).unwrap();
        let mut rows = vec![
            ok(json!([])),
            ok(json!([])),
            ok(json!([])),
            ok(json!({"total_count":0,"items":[],"incomplete_results":false})),
            ok(json!([])),
        ];
        if target.is_some() {
            rows.push(ok(json!([{"html_url":"https://github.com/example/project/commit/area","commit":{"message":"Fixes #1"}}])));
        }
        let (client, rx) = counting_server(rows);
        let mut a = activity::Activity {
            state: Some("open".into()),
            ..Default::default()
        };
        crate::application::collect_review_activity(
            &client,
            &d.github_repository,
            &issue,
            &review,
            &mut a,
        );
        let decision = readiness::decide(&review, &issue, &a);
        assert!(a.gaps.is_empty(), "{:?}", a.gaps);
        assert_eq!(decision.multiple_paths, multiple, "{body}");
        assert_eq!(decision.path, target, "{body}");
        assert_eq!(a.history_path.as_deref(), target);
        let paths = rx
            .try_iter()
            .filter(|p| p.contains("&path="))
            .collect::<Vec<_>>();
        assert_eq!(paths.len(), usize::from(target.is_some()));
        if target.is_some() {
            assert!(paths[0].ends_with("&path=src%2Fcache.rs"));
            assert!(decision.commits[0].html_url.ends_with("/area"));
        }
        assert!(decision.stop.is_some());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn direct_issue_references_get_the_three_enrichment_slots_before_keywords() {
    let d = readiness::credible_fixture();
    let pr = |n: u64, title: &str, body: &str| {
        json!({
            "number":n,"title":title,"body":body,"state":"open","merged_at":null,
            "html_url":format!("https://github.com/example/project/pull/{n}"),"updated_at":"2026-10-01"
        })
    };
    let mut pulls = vec![
        pr(2, "See #1", ""),
        pr(3, "Cleanup", "References example/project#1"),
        pr(4, "Other", "https://github.com/example/project/issues/1"),
    ];
    for n in 5..10 {
        pulls.push(pr(n, "Cache refresh stale entries", "other/project#1"));
    }
    let mut rows = vec![
        ok(json!([])),
        ok(json!(pulls)),
        ok(json!([])),
        ok(json!({"total_count":0,"items":[],"incomplete_results":false})),
    ];
    for _ in 0..3 {
        rows.push(ok(json!([{"html_url":"https://github.com/example/project/commit/f","commit":{"message":"Fixes #1"}}])));
        rows.push(ok(json!([])));
    }
    rows.push(ok(json!([])));
    let (client, rx) = counting_server(rows);
    let mut a = activity::Activity {
        state: Some("open".into()),
        ..Default::default()
    };
    client.collect_activity(&d.github_repository, &d.issues[0], None, &mut a);
    assert!(a.gaps.is_empty(), "{:?}", a.gaps);
    assert_eq!(a.enriched.into_iter().collect::<Vec<_>>(), [2, 3, 4]);
    assert_eq!(rx.try_iter().count(), 11);
    for n in 2..=4 {
        assert_eq!(a.pulls[&n].commits.len(), 1);
    }
}

#[test]
fn excess_direct_references_are_visible_and_order_independent() {
    let d = readiness::credible_fixture();
    let mut pulls: Vec<_> = (2..=5).map(|n| json!({
        "number":n,"title":"Other work","body":"See #1","state":"open","merged_at":null,
        "html_url":format!("https://github.com/example/project/pull/{n}"),"updated_at":"2026-01-01"
    })).collect();
    let mut hit = pulls[0].clone();
    hit["pull_request"] = json!({});
    for _ in 0..2 {
        let mut rows = vec![
            ok(json!([{"event":"cross-referenced","source":{"issue":hit}}])),
            ok(json!(pulls)),
            ok(json!([])),
            ok(json!({"total_count":1,"items":[hit],"incomplete_results":false})),
        ];
        rows.extend((0..7).map(|_| ok(json!([]))));
        let (client, rx) = counting_server(rows);
        let mut a = activity::Activity {
            state: Some("open".into()),
            ..Default::default()
        };
        client.collect_activity(&d.github_repository, &d.issues[0], None, &mut a);
        let review = PlanReview::generate(&d, 1).unwrap();
        let decision = readiness::decide(&review, &d.issues[0], &a);
        assert_eq!(a.enriched.iter().copied().collect::<Vec<_>>(), [2, 4, 5]);
        assert_eq!(rx.try_iter().count(), 11);
        assert!(!a.gaps.is_empty() && decision.stop.is_some());
        assert_eq!(decision.pulls.len(), 4);
        assert!(
            decision
                .pulls
                .iter()
                .all(|m| m.work == readiness::Work::Reference)
        );
        pulls.reverse();
    }
}

#[test]
fn stale_direct_search_hint_loses_priority_after_detail_refresh() {
    let d = readiness::credible_fixture();
    let hit = |n: u64| {
        json!({"number":n,"title":"Cache refresh notes","body":"See #1",
        "state":"open","merged_at":null,"updated_at":"2026-01-01",
        "html_url":format!("https://github.com/example/project/pull/{n}"),"pull_request":{}})
    };
    let mut fresh = hit(99);
    fresh["body"] = json!("");
    fresh["updated_at"] = json!("2026-02-01");
    let mut rows = vec![
        ok(json!([])),
        ok(json!([hit(2), hit(3), hit(4)])),
        ok(json!([])),
        ok(json!({"total_count":1,"items":[hit(99)],"incomplete_results":false})),
        ok(fresh),
    ];
    rows.extend((0..7).map(|_| ok(json!([]))));
    let (client, rx) = counting_server(rows);
    let mut a = activity::Activity {
        state: Some("open".into()),
        ..Default::default()
    };
    client.collect_activity(&d.github_repository, &d.issues[0], None, &mut a);
    assert_eq!(a.enriched.iter().copied().collect::<Vec<_>>(), [2, 3, 4]);
    assert!(a.gaps.is_empty(), "{:?}", a.gaps);
    assert_eq!(rx.try_iter().count(), 12);
}

#[test]
fn weak_search_details_cannot_exhaust_quota_before_direct_reference() {
    let d = readiness::credible_fixture();
    let hit = |n: u64, body: &str| {
        json!({
            "number":n,"title":"Cache refresh notes","body":body,"state":"open","merged_at":null,
            "html_url":format!("https://github.com/example/project/pull/{n}"),
            "updated_at":"2026-10-01","pull_request":{}
        })
    };
    let direct = hit(99, "See #1");
    let (client, rx) = counting_server(vec![
        ok(json!([])),
        ok(json!([])),
        ok(json!([])),
        ok(json!({"total_count":2,"items":[hit(2,""),direct],"incomplete_results":false})),
        ok(direct),
        ok(
            json!([{"html_url":"https://github.com/example/project/commit/f","commit":{"message":"Fixes #1"}}]),
        ),
        (
            200,
            "X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: 4102444800\r\n".into(),
            b"[]".to_vec(),
        ),
    ]);
    let mut a = activity::Activity {
        state: Some("open".into()),
        ..Default::default()
    };
    client.collect_activity(&d.github_repository, &d.issues[0], None, &mut a);
    let paths = rx.try_iter().collect::<Vec<_>>();
    assert_eq!(paths.len(), 7);
    assert!(paths[4].ends_with("/pulls/99"));
    assert!(paths[5].contains("/pulls/99/commits?"));
    assert!(a.unresolved.contains_key(&2) && !a.gaps.is_empty());
    let review = PlanReview::generate(&d, 1).unwrap();
    let decision = readiness::decide(&review, &d.issues[0], &a);
    assert_eq!(decision.pulls[0].work, readiness::Work::Active);
    assert!(decision.pulls[0].commit.is_some() && decision.stop.is_some());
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
            ok(tests::public_repo("example", "project")),
            ok(json!({"sha":"a".repeat(40)})),
            (code, String::new(), b"{}".to_vec()),
        ]);
        let error = crate::application::guided_issue_with(&client, "example/project", 1, None)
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
            .to_string()
            .contains("exceeds")
    );
    assert!(
        client
            .json::<u64>(&format!("{url}/other"))
            .unwrap_err()
            .to_string()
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
            .to_string()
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
            .to_string()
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
            .to_string()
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
            .unwrap_err()
            .to_string();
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
            .unwrap_err()
            .to_string();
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
