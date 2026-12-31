use std::process::Command;

#[test]
fn github_reports_local_access_without_connecting_or_disclosing_tokens() {
    use std::net::TcpListener;
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    proxy.set_nonblocking(true).unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    let primary = "AlphaCanary-PrimaryEnd";
    let fallback = "BetaCanary-SecondaryEnd";
    for (first, second, expected) in [
        (None, None, "Anonymous"),
        (Some(primary), Some(fallback), "Configured via GITHUB_TOKEN"),
        (Some(" "), Some(fallback), "Configured via GH_TOKEN"),
        (
            Some("BadCanary InvalidEnd"),
            Some(fallback),
            "Invalid GitHub credential configuration",
        ),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_hecate"));
        command
            .arg("github")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GH_TOKEN")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .env("HTTPS_PROXY", &address)
            .env("https_proxy", &address);
        if let Some(value) = first {
            command.env("GITHUB_TOKEN", value);
        }
        if let Some(value) = second {
            command.env("GH_TOKEN", value);
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        for fragment in [
            "AlphaCanary",
            "PrimaryEnd",
            "BetaCanary",
            "SecondaryEnd",
            "BadCanary",
            "InvalidEnd",
        ] {
            assert!(!stdout.contains(fragment) && !stderr.contains(fragment));
        }
        assert_eq!(
            proxy.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        if expected.starts_with("Invalid") {
            assert_eq!(output.status.code(), Some(1));
            assert!(stderr.contains(expected));
            assert!(stderr.contains("clear both variables"));
            assert!(stderr.contains("hecate github"));
            assert!(!stdout.contains("Configured via"));
        } else {
            assert!(output.status.success());
            assert!(stdout.contains(expected));
            assert!(stdout.contains("No request was sent"));
        }
        assert!(stdout.contains("has not been verified"));
        assert!(stdout.contains("Read-Host \"Enter your GitHub token\" -AsSecureString"));
        assert!(stdout.contains("Remove-Item Env:GITHUB_TOKEN"));
        assert!(stdout.contains("Remove-Item Env:GH_TOKEN"));
    }
}

#[test]
fn explicit_resume_still_requires_an_interactive_terminal() {
    let output = Command::new(env!("CARGO_BIN_EXE_hecate"))
        .args(["resume", "workspaces/issue 7"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("Resume requires interactive input and output terminals")
    );
}

#[test]
fn no_arguments_without_interactive_streams_keep_clap_help_behavior() {
    let output = Command::new(env!("CARGO_BIN_EXE_hecate"))
        .output()
        .expect("HECATE binary should start with redirected test streams");

    assert_eq!(output.status.code(), Some(2));
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("Usage: hecate"));
    assert!(text.contains("inspect"));
    assert!(!text.contains("Select an action (arrow keys"));
}

#[test]
fn explicit_help_remains_noninteractive_and_unchanged() {
    let output = Command::new(env!("CARGO_BIN_EXE_hecate"))
        .arg("--help")
        .output()
        .expect("HECATE binary should start");

    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.contains("Usage: hecate"));
    assert!(help.contains("contribute"));
    assert!(help.contains("github"));
    assert!(help.contains("local GitHub access"));
    assert!(help.contains("hecate github"));
    assert!(!help.contains("Select an action (arrow keys"));
}
