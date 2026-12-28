use std::process::Command;

#[test]
fn minimal_input_validates_before_network_or_prompts() {
    let url = "https://github.com/owner/repo";
    for (args, expected) in [
        (vec![url, "17"], "interactive terminal"),
        (vec!["start", "owner/repo", "17"], "interactive terminal"),
        (
            vec!["https://example.org/private/repo", "2"],
            "public repository URL",
        ),
        (vec![url, "0"], "invalid value"),
        (vec![url, "abc"], "invalid value"),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_hecate"))
            .args(args)
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(!result.status.success());
        assert!(error.contains(expected), "{error}");
        assert!(!error.contains('\x1b'));
        assert!(result.stdout.is_empty());
    }
}
