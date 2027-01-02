//! Single-process CLI orchestration for user-supplied, human-approved patch proposals.

use crate::agent::patch::{PATCH_PROPOSAL_SCHEMA_VERSION, PatchProposal, ValidatedPatch};
use crate::agent::patch_application::{ApplicationReport, ApplicationStatus, OperationStatus};
use crate::agent::patch_approval::{ApprovalError, ApprovedPatch};
use crate::agent::patch_validation::PatchValidator;
use crate::agent::session::ContributionContext;
use crate::application::patch_review::ValidatedReview;
use crate::intelligence::plan::intent::BoundChangeIntent;
use crate::terminal::escape::single_line;
use crate::terminal::presentation::{self, Column, Mark, Report};
use crate::workspace::WorkspaceResult;
use std::fs;
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

mod patch_review;
pub(crate) use patch_review::{advice as patch_advice, assessment as patch_assessment};

/// Serialized input is bounded before serde allocates the proposal structure. The validator then
/// enforces the smaller semantic/file/edit limits.
pub(crate) const MAX_PROPOSAL_JSON_BYTES: u64 = 8 * 1024 * 1024;
const MAX_WORKSPACE_CONFIRMATION_BYTES: usize = 256;

pub(crate) fn confirm_and_create_workspace<R, W, T>(
    input: &mut R,
    output: &mut W,
    create: impl FnOnce() -> Result<T, String>,
) -> Result<Option<T>, String>
where
    R: BufRead,
    W: Write,
{
    write!(output, "Create this workspace? [y/N] ")
        .and_then(|_| output.flush())
        .map_err(|_| "Could not display workspace confirmation prompt".to_string())?;
    let response = read_bounded_line(input, MAX_WORKSPACE_CONFIRMATION_BYTES)?;
    let response = String::from_utf8(response)
        .map_err(|_| "Workspace confirmation was not valid UTF-8".to_string())?;
    if !matches!(response.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        writeln!(output, "Cancelled. No workspace files were created.")
            .map_err(|_| "Could not display workspace cancellation".to_string())?;
        return Ok(None);
    }
    create().map(Some)
}

pub(crate) fn read_bounded_line(input: &mut impl BufRead, limit: usize) -> Result<Vec<u8>, String> {
    let mut response = Vec::new();
    loop {
        let available = input
            .fill_buf()
            .map_err(|_| "Could not read terminal input".to_string())?;
        if available.is_empty() {
            return Ok(response);
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let count = newline.map_or(available.len(), |index| index + 1);
        if response.len().saturating_add(count) > limit {
            return Err("Terminal response exceeded the input limit".into());
        }
        response.extend_from_slice(&available[..count]);
        input.consume(count);
        if newline.is_some() {
            return Ok(response);
        }
    }
}

pub(crate) fn load_proposal(path: &Path) -> Result<PatchProposal, String> {
    let path_metadata = fs::symlink_metadata(path)
        .map_err(|_| "Could not inspect the patch proposal path. Check the JSON filename and read permissions.".to_string())?;
    if !path_metadata.is_file() {
        return Err("Select a regular, non-symlink proposal JSON file, not a release folder or workspace directory.".into());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir = cap_std::fs::Dir::open_ambient_dir(parent, cap_std::ambient_authority())
        .map_err(|_| "Cannot open proposal directory")?;
    let mut file = crate::workspace::open_file_child_nofollow(
        &dir,
        path.file_name().ok_or("Missing proposal filename")?,
    )
    .map_err(|_| "Cannot safely open proposal. Check permissions and avoid links.")?;
    let metadata = file
        .metadata()
        .map_err(|_| "Could not inspect the patch proposal file".to_string())?;
    if !metadata.is_file() {
        return Err("Patch proposal input must be a regular file".into());
    }
    if metadata.len() > MAX_PROPOSAL_JSON_BYTES {
        return Err(format!(
            "Patch proposal JSON exceeds the {} MiB input limit",
            MAX_PROPOSAL_JSON_BYTES / (1024 * 1024)
        ));
    }

    let mut bytes = Vec::with_capacity(metadata.len().min(MAX_PROPOSAL_JSON_BYTES) as usize);
    Read::by_ref(&mut file)
        .take(MAX_PROPOSAL_JSON_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the patch proposal file".to_string())?;
    if bytes.len() as u64 > MAX_PROPOSAL_JSON_BYTES {
        return Err(format!(
            "Patch proposal JSON exceeds the {} MiB input limit",
            MAX_PROPOSAL_JSON_BYTES / (1024 * 1024)
        ));
    }

    let proposal: PatchProposal = serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "Malformed patch proposal JSON at line {}, column {}. Use schema v1 with replace or create operations.",
            error.line(),
            error.column()
        )
    })?;
    if proposal.schema_version != PATCH_PROPOSAL_SCHEMA_VERSION {
        return Err(format!(
            "Unsupported patch proposal schema version {}; expected {}",
            proposal.schema_version, PATCH_PROPOSAL_SCHEMA_VERSION
        ));
    }
    Ok(proposal)
}

pub(crate) fn new_cli_session_id() -> Result<String, String> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "System clock is earlier than the Unix epoch".to_string())?
        .as_nanos();
    Ok(format!("cli-{}-{timestamp}", std::process::id()))
}

pub(crate) fn plan_paths(
    plan: &crate::planning::ContributionPlan,
) -> std::collections::BTreeSet<&str> {
    plan.locations
        .iter()
        .map(|l| l.file.as_str())
        .chain(
            plan.change_justifications
                .iter()
                .filter_map(|c| c.path.as_deref()),
        )
        .collect()
}

