use super::*;
use serde_json::{Value, json};
use std::io::{ErrorKind, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Instant;
use tests::{fixture_archive, public_repo, serve};

type Reply = (u16, String, Vec<u8>);

fn json_reply(body: Value) -> Reply {
    (200, String::new(), body.to_string().into_bytes())
}

fn server(rows: Vec<Reply>) -> (String, mpsc::Receiver<(String, Option<String>)>) {
    let (tx, rx) = mpsc::channel();
    let base = serve(rows, move |request| {
        let auth = request
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
            .map(|(_, value)| value.trim().to_owned());
        tx.send((request.split_whitespace().nth(1).unwrap().to_owned(), auth))
            .unwrap();
    });
    (base, rx)
}

fn authenticated(base: String) -> GitHubClient {
    GitHubClient::build(
        base,
        PathBuf::new(),
        Authentication::from_environment(|name| {
            Some(
                if name == "GITHUB_TOKEN" {
                    "synthetic-credential"
                } else {
                    "other"
                }
                .into(),
            )
        })
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn access_reports_only_local_configuration_without_http() {
    use GitHubAccess::{Anonymous, Configured};
    use TokenSource::{GhToken, GitHubToken};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    const PRIMARY: &str = "canaryAlpha-12347-endPrimary";
    const SECONDARY: &str = "canaryBeta-98346-endSecondary";
    const INVALID: &str = "malformedDelta\nendInvalid";
    for (primary, fallback, expected) in [
        (None, None, Ok(Anonymous)),
        (Some(" "), Some("\t"), Ok(Anonymous)),
        (Some(PRIMARY), None, Ok(Configured(GitHubToken))),
        (None, Some(SECONDARY), Ok(Configured(GhToken))),
        (Some(" \t"), Some(SECONDARY), Ok(Configured(GhToken))),
        (Some(PRIMARY), Some(SECONDARY), Ok(Configured(GitHubToken))),
        (
            Some(INVALID),
            Some(SECONDARY),
            Err(Error::InvalidCredential),
        ),
        (None, Some(INVALID), Err(Error::InvalidCredential)),
    ] {
        let auth = Authentication::from_environment(|key| match key {
            "GITHUB_TOKEN" => primary.map(Into::into),
            "GH_TOKEN" => fallback.map(Into::into),
            _ => panic!("unexpected configuration lookup"),
        });
        let actual =
            auth.map(|auth| GitHubClient::build(base.clone(), PathBuf::new(), auth).unwrap());
        let output = match &actual {
            Ok(client) => {
                let access = client.access();
                assert_eq!(access, client.access());
                assert_eq!(
                    access.to_string(),
                    match access {
                        Anonymous => "Anonymous",
                        Configured(GitHubToken) => "Configured via GITHUB_TOKEN",
                        Configured(GhToken) => "Configured via GH_TOKEN",
                    }
                );
                format!("{client:?} {access:?} {access}")
            }
            Err(error) => format!("{error:?} {error}"),
        };
        for secret in [
            PRIMARY,
            SECONDARY,
            INVALID,
            "canaryAlpha",
            "canaryBeta",
            "endPrimary",
            "endSecondary",
            "malformedDelta",
            "endInvalid",
        ] {
            assert!(
                !output.contains(secret),
                "credential in configuration diagnostics"
            );
        }
        assert_eq!(actual.map(|client| client.access()), expected);
    }
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[cfg(any(unix, windows))]
#[test]
fn non_unicode_credentials_fail_only_when_selected() {
    #[cfg(windows)]
    let invalid = {
        use std::os::windows::ffi::OsStringExt;
        OsString::from_wide(&[0xd800])
    };
    #[cfg(unix)]
    let invalid = {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(vec![0xff])
    };
    for primary in [true, false] {
        let auth = Authentication::from_environment(|key| match (key, primary) {
            ("GITHUB_TOKEN", false) => Some(" ".into()),
            ("GH_TOKEN", true) => Some("valid-fallback".into()),
            _ => Some(invalid.clone()),
        });
        assert!(matches!(auth, Err(Error::InvalidCredential)));
    }
    let auth = Authentication::from_environment(|key| {
        assert_eq!(key, "GITHUB_TOKEN", "unused fallback must not be read");
        Some("valid-primary".into())
    });
    assert!(matches!(
        auth,
        Ok(Authentication::Bearer(TokenSource::GitHubToken, _))
    ));
}

const CHILD: &str = "hecate-auth-child";
#[test]
fn mock_is_anonymous_despite_inherited_credentials() {
    if std::env::args_os().any(|arg| arg == CHILD) {
        if std::env::var_os("GITHUB_TOKEN").as_deref() != Some(std::ffi::OsStr::new("fake-primary"))
            || std::env::var_os("GH_TOKEN").as_deref()
                != Some(std::ffi::OsStr::new("fake-secondary"))
        {
            panic!("invalid synthetic authentication context");
        }
        let auth = Authentication::environment().unwrap();
        assert!(
            matches!(&auth, Authentication::Bearer(TokenSource::GitHubToken, h) if h == "Bearer fake-primary")
        );
        let (base, rx) = server(vec![
            json_reply(json!(1)),
            json_reply(json!(2)),
            json_reply(json!(3)),
            json_reply(json!(4)),
            json_reply(json!(5)),
        ]);
        let mock = GitHubClient::with_config(base.clone(), PathBuf::new()).unwrap();
        assert_eq!(mock.access(), GitHubAccess::Anonymous);
        mock.json::<u64>(&base).unwrap();
        assert!(rx.recv().unwrap().1.is_none());
        let client = GitHubClient::build(base.clone(), PathBuf::new(), auth).unwrap();
        assert_eq!(
            client.access(),
            GitHubAccess::Configured(TokenSource::GitHubToken)
        );
        for path in ["one", "two"] {
            client.json::<u64>(&format!("{base}/{path}")).unwrap();
            assert!(rx.recv().unwrap().1.as_deref() == Some("Bearer fake-primary"));
        }
        let explicit = authenticated(base.clone());
        for path in ["three", "four"] {
            explicit.json::<u64>(&format!("{base}/{path}")).unwrap();
            assert_eq!(
                rx.recv().unwrap().1.as_deref(),
                Some("Bearer synthetic-credential")
            );
        }
        println!("anonymous and authenticated calls checked");
        return;
    }
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            CHILD,
            "--nocapture",
        ])
        .env("GITHUB_TOKEN", "fake-primary")
        .env("GH_TOKEN", "fake-secondary")
        .output()
        .unwrap();
    assert!(result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stdout)
            .contains("anonymous and authenticated calls checked")
    );
}

#[test]
fn independently_invoked_auth_child_rejects_missing_or_unexpected_credentials() {
    for (primary, secondary) in [
        (None, None),
        (Some("fake-primary"), None),
        (None, Some("fake-secondary")),
        (Some("unexpected-primary"), Some("fake-secondary")),
        (Some("fake-primary"), Some("unexpected-secondary")),
    ] {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args([
            "--exact",
            "github::transport_tests::mock_is_anonymous_despite_inherited_credentials",
            "--skip",
            CHILD,
            "--nocapture",
        ]);
        for (key, value) in [("GITHUB_TOKEN", primary), ("GH_TOKEN", secondary)] {
            command.env_remove(key);
            if let Some(value) = value {
                command.env(key, value);
            }
        }
        let result = command.output().unwrap();
        assert!(!result.status.success());
        let output = String::from_utf8_lossy(&result.stdout).to_string()
            + &String::from_utf8_lossy(&result.stderr);
        assert!(output.contains("invalid synthetic authentication context"));
        for secret in [primary, secondary].into_iter().flatten() {
            assert!(!output.contains(secret));
        }
    }
}

#[test]
fn status_and_decode_errors_are_typed_and_secret_free() {
    use Error::*;
    for (code, expected) in [
        (401, AuthenticationRejected),
        (403, PermissionDenied),
        (404, NotFound),
        (500, Http(500)),
        (200, InvalidResponse),
        (206, Incomplete),
    ] {
        let (base, rx) = server(vec![(
            code,
            String::new(),
            br#"{"message":"synthetic-credential"}"#.to_vec(),
        )]);
        let client = authenticated(base.clone());
        let configured = GitHubAccess::Configured(TokenSource::GitHubToken);
        assert_eq!(client.access(), configured);
        let error = client.json::<u64>(&base).unwrap_err();
        assert_eq!(client.access(), configured);
        assert_eq!(error, expected);
        for secret in ["synthetic-credential", "synthetic-", "-credential"] {
            assert!(!format!("{client:?} {error:?} {error}").contains(secret));
        }
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [("/".to_string(), Some("Bearer synthetic-credential".into()))]
        );
    }
    assert!(matches!(
        Authentication::from_environment(|name| Some(
            if name == "GITHUB_TOKEN" {
                "fake\nheader"
            } else {
                "other"
            }
            .into()
        )),
        Err(InvalidCredential)
    ));
}

