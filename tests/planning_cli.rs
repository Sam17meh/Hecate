use std::process::Command;

#[test]
fn standalone_prepare_rejects_piped_yes_before_creating_anything() {
    use std::io::Write;
    use std::process::Stdio;

    let root = std::env::temp_dir().join(format!("hecate-prepare-pipe-{}", std::process::id()));
    assert!(!root.exists());
    let mut child = Command::new(env!("CARGO_BIN_EXE_hecate"))
        .args(["prepare", "owner/repo", "123", "--workspace-dir"])
        .arg(&root)
        .env("HECATE_CACHE_DIR", root.join("cache"))
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(error) = child.stdin.take().unwrap().write_all(b"yes\n") {
        // The terminal guard can exit before the parent writes.
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("requires interactive stdin and stdout")
    );
    assert!(output.stdout.is_empty());
    assert!(!root.exists());
}

#[test]
fn plan_command_help_describes_repository_and_issue_selection() {
    let output = Command::new(env!("CARGO_BIN_EXE_hecate"))
        .args(["plan", "--help"])
        .output()
        .expect("HECATE binary should start");

    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.contains("ISSUE_NUMBER"));
    assert!(help.contains("REPOSITORY"));
    assert!(help.contains("contribution plan"));
}

#[test]
fn invalid_issue_numbers_fail_before_dispatch() {
    for command in ["start", "plan", "prepare"] {
        for number in ["0", "not-a-number"] {
            let output = Command::new(env!("CARGO_BIN_EXE_hecate"))
                .args([command, "owner/repo", number])
                .env_remove("GITHUB_TOKEN")
                .env_remove("GH_TOKEN")
                .output()
                .expect("HECATE binary should start");

            let error = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(2), "{command} {number}: {error}");
            assert!(
                error.contains("invalid value") && error.contains("ISSUE_NUMBER"),
                "{error}"
            );
            assert!(output.stdout.is_empty());
        }
    }
}

#[test]
fn prepare_command_requires_issue_selection_and_documents_workspace_override() {
    let output = Command::new(env!("CARGO_BIN_EXE_hecate"))
        .args(["prepare", "--help"])
        .output()
        .expect("HECATE binary should start");

    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.contains("ISSUE_NUMBER"));
    assert!(help.contains("--workspace-dir"));
    assert!(help.contains("confirmation"));
}
