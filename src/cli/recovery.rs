use crate::{terminal, workspace};
use terminal::presentation::{self, Mark};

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
                presentation::item(Mark::Info, &line);
            }
            "Resume stopped because this workspace has local changes. HECATE did not edit or discard your work. Inspect the repository folder manually or prepare a fresh workspace in a different location.".into()
        }
        ResumeBlock::Identity(reason) => format!("Could not verify this workspace. Check the folder and your original preparation receipt. No patch was applied. {reason}"),
        ResumeBlock::RevisionChanged => "The branch or base commit differs from preparation. Resume stopped. Inspect the checkout manually or prepare a separate workspace.".into(),
        ResumeBlock::GitUnavailable(_) => format!("Resume stopped without a complete change list. {} No patch was applied.", block.message()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::verified_git::Error as GitError;
    use workspace::{LocalChange, ResumeBlock};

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
    fn wrapped_report_preserves_whitespace_and_literal_escapes() {
        use dialoguer::console::strip_ansi_codes;
        for width in [24, 80] {
            for color in [false, true] {
                let report = presentation::Report::sample(width, color, false);
                let render = |path: &str| {
                    let row = change_summary(&[entry('?', '?', path)]);
                    let output = report.item(Mark::Info, "", &row[0], 0);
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
        assert!(report_block(ResumeBlock::Identity("mismatch".into())).contains("receipt"));
        assert!(report_block(ResumeBlock::RevisionChanged).contains("base commit differs"));
        let unavailable = report_block(ResumeBlock::GitUnavailable(GitError::Unavailable));
        assert!(
            unavailable.contains("without a complete change list")
                && unavailable.contains("prepared branch")
        );
    }

    #[test]
    fn git_failures_keep_safe_recovery_instructions() {
        let explain = |error| report_block(ResumeBlock::GitUnavailable(error));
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
        assert!(explain(GitError::Protocol).contains("undecodable status"));
    }
}