#[test]
fn malformed_targets_never_echo_input_or_reach_http() {
    for input in [
        "https://user:secret@github.com/o/r",
        "https://@github.com/o/r",
        "https://github.com:8443/o/r",
        "https://github.com/o/r?secret",
        "https://github.com/o/r#secret",
        "https://github.com/o/../r/x",
        "https://github.com/o/%2e%2e/r",
        "https://github.com//o/r",
        "o/r/extra",
        "./r",
        "o/...",
        "o/.git",
        "o/..git",
        "o/r\\s",
        "o//r",
        "http://github.com/o/r",
    ] {
        assert_eq!(
            GitHubClient::parse_target(input),
            Err(Error::InvalidRepository)
        );
        assert!(
            !GitHubClient::parse_repository(input)
                .unwrap_err()
                .contains("secret")
        );
    }
    for input in [
        "o/r",
        "o/r.git",
        "https://github.com/o/r/",
        "https://GITHUB.com:443/o/r.git/",
    ] {
        assert_eq!(
            GitHubClient::parse_target(input).unwrap(),
            ("o".into(), "r".into())
        );
    }
    assert!(GitHubClient::parse_target("org-name/.github").is_ok());
}

#[test]
fn visibility_precedes_commit_archive_and_cached_source() {
    let cache = crate::workspace::tests::test_root();
    let revision = "a".repeat(40);
    let repo = GitHubRepository {
        id: None,
        owner: "owner".into(),
        name: "repo".into(),
        url: "https://github.com/owner/repo".into(),
        default_branch: "main".into(),
        commit: revision.clone(),
    };
    let published = cache.join("repositories/owner-repo").join(revision);
    let source = published.join("repo/src");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("file"), b"preserve").unwrap();
    fs::write(published.join(".hecate-checkout"), &repo.commit).unwrap();
    assert!(complete(&published, &repo.commit));
    for (private, visibility) in [
        (Some(true), Some("private")),
        (Some(true), Some("public")),
        (Some(false), Some("private")),
        (Some(false), Some("internal")),
        (None, Some("public")),
        (Some(false), None),
        (None, None),
    ] {
        let mut body = public_repo("owner", "repo");
        body.as_object_mut().unwrap().remove("private");
        body.as_object_mut().unwrap().remove("visibility");
        if let Some(p) = private {
            body["private"] = json!(p);
        }
        if let Some(v) = visibility {
            body["visibility"] = json!(v);
        }
        let (base, rx) = server(vec![json_reply(body)]);
        let mut client = authenticated(base);
        client.cache_dir = cache.clone();
        assert_eq!(
            client.repository("owner/repo"),
            Err(Error::UnsupportedVisibility)
        );
        assert_eq!(
            client.source_checkout(&repo).unwrap_err(),
            Error::UnsupportedVisibility.to_string()
        );
        let mut uncached = repo.clone();
        uncached.commit = "b".repeat(40);
        assert_eq!(
            client.source_checkout(&uncached).unwrap_err(),
            Error::UnsupportedVisibility.to_string()
        );
        assert_eq!(rx.try_iter().count(), 1);
        assert_eq!(fs::read(source.join("file")).unwrap(), b"preserve");
    }
    fs::remove_dir_all(cache).unwrap();
}