// A scope exception lives only inside this validated patch's approval callback.
fn review_scope(
    plan: &crate::planning::ContributionPlan,
    patch: &ValidatedPatch,
    mut ask: impl FnMut(&str) -> Result<String, String>,
) -> Result<(), ApprovalError> {
    let planned = plan_paths(plan);
    let mut tests = Vec::new();
    for change in patch.changes() {
        let path = change.path();
        if planned.contains(path) {
            continue;
        }
        let file = Path::new(path);
        let eligible = change.is_new_file()
            && !planned.is_empty()
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/.-_".contains(&b))
            && !path.split('/').any(|s| s.starts_with('.'))
            && crate::inspection::is_test_path(path)
            && matches!(
                file.extension().and_then(|e| e.to_str()),
                Some(
                    "rs" | "py" | "js" | "jsx" | "ts" | "tsx" | "go" | "java" | "cs" | "cpp" | "c"
                )
            )
            && (path.starts_with("tests/")
                || path.starts_with("test/")
                || planned
                    .iter()
                    .any(|p| Path::new(p).parent() == file.parent()));
        if !eligible {
            return Err(ApprovalError::Precondition(format!(
                "Outside the reviewed plan: {}. This path was not reviewed for this issue. Remove it or prepare a plan that includes it. Only new test source files can be considered separately. No patch was applied.",
                single_line(path)
            )));
        }
        tests.push(path);
    }
    for path in tests {
        presentation::item(
            Mark::Warning,
            &format!(
                "New file outside the saved plan: {path}. Include it only if a test here is necessary for issue #{}. This applies to this proposal only. The saved plan stays unchanged and you must still review and approve the diff.",
                plan.issue_number
            ),
        );
        let expected = format!("include {path}");
        let answer = ask(&format!("Type `{expected}` to include this test"))
            .map_err(ApprovalError::Input)?;
        if answer
            .strip_suffix("\r\n")
            .or_else(|| answer.strip_suffix('\n'))
            != Some(expected.as_str())
        {
            return Err(ApprovalError::Precondition(format!(
                "Scope unchanged. The new file {path} was not accepted. No patch was applied."
            )));
        }
    }
    Ok(())
}

pub(crate) fn review_contribution(
    workspace: &WorkspaceResult,
    plan: &crate::planning::ContributionPlan,
    context: &ContributionContext,
    proposal: &PatchProposal,
    session: &str,
    receipt: &str,
    detailed: bool,
    scope_answer: impl FnMut(&str) -> Result<String, String>,
    mut current: impl FnMut() -> Result<(), String>,
    approve: impl FnOnce(ValidatedPatch, &PatchValidator, &str) -> Result<ApprovedPatch, ApprovalError>,
) -> Result<(), String> {
    workspace.check_plan(plan)?;
    let mut diff = String::new();
    let mut report = validate_approve_apply(
        workspace,
        context,
        proposal,
        session,
        None,
        detailed,
        &mut std::io::stdout(),
        |patch, validator, id| {
            review_scope(plan, &patch, scope_answer)?;
            presentation::item(
                Mark::Success,
                "The proposed paths passed validation and scope review. Check the actual edits below. No tests ran.",
            );
            if let Some(report) = Report::stdout() {
                let rows: Vec<_> = patch
                    .changes()
                    .iter()
                    .map(|change| {
                        [
                            change.path().to_owned(),
                            if change.is_new_file() {
                                "Create".into()
                            } else {
                                "Replace text".into()
                            },
                            if change.is_new_file() {
                                String::new()
                            } else {
                                change.edit_count().to_string()
                            },
                        ]
                    })
                    .collect();
                println!(
                    "{}",
                    report.table(
                        [
                            ("File", Column::Code),
                            ("Operation", Column::Text),
                            ("Edits", Column::Count)
                        ],
                        &rows
                    )
                );
            } else {
                for change in patch.changes() {
                    if change.is_new_file() {
                        println!("Create {}", single_line(change.path()));
                    } else {
                        println!(
                            "Replace text in {} ({} edits)",
                            single_line(change.path()),
                            change.edit_count()
                        );
                    }
                }
            }
            presentation::item(
                Mark::Next,
                "Read the diff below. - removes a line, + adds one and a space marks context. Backslashes and control characters are escaped. The hash identifies this exact set of changes. Press Enter to reject if unsure.",
            );
            let check_clean = || {
                workspace.check_clean(receipt).map_err(|error| {
                    ApprovalError::Precondition(format!(
                        "Workspace check failed. No patch was applied. {error}"
                    ))
                })
            };
            check_clean()?;
            current().map_err(ApprovalError::Precondition)?;
            let approved = approve(patch, validator, id)?;
            check_clean()?;
            // The prompt and the final Git checks can both outlive the assessment.
            current().map_err(ApprovalError::Precondition)?;
            Ok(approved)
        },
        |approved| {
            if detailed {
                diff = approved.patch().summary().preview.clone();
            }
            presentation::line("Applying the approved changes and checking the written files...");
            crate::agent::patch_application::apply_approved_patch(approved)
        },
    )?;
    // Report leftovers before Git or file verification can return early.
    if report.status == ApplicationStatus::AppliedAndVerified
        && let Some(warning) = recovery_warning(&report)
    {
        println!("{warning}");
        report.recovery_artifacts.clear(); // Avoid repeating the notice in the detailed report.
    }
    let changes = workspace.changes(receipt);
    if let Ok(lines) = &changes {
        presentation::line("Git status (excluding ignored files):");
        if lines.is_empty() {
            presentation::item(Mark::Success, "  Clean");
        }
        for line in lines.iter().take(40) {
            println!("  {}", single_line(line));
        }
        if lines.len() > 40 {
            println!("  {} more entries", lines.len() - 40);
        }
    } else {
        presentation::item(
            Mark::Warning,
            "Git status verification incomplete. Inspect the checkout and branch manually.",
        );
    }
    if report.status != ApplicationStatus::AppliedAndVerified {
        return report_application(&report);
    }
    let validator=PatchValidator::new(workspace,context).map_err(|_|"Files were written but workspace identity could not be reverified. Inspect the checkout.")?;
    for op in &report.operations {
        use sha2::{Digest, Sha256};
        let content = validator.inspect_source(&op.path).map_err(|_| {
            format!(
                "Cannot verify written file {}. Inspect it manually.",
                single_line(&op.path)
            )
        })?;
        if format!("{:x}", Sha256::digest(content.as_bytes())) != op.expected_sha256 {
            return Err(format!(
                "{} differs from the approved result. Inspect the workspace before continuing.",
                single_line(&op.path)
            ));
        }
    }
    if detailed {
        println!("Verified file diff against pre-application contents:\n{diff}");
    }
    let verified = verify_git_outcome(&report, changes)?;
    if detailed {
        report_application(&report)?;
    }
    presentation::section_title("Local changes applied");
    presentation::item(Mark::Success, verified);
    presentation::item(
        Mark::Warning,
        "Still unverified: whether the issue is resolved, the project tests pass or the change meets maintainer expectations. HECATE ran no project tests.",
    );
    presentation::item(
        Mark::Next,
        "Review the checkout and the reporter's example. In a trusted environment, reproduce the issue and run the project's recommended checks. Nothing was committed or published.",
    );
    Ok(())
}

