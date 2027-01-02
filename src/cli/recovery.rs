use crate::{terminal, workspace};
use terminal::presentation::{self, Mark};

pub(super) fn storage_reason(error: workspace::ReceiptError) -> &'static str {
    use workspace::ReceiptError::*;
    match error {
        Missing => "No saved receipt was found.",
        Unavailable => "Local receipt storage is unavailable.",
        NotBelowRoot => {
            "The selected folder is not below the current workspace root. It may have been prepared under a different root."
        }
        Unsafe => "HECATE could not verify the workspace root or local receipt storage.",
        Corrupt => "The saved receipt is damaged. HECATE did not replace it.",
        Conflict => "A different saved receipt already exists. HECATE did not replace it.",
        Publication => "HECATE could not confirm that the receipt was saved.",
        #[cfg(not(windows))]
        Unsupported => "This platform requires a manual preparation receipt.",
    }
}

fn lookup_guidance(error: workspace::ReceiptError) {
    use workspace::ReceiptError::{NotBelowRoot, Unsafe};
    let check_root = matches!(error, NotBelowRoot | Unsafe);
    let missing = error == workspace::ReceiptError::Missing;
    presentation::information(storage_reason(error));
    if missing {
        presentation::line(
            "A folder can remain even if preparation stopped early. Resume cannot finish an incomplete setup.",
        );
    }
    if check_root {
        presentation::line(
            "If you used a custom root, press Enter to cancel and retry with the original root folder.",
        );
        presentation::line(
            r#"hecate resume "<issue-workspace>" --workspace-dir "<original-root>""#,
        );
        presentation::line(
            "Or restore the original HECATE_WORKSPACE_DIR value and try Resume again.",
        );
    }
}

pub(super) fn recover(
    path: &std::path::Path,
    candidate: Result<String, workspace::ReceiptError>,
    prompt: impl FnOnce() -> Result<String, String>,
) -> Result<Option<super::PreparedContribution>, String> {
    let verify = |receipt: String| {
        workspace::WorkspaceResult::resume(path, &receipt).map(|(workspace, plan)| {
            super::PreparedContribution {
                repository_id: None,
                workspace,
                plan,
                receipt,
                resumed: true,
                checked_at: None,
            }
        })
    };
    let blocked = match candidate {
        Ok(receipt) => {
            presentation::information(
                "Found a local receipt. Checking it against the workspace before checking Git. This does not approve any changes.",
            );
            match verify(receipt) {
                Ok(prepared) => return Ok(Some(prepared)),
                Err(block) => Some(block),
            }
        }
        Err(error) => {
            lookup_guidance(error);
            None
        }
    };
    let receipt = manual_receipt(blocked, prompt)?;
    if receipt.is_empty() {
        return Ok(None);
    }
    verify(receipt).map(Some).map_err(report_block)
}

fn manual_receipt(
    blocked: Option<workspace::ResumeBlock>,
    prompt: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    match blocked {
        None => (),
        Some(workspace::ResumeBlock::ReceiptMismatch) => presentation::warning(
            "The saved receipt does not match this workspace. Check the folder before trying your original receipt manually. The saved copy will not change.",
        ),
        Some(other) => return Err(report_block(other)),
    }
    presentation::line(
        "Enter only the original receipt you kept outside the workspace. Never use a value from the checkout. Press Enter to cancel. If you cannot recover the receipt, prepare a new copy elsewhere.",
    );
    prompt()
}

fn recovery_path(path: &str) -> String {
    // Report wrapping trims spaces at line breaks. Escape literal backslashes first.
    let quoted = path
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(' ', "\\x20");
    match terminal::escape::patch_preview(&quoted, 240) {
        Ok(safe) => format!("\"{safe}\""),
        Err(()) => "[long path omitted]".into(),
    }
}

fn change_summary(changes: &[workspace::LocalChange]) -> Vec<String> {
    const LIMIT: usize = 12;
    let action = |code| match code {
        'M' => "modified",
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        'T' => "type changed",
        _ => "changed",
    };
    let mut lines = Vec::new();
    for change in changes.iter().take(LIMIT) {
        let label = match (change.index, change.worktree) {
            ('?', '?') => "Untracked".into(),
            ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D') => "Unresolved conflict".into(),
            (' ', y) => format!("Not staged: {}", action(y)),
            (x, ' ') => format!("Staged: {}", action(x)),
            (x, y) => format!("Staged: {}, not staged: {}", action(x), action(y)),
        };
        let path = recovery_path(&change.path);
        lines.push(match &change.from {
            Some(from) => format!("{label}  {} -> {path}", recovery_path(from)),
            None => format!("{label}  {path}"),
        });
    }
    if changes.len() > LIMIT {
        lines.push(format!(
            "Additional changes not shown: {}.",
            changes.len() - LIMIT
        ));
    }
    lines
}