#[test]
fn canonical_identity_and_branch_encoding_are_checked() {
    let mut minimal = public_repo("owner", "repo");
    for optional in ["id", "full_name"] {
        minimal.as_object_mut().unwrap().remove(optional);
    }
    let (base, _rx) = server(vec![
        json_reply(minimal),
        json_reply(json!({"sha":"a".repeat(40)})),
    ]);
    GitHubClient::with_config(base, PathBuf::new())
        .unwrap()
        .repository("owner/repo")
        .unwrap();
    for (key, value) in [
        ("name", json!("other")),
        ("owner", json!({"login":"other"})),
        ("full_name", json!("other/repo")),
        ("html_url", json!("https://example.org/owner/repo")),
        ("id", json!(0)),
    ] {
        let mut metadata = public_repo("owner", "repo");
        metadata[key] = value;
        let (base, rx) = server(vec![json_reply(metadata)]);
        let client = GitHubClient::with_config(base, PathBuf::new()).unwrap();
        assert_eq!(
            client.repository("owner/repo"),
            Err(Error::IdentityMismatch)
        );
        assert_eq!(rx.try_iter().count(), 1);
    }
    let mut body = public_repo("Owner", "Repo");
    body["default_branch"] = json!("dev/next#test");
    let mut changed = body.clone();
    changed["id"] = json!(99);
    let (base, rx) = server(vec![
        json_reply(body),
        json_reply(json!({"sha":"b".repeat(40)})),
        json_reply(changed),
    ]);
    let client = GitHubClient::with_config(base, PathBuf::new()).unwrap();
    let repo = client.repository("owner/repo").unwrap();
    assert_eq!(repo.name, "Repo");
    assert_eq!(rx.recv().unwrap().0, "/repos/owner/repo");
    assert_eq!(
        rx.recv().unwrap().0,
        "/repos/owner/repo/commits/dev%2Fnext%23test"
    );
    client.responses.borrow_mut().clear();
    assert_eq!(client.check_public(&repo), Err(Error::IdentityMismatch));
}