fn verify_git_outcome(
    report: &ApplicationReport,
    changes: Result<Vec<String>, String>,
) -> Result<&'static str, String> {
    if report.status != ApplicationStatus::AppliedAndVerified || report.operations.is_empty() {
        return Err("File verification did not complete. Inspect the checkout.".into());
    }
    let changes = changes
        .map_err(|e| format!("Files were written. Workspace verification incomplete: {e}"))?;
    if changes.len() != report.operations.len()
        || !report.operations.iter().all(|op| {
            let prefix = if op.original_sha256.is_some() {
                " M "
            } else {
                "?? "
            };
            op.actual_sha256.as_ref() == Some(&op.expected_sha256)
                && changes
                    .iter()
                    .any(|s| s.strip_prefix(prefix) == Some(&op.path))
        })
    {
        return Err("Workspace check incomplete. Unexpected or missing Git changes after writing. Inspect all files before continuing.".into());
    }

    Ok(
        "Verified: the approved contents were written and read back exactly. The workspace identity and expected Git changes matched. Git reported no other changes outside ignored files.",
    )
}

/// Validation, interactive approval and application stay in this order.
pub(crate) fn validate_approve_apply<Approve, Apply>(
    prepared: &WorkspaceResult,
    context: &ContributionContext,
    proposal: &PatchProposal,
    session_id: &str,
    intent: Option<&BoundChangeIntent<'_>>,
    detailed: bool,
    output: &mut impl Write,
    approve: Approve,
    apply: Apply,
) -> Result<ApplicationReport, String>
where
    Approve: FnOnce(ValidatedPatch, &PatchValidator, &str) -> Result<ApprovedPatch, ApprovalError>,
    Apply: FnOnce(ApprovedPatch) -> ApplicationReport,
{
    let (validator, review) = ValidatedReview::validate(prepared, context, proposal, intent)
        .map_err(|error| format!("Patch validation failed: {error}. No patch was applied. Check the proposed files and their original text against the clean copy, then request a corrected proposal."))?;
    let advisory = if detailed {
        patch_review::render(&review)
    } else {
        review.with_contribution_advisory(|view,report| {
            let mut message = view.map(crate::cli::guided::recommendation).unwrap_or_else(|| {
                "The original evidence comparison is unavailable. Compare every change with the saved plan yourself.".into()
            });
            if report.is_some_and(|r| !r.limitations().is_empty()) {
                message.push_str("\nThe comparison has limits. Check for missed files and unrelated edits.");
            }
            message
        })
    };
    let patch = review.into_patch();
    print_review_context(output, context, &prepared.path, &patch, &advisory)?;
    let approved = approve(patch, &validator, session_id).map_err(|error| match error {
        ApprovalError::Precondition(message) => message,
        ApprovalError::Rejected => {
            "Patch approval was rejected; the workspace was preserved and no patch was applied."
                .to_string()
        }
        ApprovalError::NonInteractive => {
            "Patch approval requires interactive stdin and stdout terminals".into()
        }
        other => format!("Patch approval failed: {other}. No patch was applied. Review the current files before trying again."),
    })?;
    Ok(apply(approved))
}