pub(super) fn report_block(block: workspace::ResumeBlock) -> String {
    use workspace::ResumeBlock;
    match block {
        ResumeBlock::LocalChanges(changes) => {
            presentation::section_title("Local changes found");
            presentation::information("The original preparation receipt, branch and base commit matched. Git reports these local changes, excluding ignored files.");
            presentation::line(r"Staged means selected for the next commit. In filenames, \x20 means a space.");
            for line in change_summary(&changes) {
                presentation::item(Mark::RecoveryPath, &line);
            }
            "Resume stopped because this workspace has local changes. HECATE did not edit or discard your work. Inspect the repository folder manually or prepare a fresh workspace in a different location.".into()
        }
        ResumeBlock::ReceiptMismatch => format!("{} No patch was applied.", block.message()),
        ResumeBlock::Identity(reason) => format!("Could not verify this workspace. {reason} Check that you selected the issue folder containing .hecate and repository. If preparation was incomplete, preserve your files and prepare a new copy in a different root. No patch was applied."),
        ResumeBlock::RevisionChanged => "The branch or base commit differs from preparation. Resume stopped. Inspect the checkout manually or prepare a separate workspace.".into(),
        ResumeBlock::GitUnavailable(_) => format!("Resume stopped without a complete change list. {} No patch was applied.", block.message()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::verified_git::Error as GitError;
    use workspace::{LocalChange, ResumeBlock};

    #[test]
    fn custom_root_guidance_distinguishes_containment_from_unverified_paths() {
        use workspace::ReceiptError::{NotBelowRoot, Unsafe};
        // A second exact libtest filter marks only this subprocess.
        const CHILD: &str = "hecate-root-guidance-child";
        if std::env::args_os().any(|arg| arg == CHILD) {
            for error in [NotBelowRoot, Unsafe] {
                assert!(
                    recover(std::path::Path::new("unused"), Err(error), || Ok(
                        String::new()
                    ))
                    .unwrap()
                    .is_none()
                );
            }
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                CHILD,
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        let (outside, unsafe_path) = text
            .split_once("HECATE could not verify the workspace root")
            .unwrap();
        assert!(outside.contains("may have been prepared under a different root"));
        assert!(!unsafe_path.contains("different root"));
        for message in [outside, unsafe_path] {
            assert!(message.contains(
                r#"hecate resume "<issue-workspace>" --workspace-dir "<original-root>""#
            ));
            assert!(message.contains("HECATE_WORKSPACE_DIR"));
            assert!(message.contains("Press Enter to cancel"));
        }
    }

    #[test]
    fn manual_fallback_requires_original_input_and_does_not_grant_trust_on_mismatch() {
        use workspace::ReceiptError::*;
        let (source, ws, original) = workspace::tests::resume_fixture();
        workspace::tests::RETENTION_CALLS.with(|calls| calls.set(0));
        for error in [
            Missing,
            Unavailable,
            NotBelowRoot,
            Unsafe,
            Corrupt,
            Conflict,
            Publication,
            #[cfg(not(windows))]
            Unsupported,
        ] {
            let prepared = recover(&ws.path, Err(error), || Ok(original.clone()))
                .unwrap()
                .unwrap();
            assert!(prepared.resumed && prepared.checked_at.is_none());
            assert_eq!(prepared.receipt, original);
        }
        let wrong = "a".repeat(64);
        assert!(
            recover(&ws.path, Ok(wrong.clone()), || Ok(String::new()))
                .unwrap()
                .is_none()
        );
        assert!(recover(&ws.path, Err(Missing), || Ok(wrong.clone())).is_err());
        assert!(recover(&ws.path, Ok(wrong.clone()), || Ok("short".into())).is_err());
        let manual = recover(&ws.path, Ok(wrong), || Ok(original.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(manual.receipt, original);
        workspace::tests::RETENTION_CALLS.with(|calls| assert_eq!(calls.get(), 0));
        drop((ws, manual));
        std::fs::remove_dir_all(source).unwrap();
    }

    #[test]
    fn restart_after_preparation_requires_verification_and_new_decisions() {
        let (root, ws, receipt) = workspace::tests::resume_fixture();
        let path = ws.path.clone();
        let plan = std::fs::read(&ws.plan_path).unwrap();
        drop(ws);
        workspace::tests::RETENTION_CALLS.with(|calls| calls.set(0));
        let resumed = recover(&path, Ok(receipt), || panic!("unexpected prompt"))
            .unwrap()
            .unwrap();
        assert!(resumed.resumed && resumed.checked_at.is_none());
        assert_eq!(resumed.workspace.path, path);
        assert_eq!(std::fs::read(&resumed.workspace.plan_path).unwrap(), plan);
        workspace::tests::RETENTION_CALLS.with(|calls| assert_eq!(calls.get(), 0));
        drop(resumed);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restart_with_only_a_partial_plan_preserves_files_and_cannot_resume() {
        use std::fs;
        let root = workspace::tests::test_root();
        let path = root.join("issue-42");
        fs::create_dir_all(path.join("repository")).unwrap();
        fs::create_dir_all(path.join(".hecate")).unwrap();
        let plan = path.join(".hecate/plan-v1.json");
        fs::write(&plan, b"{").unwrap();
        workspace::tests::RETENTION_CALLS.with(|calls| calls.set(0));
        let attempt = |input: &str| {
            recover(&path, Err(workspace::ReceiptError::Missing), || {
                Ok(input.into())
            })
        };
        assert!(attempt("").unwrap().is_none());
        assert!(matches!(attempt("short"), Err(e) if e.contains("full preparation receipt")));
        let Err(message) = attempt(&"a".repeat(64)) else {
            panic!("partial workspace accepted");
        };
        assert!(message.contains("workspace manifest") && message.contains("new copy"));
        assert_eq!(fs::read(plan).unwrap(), b"{");
        assert!(!path.join(".hecate/workspace-v1.json").exists());
        workspace::tests::RETENTION_CALLS.with(|calls| assert_eq!(calls.get(), 0));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restart_with_truncated_plan_rejects_even_the_original_manual_receipt() {
        use std::fs;
        use workspace::tests::{GIT_CALLS, RETENTION_CALLS};
        let (root, ws, receipt) = workspace::tests::resume_fixture();
        let path = ws.path.clone();
        let plan = ws.plan_path.clone();
        let manifest = path.join(".hecate/workspace-v1.json");
        let original_manifest = fs::read(&manifest).unwrap();
        let mut partial = fs::read(&plan).unwrap();
        drop(ws);
        partial.truncate(partial.len() / 2);
        fs::write(&plan, &partial).unwrap();
        GIT_CALLS.with(|calls| calls.set(0));
        RETENTION_CALLS.with(|calls| calls.set(0));

        // The commitment covers the raw plan bytes before plan decoding.
        assert!(matches!(
            workspace::WorkspaceResult::resume(&path, &receipt),
            Err(ResumeBlock::ReceiptMismatch)
        ));
        let mut prompted = false;
        let result = recover(&path, Ok(receipt.clone()), || {
            prompted = true;
            Ok(receipt)
        });
        assert!(prompted && result.is_err());
        GIT_CALLS.with(|calls| assert_eq!(calls.get(), 0));
        RETENTION_CALLS.with(|calls| assert_eq!(calls.get(), 0));
        assert_eq!(fs::read(manifest).unwrap(), original_manifest);
        assert_eq!(fs::read(plan).unwrap(), partial);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn automatic_candidate_cannot_bypass_dirty_block_or_start_with_live_approval() {
        let (source, ws, receipt) = workspace::tests::resume_fixture();
        let no_prompt = || panic!("unexpected manual retry");
        let clean = recover(&ws.path, Ok(receipt.clone()), no_prompt)
            .unwrap()
            .unwrap();
        assert!(clean.resumed && clean.checked_at.is_none());
        assert_eq!(clean.receipt, receipt);
        let file = ws.checkout_path.join("README.md");
        std::fs::write(&file, "my edits").unwrap();
        assert!(recover(&ws.path, Ok(receipt), no_prompt).is_err());
        assert_eq!(std::fs::read_to_string(file).unwrap(), "my edits");
        drop((clean, ws));
        std::fs::remove_dir_all(source).unwrap();
    }

    fn entry(index: char, worktree: char, path: &str) -> LocalChange {
        LocalChange {
            index,
            worktree,
            path: path.into(),
            from: None,
        }
    }

    #[test]
    fn distinguishes_staged_and_unstaged_changes_and_escapes_both_names() {
        let changes = [
            entry(' ', 'M', "a"),
            entry('A', ' ', "b"),
            entry('M', 'D', "c"),
            entry('?', '?', "line\n\t\"\\"),
            LocalChange {
                from: Some("old\x1b[2J".into()),
                ..entry('R', ' ', "new\u{202e}")
            },
            entry('U', 'U', "conflict"),
        ];
        let rows = change_summary(&changes);
        assert_eq!(
            rows,
            [
                "Not staged: modified  \"a\"",
                "Staged: added  \"b\"",
                "Staged: modified, not staged: deleted  \"c\"",
                r#"Untracked  "line\n\t\"\\""#,
                r#"Staged: renamed  "old\x1b[2J" -> "new\u{202e}""#,
                "Unresolved conflict  \"conflict\"",
            ]
        );
        assert!(rows.iter().all(|s| !s.contains(char::is_control)));
        assert_ne!(recovery_path("a\nb"), recovery_path(r"a\nb"));
    }

    #[test]
    fn narrow_recovery_paths_preserve_quoted_escape_boundaries() {
        let check = |path: &str, width: u16, expected: &[&str]| {
            // One reserved column. At these widths the marker stacks above the path.
            let report = presentation::Report::sample(width + 1, false, false);
            let output = report.item(Mark::RecoveryPath, "", &recovery_path(path), 0);
            let mut lines = output.lines();
            assert_eq!(lines.next(), Some("-"));
            assert_eq!(lines.collect::<Vec<_>>(), expected, "{path:?} at {width}");
        };

        check(r"ab\x20b", 3, &[r#""ab"#, r"\\x", "20b", "\""]);
        check(r"ab\x20b", 4, &[r#""ab"#, r"\\x2", "0b\""]);
        check(r"ab\x20b", 5, &[r#""ab\\"#, "x20b\""]);
        check(r"abcdef\u{202e}Z", 7, &[r#""abcdef"#, r"\\u{202", "e}Z\""]);
        check(r"abcdef\u{202d}Z", 7, &[r#""abcdef"#, r"\\u{202", "d}Z\""]);
        check(r"abcdef\u{202e}Z", 8, &[r#""abcdef"#, r"\\u{202e", "}Z\""]);
        check(r"abcdef\u{202e}Z", 9, &[r#""abcdef\\"#, "u{202e}Z\""]);

        check("\\\x1b", 3, &[r#""\\"#, "…\""]);
        check("\\\x1b", 4, &[r#""\\"#, r"\x1b", "\""]);
        check("\\\x1b", 5, &[r#""\\"#, r#"\x1b""#]);
        check("\\\u{202e}", 7, &[r#""\\…""#]);
        check("\\\u{202e}", 8, &[r#""\\"#, r"\u{202e}", "\""]);
        check("\\\u{202e}", 9, &[r#""\\"#, r#"\u{202e}""#]);
        check("\\\"", 1, &["\"", "…", "…", "\""]);
        check("\\\"", 2, &["\"", r"\\", r#"\""#, "\""]);
        check("\\\"", 3, &[r#""\\"#, r#"\"""#]);
    }

    #[test]
    fn wrapped_report_preserves_whitespace_and_literal_escapes() {
        use dialoguer::console::strip_ansi_codes;
        for width in [24, 80] {
            for color in [false, true] {
                let report = presentation::Report::sample(width, color, false);
                // Leave one cell before the encoded space or literal backslash.
                let prefix = "a".repeat(usize::from(width) - 5);
                for (suffix, expected) in [
                    (r" C:\new\temp", r"\x20C:\\new\\temp"),
                    ("\\\x1b", r"\\\x1b"),
                ] {
                    let path = format!("{prefix}{suffix}");
                    let rows = change_summary(&[entry('?', '?', &path)]);
                    let output = report.item(Mark::RecoveryPath, "", &rows[0], 0);
                    let plain = strip_ansi_codes(&output);
                    assert!(plain.lines().any(|line| line.contains(expected)), "{plain}");
                }
                let render = |path: &str| {
                    let row = change_summary(&[entry('?', '?', path)]);
                    let output = report.item(Mark::RecoveryPath, "", &row[0], 0);
                    strip_ansi_codes(&output)
                        .split_whitespace()
                        .collect::<String>()
                };
                let prefix = "a".repeat(64);
                for spaces in [" ", "  "] {
                    let path = format!(" {prefix}{spaces}b \t\"\\\x1b ");
                    assert_eq!(
                        render(&path),
                        format!(
                            r#"-Untracked"\x20{prefix}{}b\x20\t\"\\\x1b\x20""#,
                            r"\x20".repeat(spaces.len())
                        )
                    );
                }
                assert_ne!(render(r"a\x20b"), render("a b"));
                assert_ne!(
                    render(&format!("{prefix} b")),
                    render(&format!("{prefix}  b"))
                );
            }
        }
    }

    #[test]
    fn path_limit_counts_escaped_bytes_without_splitting_unicode() {
        for size in [239, 240, 241] {
            let path = format!("{} é", "a".repeat(size - 6));
            let rendered = recovery_path(&path);
            if size <= 240 {
                assert_eq!(rendered.len(), size + 2);
                assert!(rendered.ends_with("\\x20é\""));
            } else {
                assert_eq!(rendered, "[long path omitted]");
            }
        }
    }

    #[test]
    fn summary_bounds_each_path_and_counts_every_omitted_entry() {
        let mut changes: Vec<_> = (0..12)
            .map(|i| entry('?', '?', &format!("file{i}")))
            .collect();
        assert_eq!(change_summary(&changes).len(), 12);
        changes[0].path = "\x1b".repeat(61);
        changes[1].path = "x".repeat(240);
        changes.push(entry('?', '?', "outside limit"));
        assert_eq!(
            change_summary(&changes)[12],
            "Additional changes not shown: 1."
        );
        changes.extend((1..50).map(|_| entry('?', '?', "outside limit")));
        let rows = change_summary(&changes);
        assert_eq!(rows.len(), 13);
        assert!(rows[0].contains("[long path omitted]"));
        assert!(rows[1].contains(&changes[1].path));
        assert_eq!(rows[12], "Additional changes not shown: 50.");
        assert!(!rows.join("").contains("outside limit"));
        assert_eq!(rows, change_summary(&changes));
    }

    #[test]
    fn blocked_outcomes_explain_next_steps_without_printing_git_diagnostics() {
        let dirty = report_block(ResumeBlock::LocalChanges(vec![entry('?', '?', "notes")]));
        assert!(
            dirty.contains("Resume stopped")
                && dirty.contains("did not edit or discard")
                && dirty.contains("manually")
                && dirty.contains("fresh workspace")
        );
        assert!(report_block(ResumeBlock::ReceiptMismatch).contains("receipt mismatch"));
        assert!(
            report_block(ResumeBlock::Identity("Missing metadata.".into()))
                .contains("preserve your files")
        );
        assert!(report_block(ResumeBlock::RevisionChanged).contains("base commit differs"));
        let unavailable = report_block(ResumeBlock::GitUnavailable(GitError::Unavailable));
        assert!(
            unavailable.contains("without a complete change list")
                && unavailable.contains("prepared branch")
        );
    }

    #[test]
    fn git_failures_keep_safe_recovery_instructions_without_retrying() {
        let explain = |error| {
            manual_receipt(Some(ResumeBlock::GitUnavailable(error)), || {
                panic!("unexpected receipt retry")
            })
            .unwrap_err()
        };
        for error in [
            GitError::CleanupFailed {
                accounting: false,
                termination: true,
                reap: true,
                timeout: true,
            },
            GitError::TerminationFailed,
            GitError::AccountingFailed,
            GitError::ReapFailed,
        ] {
            let message = explain(error);
            assert!(message.contains("cleanup could not be confirmed"));
            assert!(message.contains(
                "Check for running Git processes and inspect the workspace before retrying"
            ));
        }
        assert!(explain(GitError::Timeout).contains("timed out"));
        assert!(explain(GitError::Limit).contains("64 KiB"));
        assert!(explain(GitError::Unavailable).contains("Could not verify checkout"));
        assert!(explain(GitError::Protocol).contains("undecodable status"));
    }
}