fn redirect(target: &str) -> Reply {
    (302, format!("Location: {target}\r\n"), Vec::new())
}

#[test]
fn fresh_clients_enforce_original_identity_but_do_not_invent_legacy_ids() {
    let (base, _rx) = server(vec![
        json_reply(public_repo("owner", "repo")),
        json_reply(json!({"sha":"a".repeat(40)})),
    ]);
    let original = authenticated(base).repository("owner/repo").unwrap();
    assert_eq!(original.id, Some(42));
    for id in [json!(99), Value::Null] {
        let mut replacement = public_repo("owner", "repo");
        replacement["id"] = id;
        let (base, requests) = server(vec![json_reply(replacement)]);
        let fresh = authenticated(base);
        assert_eq!(fresh.check_public(&original), Err(Error::IdentityMismatch));
        let err = crate::application::guided_issue_with(&fresh, &original.url, 1, original.id)
            .err()
            .unwrap();
        assert!(err.contains(&Error::IdentityMismatch.to_string()));
        let mut legacy = original.clone();
        legacy.id = None;
        fresh.check_public(&legacy).unwrap();
        assert_eq!(legacy.id, None);
        assert_eq!(requests.try_iter().count(), 1);
    }
}

#[test]
fn mock_headers_require_the_complete_bounded_terminator() {
    let bytes = b"GET / HTTP/1.1\r\nAuthorization: Bearer fixture\r\n\r\n";
    let mut fragments = bytes.chunks(1);
    let header = tests::capture_headers(|buf, _| fragments.next().unwrap().read(buf)).unwrap();
    assert_eq!(header.as_bytes(), bytes);
    let mut partial = &bytes[..bytes.len() - 1];
    assert_eq!(
        tests::capture_headers(|buf, _| partial.read(buf))
            .unwrap_err()
            .kind(),
        ErrorKind::UnexpectedEof
    );
    assert_eq!(
        tests::capture_headers(|buf, _| {
            buf.fill(b'x');
            Ok(buf.len())
        })
        .unwrap_err()
        .kind(),
        ErrorKind::InvalidData
    );
}