fn print_review_context(
    output: &mut impl Write,
    context: &ContributionContext,
    workspace_path: &Path,
    patch: &ValidatedPatch,
    advisory: &str,
) -> Result<(), String> {
    let repository = safe_text(&context.repository_url)?;
    let title = safe_text(&context.issue_title)?;
    let issue_number = context.issue_number;
    let workspace = safe_text(&workspace_path.display().to_string())?;
    let commit = safe_text(&patch.workspace().checkout_commit)?;
    let branch = safe_text(&patch.workspace().branch)?;
    let context_text = format!(
        "HECATE CONTRIBUTION PATCH REVIEW\n\
         Repository: {repository}\nIssue: #{issue_number} {title}\n\
         Pinned commit: {commit}\nContribution branch: {branch}\n\
         Prepared workspace: {workspace}\nOperations: {}\nPatch SHA-256: {}\n\n\
         {advisory}\nThe complete diff follows. Review it before entering the full hash.",
        patch.changes().len(),
        patch.patch_sha256(),
    );
    let rendered = if let Some(report) = Report::stdout() {
        report.review(&context_text)
    } else {
        context_text
    };
    writeln!(output, "{rendered}")
        .and_then(|_| output.flush())
        .map_err(|error| format!("Could not display patch review: {error}"))
}

pub(crate) fn recovery_warning(report: &ApplicationReport) -> Option<String> {
    if report.recovery_artifacts.is_empty() {
        return None;
    }
    let mut text = String::from(
        "Warning: inspect these preserved recovery files in the checkout (do not delete automatically):",
    );
    for path in &report.recovery_artifacts {
        text.push_str(&format!("\n  {}", single_line(path)));
    }
    Some(text)
}

pub(crate) fn render_application_report(report: &ApplicationReport) -> Result<String, String> {
    let mut output = String::new();
    match report.status {
        ApplicationStatus::AppliedAndVerified => {
            output.push_str("Written file contents match the approval.\n");
        }
        ApplicationStatus::FailedBeforeModification => {
            output.push_str("Application failed before any patch target was modified.\n");
        }
        ApplicationStatus::FailedAndRolledBack => {
            output.push_str(
                "Application failed; every attempted change was restored and verified.\n",
            );
        }
        ApplicationStatus::RecoveryRequired => {
            output.push_str("RECOVERY REQUIRED: some files may still be changed. Keep all backups and inspect this workspace before continuing.\n");
        }
    }
    if let Some(error) = &report.error {
        output.push_str(&format!("Detail: {}\n", safe_text(error)?));
    }
    output.push_str("Operations:\n");
    for operation in &report.operations {
        let path = safe_text(&operation.path)?;
        let status = match operation.status {
            OperationStatus::NotApplied => "not applied",
            OperationStatus::AppliedAndVerified => "applied and verified",
            OperationStatus::RestoredAndVerified => "restored and verified",
            OperationStatus::RemainsApplied => "remains applied",
            OperationStatus::Unresolved => "unresolved",
        };
        output.push_str(&format!("  {status}: {path}\n"));
        output.push_str(&format!(
            "    expected SHA-256: {}\n",
            operation.expected_sha256
        ));
        if let Some(original) = &operation.original_sha256 {
            output.push_str(&format!("    original SHA-256: {original}\n"));
        }
        if let Some(actual) = &operation.actual_sha256 {
            output.push_str(&format!("    verified SHA-256: {actual}\n"));
        }
        if let Some(detail) = &operation.detail {
            output.push_str(&format!("    detail: {}\n", safe_text(detail)?));
        }
    }
    if let Some(warning) = recovery_warning(report) {
        output.push_str(&warning);
        output.push('\n');
    }
    Ok(output)
}

pub(crate) fn report_application(report: &ApplicationReport) -> Result<(), String> {
    let rendered = render_application_report(report)?;
    if let Some(layout) = Report::stdout() {
        let mut lines = rendered.lines();
        let status = if report.status == ApplicationStatus::AppliedAndVerified {
            Mark::Success
        } else {
            Mark::Error
        };
        println!(
            "{}",
            layout.item(status, "", lines.next().unwrap_or_default(), 0)
        );
        for line in lines {
            if line.contains("SHA-256: ") {
                println!("{line}");
            } else {
                println!("{}", layout.line(line));
            }
        }
    } else {
        print!("{rendered}");
    }
    if report.status == ApplicationStatus::AppliedAndVerified {
        Ok(())
    } else {
        Err("Patch application did not complete successfully".into())
    }
}

pub(crate) fn safe_cli_error(message: &str) -> String {
    safe_text(message)
        .unwrap_or_else(|_| "Operation failed; unsafe terminal text was suppressed".into())
}

fn safe_text(value: &str) -> Result<String, String> {
    Ok(single_line(value))
}

#[cfg(test)]
mod tests {
    mod patch_review;

    use super::*;
    use crate::agent::patch::{FilePatch, PatchOperation, TextEdit};
    use crate::agent::patch_application::apply_approved_patch;
    use crate::agent::patch_approval::approve_with_io;
    use crate::agent::session::{ContributionPlanReference, PlanReviewStatus};
    use crate::github::GitHubRepository;
    use crate::planning::ContributionPlan;
    use crate::workspace::{create_workspace_from_source_for_tests, preview_workspace_for_tests};
    use sha2::{Digest, Sha256};
    use std::cell::Cell;
    use std::fs::{self, File};
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::process::Command;

    struct Fixture {
        root: PathBuf,
        source: PathBuf,
        prepared: WorkspaceResult,
        context: ContributionContext,
    }