fn local_response(
    reply: impl FnOnce(std::net::TcpStream) + Send + 'static,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let mut stream = tests::accept_mock(&listener);
        tests::request_headers(&mut stream);
        reply(stream);
    });
    (base, handle)
}

#[test]
fn waiting_for_headers_uses_the_request_deadline() {
    let (release, wait) = mpsc::channel();
    let (base, handle) = local_response(move |_socket| {
        let _ = wait.recv_timeout(Duration::from_secs(2));
    });
    let result = authenticated(base.clone()).send_until(
        &base,
        false,
        Instant::now() + Duration::from_millis(400),
    );
    let _ = release.send(());
    handle.join().unwrap();
    assert_eq!(result.unwrap_err(), Error::Timeout);
}

#[test]
fn ongoing_body_progress_cannot_extend_json_or_archive_deadlines() {
    for (archive, redirected) in [(false, false), (true, false), (true, true)] {
        let data = if archive {
            fixture_archive()
        } else {
            vec![b' '; 100]
        };
        let (stop, wait) = mpsc::channel();
        let (body, handle) = local_response(move |mut stream| {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                data.len()
            )
            .unwrap();
            for byte in data.into_iter().take(80) {
                if stream.write_all(&[byte]).is_err()
                    || wait.recv_timeout(Duration::from_millis(20)).is_ok()
                {
                    break;
                }
            }
        });
        let (base, _rx) = if redirected {
            let (api, rx) = server(vec![redirect(&body)]);
            (api, Some(rx))
        } else {
            (body.clone(), None)
        };
        let mut client = authenticated(base.clone());
        client.archive_origin = body;
        let response = client
            .send_until(&base, archive, Instant::now() + Duration::from_millis(400))
            .unwrap();
        let result = read_response_limited(response, MAX_GITHUB_JSON_RESPONSE_BYTES);
        let _ = stop.send(());
        handle.join().unwrap();
        assert_eq!(result, Err(Error::Timeout));
    }
}

#[test]
fn expired_redirect_deadline_never_opens_the_download_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let target = format!("http://{}", listener.local_addr().unwrap());
    let mut client = authenticated(target.clone());
    client.archive_origin = target.clone();
    assert_eq!(
        client
            .download(target.parse().unwrap(), Instant::now())
            .unwrap_err(),
        Error::Timeout
    );
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn premature_eof_and_non_timeout_io_errors_are_incomplete() {
    let (base, handle) = local_response(|mut stream| {
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n12")
            .unwrap();
    });
    assert_eq!(
        authenticated(base.clone()).json::<Value>(&base),
        Err(Error::Incomplete)
    );
    handle.join().unwrap();
    assert_eq!(
        body_error(ErrorKind::ConnectionReset.into()),
        Error::Incomplete
    );
    assert_eq!(body_error(ErrorKind::TimedOut.into()), Error::Timeout);
}

#[test]
fn wrapped_reqwest_timeout_remains_a_timeout() {
    let (release, wait) = mpsc::channel();
    let (base, handle) = local_response(move |_socket| {
        let _ = wait.recv_timeout(Duration::from_secs(2));
    });
    let err = authenticated(base.clone())
        .http
        .get(base)
        .timeout(Duration::from_millis(400))
        .send()
        .unwrap_err();
    let _ = release.send(());
    handle.join().unwrap();
    assert!(err.is_timeout());
    assert_eq!(body_error(std::io::Error::other(err)), Error::Timeout);
}

#[test]
fn archive_hop_uses_a_new_anonymous_request_and_rejects_another_redirect() {
    let (download, requests) = server(vec![
        (200, String::new(), fixture_archive()),
        redirect("https://example.org/"),
    ]);
    let (base, api) = server(vec![
        json_reply(public_repo("owner", "repo")),
        json_reply(json!({"sha":"a".repeat(40)})),
        redirect(&download),
        redirect(&download),
    ]);
    let mut client = authenticated(base.clone());
    client.archive_origin = download;
    client.cache_dir = crate::workspace::tests::test_root();
    let repo = client.repository("owner/repo").unwrap();
    let checkout = client.source_checkout(&repo).unwrap();
    assert!(checkout.join("src/main.rs").is_file());
    assert_eq!(
        client.send(&base, true).unwrap_err(),
        Error::UnexpectedRedirect
    );
    assert_eq!(
        requests.try_iter().map(|(_, a)| a).collect::<Vec<_>>(),
        [None, None]
    );
    let headers: Vec<_> = api.try_iter().collect();
    assert_eq!(headers.len(), 4);
    assert!(
        headers
            .iter()
            .all(|(_, a)| a.as_deref() == Some("Bearer synthetic-credential"))
    );
    fs::remove_dir_all(client.cache_dir).unwrap();
}

#[test]
fn api_and_archive_destinations_are_separate_and_fail_closed() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let other = format!("http://{}", listener.local_addr().unwrap());
    for (archive, target) in [
        (false, "https://codeload.github.com/o/r/tar.gz/main"),
        (true, "http://codeload.github.com/o/r"),
        (true, "https://codeload.github.com.evil.invalid/o/r"),
        (true, "https://user@codeload.github.com/o/r"),
        (true, "https://codeload.github.com:9443/o/r"),
        (true, other.as_str()),
    ] {
        let (base, api) = server(vec![redirect(target)]);
        let client = authenticated(base.clone());
        assert_eq!(
            client.send(&base, archive).unwrap_err(),
            Error::UnexpectedRedirect
        );
        assert_eq!(api.try_iter().count(), 1);
        assert_eq!(
            client.request(&other).unwrap_err(),
            Error::UnexpectedRedirect
        );
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn primary_limit_setup_depends_on_api_access_including_preflight() {
    for anonymous in [true, false] {
        let (base, requests) = server(vec![(
            403,
            "X-RateLimit-Remaining: 0\r\nRetry-After: 120\r\n".into(),
            vec![],
        )]);
        let client = if anonymous {
            GitHubClient::with_config(base.clone(), PathBuf::new()).unwrap()
        } else {
            authenticated(base.clone())
        };
        for _ in 0..2 {
            let error = client.json::<Value>(&base).unwrap_err();
            let message = error.to_string();
            assert!(message.contains("core rate limit") && message.contains("Wait at least"));
            assert_eq!(message.contains("hecate github"), anonymous);
        }
        assert_eq!(
            requests
                .try_iter()
                .map(|(_, auth)| auth.is_none())
                .collect::<Vec<_>>(),
            [anonymous]
        );
    }
}

#[test]
fn rejected_api_token_does_not_start_an_anonymous_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut stream = tests::accept_mock(&listener);
        assert!(
            tests::request_headers(&mut stream)
                .to_ascii_lowercase()
                .contains("authorization: bearer synthetic-credential")
        );
        stream
            .write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        // Keep listening until the synchronous request has returned.
        listener
    });
    let error = authenticated(base.clone()).request(&base).unwrap_err();
    let listener = server.join().unwrap();
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert_eq!(error, Error::AuthenticationRejected);
    assert!(error.to_string().contains("rejected") && error.to_string().contains("hecate github"));
}