    impl Fixture {
        fn new() -> Self {
            let root = crate::workspace::tests::test_root();
            let source = root.join("source");
            fs::create_dir_all(source.join("src")).unwrap();
            fs::write(source.join("src/lib.rs"), "before\n").unwrap();
            let git = |args: &[&str]| {
                Command::new("git")
                    .args(args)
                    .current_dir(&source)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("GIT_CONFIG_GLOBAL", "NUL")
                    .env("GIT_AUTHOR_NAME", "HECATE Test")
                    .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                    .env("GIT_COMMITTER_NAME", "HECATE Test")
                    .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                    .output()
                    .unwrap()
            };
            assert!(git(&["init", "--initial-branch=main"]).status.success());
            assert!(git(&["add", "."]).status.success());
            assert!(git(&["commit", "-m", "initial"]).status.success());
            let commit = String::from_utf8(git(&["rev-parse", "HEAD"]).stdout)
                .unwrap()
                .trim()
                .to_string();
            let repository = GitHubRepository {
                id: None,
                owner: "owner".into(),
                name: "repo".into(),
                url: "https://github.com/owner/repo".into(),
                default_branch: "main".into(),
                commit,
            };
            let plan = ContributionPlan {
                repository_url: repository.url.clone(),
                issue_number: 5,
                issue_title: "Change behavior".into(),
                issue_url: "https://github.com/owner/repo/issues/5".into(),
                labels: vec!["bug".into()],
                created_at: "now".into(),
                updated_at: "now".into(),
                comments: 0,
                expected_outcome: "Updated behavior".into(),
                interpretation: "A possible issue".into(),
                issue_body_sha256: Some(crate::planning::issue_body_digest("")),
                locations: ["src/lib.rs", "src/new.rs"]
                    .into_iter()
                    .map(|file| crate::planning::PlannedLocation {
                        file: file.into(),
                        symbol: None,
                        line: None,
                        evidence: vec!["fixture".into()],
                        relationships: vec![],
                        test_gaps: vec![],
                    })
                    .collect(),
                documents: vec![],
                steps: vec!["Update behavior".into()],
                test_recommendations: vec![],
                validation_commands: vec![],
                risks_and_assumptions: vec![],
                unresolved_questions: vec![],
                change_justifications: vec![],
                change_justifications_truncated: false,
                change_justifications_truncation_reasons: Some(vec![]),
                change_justification_format: Some(
                    crate::planning::PlanChangeJustificationFormat::TruncationReasonsV1,
                ),
            };
            let preview =
                preview_workspace_for_tests(&repository, 5, &root.join("workspaces")).unwrap();
            let prepared = create_workspace_from_source_for_tests(
                &repository,
                &plan,
                &preview,
                source.to_str().unwrap(),
            )
            .unwrap();
            let context = ContributionContext {
                repository_url: repository.url.clone(),
                issue_number: 5,
                issue_title: plan.issue_title.clone(),
                plan: ContributionPlanReference {
                    artifact_id: ".hecate/plan-v1.json".into(),
                    repository_url: repository.url.clone(),
                    issue_number: 5,
                    schema_version: crate::workspace::PLAN_SCHEMA_VERSION,
                    review_status: PlanReviewStatus::Approved,
                },
            };
            Self {
                root,
                source,
                prepared,
                context,
            }
        }