#[test]
fn anonymous_archive_denial_never_blames_the_api_token() {
    for (status, headers, expected) in [
        (401, "", Error::ArchiveDenied),
        (403, "", Error::ArchiveDenied),
        (403, "Retry-After: 10\r\n", Error::TemporaryRestriction(10)),
        (429, "", Error::TemporaryRestriction(60)),
    ] {
        let (download, requests) = server(vec![(status, headers.into(), vec![])]);
        let (base, api) = server(vec![redirect(&format!(
            "{download}/source?signature=private-link"
        ))]);
        let mut client = authenticated(base.clone());
        client.archive_origin = download;
        let error = client.send(&base, true).unwrap_err();
        assert_eq!(error, expected);
        assert!(api.recv().unwrap().1.is_some());
        assert!(requests.recv().unwrap().1.is_none());
        if error == Error::ArchiveDenied {
            assert!(error.to_string().contains("source archive"));
        }
        assert!(client.check_budget(false, 1).is_ok());
        for forbidden in [
            "token",
            "credential",
            "hecate github",
            "private-link",
            "signature",
        ] {
            assert!(!error.to_string().contains(forbidden));
        }
    }
}

#[test]
fn recovery_uses_only_supported_evidence_and_safe_text() {
    for (code, headers, reason, expected) in [
        (401, "", "", Error::AnonymousDenied),
        (403, "", "", Error::PermissionDenied),
        (
            403,
            "Retry-After: 30\r\n",
            "",
            Error::TemporaryRestriction(30),
        ),
        (403, "", "abuse detection", Error::TemporaryRestriction(60)),
        (403, "", "secondary rate limit", Error::SecondaryLimit(60)),
        (503, "Retry-After: 30\r\n", "", Error::Http(503)),
    ] {
        let body = json!({"message":format!("{reason} Authorization: Bearer secret-fragment https://example.invalid/private-link")});
        let (base, requests) = server(vec![(code, headers.into(), body.to_string().into_bytes())]);
        let client = GitHubClient::with_config(base.clone(), PathBuf::new()).unwrap();
        let error = client.request(&base).unwrap_err();
        assert_eq!(error, expected);
        assert!(requests.recv().unwrap().1.is_none());
        let message = error.to_string();
        for forbidden in [
            "Authorization",
            "Bearer",
            "secret",
            "fragment",
            "example.invalid",
            "private-link",
            "rejected",
        ] {
            assert!(!message.contains(forbidden));
        }
        match error {
            Error::PermissionDenied => {
                assert!(!message.contains("limit") && !message.contains("token"))
            }
            Error::TemporaryRestriction(_) => {
                assert!(!message.contains("secondary") && !message.contains("token"))
            }
            Error::AnonymousDenied => assert!(message.contains("anonymous")),
            Error::Http(_) => assert!(!message.contains("connection")),
            Error::SecondaryLimit(_) => assert!(!message.contains("token")),
            _ => unreachable!(),
        }
    }
    assert!(Error::Timeout.to_string().contains("timed out"));
    assert!(Error::Incomplete.to_string().contains("incomplete"));
    assert!(Error::Network.to_string().contains("connection"));
}

#[test]
fn authentication_and_quota_failures_have_distinct_types() {
    for (status, headers, expected) in [
        (
            403,
            "X-RateLimit-Remaining: 0\r\n",
            Error::PrimaryLimit {
                search: false,
                seconds: Some(60),
                anonymous: false,
            },
        ),
        (429, "Retry-After: 15\r\n", Error::TemporaryRestriction(15)),
        (
            401,
            "X-RateLimit-Remaining: 0\r\n",
            Error::AuthenticationRejected,
        ),
    ] {
        let (base, rx) = server(vec![(status, headers.into(), vec![])]);
        let client = authenticated(base.clone());
        assert_eq!(client.json::<Value>(&base), Err(expected));
        assert_eq!(rx.try_iter().count(), 1);
    }
}