        fn proposal(&self) -> PatchProposal {
            PatchProposal::new(vec![
                FilePatch {
                    path: "src/lib.rs".into(),
                    operation: PatchOperation::Replace {
                        expected_original_sha256: digest(b"before\n"),
                        edits: vec![TextEdit {
                            old_text: "before".into(),
                            new_text: "after".into(),
                        }],
                    },
                },
                FilePatch {
                    path: "src/new.rs".into(),
                    operation: PatchOperation::Create {
                        content: "new file\n".into(),
                    },
                },
            ])
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn digest(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    #[test]
    fn resume_rejects_foreign_receipts_and_substituted_metadata_before_git() {
        let fixture = Fixture::new();
        let ws = &fixture.prepared;
        let receipt = ws.receipt().unwrap();
        assert!(WorkspaceResult::resume(&ws.path, &"0".repeat(64)).is_err());
        assert!(WorkspaceResult::resume(&ws.checkout_path, &receipt).is_err());
        for file in [
            &ws.plan_path,
            &ws.path.join(".hecate/workspace-v1.json"),
            &ws.checkout_path.join(".git/config"),
        ] {
            let bytes = fs::read(file).unwrap();
            let mut changed = bytes.clone();
            changed.push(b' ');
            fs::write(file, changed).unwrap();
            assert!(
                WorkspaceResult::resume(&ws.path, &receipt)
                    .unwrap_err()
                    .message()
                    .contains("mismatch")
            );
            fs::write(file, bytes).unwrap();
        }
        fs::write(ws.checkout_path.join("unrelated"), "keep").unwrap();
        assert!(
            WorkspaceResult::resume(&ws.path, &receipt)
                .unwrap_err()
                .message()
                .contains("existing changes")
        );
    }

    #[test]
    fn resumed_file_proposal_uses_original_plan_and_verifies_result() {
        let fixture = Fixture::new();
        let receipt = fixture.prepared.receipt().unwrap();
        let (ws, plan) = WorkspaceResult::resume(&fixture.prepared.path, &receipt).unwrap();
        assert_eq!(
            plan,
            crate::workspace::load_plan(&fixture.prepared.plan_path).unwrap()
        );
        assert_eq!(ws.commit, fixture.prepared.commit);
        assert_eq!(ws.branch, fixture.prepared.branch);
        assert!(ws.patch_input().is_none());
        let mut detached = plan.clone();
        detached.issue_title.push_str(" other");
        assert!(ws.check_plan(&detached).is_err());
        let validator = PatchValidator::new(&ws, &fixture.context).unwrap();
        assert_eq!(validator.inspect_source("src/lib.rs").unwrap(), "before\n");
        for path in ["../src/lib.rs", ".git/config", ".env"] {
            assert!(validator.inspect_source(path).is_err());
        }
        let file = fixture.root.join("proposal.json");
        fs::write(&file, serde_json::to_vec(&fixture.proposal()).unwrap()).unwrap();
        review_contribution(
            &ws,
            &plan,
            &fixture.context,
            &load_proposal(&file).unwrap(),
            "resume-test",
            &receipt,
            false,
            |_| panic!("unexpected scope request"),
            || Ok(()),
            |patch, validator, session| {
                let hash = patch.patch_sha256().to_string();
                let mut output = Vec::new();
                let result = approve_with_io(
                    patch,
                    validator,
                    session,
                    true,
                    true,
                    Cursor::new(format!("approve {hash}\n")),
                    &mut output,
                );
                let review = String::from_utf8(output).unwrap();
                assert!(
                    review.contains(&hash)
                        && review.contains("+after")
                        && review.contains("+new file")
                );
                result
            },
        )
        .unwrap();
        assert_eq!(validator.inspect_source("src/lib.rs").unwrap(), "after\n");
        assert_eq!(ws.changes(&receipt).unwrap().len(), 2);
        assert!(WorkspaceResult::resume(&ws.path, &receipt).is_err());
    }

    #[test]
    fn test_scope_requires_exact_consent_then_independent_patch_approval() {
        let f = Fixture::new();
        let receipt = f.prepared.receipt().unwrap();
        let (ws, plan) = WorkspaceResult::resume(&f.prepared.path, &receipt).unwrap();
        let mut proposal = f.proposal();
        proposal.files[1].path = "src/cache_test.rs".into();
        let target = ws.checkout_path.join("src/cache_test.rs");
        for answer in [
            "",
            "yes\n",
            "include src/different_test.rs\n",
            "include src/cache_test.rs",
            " include src/cache_test.rs\n",
            "include src/cache_test.rs \r\n",
        ] {
            let result = review_contribution(
                &ws,
                &plan,
                &f.context,
                &proposal,
                "scope",
                &receipt,
                false,
                |_| Ok(answer.into()),
                || Ok(()),
                |_, _, _| panic!("scope refusal reached approval"),
            );
            assert!(result.unwrap_err().contains("Scope unchanged"));
            assert!(!target.exists());
        }
        let include = |prompt: &str| {
            assert!(prompt.contains("include src/cache_test.rs"));
            Ok("include src/cache_test.rs\r\n".into())
        };
        let rejected = review_contribution(
            &ws,
            &plan,
            &f.context,
            &proposal,
            "scope",
            &receipt,
            false,
            include,
            || Ok(()),
            |_, _, _| Err(ApprovalError::Rejected),
        );
        assert!(rejected.is_err() && !target.exists());
        let mut unsafe_path = proposal.clone();
        unsafe_path.files[1].path = "../outside_test.rs".into();
        assert!(
            review_contribution(
                &ws,
                &plan,
                &f.context,
                &unsafe_path,
                "scope",
                &receipt,
                false,
                |_| panic!("unsafe scope"),
                || Ok(()),
                |_, _, _| panic!("approval")
            )
            .is_err()
        );
        review_contribution(
            &ws,
            &plan,
            &f.context,
            &proposal,
            "scope",
            &receipt,
            false,
            include,
            || Ok(()),
            |patch, validator, id| {
                let hash = patch.patch_sha256().to_owned();
                let preview = patch.summary().preview.clone();
                let mut output = vec![];
                let result = approve_with_io(
                    patch,
                    validator,
                    id,
                    true,
                    true,
                    Cursor::new(format!("approve {hash}\n")),
                    &mut output,
                );
                let shown = String::from_utf8(output).unwrap();
                assert!(
                    shown.contains(&preview)
                        && shown.contains(&hash)
                        && preview.contains("+++ b/src/cache_test.rs")
                );
                result
            },
        )
        .unwrap();
        assert_eq!(fs::read_to_string(target).unwrap(), "new file\n");
        assert_eq!(crate::workspace::load_plan(&ws.plan_path).unwrap(), plan);
    }

    #[test]
    fn expired_readiness_after_hash_confirmation_prevents_writes() {
        let f = Fixture::new();
        let receipt = f.prepared.receipt().unwrap();
        let (ws, plan) = WorkspaceResult::resume(&f.prepared.path, &receipt).unwrap();
        let expired = std::cell::Cell::new(false);
        let result = review_contribution(
            &ws,
            &plan,
            &f.context,
            &f.proposal(),
            "expiry",
            &receipt,
            false,
            |_| panic!("unexpected scope request"),
            || {
                if expired.get() {
                    crate::cli::guided::reassess(
                        &plan,
                        &ws.commit,
                        false,
                        Err("readiness expired".into()),
                    )
                } else {
                    Ok(())
                }
            },
            |patch, validator, id| {
                let answer = format!("approve {}\n", patch.patch_sha256());
                let approved = approve_with_io(
                    patch,
                    validator,
                    id,
                    true,
                    true,
                    Cursor::new(answer),
                    &mut Vec::new(),
                )?;
                expired.set(true);
                Ok(approved)
            },
        );
        assert!(expired.get());
        assert!(!ws.checkout_path.join("src/new.rs").exists());
        let message = crate::cli::review_failure(&result.unwrap_err(), &ws.path);
        assert!(message.contains("readiness expired"));
        assert_eq!(message.matches("No patch was applied").count(), 1);
        assert_eq!(message.matches("workspace is preserved").count(), 1);
        assert_eq!(message.matches("Resume only if clean").count(), 1);
    }

    #[test]
    fn resumed_review_refuses_extra_paths_rejection_and_change_during_confirmation() {
        let f = Fixture::new();
        let receipt = f.prepared.receipt().unwrap();
        let (ws, plan) = WorkspaceResult::resume(&f.prepared.path, &receipt).unwrap();
        let mut proposal = f.proposal();
        proposal.files[1].path = "src/unrelated.rs".into();
        assert!(
            review_contribution(
                &ws,
                &plan,
                &f.context,
                &proposal,
                "scope",
                &receipt,
                false,
                |_| panic!("unexpected scope request"),
                || Ok(()),
                |_, _, _| panic!("approval reached")
            )
            .unwrap_err()
            .contains("Outside the reviewed plan")
        );
        for answer in ["reject\n", "", "approve wrong\n", "valid"] {
            let result = review_contribution(
                &ws,
                &plan,
                &f.context,
                &f.proposal(),
                "resume-test",
                &receipt,
                false,
                |_| panic!("unexpected scope request"),
                || Ok(()),
                |patch, validator, session| {
                    let response = if answer == "valid" {
                        format!("approve {}\n", patch.patch_sha256())
                    } else {
                        answer.into()
                    };
                    let approved = approve_with_io(
                        patch,
                        validator,
                        session,
                        true,
                        true,
                        Cursor::new(response),
                        &mut Vec::new(),
                    );
                    if answer == "valid" {
                        assert!(approved.is_ok());
                        fs::write(ws.checkout_path.join("other"), "independent work").unwrap();
                    }
                    approved
                },
            );
            assert!(result.is_err());
            assert_eq!(
                fs::read(ws.checkout_path.join("src/lib.rs")).unwrap(),
                b"before\n"
            );
            assert!(!ws.checkout_path.join("src/new.rs").exists());
        }
    }

    #[test]
    fn resume_requires_original_branch_and_empty_disabled_hooks() {
        let f = Fixture::new();
        let ws = &f.prepared;
        let receipt = ws.receipt().unwrap();
        let status = Command::new("git")
            .current_dir(&ws.checkout_path)
            .args(["switch", "-c", "alternate"])
            .status()
            .unwrap();
        assert!(status.success());
        assert!(
            WorkspaceResult::resume(&ws.path, &receipt)
                .unwrap_err()
                .message()
                .contains("branch")
        );
        fs::write(ws.path.join(".hecate/hooks-disabled/test"), "unexpected").unwrap();
        assert!(
            WorkspaceResult::resume(&ws.path, &receipt)
                .unwrap_err()
                .message()
                .contains("hooks")
        );
    }

    #[test]
    fn proposal_file_must_be_regular_and_unlinked() {
        let fixture = Fixture::new();
        assert!(load_proposal(&fixture.root).unwrap_err().contains("folder"));
        assert!(load_proposal(&fixture.root.join("missing")).is_err());
        let link = fixture.root.join("linked.json");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&fixture.prepared.plan_path, &link).unwrap();
        #[cfg(windows)]
        if let Err(e) = std::os::windows::fs::symlink_file(&fixture.prepared.plan_path, &link) {
            if e.raw_os_error() == Some(1314) {
                panic!("Proposal symlink requires Developer Mode or symlink privilege: {e}");
            }
            panic!("Failed to create proposal symlink: {e}");
        }
        assert!(load_proposal(&link).unwrap_err().contains("non-symlink"));
    }

    #[test]
    fn proposal_loader_bounds_input_and_rejects_json_and_schema_errors() {
        let root = std::env::temp_dir().join(format!(
            "hecate-proposal-loader-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("proposal.json");
        fs::write(&path, b"{").unwrap();
        assert!(load_proposal(&path).unwrap_err().contains("Malformed"));
        fs::write(&path, br#"{"schema_version":999,"files":[]}"#).unwrap();
        assert!(load_proposal(&path).unwrap_err().contains("Unsupported"));
        fs::write(&path, vec![b' '; (MAX_PROPOSAL_JSON_BYTES + 1) as usize]).unwrap();
        assert!(load_proposal(&path).unwrap_err().contains("input limit"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn successful_workflow_approves_and_applies_exactly_once() {
        let fixture = Fixture::new();
        let proposal = fixture.proposal();
        let apply_count = Cell::new(0);
        let mut output = Vec::new();
        let report = validate_approve_apply(
            &fixture.prepared,
            &fixture.context,
            &proposal,
            "cli-test-session",
            None,
            true,
            &mut output,
            |patch, validator, session| {
                let hash = patch.patch_sha256().to_string();
                Ok(approve_with_io(
                    patch,
                    validator,
                    session,
                    true,
                    true,
                    Cursor::new(format!("approve {hash}\n").into_bytes()),
                    &mut Vec::new(),
                )
                .unwrap())
            },
            |approved| {
                apply_count.set(apply_count.get() + 1);
                apply_approved_patch(approved)
            },
        )
        .unwrap();
        assert_eq!(apply_count.get(), 1);
        let expected = vec![" M src/lib.rs".to_owned(), "?? src/new.rs".to_owned()];
        let success = verify_git_outcome(&report, Ok(expected.clone())).unwrap();
        assert!(success.contains("workspace identity") && success.contains("read back exactly"));
        assert!(
            verify_git_outcome(&report, Err("unavailable".into()))
                .unwrap_err()
                .contains("incomplete")
        );
        assert!(
            verify_git_outcome(&report, Ok(vec![]))
                .unwrap_err()
                .contains("missing")
        );
        let mut mismatched = report.clone();
        mismatched.operations[0].actual_sha256 = None;
        assert!(verify_git_outcome(&mismatched, Ok(expected)).is_err());
        assert!(
            String::from_utf8(output)
                .unwrap()
                .contains("Review unavailable — original plan binding")
        );
        assert_eq!(report.status, ApplicationStatus::AppliedAndVerified);
        assert_eq!(
            fs::read(fixture.prepared.checkout_path.join("src/lib.rs")).unwrap(),
            b"after\n"
        );
        assert_eq!(
            fs::read(fixture.prepared.checkout_path.join("src/new.rs")).unwrap(),
            b"new file\n"
        );
        assert_eq!(
            fs::read(fixture.source.join("src/lib.rs")).unwrap(),
            b"before\n"
        );
    }

    #[test]
    fn invalid_patch_never_reaches_approval_or_application() {
        let fixture = Fixture::new();
        let mut proposal = fixture.proposal();
        if let PatchOperation::Replace {
            expected_original_sha256,
            ..
        } = &mut proposal.files[0].operation
        {
            *expected_original_sha256 = "0".repeat(64);
        }
        let approvals = Cell::new(0);
        let applications = Cell::new(0);
        let result = validate_approve_apply(
            &fixture.prepared,
            &fixture.context,
            &proposal,
            "cli-test-session",
            None,
            true,
            &mut Vec::new(),
            |patch, validator, session| {
                approvals.set(approvals.get() + 1);
                let hash = patch.patch_sha256().to_string();
                approve_with_io(
                    patch,
                    validator,
                    session,
                    true,
                    true,
                    Cursor::new(format!("approve {hash}\n").into_bytes()),
                    &mut Vec::new(),
                )
            },
            |approved| {
                applications.set(applications.get() + 1);
                apply_approved_patch(approved)
            },
        );
        assert!(result.is_err());
        assert_eq!(approvals.get(), 0);
        assert_eq!(applications.get(), 0);
    }

    #[test]
    fn approval_rejection_never_invokes_application() {
        let fixture = Fixture::new();
        let applications = Cell::new(0);
        let result = validate_approve_apply(
            &fixture.prepared,
            &fixture.context,
            &fixture.proposal(),
            "cli-test-session",
            None,
            true,
            &mut Vec::new(),
            |_patch, _validator, _session| Err(ApprovalError::Rejected),
            |approved| {
                applications.set(applications.get() + 1);
                apply_approved_patch(approved)
            },
        );
        assert!(result.unwrap_err().contains("approval was rejected"));
        assert_eq!(applications.get(), 0);
        assert_eq!(
            fs::read(fixture.prepared.checkout_path.join("src/lib.rs")).unwrap(),
            b"before\n"
        );
    }

    #[test]
    fn guided_application_failure_preserves_a_file_created_after_approval() {
        let fixture = Fixture::new();
        let path = fixture.prepared.checkout_path.join("src/new.rs");
        let mut output = Vec::new();
        let report = validate_approve_apply(
            &fixture.prepared,
            &fixture.context,
            &fixture.proposal(),
            "guided",
            None,
            false,
            &mut output,
            |patch, validator, id| {
                let answer = format!("approve {}\n", patch.patch_sha256());
                approve_with_io(
                    patch,
                    validator,
                    id,
                    true,
                    true,
                    answer.as_bytes(),
                    &mut Vec::new(),
                )
            },
            |approved| {
                fs::write(&path, "local work").unwrap();
                crate::agent::patch_application::apply_approved_patch(approved)
            },
        )
        .unwrap();
        let summary = String::from_utf8(output).unwrap();
        assert!(
            summary.contains("comparison is unavailable")
                && !summary.contains("PATCH INTELLIGENCE")
        );
        assert_eq!(report.status, ApplicationStatus::FailedBeforeModification);
        assert!(report_application(&report).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "local work");
    }

    #[test]
    fn failed_application_report_is_not_success() {
        let report = ApplicationReport {
            status: ApplicationStatus::RecoveryRequired,
            error: Some("manual recovery needed".into()),
            operations: vec![],
            recovery_artifacts: vec!["src/.hecate-backup.tmp".into()],
        };
        let rendered = render_application_report(&report).unwrap();
        assert!(rendered.contains("RECOVERY REQUIRED"));
        assert!(rendered.contains("do not delete automatically"));
    }

    #[test]
    fn workspace_refusal_stops_before_workspace_creation() {
        let creations = Cell::new(0);
        let mut input = Cursor::new(b"n\n".as_slice());
        let mut output = Vec::new();
        let created = confirm_and_create_workspace(&mut input, &mut output, || {
            creations.set(creations.get() + 1);
            Ok(())
        })
        .unwrap();
        assert!(created.is_none());
        assert_eq!(creations.get(), 0);
        assert!(String::from_utf8(output).unwrap().contains("Cancelled"));
    }

    #[test]
    fn oversized_workspace_confirmation_fails_before_creation() {
        let creations = Cell::new(0);
        let input_bytes = vec![b'y'; MAX_WORKSPACE_CONFIRMATION_BYTES + 1];
        let mut input = Cursor::new(input_bytes);
        let mut output = Vec::new();
        let result = confirm_and_create_workspace(&mut input, &mut output, || {
            creations.set(creations.get() + 1);
            Ok(())
        });
        assert!(result.unwrap_err().contains("input limit"));
        assert_eq!(creations.get(), 0);
    }
}
