use crate::analysis::analyzer::capabilities_for;
use crate::analysis::evidence_reporting::{
    EvidenceCoverageSummary, EvidenceSource, EvidenceUncertainty, IssueLink, ObservedFact,
    evidence_source_label, evidence_uncertainty_label, issue_link_label, observed_fact_label,
};
use crate::{agent, application, contribution_cli, github, planning, terminal, workspace};
use clap::{CommandFactory, Parser};
use std::path::Path;
use std::{env, fmt::Write as FmtWrite, io::IsTerminal};
use terminal::presentation::{self, Column, Mark, Report};

macro_rules! safe_line {
    ($($argument:tt)*) => {{
        let line = format!($($argument)*);
        terminal::presentation::line(&line);
    }};
}

#[derive(Parser, Debug)]
#[command(
    name = "hecate",
    version,
    about = "Repository intelligence for open-source contributors",
    after_help = "Quick start: hecate https://github.com/owner/repo 123\nGitHub access and troubleshooting: hecate github"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    /// Show local GitHub access and optional token setup without contacting GitHub
    Github,
    /// Start a guided contribution with a public GitHub URL and an open issue number
    Start {
        repository: String,
        #[arg(value_parser = clap::value_parser!(u64).range(1..))]
        issue_number: u64,
    },
    /// Review a clean prepared issue workspace using its independent preparation receipt
    Resume {
        workspace: std::path::PathBuf,
        /// Workspace root used at preparation, if different from HECATE_WORKSPACE_DIR or the default
        #[arg(long)]
        workspace_dir: Option<std::path::PathBuf>,
    },
    /// Inspect a local directory or public GitHub repository
    Inspect { repository: String },
    /// Find and rank contribution opportunities from a public repository's open issues
    Discover { repository: String },
    /// Investigate a discovered issue and prepare an evidence-backed contribution plan
    Plan {
        repository: String,
        #[arg(value_parser = clap::value_parser!(u64).range(1..))]
        issue_number: u64,
    },
    /// Review an issue plan, request confirmation, and create an isolated local Git clone
    Prepare {
        repository: String,
        #[arg(value_parser = clap::value_parser!(u64).range(1..))]
        issue_number: u64,
        /// Override the HECATE-managed workspace root (also configurable via HECATE_WORKSPACE_DIR)
        #[arg(long)]
        workspace_dir: Option<std::path::PathBuf>,
    },
    /// Prepare a workspace, obtain or generate a proposal, require approval, and apply it
    #[command(group(
        clap::ArgGroup::new("proposal_source")
            .required(true)
            .args(["proposal", "generate"])
    ))]
    Contribute {
        repository: String,
        issue_number: u64,
        /// Bounded JSON PatchProposal file (schema version 1)
        #[arg(long)]
        proposal: Option<std::path::PathBuf>,
        /// Generate an untrusted proposal with the configured native model provider
        #[arg(long)]
        generate: bool,
        /// Override the HECATE-managed workspace root (also configurable via HECATE_WORKSPACE_DIR)
        #[arg(long)]
        workspace_dir: Option<std::path::PathBuf>,
    },
}

pub(crate) fn run() {
    let has_arguments = env::args_os().len() > 1;
    if startup_mode(
        has_arguments,
        std::io::stdin().is_terminal(),
        std::io::stdout().is_terminal(),
    ) == StartupMode::InteractiveMenu
    {
        if let Err(error) = crate::terminal::menu::run() {
            terminal::presentation::error(&error);
            std::process::exit(1);
        }
        return;
    }

    let mut args: Vec<_> = env::args_os().collect();
    if args
        .get(1)
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.contains('/'))
    {
        args.insert(1, "start".into());
    }
    let cli = Cli::parse_from(args);
    finish_command(dispatch::dispatch(cli.command));
}

fn finish_command(result: Result<dispatch::Outcome, String>) {
    match result {
        Ok(dispatch::Outcome::Completed) => {}
        Ok(dispatch::Outcome::Cancelled) => std::process::exit(3),
        Err(error) => {
            terminal::presentation::error(&error);
            std::process::exit(1);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartupMode {
    InteractiveMenu,
    CommandLine,
}

fn startup_mode(
    has_arguments: bool,
    stdin_is_terminal: bool,
    stdout_is_terminal: bool,
) -> StartupMode {
    if !has_arguments && stdin_is_terminal && stdout_is_terminal {
        StartupMode::InteractiveMenu
    } else {
        StartupMode::CommandLine
    }
}

pub(crate) fn dispatch_command(command: Command) -> Result<(), String> {
    // Only the interactive home menu enters a browsing session.
    match command {
        Command::Discover { repository } => discover::run(&dispatch::fetch_discovery(&repository)?),
        // A declined preparation has already explained cancellation. Return to the menu.
        other => dispatch::dispatch(other).map(|_| ()),
    }
}

pub(crate) fn help_text() -> String {
    Cli::command().render_help().to_string()
}

fn github_access() -> Result<(), String> {
    let access = github::GitHubClient::new().map(|client| client.access());
    presentation::section_title("GitHub access");
    match &access {
        Ok(state) => presentation::information(&format!(
            "{state}. Local settings only. No request was sent to GitHub."
        )),
        Err(_) => presentation::warning("Could not determine access. Check the settings below."),
    }
    presentation::line(
        "You can inspect public repositories without a token. An optional read-only token may raise API limits. Private repositories are unsupported.",
    );
    presentation::line(
        "HECATE uses GITHUB_TOKEN first, then GH_TOKEN only if the first is missing or blank. A configured token has not been verified by this command.",
    );
    presentation::line("GitHub access is separate from your AI provider key (HECATE_API_KEY).");

    presentation::section_title("Optional setup in PowerShell 5.1");
    presentation::line(
        "Run these lines in PowerShell. Enter the token only at the masked prompt. Programs started from this session can read the variable.",
    );
    presentation::multiline_block(
        "",
        r#"$secureToken = Read-Host "Enter your GitHub token" -AsSecureString
$credential = [System.Net.NetworkCredential]::new("", $secureToken)
$env:GITHUB_TOKEN = $credential.Password
Remove-Variable credential, secureToken"#,
    );

    presentation::section_title("Remove both tokens from this session");
    presentation::multiline_block(
        "",
        "Remove-Item Env:GITHUB_TOKEN -ErrorAction SilentlyContinue\nRemove-Item Env:GH_TOKEN -ErrorAction SilentlyContinue",
    );
    presentation::line(
        "After changing settings, run hecate github again from that PowerShell session.",
    );
    access.map(|_| ())
}

pub(crate) mod advisory;
mod discover;
mod dispatch;
pub(crate) mod guided;
mod recovery;

#[cfg(test)]
pub(crate) fn blocked_resume_without_prompt(path: &Path, receipt: &str) -> String {
    match recovery::recover(path, Ok(receipt.to_owned()), || {
        panic!("unexpected receipt retry")
    }) {
        Err(reason) => reason,
        Ok(_) => panic!("expected a blocked resume"),
    }
}

#[cfg(test)]
mod startup_tests {
    use super::{StartupMode, startup_mode};

    #[test]
    fn positive_issue_numbers_parse_without_dispatch() {
        use super::{Cli, Command};
        use clap::Parser;

        for command in ["start", "plan", "prepare"] {
            for number in [1, 123, u64::MAX] {
                let cli =
                    Cli::try_parse_from(["hecate", command, "owner/repo", &number.to_string()])
                        .unwrap();
                match cli.command {
                    Command::Start { issue_number, .. }
                    | Command::Plan { issue_number, .. }
                    | Command::Prepare { issue_number, .. } => assert_eq!(issue_number, number),
                    other => panic!("unexpected command: {other:?}"),
                }
            }
        }
    }

    #[test]
    fn standalone_prepare_requires_each_terminal_before_investigation() {
        for (input, output) in [(false, true), (true, false), (false, false)] {
            let result = super::standalone_prepare::<()>(input, output, || {
                panic!("redirected preparation reached workspace or receipt creation")
            });
            assert!(result.unwrap_err().contains("interactive stdin and stdout"));
        }
    }

    #[test]
    fn standalone_prepare_process_status_distinguishes_refusal_success_and_error() {
        // Exercise the actual confirmation reader and process exit without GitHub or a real store.
        if let Some(case) = std::env::args().find(|arg| arg.starts_with("prepare-fixture-")) {
            let mut answer = if case == "prepare-fixture-decline" {
                &b"no\n"[..]
            } else {
                &b"yes\n"[..]
            };
            let mut created = false;
            let result = super::standalone_prepare(true, true, || {
                crate::contribution_cli::confirm_and_create_workspace(
                    &mut answer,
                    &mut std::io::stdout(),
                    || {
                        if case == "prepare-fixture-error" {
                            return Err("fixture preparation failed".to_string());
                        }
                        created = true;
                        Ok(())
                    },
                )
            });
            assert_eq!(created, case == "prepare-fixture-accept");
            super::finish_command(result);
            return;
        }
        for (case, code) in [("decline", 3), ("accept", 0), ("error", 1)] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "cli::startup_tests::standalone_prepare_process_status_distinguishes_refusal_success_and_error",
                    "--nocapture",
                    "--skip",
                    &format!("prepare-fixture-{case}"),
                ])
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(code));
            let stdout = String::from_utf8(output.stdout).unwrap();
            assert!(stdout.contains("Create this workspace?"));
            assert_eq!(
                stdout
                    .matches("Cancelled. No workspace files were created.")
                    .count(),
                usize::from(case == "decline")
            );
            if case == "error" {
                assert!(
                    String::from_utf8_lossy(&output.stderr).contains("fixture preparation failed")
                );
            } else {
                assert!(output.stderr.is_empty());
            }
        }
    }

    #[test]
    fn only_no_argument_invocations_with_both_terminals_enter_menu() {
        assert_eq!(
            startup_mode(false, true, true),
            StartupMode::InteractiveMenu
        );
        assert_eq!(startup_mode(false, false, true), StartupMode::CommandLine);
        assert_eq!(startup_mode(false, true, false), StartupMode::CommandLine);
        assert_eq!(startup_mode(true, true, true), StartupMode::CommandLine);
    }
}

#[cfg(test)]
mod change_justification_tests {
    use super::*;

    #[test]
    fn renders_additive_candidate_map_with_provenance_and_uncertainty() {
        let candidate = planning::ChangeJustification {
            path: Some("pkg/cache.py".into()),
            language: Some(crate::analysis::analyzer::LanguageId::Python),
            declaration_id: Some("decl:cache".into()),
            symbol_id: Some("sym:cache".into()),
            symbol_name: None,
            relationship_target_id: None,
            line: None,
            source_range: Some(planning::PlanSourceRange {
                start_line: 3,
                start_column: Some(0),
                start_byte: Some(20),
                end_line: 6,
                end_column: Some(1),
                end_byte: Some(70),
                precision: planning::PlanRangePrecision::Exact,
            }),
            roles: vec![planning::ChangeCandidateRole::StructuralDeclaration],
            evidence: vec![
                planning::ChangeEvidence::IssueReference {
                    reference: planning::IssueReferenceKind::ExactIdentifier,
                    detail: "refresh_cache".into(),
                },
                planning::ChangeEvidence::Structural {
                    assessment: planning::PlanStructuralAssessment::Partial,
                    parse_status: Some(planning::PlanParseStatus::Partial),
                    capability: Some(planning::PlanCapabilityStatus::Supported),
                    declaration_id: Some("decl:cache".into()),
                    symbol_id: Some("sym:cache".into()),
                    basis: vec![planning::PlanStructuralBasis::ExactIdentifierReference],
                    ambiguous_candidates: vec![],
                },
            ],
            support: planning::CandidateSupport::DirectIssueReference,
            uncertainties: vec![
                planning::PlanUncertainty::PartialParse,
                planning::PlanUncertainty::IssueTextFieldNotRecorded,
            ],
            evidence_truncated: false,
        };
        let lines = change_justification_lines(&[candidate], false).join("\n");
        assert!(lines.contains("Change") == false); // The caller supplies the section title.
        assert!(lines.contains("pkg/cache.py [python]"));
        assert!(lines.contains("direct issue reference; relevance remains unverified"));
        assert!(lines.contains("partial"));
        assert!(lines.contains("title/body source was not recorded"));
        assert!(lines.contains("do not establish issue causality"));
        assert!(
            serde_json::to_string(&crate::analysis::analyzer::LanguageId::Python)
                .unwrap()
                .contains("python")
        );
    }

    #[test]
    fn renders_heuristic_support_as_a_lead_instead_of_a_required_change() {
        let candidate = planning::ChangeJustification {
            path: Some("web/cache.js".into()),
            language: Some(crate::analysis::analyzer::LanguageId::JavaScript),
            declaration_id: None,
            symbol_id: None,
            symbol_name: None,
            relationship_target_id: None,
            line: None,
            source_range: None,
            roles: vec![planning::ChangeCandidateRole::StructuralFile],
            evidence: vec![planning::ChangeEvidence::FilenameHeuristic {
                detail: "cache".into(),
            }],
            support: planning::CandidateSupport::Heuristic,
            uncertainties: vec![planning::PlanUncertainty::HeuristicEvidence],
            evidence_truncated: false,
        };
        let lines = change_justification_lines(&[candidate], false).join("\n");
        assert!(lines.contains("heuristic lead; investigate"));
        assert!(lines.contains("heuristic only"));
        assert!(!lines.contains("must change"));
    }
}

#[cfg(test)]
mod evidence_reporting_tests {
    use super::*;
    use crate::analysis::analyzer::LanguageId;
    use crate::analysis::evidence_reporting::build_evidence_coverage;
    use crate::analysis::structural::{
        ImportKind, ImportResolution, LanguageImportDetails, LanguageRelationshipDetails,
        ParseStatus, PythonImportDetails, RelationshipKind, SourceRange, StructuralAnalysis,
        StructuralId, StructuralImport, StructuralRelationship,
    };
    use crate::analysis::structural_index::StructuralIndex;
    use crate::discovery::{
        StructuralEvidence, StructuralEvidenceAssessment, StructuralEvidenceBasis,
        StructuralEvidenceBasisKind,
    };
    use crate::inspection::{ExcludedPath, RepositoryInventory, TraversalWarning};

    #[test]
    fn plan_overview_keeps_reporter_constraints_separate_and_abstains_without_leads() {
        const MODE: &str = "HECATE_TEST_PLAN_OVERVIEW";
        if let Ok(mode) = std::env::var(MODE) {
            let original = crate::intelligence::plan::tests::discovery();
            let mut issue = original.issues[0].clone();
            issue.title = "Unexpected behavior".into();
            issue.body = if mode == "negative" {
                "Do not modify src/lib.rs.\n\x1b[2J\u{202e}details".into()
            } else {
                "Acceptance criteria TBD.".into()
            };
            let discovery = if mode == "structural" {
                let root =
                    std::env::temp_dir().join(format!("hecate-overview-{}", std::process::id()));
                std::fs::create_dir(&root).unwrap();
                std::fs::write(root.join("worker.py"), "def refresh_cache(): pass\n").unwrap();
                let report = crate::intelligence::plan::tests::discovery_at(&root, "production");
                std::fs::remove_file(root.join("worker.py")).unwrap();
                std::fs::remove_dir(&root).unwrap();
                report
            } else {
                crate::intelligence::plan::tests::discover_issue(
                    &original.analysis.repository.root,
                    issue,
                )
            };
            let review = crate::intelligence::plan::PlanReview::generate(&discovery, 1).unwrap();
            print_plan_review(&review);
            return;
        }
        for mode in ["negative", "empty", "structural"] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "cli::evidence_reporting_tests::plan_overview_keeps_reporter_constraints_separate_and_abstains_without_leads", "--nocapture"])
                .env(MODE, mode)
                .output().unwrap();
            assert!(output.status.success());
            let text = String::from_utf8(output.stdout).unwrap();
            let primary = text
                .split_once("Investigation notes")
                .or_else(|| text.split_once("Issue metadata"))
                .unwrap()
                .0;
            assert!(!primary.contains('\u{202e}') && !primary.contains("\x1b[2J"));
            assert!(primary.contains("If a change is justified"));
            assert!(!primary.contains("Evidence:") && !primary.contains("Discovery relevance"));
            if mode == "structural" {
                assert!(primary.contains("worker.py:1 (refresh_cache)"));
                assert!(
                    !primary.contains("No candidates")
                        && !text.contains("Discovery matches (heuristic)")
                );
                assert!(text.contains("declaration recorded"));
            } else if mode == "negative" {
                assert!(
                    primary
                        .contains("Reporter description (unverified): Do not modify src/lib.rs.")
                );
                assert!(primary.contains(r"\u{202e}details"));
                assert_eq!(primary.matches("modify src/lib.rs").count(), 1);
                assert!(primary.contains("neither cause nor permission to edit"));
            } else {
                assert!(primary.contains("cannot yet establish an implementation boundary"));
                assert!(primary.contains("Relevant code may still exist"));
                assert!(primary.contains("No specific test identified"));
                assert!(
                    !primary.contains("Candidate index") && !text.contains("Investigation notes")
                );
            }
        }
    }

    #[test]
    fn prepared_summary_uses_verified_checkout_values_and_manual_next_steps() {
        const CHILD: &str = "HECATE_TEST_VERIFIED_SUMMARY";
        if std::env::var_os(CHILD).is_some() {
            let mut discovery = crate::intelligence::plan::tests::discovery();
            let (source, result) = workspace::tests::patch_fixture(&mut discovery);
            print_prepared_workspace(
                &discovery.github_repository,
                &result,
                Preparation::Only,
                &result.receipt().unwrap(),
                Err(workspace::ReceiptError::Unavailable),
            );
            for value in [
                format!("Repository: {}", discovery.github_repository.url),
                format!("Workspace: {}", result.path.display()),
                format!("Checkout: {}", result.checkout_path.display()),
                format!("Branch: {}", result.branch),
                format!("Base commit: {}", discovery.github_repository.commit),
                format!("Reviewed plan: {}", result.plan_path.display()),
                result.receipt().unwrap(),
            ] {
                safe_line!("Expected value: {value}");
            }
            drop(result);
            std::fs::remove_dir_all(source).unwrap();
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "cli::evidence_reporting_tests::prepared_summary_uses_verified_checkout_values_and_manual_next_steps", "--nocapture"])
            .env(CHILD, "1")
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        let (summary, expected) = text.split_once("Expected value: ").unwrap();
        for line in expected.split("Expected value: ") {
            assert!(
                summary
                    .lines()
                    .any(|shown| Some(shown) == line.lines().next())
            );
        }
        assert!(summary.contains("Workspace created and verified"));
        assert!(summary.contains("Save this preparation receipt outside the workspace"));
        assert!(summary.contains("storage is unavailable"));
        assert!(summary.contains("Checkout clean at verification"));
        assert!(summary.contains("Preparation ran no tests"));
        assert!(summary.contains("Next: open the checkout"));
    }

    #[test]
    fn plan_and_prepare_show_intelligence_while_contribute_suppresses_full_display() {
        const MODE: &str = "HECATE_TEST_PLAN_DISPLAY_MODE";
        if let Ok(mode) = std::env::var(MODE) {
            let mut discovery = crate::intelligence::plan::tests::discovery();
            discovery
                .analysis
                .repository
                .project_markers
                .push("Cargo.toml".into());
            if mode == "plan" || mode == "binding-failure" {
                if mode == "binding-failure" {
                    discovery.github_repository.commit.clear();
                }
                let review =
                    crate::intelligence::plan::PlanReview::generate(&discovery, 1).unwrap();
                print_plan_review(&review);
                return;
            }
            if mode == "unavailable" {
                discovery.opportunities[0].issue.updated_at.clear();
            }
            let root =
                std::env::temp_dir().join(format!("hecate-review-refusal-{}", std::process::id()));
            assert!(!root.exists());
            let preview =
                workspace::preview_workspace(&discovery.github_repository, 1, &root).unwrap();
            let contribute = mode == "contribute";
            let review = crate::intelligence::plan::PlanReview::generate(&discovery, 1).unwrap();
            let result = prepare_discovered_workspace(
                discovery.github_repository,
                review,
                Some(&root),
                if contribute {
                    Preparation::File
                } else {
                    Preparation::Only
                },
                std::time::Instant::now(),
            )
            .unwrap();
            assert!(result.is_none());
            assert!(!root.exists());
            // Compare the rendered paths with the ordinary preview for this exact fixture.
            println!(
                "Expected workspace: {}",
                contribution_cli::safe_cli_error(&preview.path.display().to_string())
            );
            println!(
                "Expected checkout: {}",
                contribution_cli::safe_cli_error(&preview.checkout_path.display().to_string())
            );
            return;
        }
        let mut displays = Vec::new();
        let mut overviews = Vec::new();
        for mode in [
            "plan",
            "prepare",
            "contribute",
            "unavailable",
            "binding-failure",
        ] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "cli::evidence_reporting_tests::plan_and_prepare_show_intelligence_while_contribute_suppresses_full_display", "--nocapture"])
                .env(MODE, mode)
                .stdin(std::process::Stdio::null())
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let text = String::from_utf8(output.stdout).unwrap();
            assert_eq!(text.contains("Review advisory"), mode != "contribute");
            let guidance = text
                .find("A description is available. Verify the intended behavior and constraints")
                .unwrap();
            assert_eq!(text.matches("Consider: cargo test").count(), 1);
            assert!(text.contains("Root Cargo.toml") && text.contains("were not run"));
            assert!(text.contains("agreed result"));
            assert!(!text.contains("test-like path"));
            assert!(!text.contains("  - Run:"));
            let end = text.find("Consider: cargo test").unwrap();
            let overview = &text[guidance..end];
            let mut previous = 0;
            for label in [
                "Reporter description",
                "Proposed steps",
                "instructions and constraints",
                "Start with the paths",
                "Compare responsibilities",
                "smallest change",
                "Unresolved questions",
                "Tests and validation",
                "regression case",
                "Consider: cargo fmt",
            ] {
                let position = overview
                    .find(label)
                    .unwrap_or_else(|| panic!("missing {label} in {overview}"));
                assert!(previous < position, "{label}");
                assert_eq!(overview.matches(label).count(), 1);
                previous = position;
            }
            assert!(!overview.contains("heuristic discovery match"));
            overviews.push(overview.to_owned());
            if matches!(mode, "prepare" | "unavailable" | "contribute") {
                let preview = text.find("ISOLATED WORKSPACE PREPARATION").unwrap();
                let prompt = text.find("Create this workspace? [y/N]").unwrap();
                assert!(guidance < prompt);
                assert!(text[..prompt].contains("Consider: cargo test"));
                assert!(preview < prompt);
                assert!(text[prompt..].contains("Cancelled. No workspace files were created."));
                assert!(text[preview..prompt].contains("New branch: hecate/issue-1"));
                let details = &text[preview..prompt];
                assert!(details.contains(&format!(
                    "Base revision (analyzed commit): {}",
                    "a".repeat(40)
                )));
                assert!(details.contains("Base branch: main"));
                assert!(
                    details.contains("src/lib.rs") && details.contains("competing declarations")
                );
                assert!(details.contains("never reused") && details.contains("remote unchanged"));
                assert!(!text.contains("Workspace created"));
                if mode == "contribute" {
                    assert!(details.contains("separate full-hash approval"));
                } else {
                    assert!(details.contains("Open questions:"));
                }
                for (label, expected) in [
                    ("Workspace", "Expected workspace: "),
                    ("Git checkout", "Expected checkout: "),
                ] {
                    let path = text
                        .lines()
                        .find_map(|line| line.strip_prefix(expected))
                        .unwrap();
                    assert!(text[preview..prompt].contains(&format!("{label}: {path}")));
                }
                if mode != "contribute" {
                    assert!(text.find("Structural analysis coverage").unwrap() < preview);
                }
            }
            assert_eq!(
                text.contains("Workspace creation still requires your confirmation."),
                mode == "prepare"
            );
            if mode == "contribute" {
                assert!(!text.contains("Plan Intelligence"));
                assert!(!text.contains("Expected outcome"));
            } else {
                let map = text.find("Change justification map").unwrap();
                let notes = text.find("Investigation notes").unwrap();
                assert!(end < notes && notes < map);
                assert!(text[map..].contains("Candidate index 0 — src/lib.rs"));
                assert!(text[map..].contains("Evidence 0:"));
                let intelligence = text.find("Plan Intelligence").unwrap();
                let coverage = text.find("Structural analysis coverage").unwrap();
                assert!(map < intelligence && intelligence < coverage);
                assert!(text.contains("Expected outcome"));
                assert!(text.contains("Reporter description (unverified): Check src/lib.rs"));
                assert!(text.contains(
                    "Verify the latest issue status, discussion, assignment and existing work"
                ));
                if matches!(mode, "plan" | "prepare") {
                    let summary = text.find("Review advisory").unwrap();
                    assert!(map < summary && summary < intelligence);
                    assert!(text[summary..intelligence].contains("Opportunity/F"));
                    assert!(text[summary..intelligence].chars().count() <= 3_000);
                    assert!(
                        text[summary..coverage].trim_end().chars().count() <= PLAN_SECTION_LIMIT
                    );
                }
                if matches!(mode, "unavailable" | "binding-failure") {
                    assert!(text.contains("Review advisory unavailable"));
                    assert!(!text.contains("Review this first"));
                    assert!(text.contains("Review unavailable"));
                }
                displays.push(text);
            }
        }
        assert!(overviews.windows(2).all(|pair| pair[0] == pair[1]));
        // The additive section leaves the preceding generated-plan display intact.
        let prefix = |text: &str| {
            text[text.find("Repository:").unwrap()
                ..text
                    .find("Review advisory")
                    .or_else(|| text.find("Plan Intelligence"))
                    .unwrap()]
                .to_owned()
        };
        assert_eq!(prefix(&displays[0]), prefix(&displays[1]));
        // The unavailable fixture clears only the issue update timestamp.
        assert_eq!(
            prefix(&displays[0]).replace("2026-01-02T00:00:00Z", ""),
            prefix(&displays[2])
        );
        assert_eq!(prefix(&displays[0]), prefix(&displays[3]));
        let detail = |text: &str| {
            text[text.find("Plan Intelligence").unwrap()
                ..text.find("Structural analysis coverage").unwrap()]
                .to_owned()
        };
        assert_eq!(detail(&displays[0]), detail(&displays[1]));
    }

    #[test]
    fn discover_shares_one_evaluation_per_displayed_issue() {
        const CHILD: &str = "HECATE_TEST_DISCOVER_DISPLAY";
        if std::env::var_os(CHILD).is_some() {
            use crate::intelligence::opportunity::EVALUATIONS;
            let mut d = crate::intelligence::plan::tests::discovery();
            d.issues = (1..=11)
                .map(|number| {
                    let mut issue = d.issues[0].clone();
                    issue.number = number;
                    issue.url = format!("{}/issues/{number}", d.github_repository.url);
                    issue.labels = vec![
                        if number % 2 == 0 {
                            "resolved"
                        } else {
                            "duplicate"
                        }
                        .into(),
                    ];
                    issue
                })
                .collect();
            let a = &d.analysis;
            d.opportunities = crate::discovery::discover_opportunities_with_structural(
                &d.issues,
                &a.repository,
                &a.module_index,
                &a.symbols,
                &a.imports,
                &a.architecture,
                &a.structural_index(),
            );
            assert_eq!(d.opportunities.len(), 11);
            let start = EVALUATIONS.get();
            print_discovery(&d);
            assert_eq!(EVALUATIONS.get() - start, 10);
            for op in d.opportunities.iter().take(10) {
                println!("Expected issue {}", op.issue.number);
            }
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cli::evidence_reporting_tests::discover_shares_one_evaluation_per_displayed_issue",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        let mut blocks = text.split("Review advisory").skip(1);
        let mut ranked = text.as_str();
        for (i, number) in text
            .lines()
            .filter_map(|line| line.strip_prefix("Expected issue "))
            .enumerate()
        {
            let header = format!("{}. #{number} ", i + 1);
            ranked = ranked.split_once(&header).unwrap().1;
            let label = if number.parse::<u64>().unwrap() % 2 == 0 {
                "resolved"
            } else {
                "duplicate"
            };
            let (summary, detail) = blocks
                .next()
                .unwrap()
                .split_once("Opportunity intelligence")
                .unwrap();
            assert!(summary.contains(&format!("issue carries label \"{label}\"")));
            assert!(detail.contains(&format!("Observed: issue label {label}")));
        }
        assert_eq!(text.matches("Review advisory").count(), 10);
        assert!(!text.contains("Ranking factors out of 100"));
        assert!(!text.contains("(selected check)"));
        assert!(blocks.next().is_none());
    }

    #[test]
    fn detail_plan_paths_count_escaped_scalars_and_marker() {
        use crate::intelligence::{ContributionSubject, plan};
        let discovery = plan::tests::discovery();
        let subject =
            ContributionSubject::new(&discovery.github_repository, &discovery.issues[0]).unwrap();
        let (mut artifact, _) = plan::PlanInput::generate_with_plan(&discovery, 1).unwrap();
        artifact.locations.truncate(1);
        for (path, expected) in [
            (
                format!("{}.rs", "a".repeat(190)),
                format!("{}…", "a".repeat(179)),
            ),
            (
                format!("{}\u{202e}.rs", "é".repeat(171)),
                format!("{}\\u{{202e}}…", "é".repeat(171)),
            ),
            (
                format!("{}\u{202e}.rs", "b".repeat(172)),
                format!("{}…", "b".repeat(172)),
            ),
            (
                format!("{}.rs", "c".repeat(177)),
                format!("{}.rs", "c".repeat(177)),
            ),
        ] {
            artifact.locations[0].file = path.clone();
            artifact.change_justifications = vec![plan::tests::exact(&path)];
            let report = plan::evaluate(&plan::tests::stored(&artifact, &subject)).unwrap();
            let text = plan_detail_text(Some(&report), PLAN_SECTION_LIMIT);
            assert!(
                text.contains(&format!("Recorded issue reference: {expected}\n")),
                "{text}"
            );
            assert!(text.contains(&format!("recorded reference {expected}.")));
            assert!(expected.chars().count() <= 180);
        }
    }

    fn filename_report(paths: &[String]) -> crate::intelligence::IntelligenceReport {
        let mut discovery = crate::intelligence::plan::tests::discovery();
        let opportunity = &mut discovery.opportunities[0];
        opportunity.structural_evidence = paths
            .iter()
            .map(|path| {
                let mut entry =
                    structural_evidence(StructuralEvidenceBasisKind::FileNameTokenOverlap, "cache");
                entry.file = Some(path.clone());
                entry.declaration_id = None;
                entry.symbol_id = None;
                entry
            })
            .collect();
        crate::intelligence::opportunity::evaluate(
            &discovery.github_repository,
            opportunity,
            &discovery.analysis.repository.inventory,
            &build_evidence_coverage(&discovery.analysis.structural_index()),
        )
        .unwrap()
    }

    #[test]
    fn detail_discover_escapes_subjects_before_layout() {
        let render = |path: &str| opportunity_intelligence_lines(&filename_report(&[path.into()]));
        let short = render("cache.py");
        assert!(short.contains("     Inferred lead: filename token lead for cache.py\n"));
        assert!(
            short.contains("       Evidence: filename token cache overlaps cache.py (python)\n")
        );
        let controls = render("cache\n\r\u{1b}.py");
        assert_eq!(controls, short.replace("cache.py", "cache\\n\\r\\x1b.py"));
        let expanded = render(&format!("cache{}.py", "\u{202e}".repeat(30)));
        for prefix in [
            "     Inferred lead: ",
            "       Evidence: ",
            "     Review suggestion for FilenameLead / ",
        ] {
            let field = expanded
                .lines()
                .find_map(|line| line.strip_prefix(prefix))
                .unwrap();
            let field = field.split(": Check").next().unwrap();
            assert!(field.chars().count() <= 180);
            assert!(field.ends_with("\\u{202e}…"));
        }
    }

    #[test]
    fn detail_discover_omits_whole_multi_citation_suggestions() {
        use crate::intelligence::{IntelligenceReport, Layer, Recommendation};
        let paths: Vec<_> = (0..6)
            .map(|i| format!("cache{i}{}.py", "\u{202e}".repeat(30)))
            .collect();
        let source = filename_report(&paths);
        // Today's producer emits singletons. Exercise the report contract with
        // distinct combinations of its original filename findings and action.
        let recommendations = (0u32..64)
            .filter(|mask| mask.count_ones() >= 4)
            .take(12)
            .map(|mask| Recommendation {
                action: source.recommendations()[0].action,
                findings: source
                    .findings()
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| mask & (1 << i) != 0)
                    .map(|(_, f)| f.id.clone())
                    .collect(),
            })
            .collect();
        let report = IntelligenceReport::new(
            Layer::Opportunity,
            source.evidence()[0].record().subject().clone(),
            source.evidence().to_vec(),
            source.findings().to_vec(),
            recommendations,
            source.limitations().to_vec(),
        )
        .unwrap();
        let text = opportunity_intelligence_lines(&report);
        assert!(text.chars().count() <= 12_000);
        assert!(text.ends_with("omitted at the display limit.\n"));
        let mut lines = text
            .lines()
            .skip_while(|line| !line.contains("Review suggestion"))
            .peekable();
        let mut retained = 0;
        for recommendation in report.recommendations() {
            if !lines.peek().unwrap().contains("Review suggestion") {
                break;
            }
            for id in &recommendation.findings {
                let line = lines.next().unwrap();
                assert!(line.starts_with(&format!(
                    "     Review suggestion for FilenameLead / {}",
                    &id.subject[..6]
                )));
                assert!(line.ends_with(
                    "\\u{202e}…: Check whether the filename match relates to the issue."
                ));
            }
            retained += 1;
        }
        assert!((1..12).contains(&retained));
        assert_eq!(lines.count(), 1);
    }

    #[test]
    fn opportunity_renderer_is_bounded_safe_and_evidence_linked() {
        let analysis = crate::application::analyze_local_repository(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ambiguous_header"),
        )
        .unwrap();
        let index = analysis.structural_index();
        let issue = crate::github::GitHubIssue {
            number: 1,
            title: format!("Inspect {}", "x".repeat(500)),
            body: "include/shared.h\u{1b}[2J".into(),
            labels: vec!["resolved".into()],
            url: String::new(),
            comments: 0,
            created_at: String::new(),
            updated_at: "now".into(),
        };
        let opportunities = crate::discovery::discover_opportunities_with_structural(
            &[issue],
            &analysis.repository,
            &analysis.module_index,
            &analysis.symbols,
            &analysis.imports,
            &analysis.architecture,
            &index,
        );
        let coverage = build_evidence_coverage(&index);
        let repo = crate::github::GitHubRepository {
            id: None,
            owner: "owner".into(),
            name: "repo".into(),
            default_branch: "main".into(),
            commit: "a".repeat(40),
            url: "https://github.com/owner/repo".into(),
        };
        let report = crate::intelligence::opportunity::evaluate(
            &repo,
            &opportunities[0],
            &analysis.repository.inventory,
            &coverage,
        )
        .unwrap();
        let rendered = opportunity_intelligence_lines(&report);
        let summary = advisory::discover(Ok(&report));
        assert!(summary.contains("Review this first"));
        assert!(summary.contains("Verify the reported fix"));
        assert!(summary.contains("issue carries label \"resolved\""));
        assert!(!summary.contains("Check how the project uses this file"));
        assert!(rendered.contains("Observed: issue label"));
        assert!(rendered.contains("Inferred lead"));
        assert!(rendered.contains("multiple or ambiguous candidates were retained"));
        assert!(rendered.contains("Check how the project uses this file"));
        assert!(!rendered.contains("\u{1b}[2J"));
        assert!(rendered.contains("reported fix"));
        assert!(rendered.chars().count() <= 12_000);
        for recommendation in report.recommendations() {
            for id in &recommendation.findings {
                let finding = report
                    .findings()
                    .iter()
                    .find(|finding| &finding.id == id)
                    .unwrap();
                assert!(!finding.evidence.is_empty());
                assert!(
                    finding
                        .evidence
                        .iter()
                        .all(|evidence| report.evidence().contains(evidence))
                );
            }
        }
    }

    #[test]
    fn opportunity_recommendations_require_displayed_findings_and_evidence() {
        use crate::intelligence::{
            Claim, ClaimSupport, ContributionFinding, ContributionSubject, EvidenceRecord, Impact,
            IntelligenceReport, Layer, Observation, Recommendation, ReviewAction,
        };

        let repo = crate::github::GitHubRepository {
            id: None,
            owner: "owner".into(),
            name: "repo".into(),
            default_branch: "main".into(),
            commit: "a".repeat(40),
            url: "https://github.com/owner/repo".into(),
        };
        let issue = crate::github::GitHubIssue {
            number: 1,
            title: "Renderer references".into(),
            body: String::new(),
            labels: vec![],
            url: String::new(),
            comments: 0,
            created_at: String::new(),
            updated_at: "now".into(),
        };
        let subject = ContributionSubject::new(&repo, &issue).unwrap();
        let mut evidence = Vec::new();
        let mut findings = Vec::new();
        for index in 0..8 {
            let name = format!("visible-{index:02}");
            let record = EvidenceRecord::identify(
                &subject,
                Observation::IssueNamesIdentifier {
                    identifier: name.clone(),
                },
            )
            .unwrap();
            let id = crate::intelligence::FindingId {
                claim: Claim::IdentifierNamed,
                subject: name,
            };
            evidence.push(record.clone());
            findings.push(ContributionFinding {
                id,
                support: ClaimSupport::DirectObservation,
                impact: Impact::Unassessed,
                uncertainties: vec![],
                evidence: vec![record],
            });
        }
        let recommendations = vec![
            Recommendation {
                action: ReviewAction::VerifyCanonicalIssue,
                findings: vec![findings[0].id.clone()],
            },
            Recommendation {
                action: ReviewAction::CheckLanguageUsage,
                findings: vec![findings[5].id.clone()],
            },
            Recommendation {
                action: ReviewAction::VerifyReportedFix,
                findings: vec![findings[7].id.clone()],
            },
            Recommendation {
                action: ReviewAction::InspectReferencedLocation,
                findings: vec![findings[1].id.clone(), findings[7].id.clone()],
            },
        ];
        let report = IntelligenceReport::new(
            Layer::Opportunity,
            subject,
            evidence,
            findings,
            recommendations,
            vec![],
        )
        .unwrap();

        let rendered = opportunity_intelligence_lines(&report);
        assert!(rendered.contains("2 additional finding(s) omitted from display."));
        assert!(rendered.contains("Review suggestion for IdentifierNamed / visible-00"));
        assert!(rendered.contains("Review suggestion for IdentifierNamed / visible-05"));
        assert!(!rendered.contains("Review suggestion for IdentifierNamed / visible-07"));
        assert!(rendered.contains(
            "2 review suggestion(s) omitted because one or more supporting findings and evidence were omitted from display."
        ));
        assert!(rendered.contains("Evidence: issue text names visible-00"));
        assert!(rendered.contains("Evidence: issue text names visible-05"));
        assert!(!rendered.contains("Evidence: issue text names visible-07"));
        // The detail fixture deliberately combines unsupported claims and actions.
        assert!(advisory::discover(Ok(&report)).contains("Decision unavailable"));
    }

    #[test]
    fn empty_opportunity_report_is_neutral_and_top_ten_selection_is_fixed() {
        assert_eq!(
            (1..=12)
                .take(DISPLAYED_OPPORTUNITY_LIMIT)
                .collect::<Vec<_>>(),
            (1..=10).collect::<Vec<_>>()
        );
        let repo = crate::github::GitHubRepository {
            id: None,
            owner: "o".into(),
            name: "r".into(),
            default_branch: "main".into(),
            commit: "a".into(),
            url: "https://github.com/o/r".into(),
        };
        let issue = crate::github::GitHubIssue {
            number: 1,
            title: String::new(),
            body: String::new(),
            labels: vec![],
            url: String::new(),
            comments: 0,
            created_at: String::new(),
            updated_at: "now".into(),
        };
        let subject = crate::intelligence::ContributionSubject::new(&repo, &issue).unwrap();
        let report = crate::intelligence::IntelligenceReport::new(
            crate::intelligence::Layer::Opportunity,
            subject,
            vec![],
            vec![],
            vec![],
            vec![crate::intelligence::Uncertainty::Evidence(
                crate::analysis::evidence_reporting::EvidenceUncertainty::NoSupportingEvidence,
            )],
        )
        .unwrap();
        let rendered = opportunity_intelligence_lines(&report);
        assert!(rendered.contains("No additional findings"));
        assert!(rendered.contains("missing evidence is neutral"));
        assert!(advisory::discover(Ok(&report)).contains("Insufficient evidence"));
        assert_eq!(
            advisory::discover(Err("private\u{1b}[2J")),
            "   Review advisory — Required assessment unavailable."
        );
    }

    fn structural_evidence(
        basis_kind: StructuralEvidenceBasisKind,
        detail: &str,
    ) -> StructuralEvidence {
        StructuralEvidence {
            language: Some(LanguageId::Python),
            file: Some("src/cache.py".into()),
            declaration_id: Some(StructuralId("decl:refresh_cache".into())),
            symbol_id: None,
            source_range: SourceRange::from_lines(4, 9),
            parse_status: Some(ParseStatus::Complete),
            basis: vec![StructuralEvidenceBasis {
                kind: basis_kind,
                detail: detail.into(),
            }],
            assessment: StructuralEvidenceAssessment::CompleteParse,
            ambiguous_candidates: Vec::new(),
            explicit_import: None,
            explicit_relationship: None,
        }
    }

    #[test]
    fn discovery_and_plan_use_the_same_exact_and_heuristic_evidence_terms() {
        let exact_lines = structural_discovery_evidence_lines(&structural_evidence(
            StructuralEvidenceBasisKind::ExactPathReference,
            "src/cache.py",
        ))
        .join("\n");
        let plan_exact = change_evidence_label(&planning::ChangeEvidence::IssueReference {
            reference: planning::IssueReferenceKind::ExactPath,
            detail: "src/cache.py".into(),
        });
        for rendered in [&exact_lines, &plan_exact] {
            assert!(rendered.contains("exact issue path reference"));
            assert!(rendered.contains("exact text reference; relevance unverified"));
        }
        assert!(exact_lines.contains("structural declaration"));
        assert!(exact_lines.contains("lines 4–9"));

        let identifier_lines = structural_discovery_evidence_lines(&structural_evidence(
            StructuralEvidenceBasisKind::ExactIdentifierReference,
            "refresh_cache",
        ))
        .join("\n");
        let plan_identifier = change_evidence_label(&planning::ChangeEvidence::IssueReference {
            reference: planning::IssueReferenceKind::ExactIdentifier,
            detail: "refresh_cache".into(),
        });
        for rendered in [&identifier_lines, &plan_identifier] {
            assert!(rendered.contains("exact issue identifier reference"));
            assert!(rendered.contains("issue text names an identifier"));
            assert!(rendered.contains("exact text reference; relevance unverified"));
        }

        let heuristic_lines = structural_discovery_evidence_lines(&structural_evidence(
            StructuralEvidenceBasisKind::FileNameTokenOverlap,
            "cache",
        ))
        .join("\n");
        let plan_heuristic = change_evidence_label(&planning::ChangeEvidence::FilenameHeuristic {
            detail: "cache".into(),
        });
        for rendered in [&heuristic_lines, &plan_heuristic] {
            assert!(rendered.contains("heuristic lead; relevance unverified"));
            assert!(rendered.contains("filename-token overlap"));
        }

        let rust_gap = change_evidence_label(&planning::ChangeEvidence::RustTestGapSignal {
            symbol: "refresh_cache".into(),
            line: 4,
            explanation: "no test-gap relation was recorded".into(),
        });
        let filename_test = change_evidence_label(&planning::ChangeEvidence::TestPathHeuristic {
            test_path: "tests/cache_test.rs".into(),
            related_source_path: "src/cache.rs".into(),
        });
        assert!(rust_gap.contains("Rust test-gap signal"));
        assert!(rust_gap.contains("recorded repository context; issue link unverified"));
        assert!(filename_test.contains("filename-based test-path heuristic"));
        assert!(filename_test.contains("heuristic lead; relevance unverified"));
        assert!(!filename_test.contains("Rust test-gap signal"));
    }

    #[test]
    fn relationship_reporting_preserves_ambiguous_and_unresolved_states() {
        let mut evidence = structural_evidence(
            StructuralEvidenceBasisKind::ExplicitRelationship,
            "module dependency",
        );
        evidence.assessment = StructuralEvidenceAssessment::Ambiguous;
        evidence.ambiguous_candidates = vec![
            StructuralId("module:a".into()),
            StructuralId("module:b".into()),
        ];
        evidence.explicit_relationship = Some(StructuralRelationship {
            source: StructuralId("module:root".into()),
            target: None,
            target_candidates: evidence.ambiguous_candidates.clone(),
            target_path: None,
            kind: RelationshipKind::ModuleDependency,
            details: LanguageRelationshipDetails::PythonImport,
        });
        let rendered = structural_discovery_evidence_lines(&evidence).join("\n");
        assert!(rendered.contains("explicit relationship record"));
        assert!(rendered.contains("target state ambiguous; candidate targets retained"));
        assert!(rendered.contains("candidate IDs [module:a, module:b]"));
        assert!(rendered.contains("Ambiguous candidates: [module:a, module:b]"));
        assert!(rendered.contains("assessment ambiguous candidate set"));

        evidence.ambiguous_candidates.clear();
        evidence.explicit_relationship = Some(StructuralRelationship {
            source: StructuralId("module:root".into()),
            target: None,
            target_candidates: Vec::new(),
            target_path: None,
            kind: RelationshipKind::ModuleDependency,
            details: LanguageRelationshipDetails::PythonImport,
        });
        let unresolved = structural_discovery_evidence_lines(&evidence).join("\n");
        assert!(unresolved.contains("target state unresolved; no target recorded"));

        evidence.basis = vec![StructuralEvidenceBasis {
            kind: StructuralEvidenceBasisKind::ExplicitImport,
            detail: "pkg.cache".into(),
        }];
        evidence.explicit_relationship = None;
        evidence.explicit_import = Some(StructuralImport {
            id: StructuralId("import:cache".into()),
            file: "src/cache.py".into(),
            language: LanguageId::Python,
            spelling: "pkg.cache".into(),
            kind: ImportKind::Import,
            range: SourceRange::from_lines(1, 1).unwrap(),
            parent_scope: None,
            resolution: ImportResolution::Ambiguous,
            target_file: None,
            target_symbol: None,
            details: LanguageImportDetails::Python(PythonImportDetails::default()),
        });
        let ambiguous_import = structural_discovery_evidence_lines(&evidence).join("\n");
        assert!(ambiguous_import.contains("explicit import record"));
        assert!(ambiguous_import.contains("resolution Ambiguous"));
    }

    #[test]
    fn coverage_rendering_is_bounded_and_missing_evidence_stays_neutral() {
        let inventory = RepositoryInventory {
            excluded_paths: (0..8)
                .map(|index| ExcludedPath {
                    path: format!("vendor/{index}"),
                    is_directory: false,
                    reason: crate::inspection::ExclusionReason::DependencyVendor,
                })
                .collect(),
            traversal_warnings: (0..8)
                .map(|index| TraversalWarning {
                    path: format!("limited/{index}"),
                    limit: crate::inspection::TraversalLimit::TotalEntries,
                })
                .collect(),
            ..RepositoryInventory::default()
        };
        let structural = StructuralAnalysis::default();
        let index = StructuralIndex::with_inventory(&structural, &inventory);
        let summary = build_evidence_coverage(&index);
        let lines = coverage_text(&summary, true);
        let rendered = lines.join("\n");
        assert!(rendered.contains("repository intelligence"));
        assert!(rendered.contains("parse complete"));
        assert!(rendered.contains("4 additional unattributed exclusion(s) omitted"));
        assert!(rendered.contains("4 additional traversal warning(s) omitted"));
        assert!(!rendered.contains("coverage percentage"));
        assert!(lines.len() < 40);

        let no_evidence = change_justification_lines(&[], false).join("\n");
        assert!(no_evidence.contains("this is unknown, not evidence against a fix"));
    }
}

fn prepare_workspace(
    repository_input: &str,
    issue_number: u64,
    workspace_root: Option<&Path>,
) -> Result<dispatch::Outcome, String> {
    standalone_prepare(
        std::io::stdin().is_terminal(),
        std::io::stdout().is_terminal(),
        || {
            prepare_workspace_with_proposal(
                repository_input,
                issue_number,
                workspace_root,
                Preparation::Only,
            )
        },
    )
}

fn standalone_prepare<T>(
    stdin_terminal: bool,
    stdout_terminal: bool,
    prepare: impl FnOnce() -> Result<Option<T>, String>,
) -> Result<dispatch::Outcome, String> {
    if !stdin_terminal || !stdout_terminal {
        return Err("The prepare workflow requires interactive stdin and stdout terminals; no workspace was created".into());
    }
    match prepare()? {
        Some(_) => Ok(dispatch::Outcome::Completed),
        None => Ok(dispatch::Outcome::Cancelled),
    }
}

struct PreparedContribution {
    repository_id: Option<u64>,
    receipt: String,
    checked_at: Option<std::time::Instant>,
    resumed: bool,
    plan: planning::ContributionPlan,
    workspace: workspace::WorkspaceResult,
}

fn prepare_workspace_with_proposal(
    repository_input: &str,
    issue_number: u64,
    workspace_root: Option<&Path>,
    mode: Preparation,
) -> Result<Option<PreparedContribution>, String> {
    terminal::presentation::information(
        "Checking issue activity and looking for code connected to the report...",
    );
    let checked_at = std::time::Instant::now();
    let (discovery, review, activity) =
        application::guided_issue(repository_input, issue_number, None)
            .map_err(guided::before_preparation)?;
    let decision = crate::intelligence::readiness::decide(&review, &discovery.issues[0], &activity);
    println!("{}", guided::summary(&review, &activity, &decision));
    if decision.stop.is_some() {
        return Err("Preparation stopped. No workspace was created or patch requested. Use Start to inspect the evidence.".into());
    }
    prepare_discovered_workspace(
        discovery.github_repository,
        review,
        workspace_root,
        mode,
        checked_at,
    )
}

fn prepare_discovered_workspace(
    repository: github::GitHubRepository,
    review: crate::intelligence::plan::PlanReview,
    workspace_root: Option<&Path>,
    mode: Preparation,
    checked_at: std::time::Instant,
) -> Result<Option<PreparedContribution>, String> {
    let (plan, patch_input) = if mode == Preparation::Only {
        print_review_with_summary(&review, advisory::prepare(&review));
        (review.into_plan(), None)
    } else {
        review.into_patch_input()
    };
    let result = prepare_reviewed_workspace(&repository, &plan, patch_input, workspace_root, mode)?;
    Ok(result.map(|(workspace, receipt)| PreparedContribution {
        repository_id: repository.id,
        receipt,
        plan,
        workspace,
        resumed: false,
        checked_at: Some(checked_at),
    }))
}

#[derive(Clone, Copy, PartialEq)]
enum Preparation {
    Only,
    File,
    Generate,
    Guided,
}

fn prepare_reviewed_workspace(
    repository: &github::GitHubRepository,
    plan: &planning::ContributionPlan,
    patch_input: Option<crate::intelligence::plan::PlanInput>,
    workspace_root: Option<&Path>,
    mode: Preparation,
) -> Result<Option<(workspace::WorkspaceResult, String)>, String> {
    let applying_proposal = mode != Preparation::Only;
    let issue_number = plan.issue_number;
    let root = workspace_root
        .map(Path::to_owned)
        .unwrap_or_else(workspace::default_workspace_root);
    let root = std::path::absolute(root).map_err(|_| "Check the workspace root path.")?;
    let preview = workspace::preview_workspace(repository, issue_number, &root)?;
    terminal::presentation::section_title("HECATE — ISOLATED WORKSPACE PREPARATION");
    safe_line!(
        "Repository: {}",
        contribution_cli::safe_cli_error(&repository.url)
    );
    safe_line!(
        "Issue: #{} {}",
        plan.issue_number,
        contribution_cli::safe_cli_error(&plan.issue_title)
    );
    if matches!(mode, Preparation::File | Preparation::Generate) {
        print_plan_overview(plan);
        safe_line!(
            "For a separate detailed review, use hecate plan. Issue or repository data may have changed."
        );
    } else if mode == Preparation::Only {
        safe_line!("Reviewed plan: {}", plan.expected_outcome);
        if let Some(scope) = plan.steps.get(1) {
            safe_line!("Investigation: {scope}");
        }
        for risk in &plan.risks_and_assumptions {
            safe_line!("  - {risk}");
        }
        if !plan.unresolved_questions.is_empty() {
            safe_line!("Open questions:");
        }
        for question in &plan.unresolved_questions {
            safe_line!("  - {question}");
        }
    }
    safe_line!("Base revision (analyzed commit): {}", repository.commit);
    safe_line!(
        "Base branch: {}",
        contribution_cli::safe_cli_error(&repository.default_branch)
    );
    safe_line!(
        "New branch: {}",
        contribution_cli::safe_cli_error(&preview.branch)
    );
    safe_line!(
        "Workspace: {}",
        contribution_cli::safe_cli_error(&preview.path.display().to_string())
    );
    safe_line!(
        "Git checkout: {}",
        contribution_cli::safe_cli_error(&preview.checkout_path.display().to_string())
    );
    safe_line!(
        "Plan metadata: .hecate/plan-v1.json (version {})",
        workspace::PLAN_SCHEMA_VERSION
    );
    safe_line!(
        "After confirmation, Git checks for a branch conflict and clones the base branch. It creates a local branch at the selected revision and leaves the remote unchanged. Existing workspaces and contribution branches are never reused."
    );
    safe_line!(
        "HECATE creates missing parent directories and writes the plan and manifest under .hecate. Only the new clone switches branches. A destination inside another checkout may appear as untracked files there."
    );
    if mode == Preparation::Guided {
        safe_line!(
            "Creating this copy does not send data to a model or edit source files. You decide separately whether to request a proposal and whether to apply it. HECATE will not run tests, commit, push or open a pull request."
        );
    } else if mode == Preparation::Generate {
        safe_line!(
            "HECATE will send the contribution plan and read-only repository excerpts to the configured model provider to generate an untrusted proposal. HECATE will validate it, show the complete diff, and require separate full-hash approval before applying it. It will not run tests, commit, push, or create a pull request."
        );
    } else if applying_proposal {
        safe_line!(
            "HECATE will validate the supplied proposal, show its complete diff, and require separate full-hash approval before applying it. It will not run tests, commit, push, or create a pull request."
        );
    } else {
        safe_line!(
            "Preparation does not edit source files, run tests, commit, push or create a pull request."
        );
    }
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    #[cfg(windows)]
    safe_line!("After preparation, HECATE will try to save a local receipt for future resume.");
    let result = contribution_cli::confirm_and_create_workspace(&mut input, &mut output, || {
        terminal::presentation::information(
            "Preparing the clone and verifying its branch, revision and files...",
        );
        workspace::prepare_approved(repository, issue_number, plan, patch_input, &root)
            .map_err(|reason| format!("Preparation stopped. {reason} No patch was applied. Keep any files left behind. Check Git access and folder permissions. If setup was incomplete, prepare a new copy in a different root."))
    })?;
    let Some(result) = result else {
        return Ok(None);
    };
    print_prepared_workspace(
        repository,
        &result.workspace,
        mode,
        &result.receipt,
        result.retention,
    );
    Ok(Some((result.workspace, result.receipt)))
}

fn print_prepared_workspace(
    repository: &github::GitHubRepository,
    result: &workspace::WorkspaceResult,
    mode: Preparation,
    receipt: &str,
    retention: Result<(), workspace::ReceiptError>,
) {
    terminal::presentation::success("Workspace created and verified.");
    if mode != Preparation::Guided {
        safe_line!("Repository: {}", repository.url);
        safe_line!("Workspace: {}", result.path.display());
        safe_line!(
            "Branch: {}",
            contribution_cli::safe_cli_error(&result.branch)
        );
        safe_line!(
            "Checkout: {}",
            contribution_cli::safe_cli_error(&result.checkout_path.display().to_string())
        );
        safe_line!(
            "Workspace metadata: {}",
            contribution_cli::safe_cli_error(&result.path.join(".hecate").display().to_string())
        );
        safe_line!(
            "Base commit: {}",
            contribution_cli::safe_cli_error(&result.commit)
        );
        safe_line!(
            "Git status: {}",
            contribution_cli::safe_cli_error(&result.git_status)
        );
        safe_line!(
            "Checkout clean at verification. Preparation made no source edits. Git reported no tracked changes or untracked files. Preparation ran no tests."
        );
    } else {
        safe_line!("Workspace: {}", result.path.display());
        safe_line!("Your files are in {}", result.checkout_path.display());
        safe_line!("Git found no local changes. HECATE made no source edits and ran no tests.");
    }
    match retention {
        Ok(()) => terminal::presentation::information(
            "A receipt was saved locally for resume. Keep a separate backup.",
        ),
        Err(error) => terminal::presentation::warning(&format!(
            "{} Automatic recovery is not assured. You can continue now, but must keep this receipt for manual resume.",
            recovery::storage_reason(error)
        )),
    }
    println!("Save this preparation receipt outside the workspace for later use:\n{receipt}");
    safe_line!(
        "To continue while clean, use hecate resume <issue-workspace> with the workspace path above."
    );
    if mode == Preparation::Guided {
        safe_line!(
            "You can stop here or choose a proposal source. You will see the changes before deciding."
        );
    } else if mode != Preparation::Only {
        safe_line!(
            "Next: review the proposal and diff. Applying changes requires separate approval."
        );
    } else {
        safe_line!("Reviewed plan: {}", result.plan_path.display());
        safe_line!(
            "Next: open the checkout, reproduce the behavior and confirm scope before editing. Review and run appropriate checks yourself."
        );
    }
}

fn provider_configuration() -> Result<agent::OpenAiCompatibleConfig, String> {
    let config = agent::OpenAiCompatibleConfig::from_env().map_err(|e| {
        format!("To generate a proposal, set HECATE_API_KEY, HECATE_BASE_URL and HECATE_MODEL in your terminal. {}. Check the settings or choose a proposal file.",e.message)
    })?;
    safe_line!(
        "OpenAI-compatible endpoint: {}. Network access is required. Reachability is unknown until the request.",
        config.endpoint_host()
    );
    safe_line!(
        "Generation shares the plan, tool definitions and requested repository excerpts with this provider."
    );
    Ok(config)
}

fn prompt_line(label: &str) -> Result<String, String> {
    Ok(prompt_response(label)?.trim().to_owned())
}

fn prompt_response(label: &str) -> Result<String, String> {
    use std::io::Write;
    print!("{label} (blank cancels): ");
    std::io::stdout()
        .flush()
        .map_err(|_| "Cannot display prompt")?;
    let bytes = contribution_cli::read_bounded_line(&mut std::io::stdin().lock(), 8192)?;
    String::from_utf8(bytes).map_err(|_| "Use UTF-8 text".into())
}

fn resume(path: &Path, root: Option<&Path>) -> Result<(), String> {
    let root = root
        .map(Path::to_owned)
        .unwrap_or_else(workspace::default_workspace_root);
    resume_checked(path, &root, None, false)
}

fn resume_checked(
    path: &Path,
    root: &Path,
    expected: Option<(
        &planning::ContributionPlan,
        &github::GitHubRepository,
        std::time::Instant,
    )>,
    detailed: bool,
) -> Result<(), String> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err("Resume requires interactive input and output terminals".into());
    }
    let Some(mut prepared) =
        recovery::recover(path, workspace::retained_receipt(root, path), || {
            prompt_line("Preparation receipt")
        })?
    else {
        terminal::presentation::information("Resume cancelled. No patch was applied.");
        return Ok(());
    };
    if expected.is_some_and(|(current, repo, _)| {
        !guided::same_scope(&prepared.plan, current) || prepared.workspace.commit != repo.commit
    }) {
        return Err("The saved plan or revision differs from the one just checked. No patch was applied. Keep this workspace and choose a different HECATE_WORKSPACE_DIR for the current issue.".into());
    }
    prepared.repository_id = expected.and_then(|(_, repo, _)| repo.id);
    prepared.checked_at = expected.map(|(_, _, at)| at);
    let plan = &prepared.plan;
    let ws = &prepared.workspace;
    terminal::presentation::section_title("Workspace verified");
    safe_line!(
        "{} • #{} {}",
        plan.repository_url,
        plan.issue_number,
        plan.issue_title
    );
    safe_line!("Workspace: {}", ws.path.display());
    safe_line!("Branch: {} • Base: {}", ws.branch, ws.commit);
    safe_line!(
        "Receipt, workspace identity, branch and base commit verified. Git reports a clean checkout. You can inspect it offline. Previous approvals do not carry over. Generation and patch approval require a current GitHub check and your separate decisions."
    );
    if detailed {
        print_plan_overview(plan);
        for note in plan.steps.iter().skip(planning::PLAN_ACTION_COUNT) {
            safe_line!("  {note}");
        }
    }
    safe_line!("Full reviewed plan: {}", ws.plan_path.display());
    safe_line!("Check reporter constraints before approving.");
    proposal_menu(&prepared, detailed)
}

fn show_scope(plan: &planning::ContributionPlan) {
    terminal::presentation::information(
        "The investigation identified these possible targets. Only recorded paths can be edited. Every change still needs validation and approval.",
    );
    for path in contribution_cli::plan_paths(plan) {
        safe_line!("  - {path}");
    }
    terminal::presentation::information(
        "A new test source file in an existing tests/ or test/ folder or beside a planned file needs separate permission for this proposal. Other unlisted paths are rejected.",
    );
}

fn proposal_menu(prepared: &PreparedContribution, mut detailed: bool) -> Result<(), String> {
    let ws = &prepared.workspace;
    let can_propose = guided::has_path(&prepared.plan);
    if can_propose {
        show_scope(&prepared.plan);
    }
    terminal::presentation::section_title("Choose how to propose changes");
    safe_line!(
        "Generate asks a model to suggest edits. You can also inspect files, supply a saved proposal or stop and resume later."
    );
    loop {
        match terminal::menu::choose(
            "Contribution",
            &[
                "Inspect a source file",
                "Use a proposal JSON file",
                "Generate with the configured provider",
                "Stop and keep this workspace",
                "Show technical details for the saved plan and patch",
            ],
            if can_propose && !prepared.resumed {
                2
            } else {
                0
            },
        )? {
            Some(4) => {
                detailed = true;
                print_plan_overview(&prepared.plan);
                for note in prepared.plan.steps.iter().skip(planning::PLAN_ACTION_COUNT) {
                    safe_line!("  {note}");
                }
            }
            Some(1 | 2) if !can_propose => {
                terminal::presentation::warning(
                    "The plan lists no files for a proposal. Nothing was sent or applied. Inspect files or ask for a more specific report.",
                );
            }
            Some(0) => {
                let file = prompt_line("Repository-relative text file")?;
                if file.is_empty() {
                    continue;
                }
                let validator =
                    agent::patch_validation::PatchValidator::new(ws, &prepared.context())
                        .map_err(|e| e.to_string())?;
                match validator.inspect_source(&file) {
                    Ok(text) => {
                        let text = agent::repository_tools::redact_sensitive_text(&text);
                        for (i, line) in text.lines().take(100).enumerate() {
                            let excerpt: String = line.chars().take(240).collect();
                            println!(
                                "{:4}  {}{}",
                                i + 1,
                                terminal::escape::single_line(&excerpt),
                                if excerpt.len() < line.len() {
                                    "…"
                                } else {
                                    ""
                                }
                            );
                        }
                        if text.lines().nth(100).is_some() {
                            safe_line!(
                                "First 100 lines shown. Open the checkout for the remainder."
                            );
                        }
                    }
                    Err(e) => safe_line!("Cannot inspect file: {e}"),
                }
            }
            Some(1) => {
                let file =
                    prompt_line("Regular proposal JSON file, not a release or workspace folder")?;
                if file.is_empty() {
                    continue;
                }
                match contribution_cli::load_proposal(Path::new(&file)) {
                    Ok(proposal) => {
                        return finish_contribution(prepared, Some(proposal), None, detailed);
                    }
                    Err(e) => terminal::presentation::warning(&format!(
                        "Could not use this proposal. No patch was applied. Check the file or choose Generate. {e}"
                    )),
                }
            }
            Some(2) => {
                let config = match provider_configuration() {
                    Ok(config) => config,
                    Err(e) => {
                        terminal::presentation::warning(&format!(
                            "Generation is unavailable. Nothing was sent or applied. {e} See docs/PROVIDERS.md, then resume with the saved receipt."
                        ));
                        continue;
                    }
                };
                if prompt_line("Only use a provider you trust. Type generate to send this context")?
                    == "generate"
                {
                    return finish_contribution(prepared, None, Some(config), detailed);
                }
                terminal::presentation::information(
                    "Generation cancelled. Nothing was sent or applied.",
                );
            }
            _ => {
                terminal::presentation::information(
                    "Stopped. No patch was applied. Keep your receipt to resume while the copy is clean.",
                );
                return Ok(());
            }
        }
    }
}

fn contribute(
    repository_input: &str,
    issue_number: u64,
    proposal_path: Option<&Path>,
    generate: bool,
    workspace_root: Option<&Path>,
) -> Result<(), String> {
    use std::io::IsTerminal;

    github::GitHubClient::parse_repository(repository_input)?;
    if issue_number == 0 {
        return Err("Issue number must be greater than zero".into());
    }
    let proposal = proposal_path
        .map(contribution_cli::load_proposal)
        .transpose()?;
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(
            "The contribute workflow requires interactive stdin and stdout terminals; no workspace was created".into(),
        );
    }
    let provider_config = if generate {
        Some(provider_configuration()?)
    } else {
        None
    };

    let Some(prepared) = prepare_workspace_with_proposal(
        repository_input,
        issue_number,
        workspace_root,
        if generate {
            Preparation::Generate
        } else {
            Preparation::File
        },
    )?
    else {
        return Ok(());
    };
    show_scope(&prepared.plan);
    finish_contribution(&prepared, proposal, provider_config, true)
}

impl PreparedContribution {
    fn context(&self) -> agent::session::ContributionContext {
        let issue_number = self.plan.issue_number;
        agent::session::ContributionContext {
            repository_url: self.plan.repository_url.clone(),
            issue_number,
            issue_title: self.plan.issue_title.clone(),
            plan: agent::session::ContributionPlanReference {
                artifact_id: ".hecate/plan-v1.json".into(),
                repository_url: self.plan.repository_url.clone(),
                issue_number,
                schema_version: workspace::PLAN_SCHEMA_VERSION,
                review_status: agent::session::PlanReviewStatus::Approved,
            },
        }
    }
}

fn generation_advice(error: &agent::proposal_generation::ProposalGenerationError) -> &'static str {
    use agent::proposal_generation::ProposalGenerationError::*;
    match error {
        Runtime(agent::RuntimeError::Provider(provider)) => match provider.kind {
            agent::ProviderErrorKind::Authentication => {
                "Check your provider API key and model access."
            }
            agent::ProviderErrorKind::RateLimited => {
                "Your provider is limiting requests. Wait before retrying."
            }
            agent::ProviderErrorKind::Timeout | agent::ProviderErrorKind::Unavailable => {
                "Check your connection and the provider address, then retry."
            }
            _ => "Check your provider settings or use a proposal file.",
        },
        InvalidWorkspace(_) => "Keep your local work and check the workspace and saved plan.",
        NoActionableProposal | EmptyProposal => {
            "The model offered no usable edit. Review the evidence and clarify the expected behavior before retrying."
        }
        _ => {
            "The model could not provide a usable change. Review the plan and try a smaller proposal file."
        }
    }
}

fn finish_contribution(
    prepared: &PreparedContribution,
    proposal: Option<agent::patch::PatchProposal>,
    provider_config: Option<agent::OpenAiCompatibleConfig>,
    detailed: bool,
) -> Result<(), String> {
    let receipt = prepared.receipt.as_str();
    prepared.workspace.check_clean(receipt)
        .and_then(|_| prepared.workspace.check_plan(&prepared.plan))
        .map_err(|e| {
            format!("Workspace verification failed. No patch was applied. Preserve your files and check the branch and saved plan. {e}")
        })?;
    let context = prepared.context();
    let session_id = contribution_cli::new_cli_session_id()?;
    let mut checked = prepared.checked_at;
    let mut current = || {
        guided::ensure_fresh(&mut checked, || {
            guided::refresh(prepared, detailed)?;
            // The network round trip may itself have outlasted the workspace checks.
            prepared
                .workspace
                .check_clean(receipt)
                .and_then(|_| prepared.workspace.check_plan(&prepared.plan))
                .map_err(|error| format!("Workspace check failed. No patch was applied. {error}"))
        })
    };
    let proposal = if let Some(proposal) = proposal {
        proposal
    } else {
        let config = provider_config.ok_or_else(|| "A proposal source is required".to_string())?;
        current()?;
        let provider = agent::OpenAiCompatibleProvider::new(config).map_err(|error| {
            format!(
                "No patch was applied. Check docs/PROVIDERS.md and resume with your receipt. Could not initialize configured model provider: {}",
                error.message
            )
        })?;
        terminal::presentation::warning(
            "Generating an untrusted patch proposal with the configured model...",
        );
        let generated = agent::proposal_generation::generate_patch_proposal(
            provider,
            &prepared.workspace,
            &context,
            &prepared.plan,
            &session_id,
            agent::ExecutionLimits::default(),
            &agent::CancellationToken::default(),
        )
        .map_err(|error| {
            format!(
                "Generation stopped. No patch was applied. {} Use hecate resume with your receipt and this workspace: {}. {error}",
                generation_advice(&error),
                contribution_cli::safe_cli_error(&prepared.workspace.path.display().to_string())
            )
        })?;
        safe_line!(
            "Proposal generated after {} model iteration(s) and {} read-only tool call(s).",
            generated.summary.model_iterations,
            generated.summary.tool_calls
        );
        generated.proposal
    };
    terminal::presentation::section_title("Check the proposed changes");
    contribution_cli::review_contribution(
        &prepared.workspace,
        &prepared.plan,
        &context,
        &proposal,
        &session_id,
        receipt,
        detailed,
        prompt_response,
        current,
        agent::patch_approval::approve_interactively,
    )
    .map_err(|error| review_failure(&error, &prepared.workspace.path))?;
    print_validation(&prepared.plan);
    Ok(())
}

pub(crate) fn review_failure(error: &str, path: &Path) -> String {
    format!(
        "{}. Inspect the workspace before retrying. Resume only if clean, using your receipt and this folder: {}",
        error.trim_end_matches('.'),
        path.display()
    )
}

fn print_plan_review(review: &crate::intelligence::plan::PlanReview) {
    print_review_with_summary(review, advisory::plan(review));
}

fn print_review_with_summary(review: &crate::intelligence::plan::PlanReview, summary: String) {
    let detail = plan_detail_text(review.base(), PLAN_SECTION_LIMIT - summary.chars().count());
    print_plan(
        review.plan(),
        review.coverage(),
        &format!("{summary}{detail}"),
    );
}

fn print_plan_overview(plan: &planning::ContributionPlan) {
    safe_line!("  {}", plan.expected_outcome);
    safe_line!("  {}", plan.interpretation);
    terminal::presentation::section_title("Proposed steps");
    for (index, step) in plan
        .steps
        .iter()
        .take(planning::PLAN_ACTION_COUNT)
        .enumerate()
    {
        safe_line!("  {}. {}", index + 1, step);
    }
    if !plan.unresolved_questions.is_empty() {
        terminal::presentation::section_title("Unresolved questions");
        for question in &plan.unresolved_questions {
            safe_line!("  - {question}");
        }
    }
    terminal::presentation::section_title("Risks and assumptions");
    for item in &plan.risks_and_assumptions {
        safe_line!("  - {item}");
    }
    print_validation(plan);
}

fn print_validation(plan: &planning::ContributionPlan) {
    terminal::presentation::section_title("Tests and validation");
    for test in &plan.test_recommendations {
        safe_line!("  - {test}");
    }
    for command in &plan.validation_commands {
        safe_line!("  - Consider: {command}");
    }
}

fn print_plan(
    plan: &planning::ContributionPlan,
    coverage: &EvidenceCoverageSummary,
    intelligence: &str,
) {
    terminal::presentation::section_title("HECATE — CONTRIBUTION PLAN (FOR HUMAN REVIEW)");
    safe_line!("Repository: {}", plan.repository_url);
    safe_line!("Issue: #{} {}", plan.issue_number, plan.issue_title);
    terminal::presentation::section_title("Expected outcome");
    print_plan_overview(plan);
    let mut notes = plan
        .steps
        .iter()
        .skip(planning::PLAN_ACTION_COUNT)
        .peekable();
    if notes.peek().is_some() {
        terminal::presentation::hypothesis_title("Investigation notes (map order, not priority)");
        for note in notes {
            safe_line!("  - {note}");
        }
    }
    print_evidence(plan, coverage, intelligence);
}

fn print_evidence(
    plan: &planning::ContributionPlan,
    coverage: &EvidenceCoverageSummary,
    intelligence: &str,
) {
    terminal::presentation::section_title("Issue metadata");
    safe_line!("URL: {}", plan.issue_url);
    safe_line!(
        "Labels: {}",
        if plan.labels.is_empty() {
            "none".into()
        } else {
            plan.labels.join(", ")
        }
    );
    safe_line!(
        "Created: {} | updated: {} | comments: {}",
        plan.created_at,
        plan.updated_at,
        plan.comments
    );
    if !plan.locations.is_empty() {
        terminal::presentation::section_title("Discovery matches (heuristic)");
    }
    if let Some(report) = Report::stdout()
        && !plan.locations.is_empty()
    {
        let rows: Vec<_> = plan
            .locations
            .iter()
            .map(|location| {
                let mut evidence = location.evidence.clone();
                evidence.extend(
                    location
                        .relationships
                        .iter()
                        .map(|s| format!("Relationship: {s}")),
                );
                evidence.extend(
                    location
                        .test_gaps
                        .iter()
                        .map(|s| format!("Test-gap signal (heuristic): {s}")),
                );
                [
                    location.file.clone(),
                    location.line.map(|v| v.to_string()).unwrap_or_default(),
                    location.symbol.clone().unwrap_or_default(),
                    evidence.join(" | "),
                ]
            })
            .collect();
        println!(
            "{}",
            report.table(
                [
                    ("File", Column::Code),
                    ("Line", Column::Count),
                    ("Symbol", Column::Code),
                    ("Evidence", Column::Text)
                ],
                &rows
            )
        );
    } else {
        for location in &plan.locations {
            safe_line!(
                "  {}{}{}",
                location.file,
                location
                    .line
                    .map(|line| format!(":{line}"))
                    .unwrap_or_default(),
                location
                    .symbol
                    .as_ref()
                    .map(|symbol| format!(" ({symbol})"))
                    .unwrap_or_default()
            );
            for evidence in &location.evidence {
                safe_line!("    Evidence: {evidence}");
            }
            for relationship in &location.relationships {
                safe_line!("    Relationship: {relationship}");
            }
            for gap in &location.test_gaps {
                safe_line!("    Test-gap signal (heuristic): {gap}");
            }
        }
    }
    terminal::presentation::section_title("Relevant repository documentation");
    if plan.documents.is_empty() {
        safe_line!("  No relevant documentation excerpt found (or documentation is unavailable).");
    }
    for document in &plan.documents {
        safe_line!("  {} —", document.path);
        terminal::presentation::multiline_block("    ", &document.excerpt);
    }
    terminal::presentation::section_title(
        "Change justification map (candidate leads, not required edits)",
    );
    for line in change_justification_lines(
        &plan.change_justifications,
        plan.change_justifications_truncated,
    ) {
        safe_line!("  {line}");
    }
    presentation::block(intelligence);
    terminal::presentation::section_title("Structural analysis coverage");
    print_coverage(coverage);
    println!();
}

const PLAN_SECTION_LIMIT: usize = 12_000;

#[cfg(test)]
pub(crate) fn plan_intelligence_text(
    result: &Result<crate::intelligence::IntelligenceReport, String>,
) -> String {
    plan_detail_text(result.as_ref().ok(), PLAN_SECTION_LIMIT)
}

fn plan_detail_text(
    report: Option<&crate::intelligence::IntelligenceReport>,
    budget: usize,
) -> String {
    use crate::intelligence::{
        Claim, Observation, PlanCitation, PlanLookupOutcome, ReviewAction, Uncertainty,
    };
    const RESERVED_NOTICE: usize = 300;
    let mut output = String::from("Plan Intelligence\n");
    let report = match report {
        Some(report) => report,
        None => {
            output.push_str("  Review unavailable: the plan artifact or original snapshot could not be validated.\n");
            return output;
        }
    };
    for limitation in report.limitations() {
        let message = match limitation {
            Uncertainty::OriginalReviewContextUnavailable => {
                "Original discovery review context unavailable; only stored plan observations are shown."
            }
            Uncertainty::DiscoveryEvidenceTruncated => {
                "Discovery retained incomplete scope evidence."
            }
            Uncertainty::LegacyMetadataUnavailable => {
                "Legacy justification metadata is unavailable; lookup completeness is unknown."
            }
            Uncertainty::ReportOutputTruncated => {
                "Evaluator output limit: some location findings or evidence were omitted."
            }
            Uncertainty::PlanMapTruncated(Some(
                crate::planning::PlanTruncationReason::CandidateLimit,
            )) => "Input plan candidate limit: candidate rows were omitted.",
            Uncertainty::PlanMapTruncated(Some(
                crate::planning::PlanTruncationReason::UpstreamStructuralEvidence,
            )) => "Input plan: upstream structural evidence was truncated.",
            Uncertainty::PlanMapTruncated(Some(
                crate::planning::PlanTruncationReason::RelationshipTargetLimit,
            )) => "Input plan relationship-target limit: target details were omitted.",
            Uncertainty::PlanMapTruncated(Some(
                crate::planning::PlanTruncationReason::TestCandidateLimit,
            )) => "Input plan test-candidate limit: test candidates were omitted.",
            Uncertainty::PlanMapTruncated(None) => {
                "Legacy input plan reports truncation with unavailable reason metadata."
            }
            _ => "Additional evidence limitations were recorded.",
        };
        let _ = writeln!(output, "  {message}");
    }
    if report.findings().is_empty() {
        output
            .push_str("  No additional location findings were produced from retained evidence.\n");
    }
    let mut visible = Vec::new();
    let mut omitted_evidence = 0;
    for finding in report.findings().iter().take(6) {
        let label = match finding.id.claim {
            Claim::PlanPathReferenceRecorded => "Recorded issue reference",
            Claim::PlanScopeLead => "Unverified location hint",
            Claim::PlanCandidateRecorded => "Recorded plan context",
            Claim::PlanJustificationUnavailable => "Justification to investigate",
            _ => continue,
        };
        let mut block = format!(
            "  F{} {label}: {}\n    Impact: unassessed.\n",
            visible.len() + 1,
            detail_field(&finding.id.subject)
        );
        // Show exact-reference citations first for a finding making that claim.
        let mut citations: Vec<_> = finding
            .evidence
            .iter()
            .filter(|id| report.evidence().contains(id))
            .collect();
        citations.sort_by_key(|id| {
            !matches!(
                id.record().observation(),
                Observation::PlanCandidate {
                    citation: PlanCitation::ExactPathReference { .. },
                    ..
                }
            )
        });
        citations.sort_by_key(|id| {
            !matches!(
                id.record().observation(),
                Observation::RecordedPlanScope { .. }
            )
        });
        let mut evidence_count = 0;
        for id in citations.iter().take(3) {
            let detail = match id.record().observation() {
                Observation::RecordedPlanScope {
                    scope, plan_sha256, ..
                } => {
                    let digest: String = plan_sha256.iter().map(|b| format!("{b:02x}")).collect();
                    let mut detail = format!("artifact {digest}, recorded scope");
                    for (basis, (row, item)) in &scope.witnesses {
                        let _ = write!(detail, " {basis:?} (candidate {row}, evidence {item})");
                    }
                    if let Some((a, b)) = scope.competing {
                        let _ = write!(detail, "; competing declaration candidates {a} and {b}");
                    }
                    if let Some(language) = &scope.language {
                        let _ = write!(detail, "; path inventory {language:?}");
                    }
                    if scope.parses.is_empty() {
                        detail.push_str("; no structural file record for this path");
                    }
                    for (language, status) in &scope.parses {
                        let _ = write!(detail, "; {language:?} parse {status:?}");
                    }
                    for uncertainty in &scope.uncertainties {
                        let _ = write!(detail, "; {uncertainty:?}");
                    }
                    detail
                        .push_str(". Relevance to the requested change still needs verification.");
                    detail
                }
                Observation::PlanCandidate {
                    plan_sha256,
                    candidate_index,
                    citation,
                    evidence_truncated,
                    ..
                } => {
                    let digest: String = plan_sha256.iter().map(|b| format!("{b:02x}")).collect();
                    let detail = match citation {
                        PlanCitation::CandidateRow => "candidate row is present".to_owned(),
                        PlanCitation::ExactPathReference {
                            evidence_index,
                            reference,
                        } => format!(
                            "evidence index {evidence_index}, recorded reference {}",
                            detail_field(reference)
                        ),
                    };
                    format!(
                        "artifact {digest}, candidate index {candidate_index}: {detail}.{}",
                        if *evidence_truncated {
                            " Candidate evidence was truncated in the input plan."
                        } else {
                            ""
                        }
                    )
                }
                Observation::PlanJustificationLookup {
                    plan_sha256,
                    outcome,
                    ..
                } => {
                    let digest: String = plan_sha256.iter().map(|b| format!("{b:02x}")).collect();
                    let detail = match outcome {
                        PlanLookupOutcome::MissingFromRetainedCandidates => {
                            "no matching row in the retained map"
                        }
                        PlanLookupOutcome::CandidatesTruncated => {
                            "lookup is incomplete because candidate rows were omitted"
                        }
                        PlanLookupOutcome::LegacyMetadataUnavailable => {
                            "legacy metadata cannot establish lookup completeness"
                        }
                    };
                    format!("artifact {digest}, exact-path lookup: {detail}.")
                }
                _ => continue,
            };
            evidence_count += 1;
            let _ = writeln!(block, "    E{evidence_count}: {detail}");
        }
        if evidence_count == 0 {
            continue;
        }
        if finding.uncertainties.contains(&Uncertainty::Evidence(
            crate::analysis::evidence_reporting::EvidenceUncertainty::EvidenceTruncated,
        )) && !citations.iter().take(3).any(|id| {
            matches!(
                id.record().observation(),
                Observation::PlanCandidate {
                    evidence_truncated: true,
                    ..
                }
            )
        }) {
            block.push_str("    Candidate evidence was truncated in the input plan; its citation is outside this display limit.\n");
        }
        if finding.id.claim == Claim::PlanPathReferenceRecorded {
            block.push_str("    The reference identifies a file; declaration relevance still needs investigation.\n");
        }
        if output.chars().count() + block.chars().count() > budget - RESERVED_NOTICE {
            break;
        }
        omitted_evidence += citations.len().saturating_sub(evidence_count);
        output.push_str(&block);
        visible.push(&finding.id);
    }
    let mut rendered_recommendations = 0;
    for recommendation in report.recommendations() {
        if rendered_recommendations == 12 {
            break;
        }
        if !recommendation
            .findings
            .iter()
            .all(|id| visible.contains(&id))
        {
            continue;
        }
        let action = match recommendation.action {
            ReviewAction::InspectReferencedLocation => {
                "Inspect the referenced file against the requested behavior."
            }
            ReviewAction::InvestigatePlanJustification => {
                "Investigate how this location relates to the intended outcome."
            }
            _ => continue,
        };
        let references = recommendation
            .findings
            .iter()
            .map(|id| format!("F{}", visible.iter().position(|f| *f == id).unwrap() + 1))
            .collect::<Vec<_>>()
            .join(", ");
        let line = format!("  Review ({references}, evidence above): {action}\n");
        if output.chars().count() + line.chars().count() > budget - RESERVED_NOTICE {
            break;
        }
        output.push_str(&line);
        rendered_recommendations += 1;
    }
    let omitted_findings = report.findings().len() - visible.len();
    let omitted_recommendations = report.recommendations().len() - rendered_recommendations;
    if omitted_findings + omitted_recommendations + omitted_evidence > 0 {
        let _ = writeln!(
            output,
            "  CLI display limits: {omitted_findings} finding(s), {omitted_evidence} evidence item(s) within displayed findings, and {omitted_recommendations} recommendation(s) omitted."
        );
    }
    output
}

fn change_justification_lines(
    entries: &[planning::ChangeJustification],
    truncated: bool,
) -> Vec<String> {
    const MAX_RENDERED_CANDIDATES: usize = 40;
    const MAX_RENDERED_EVIDENCE_PER_CANDIDATE: usize = 8;
    let mut lines = Vec::new();
    if entries.is_empty() {
        lines.push(
            "No separate change candidate was established from available evidence; this is unknown, not evidence against a fix.".into(),
        );
    }
    for (index, entry) in entries.iter().take(MAX_RENDERED_CANDIDATES).enumerate() {
        let path = entry.path.as_deref().unwrap_or("<path not established>");
        let language = entry
            .language
            .map(|language| language.as_str())
            .unwrap_or("language unknown");
        lines.push(format!(
            "Candidate index {index} — {path} [{language}] — {}",
            candidate_support_label(entry.support)
        ));
        if let Some(id) = &entry.declaration_id {
            lines.push(format!("Declaration ID: {id}"));
        }
        if let Some(id) = &entry.symbol_id {
            lines.push(format!("Symbol ID: {id}"));
        }
        if let Some(name) = &entry.symbol_name {
            lines.push(format!("Symbol name: {name}"));
        }
        if let Some(range) = &entry.source_range {
            lines.push(format!(
                "Source range: lines {}–{} ({:?} precision)",
                range.start_line, range.end_line, range.precision
            ));
        } else if let Some(line) = entry.line {
            lines.push(format!("Source line: {line}"));
        }
        if !entry.roles.is_empty() {
            let roles = entry
                .roles
                .iter()
                .map(|role| match role {
                    planning::ChangeCandidateRole::DiscoveryMatch => "legacy discovery match",
                    planning::ChangeCandidateRole::StructuralFile => "structural file candidate",
                    planning::ChangeCandidateRole::StructuralDeclaration => {
                        "structural declaration candidate"
                    }
                    planning::ChangeCandidateRole::ExplicitRelationshipCandidate => {
                        "explicit relationship candidate"
                    }
                    planning::ChangeCandidateRole::TestPathCandidate => "test path candidate",
                })
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("Candidate role: {roles}"));
        }
        for (position, evidence) in entry
            .evidence
            .iter()
            .take(MAX_RENDERED_EVIDENCE_PER_CANDIDATE)
            .enumerate()
        {
            lines.push(format!(
                "Evidence {position}: {}",
                change_evidence_label(evidence)
            ));
        }
        if entry.evidence.len() > MAX_RENDERED_EVIDENCE_PER_CANDIDATE {
            lines.push(format!(
                "{} additional evidence item(s) are retained in the plan data.",
                entry.evidence.len() - MAX_RENDERED_EVIDENCE_PER_CANDIDATE
            ));
        }
        for uncertainty in &entry.uncertainties {
            lines.push(format!("Uncertainty: {}", uncertainty_label(*uncertainty)));
        }
        if entry.evidence_truncated {
            lines.push("Some evidence for this candidate was truncated.".into());
        }
    }
    if entries.len() > MAX_RENDERED_CANDIDATES {
        lines.push(format!(
            "Showing {} of {} candidates; the full bounded map is retained in the serialized plan.",
            MAX_RENDERED_CANDIDATES,
            entries.len()
        ));
    }
    if truncated {
        lines.push("Candidate or evidence collection reached a configured limit.".into());
    }
    lines.push("These records explain candidate provenance; they do not establish issue causality, necessity, or maintainer acceptance.".into());
    lines
}

const MAX_LANGUAGES: usize = 32;

fn print_coverage(summary: &EvidenceCoverageSummary) {
    let report = Report::stdout();
    let mut lines = coverage_text(summary, report.is_none()).into_iter();
    if let Some(first) = lines.next() {
        safe_line!("  {first}");
    }
    if let Some(r) = report
        && !summary.languages.is_empty()
    {
        use Column::*;
        let languages = summary.languages.iter().take(MAX_LANGUAGES);
        let parse: Vec<_> = languages
            .clone()
            .map(|l| {
                [
                    l.language.as_str().to_owned(),
                    format!("{:?}", l.capabilities.structural),
                    format!("{:?}", l.capabilities.repository_intelligence),
                    l.complete_parse_files.to_string(),
                    l.partial_parse_files.to_string(),
                    l.failed_parse_files.to_string(),
                    l.not_parsed_files.to_string(),
                ]
            })
            .collect();
        println!(
            "\n{}",
            r.table(
                [
                    ("Language", Code),
                    ("Structural", State),
                    ("Repo intel", State),
                    ("Complete", Count),
                    ("Partial", Count),
                    ("Failed", Count),
                    ("Unparsed", Count)
                ],
                &parse
            )
        );
        let inventory: Vec<_> = languages
            .map(|l| {
                [
                    l.language.as_str().to_owned(),
                    l.inventory_only_candidates.to_string(),
                    l.ambiguous_language_candidates.to_string(),
                    l.unverified_language_candidates.to_string(),
                    l.excluded_files.to_string(),
                    l.structural_files_without_inventory_language_candidate
                        .to_string(),
                    l.attributed_diagnostics.to_string(),
                    l.ambiguous_diagnostics.to_string(),
                ]
            })
            .collect();
        println!(
            "\n{}",
            r.table(
                [
                    ("Language", Code),
                    ("Only", Count),
                    ("Ambig.", Count),
                    ("Unverified", Count),
                    ("Excluded", Count),
                    ("Unlisted", Count),
                    ("Diag.", Count),
                    ("Unclear", Count)
                ],
                &inventory
            )
        );
        presentation::line(
            "Only = inventory only. Ambig. = ambiguous language. Unlisted = structural file without an inventory language candidate.",
        );
        presentation::line("Diag. = attributed diagnostics. Unclear = ambiguous diagnostics.");
    }
    for line in lines {
        safe_line!("  {line}");
    }
}

fn coverage_text(summary: &EvidenceCoverageSummary, include_languages: bool) -> Vec<String> {
    const MAX_DETAILS: usize = 4;
    let mut lines = vec![format!(
        "Inventory: {}; traversal limited: {}. Complete parse means parser status only, not full language or semantic understanding.",
        if summary.inventory_available {
            "available"
        } else {
            "unavailable"
        },
        summary.inventory_truncated
    )];
    for language in summary
        .languages
        .iter()
        .take(if include_languages { MAX_LANGUAGES } else { 0 })
    {
        lines.push(format!(
            "{} — structural {:?}; repository intelligence {:?}; parse complete {}, partial {}, failed {}, not parsed {}; inventory-only {}; ambiguous {}, unverified {}, excluded {}; structural files without an inventory language candidate {}; diagnostics attributed {}, ambiguous {}.",
            language.language.as_str(),
            language.capabilities.structural,
            language.capabilities.repository_intelligence,
            language.complete_parse_files,
            language.partial_parse_files,
            language.failed_parse_files,
            language.not_parsed_files,
            language.inventory_only_candidates,
            language.ambiguous_language_candidates,
            language.unverified_language_candidates,
            language.excluded_files,
            language.structural_files_without_inventory_language_candidate,
            language.attributed_diagnostics,
            language.ambiguous_diagnostics
        ));
    }
    if summary.languages.len() > MAX_LANGUAGES {
        lines.push(format!(
            "{} additional language summaries omitted.",
            summary.languages.len() - MAX_LANGUAGES
        ));
    }
    lines.push(format!(
        "Diagnostics: {} language-attributed, {} ambiguous, {} unassociated. Repository exclusions without language attribution: {}.",
        summary.diagnostics.attributed,
        summary.diagnostics.ambiguous,
        summary.diagnostics.unassociated,
        summary.repository_exclusions_without_language
    ));
    for exclusion in summary
        .unattributed_exclusion_examples
        .iter()
        .take(MAX_DETAILS)
    {
        lines.push(format!(
            "Unattributed exclusion: {} ({:?}, {}).",
            bounded_report_text(&exclusion.path, 120),
            exclusion.reason,
            if exclusion.is_directory {
                "directory"
            } else {
                "file"
            }
        ));
    }
    if summary.repository_exclusions_without_language > MAX_DETAILS {
        lines.push(format!(
            "{} additional unattributed exclusion(s) omitted.",
            summary.repository_exclusions_without_language - MAX_DETAILS
        ));
    }
    lines.push(format!(
        "Traversal warnings: {}.",
        summary.traversal_warning_count
    ));
    for warning in summary.traversal_warnings.iter().take(MAX_DETAILS) {
        lines.push(format!(
            "Traversal limit {:?} at {}.",
            warning.limit,
            bounded_report_text(&warning.path, 120)
        ));
    }
    if summary.traversal_warning_count > MAX_DETAILS {
        lines.push(format!(
            "{} additional traversal warning(s) omitted.",
            summary.traversal_warning_count - MAX_DETAILS
        ));
    }
    if summary.details_truncated {
        lines.push("Some exclusion or traversal-warning examples were omitted by the coverage detail limit.".into());
    }
    lines
}

fn bounded_report_text(value: &str, limit: usize) -> String {
    let mut chars = value.chars();
    let text: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        format!("{text}…")
    } else {
        text
    }
}

fn structural_discovery_evidence_lines(
    evidence: &crate::discovery::StructuralEvidence,
) -> Vec<String> {
    use crate::discovery::StructuralEvidenceBasisKind as Basis;
    let mut lines = Vec::new();
    for basis in &evidence.basis {
        let (source, fact, link) = match basis.kind {
            Basis::ExactPathReference => (
                EvidenceSource::ExactIssuePathReference,
                ObservedFact::IssueTextNamesPath,
                IssueLink::ExactTextReference,
            ),
            Basis::ExactIdentifierReference => (
                EvidenceSource::ExactIssueIdentifierReference,
                ObservedFact::IssueTextNamesIdentifier,
                IssueLink::ExactTextReference,
            ),
            Basis::FileNameTokenOverlap => (
                EvidenceSource::StructuralFilenameTokenHeuristic,
                ObservedFact::FilenameTokenOverlapObserved,
                IssueLink::HeuristicLead,
            ),
            Basis::ExplicitImport => (
                EvidenceSource::ExplicitImport,
                ObservedFact::ImportRecorded,
                IssueLink::RecordedContext,
            ),
            Basis::ExplicitRelationship => (
                EvidenceSource::ExplicitRelationship,
                ObservedFact::RelationshipRecorded,
                IssueLink::RecordedContext,
            ),
        };
        lines.push(shared_evidence_label(
            source,
            fact,
            link,
            &bounded_report_text(&basis.detail, 160),
        ));
    }
    if evidence.declaration_id.is_some() {
        lines.push(shared_evidence_label(
            EvidenceSource::StructuralDeclaration,
            ObservedFact::DeclarationRecorded,
            IssueLink::RecordedContext,
            "syntax record; not proof of issue causality",
        ));
    } else if evidence.explicit_import.is_none() && evidence.explicit_relationship.is_none() {
        lines.push(shared_evidence_label(
            EvidenceSource::StructuralFile,
            ObservedFact::StructuralFileRecorded,
            IssueLink::RecordedContext,
            "syntax file record; not proof of issue causality",
        ));
    }
    let location = evidence
        .source_range
        .map(|range| {
            format!(
                "lines {}–{} ({:?} range precision)",
                range.start_line, range.end_line, range.precision
            )
        })
        .unwrap_or_else(|| "location unavailable".into());
    lines.push(format!(
        "Analysis: language {}, parse {:?}, assessment {}; {location}.",
        evidence
            .language
            .map(|language| language.as_str())
            .unwrap_or("unknown"),
        evidence.parse_status,
        discovery_assessment_label(evidence.assessment)
    ));
    if let Some(import) = &evidence.explicit_import {
        lines.push(format!(
            "Recorded import: {:?} `{}`; resolution {:?}; explicit target {:?}.",
            import.kind,
            bounded_report_text(&import.spelling, 160),
            import.resolution,
            import
                .target_file
                .as_deref()
                .map(|path| bounded_report_text(path, 120))
        ));
    }
    if let Some(relationship) = &evidence.explicit_relationship {
        let target_state = match (
            relationship.target.is_some(),
            relationship.target_candidates.is_empty(),
        ) {
            (true, _) => "recorded target ID; semantic resolution unverified",
            (false, false) => "ambiguous; candidate targets retained",
            (false, true) => "unresolved; no target recorded",
        };
        let candidate_ids = relationship
            .target_candidates
            .iter()
            .take(4)
            .map(|id| bounded_report_text(&id.0, 80))
            .collect::<Vec<_>>();
        lines.push(format!(
            "Recorded relationship: {:?}; target state {target_state}; target {:?}; target path {:?}; candidate IDs [{}]{}.",
            relationship.kind,
            relationship.target.as_ref().map(|id| bounded_report_text(&id.0, 80)),
            relationship
                .target_path
                .as_deref()
                .map(|path| bounded_report_text(path, 120)),
            candidate_ids.join(", "),
            if relationship.target_candidates.len() > 4 {
                format!("; {} more omitted", relationship.target_candidates.len() - 4)
            } else {
                String::new()
            }
        ));
    }
    if !evidence.ambiguous_candidates.is_empty() {
        let candidates = evidence
            .ambiguous_candidates
            .iter()
            .take(4)
            .map(|id| bounded_report_text(&id.0, 80))
            .collect::<Vec<_>>();
        lines.push(format!(
            "Ambiguous candidates: [{}]{}.",
            candidates.join(", "),
            if evidence.ambiguous_candidates.len() > 4 {
                format!("; {} more omitted", evidence.ambiguous_candidates.len() - 4)
            } else {
                String::new()
            }
        ));
    }
    lines
}

fn discovery_assessment_label(
    assessment: crate::discovery::StructuralEvidenceAssessment,
) -> &'static str {
    use crate::discovery::StructuralEvidenceAssessment as Assessment;
    match assessment {
        Assessment::ExactReference => "exact issue text reference; relevance unverified",
        Assessment::CompleteParse => "parse completed; no exact reference implied",
        Assessment::Heuristic => "heuristic candidate",
        Assessment::Ambiguous => "ambiguous candidate set",
        Assessment::Partial => "partial parse",
        Assessment::ParseFailed => "parse failed",
        Assessment::NotParsed => "not parsed",
        Assessment::InventoryOnly => "inventory only; no structural record",
        Assessment::Unsupported => "structural analysis unsupported",
    }
}

fn candidate_support_label(support: planning::CandidateSupport) -> &'static str {
    match support {
        planning::CandidateSupport::DirectIssueReference => {
            "direct issue reference; relevance remains unverified"
        }
        planning::CandidateSupport::ExplicitRelationshipContext => {
            "explicit recorded context; semantic relevance remains unverified"
        }
        planning::CandidateSupport::Heuristic => {
            "heuristic lead; investigate before treating as in scope"
        }
        planning::CandidateSupport::Insufficient => {
            "insufficient evidence; human investigation required"
        }
    }
}

fn change_evidence_label(evidence: &planning::ChangeEvidence) -> String {
    use planning::ChangeEvidence;
    match evidence {
        ChangeEvidence::IssueReference { reference, detail } => match reference {
            planning::IssueReferenceKind::ExactPath => shared_evidence_label(
                EvidenceSource::ExactIssuePathReference,
                ObservedFact::IssueTextNamesPath,
                IssueLink::ExactTextReference,
                &format!(
                    "`{}`; title/body source was not recorded",
                    bounded_report_text(detail, 160)
                ),
            ),
            planning::IssueReferenceKind::ExactIdentifier => shared_evidence_label(
                EvidenceSource::ExactIssueIdentifierReference,
                ObservedFact::IssueTextNamesIdentifier,
                IssueLink::ExactTextReference,
                &format!(
                    "`{}`; title/body source was not recorded",
                    bounded_report_text(detail, 160)
                ),
            ),
        },
        ChangeEvidence::DiscoveryMatch {
            legacy_relevance,
            detail,
        } => shared_evidence_label(
            EvidenceSource::LegacyHeuristicDiscoveryMatch,
            ObservedFact::LegacyDiscoveryMatchRecorded,
            IssueLink::HeuristicLead,
            &format!(
                "Rust discovery relevance {legacy_relevance}: {}",
                bounded_report_text(detail, 160)
            ),
        ),
        ChangeEvidence::FilenameHeuristic { detail } => shared_evidence_label(
            EvidenceSource::StructuralFilenameTokenHeuristic,
            ObservedFact::FilenameTokenOverlapObserved,
            IssueLink::HeuristicLead,
            &format!("`{}`; heuristic only", bounded_report_text(detail, 160)),
        ),
        ChangeEvidence::Structural {
            assessment,
            parse_status,
            capability,
            declaration_id,
            basis,
            ambiguous_candidates,
            ..
        } => {
            let link = basis
                .iter()
                .find_map(|basis| match basis {
                    planning::PlanStructuralBasis::ExactPathReference
                    | planning::PlanStructuralBasis::ExactIdentifierReference => {
                        Some(IssueLink::ExactTextReference)
                    }
                    planning::PlanStructuralBasis::FileNameTokenOverlap => {
                        Some(IssueLink::HeuristicLead)
                    }
                    planning::PlanStructuralBasis::ExplicitImport
                    | planning::PlanStructuralBasis::ExplicitRelationship => {
                        Some(IssueLink::RecordedContext)
                    }
                })
                .unwrap_or(IssueLink::NoLinkEstablished);
            let source = if declaration_id.is_some() {
                EvidenceSource::StructuralDeclaration
            } else {
                EvidenceSource::StructuralFile
            };
            let fact = if declaration_id.is_some() {
                ObservedFact::DeclarationRecorded
            } else {
                ObservedFact::StructuralFileRecorded
            };
            let ambiguous = ambiguous_candidates
                .iter()
                .take(4)
                .map(|candidate| bounded_report_text(candidate, 80))
                .collect::<Vec<_>>();
            format!(
                "{} (structural assessment {}, parse {parse_status:?}, structural capability {capability:?}, basis {basis:?}, ambiguous candidates [{}]{})",
                shared_evidence_label(source, fact, link, ""),
                structural_assessment_label(*assessment),
                ambiguous.join(", "),
                if ambiguous_candidates.len() > 4 {
                    format!("; {} more omitted", ambiguous_candidates.len() - 4)
                } else {
                    String::new()
                }
            )
        }
        ChangeEvidence::ExplicitImport {
            spelling,
            kind,
            resolution,
            target_path,
            target_symbol,
            target_analysis,
        } => {
            format!(
                "{} (kind {kind:?} `{}`, resolution {resolution:?}, target file {:?}, target symbol {:?}, target analysis {}; spelling is not independently resolved here)",
                shared_evidence_label(
                    EvidenceSource::ExplicitImport,
                    ObservedFact::ImportRecorded,
                    IssueLink::RecordedContext,
                    "",
                ),
                bounded_report_text(spelling, 160),
                target_path
                    .as_deref()
                    .map(|path| bounded_report_text(path, 120)),
                target_symbol
                    .as_deref()
                    .map(|symbol| bounded_report_text(symbol, 120)),
                target_analysis_label(*target_analysis)
            )
        }
        ChangeEvidence::ExplicitRelationship {
            kind,
            source_id,
            target_id,
            target_candidates,
            target_path,
            resolution,
            target_analysis,
            ..
        } => {
            let candidates = target_candidates
                .iter()
                .take(4)
                .map(|candidate| bounded_report_text(candidate, 80))
                .collect::<Vec<_>>();
            format!(
                "{} ({kind:?} from `{}`: {resolution:?}, target {:?}, candidate IDs [{}]{}, path {:?}, target analysis {})",
                shared_evidence_label(
                    EvidenceSource::ExplicitRelationship,
                    ObservedFact::RelationshipRecorded,
                    IssueLink::RecordedContext,
                    "",
                ),
                bounded_report_text(source_id, 80),
                target_id.as_deref().map(|id| bounded_report_text(id, 80)),
                candidates.join(", "),
                if target_candidates.len() > 4 {
                    format!("; {} more omitted", target_candidates.len() - 4)
                } else {
                    String::new()
                },
                target_path
                    .as_deref()
                    .map(|path| bounded_report_text(path, 120)),
                target_analysis_label(*target_analysis)
            )
        }
        ChangeEvidence::RustTestGapSignal {
            symbol,
            line,
            explanation,
        } => {
            format!(
                "{} (`{}` at line {line}: {}; partial analysis, not proof of missing coverage)",
                shared_evidence_label(
                    EvidenceSource::RustTestGapSignal,
                    ObservedFact::RustTestGapSignalRecorded,
                    IssueLink::RecordedContext,
                    "",
                ),
                bounded_report_text(symbol, 120),
                bounded_report_text(explanation, 160)
            )
        }
        ChangeEvidence::TestPathHeuristic {
            test_path,
            related_source_path,
        } => {
            format!(
                "{} (`{}` resembles `{}`; test relevance is unverified)",
                shared_evidence_label(
                    EvidenceSource::FilenameTestPathHeuristic,
                    ObservedFact::TestPathNameOverlapObserved,
                    IssueLink::HeuristicLead,
                    "",
                ),
                bounded_report_text(test_path, 120),
                bounded_report_text(related_source_path, 120)
            )
        }
    }
}

fn shared_evidence_label(
    source: EvidenceSource,
    fact: ObservedFact,
    link: IssueLink,
    detail: &str,
) -> String {
    let detail = if detail.is_empty() {
        String::new()
    } else {
        format!(": {detail}")
    };
    format!(
        "source: {}; issue link: {}; observed fact: {}{}",
        evidence_source_label(source),
        issue_link_label(link),
        observed_fact_label(fact),
        detail
    )
}

fn uncertainty_label(uncertainty: planning::PlanUncertainty) -> &'static str {
    use planning::PlanUncertainty;
    let shared = match uncertainty {
        PlanUncertainty::HeuristicEvidence => EvidenceUncertainty::HeuristicEvidence,
        PlanUncertainty::CausalityUnverified => EvidenceUncertainty::CausalityUnverified,
        PlanUncertainty::AmbiguousCandidates => EvidenceUncertainty::AmbiguousCandidates,
        PlanUncertainty::PartialParse => EvidenceUncertainty::PartialParse,
        PlanUncertainty::ParseFailed => EvidenceUncertainty::ParseFailed,
        PlanUncertainty::NotParsed => EvidenceUncertainty::NotParsed,
        PlanUncertainty::InventoryOnly => EvidenceUncertainty::InventoryOnly,
        PlanUncertainty::UnsupportedLanguage => EvidenceUncertainty::UnsupportedLanguage,
        PlanUncertainty::StructuralCapabilityPartial => {
            EvidenceUncertainty::StructuralCapabilityPartial
        }
        PlanUncertainty::UnresolvedRelationship => EvidenceUncertainty::UnresolvedRelationship,
        PlanUncertainty::TestRelevanceUnverified => EvidenceUncertainty::TestRelevanceUnverified,
        PlanUncertainty::EvidenceTruncated => EvidenceUncertainty::EvidenceTruncated,
        PlanUncertainty::IssueTextFieldNotRecorded => {
            EvidenceUncertainty::IssueTextFieldNotRecorded
        }
        PlanUncertainty::NoSupportingEvidence => EvidenceUncertainty::NoSupportingEvidence,
        PlanUncertainty::NoIssueLinkEvidence => EvidenceUncertainty::NoIssueLinkEvidence,
        PlanUncertainty::TargetAnalysisUnavailable => {
            EvidenceUncertainty::TargetAnalysisUnavailable
        }
    };
    evidence_uncertainty_label(shared)
}

fn structural_assessment_label(assessment: planning::PlanStructuralAssessment) -> &'static str {
    match assessment {
        planning::PlanStructuralAssessment::CompleteParse => {
            "parse completed; no exact issue reference implied"
        }
        planning::PlanStructuralAssessment::ExactReference => {
            "exact issue text reference; relevance remains unverified"
        }
        planning::PlanStructuralAssessment::Heuristic => "heuristic structural candidate",
        planning::PlanStructuralAssessment::Ambiguous => "ambiguous structural candidates",
        planning::PlanStructuralAssessment::Partial => "partial structural analysis",
        planning::PlanStructuralAssessment::ParseFailed => "parse failed",
        planning::PlanStructuralAssessment::NotParsed => "not parsed",
        planning::PlanStructuralAssessment::InventoryOnly => "inventory only",
        planning::PlanStructuralAssessment::Unsupported => "structural analysis unsupported",
    }
}

fn target_analysis_label(analysis: planning::PlanTargetAnalysis) -> String {
    match analysis {
        planning::PlanTargetAnalysis::Unknown => "unknown".to_string(),
        planning::PlanTargetAnalysis::Known {
            parse_status,
            capability,
        } => format!("parse {parse_status:?}, capability {capability:?}"),
    }
}

fn print_analysis(
    analysis: &application::RepositoryAnalysis,
    github: Option<&github::GitHubRepository>,
) {
    terminal::presentation::section_title("HECATE — REPOSITORY INSPECTION");
    if let Some(repository) = github {
        safe_line!("Repository: {} ({})", repository.url, repository.commit);
    }
    safe_line!("Root: {}", analysis.repository.root.display());
    safe_line!(
        "Git repository: {}",
        if analysis.repository.is_git_repository {
            "yes"
        } else {
            "no"
        }
    );
    safe_line!(
        "Languages: {}",
        analysis
            .repository
            .language_counts
            .iter()
            .map(|(language, count)| format!("{language} ({count})"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    safe_line!("Source files: {}", analysis.repository.source_files.len());
    safe_line!("Language inventory (extension detection and text verification):");
    if analysis.repository.inventory.language_counts.is_empty() {
        safe_line!("  No catalog languages detected.");
    } else if let Some(report) = Report::stdout() {
        use Column::*;
        let counts = &analysis.repository.inventory.language_counts;
        let rows: Vec<_> = counts
            .iter()
            .map(|c| {
                [
                    c.language.as_str().to_owned(),
                    c.files.to_string(),
                    c.ambiguous_files.to_string(),
                    c.unverified_files.to_string(),
                ]
            })
            .collect();
        println!(
            "{}",
            report.table(
                [
                    ("Language", Code),
                    ("Text samples", Count),
                    ("Ambiguous headers", Count),
                    ("Unverified", Count)
                ],
                &rows
            )
        );
        presentation::section_title("Analyzer capabilities");
        presentation::line("Detection does not imply structural support.");
        let rows: Vec<_> = counts
            .iter()
            .map(|c| {
                let caps = capabilities_for(c.language);
                [
                    c.language.as_str().to_owned(),
                    format!("{:?}", caps.detection),
                    format!("{:?}", caps.structural),
                    format!("{:?}", caps.repository_intelligence),
                ]
            })
            .collect();
        println!(
            "{}",
            report.table(
                [
                    ("Language", Code),
                    ("Detection", State),
                    ("Structural", State),
                    ("Repository intelligence", State)
                ],
                &rows
            )
        );
        presentation::item(
            Mark::Uncertain,
            "Partial structural support is a bounded syntax projection, not full language understanding.",
        );
    } else {
        for count in &analysis.repository.inventory.language_counts {
            safe_line!(
                "  {}: {} sample-verified text file(s), {} ambiguous header(s), {} unverified candidate(s)",
                count.language.as_str(),
                count.files,
                count.ambiguous_files,
                count.unverified_files
            );
        }
        safe_line!("Analyzer capabilities (detection does not imply structural support):");
        for count in &analysis.repository.inventory.language_counts {
            let capabilities = capabilities_for(count.language);
            safe_line!(
                "  {}: detection={:?}, structural={:?}, repository_intelligence={:?}",
                count.language.as_str(),
                capabilities.detection,
                capabilities.structural,
                capabilities.repository_intelligence
            );
        }
        safe_line!(
            "  Partial structural support is a bounded syntax projection, not full language understanding."
        );
    }
    let content_limited = analysis
        .repository
        .inventory
        .files
        .iter()
        .filter(|file| {
            file.exclusion == Some(crate::inspection::ExclusionReason::ContentInspectionLimit)
        })
        .count();
    if content_limited > 0 {
        safe_line!(
            "Content inspection incomplete for {content_limited} candidate(s); they were excluded from analyzer inputs."
        );
    }
    if !analysis.repository.inventory.traversal_warnings.is_empty() {
        safe_line!(
            "Warning: repository traversal was truncated; legacy Rust source inputs may be incomplete:"
        );
        for warning in &analysis.repository.inventory.traversal_warnings {
            safe_line!("  {}: {:?}", warning.path, warning.limit);
        }
    }
    if Report::stdout().is_some() {
        presentation::section_title("Repository structure");
    }
    safe_line!("Project ecosystems (manifest evidence):");
    if analysis.repository.inventory.ecosystems.is_empty() {
        safe_line!("  none detected");
    } else {
        for evidence in &analysis.repository.inventory.ecosystems {
            safe_line!(
                "  {:?}: {} ({})",
                evidence.ecosystem,
                evidence.manifest_path,
                evidence.evidence
            );
        }
    }
    if !analysis.repository.inventory.excluded_paths.is_empty() {
        safe_line!(
            "Excluded paths: {}",
            analysis.repository.inventory.excluded_paths.len()
        );
        for excluded in analysis
            .repository
            .inventory
            .excluded_paths
            .iter()
            .take(100)
        {
            safe_line!("  {} ({:?})", excluded.path, excluded.reason);
        }
        if analysis.repository.inventory.excluded_paths.len() > 100 {
            safe_line!("  ... additional excluded paths omitted");
        }
    }
    safe_line!(
        "Top-level entries: {}",
        analysis.repository.entries.join(", ")
    );
    safe_line!(
        "Project markers: {}",
        if analysis.repository.project_markers.is_empty() {
            "none".to_string()
        } else {
            analysis.repository.project_markers.join(", ")
        }
    );
    safe_line!(
        "Rust modules indexed: {}",
        analysis.module_index.modules.len()
    );
    for module in &analysis.module_index.modules {
        let logical = if module.module_path.is_empty() {
            "(crate root)".to_string()
        } else {
            module.module_path.join("::")
        };
        safe_line!(
            "  module {logical} [{}] -> {}",
            module.crate_root,
            module.file
        );
    }
    for unresolved in &analysis.module_index.unresolved_modules {
        safe_line!(
            "  unresolved module {} in {} ({})",
            unresolved.module_name,
            unresolved.source,
            unresolved.crate_root
        );
    }
    for diagnostic in &analysis.module_index.diagnostics {
        safe_line!(
            "  module index diagnostic [{}] {}: {}",
            diagnostic.crate_root,
            diagnostic.file,
            diagnostic.message
        );
    }
    safe_line!(
        "Module dependencies: {}",
        analysis.dependency_graph.dependencies.len()
    );
    safe_line!(
        "Unresolved module declarations: {}",
        analysis.dependency_graph.unresolved_modules.len()
    );
    for dependency in &analysis.dependency_graph.dependencies {
        safe_line!(
            "  {} -> {} ({}{})",
            dependency.source,
            dependency.target,
            if dependency.module_context.is_empty() {
                String::new()
            } else {
                format!("{}::", dependency.module_context.join("::"))
            },
            dependency.module_name
        );
    }
    for unresolved in &analysis.dependency_graph.unresolved_modules {
        safe_line!(
            "  unresolved declaration {} in {}",
            unresolved.module_name,
            unresolved.source
        );
    }
    for error in &analysis.dependency_graph.parse_errors {
        safe_line!("  parse diagnostic {}: {}", error.source, error.message);
    }
    if Report::stdout().is_some() {
        presentation::section_title("Symbols and imports");
    }
    safe_line!("Rust symbols: {}", analysis.symbols.symbols.len());
    if let Some(report) = Report::stdout()
        && !analysis.symbols.symbols.is_empty()
    {
        for batch in analysis.symbols.symbols.chunks(40) {
            let rows: Vec<_> = batch
                .iter()
                .map(|s| {
                    [
                        format!("{}{}", s.kind, if s.is_test { " [test]" } else { "" }),
                        s.name.clone(),
                        s.file.clone(),
                        format!("{}-{}", s.start_line, s.end_line),
                    ]
                })
                .collect();
            println!(
                "{}",
                report.table(
                    [
                        ("Kind", Column::Text),
                        ("Symbol", Column::Code),
                        ("File", Column::Code),
                        ("Lines", Column::Count)
                    ],
                    &rows
                )
            );
        }
    } else {
        for symbol in &analysis.symbols.symbols {
            let test = if symbol.is_test { " [test]" } else { "" };
            safe_line!(
                "  {} {}:{}:{}-{}{}",
                symbol.kind,
                symbol.name,
                symbol.file,
                symbol.start_line,
                symbol.end_line,
                test
            );
        }
    }
    for diagnostic in &analysis.symbols.diagnostics {
        safe_line!(
            "  symbol diagnostic {}: {}",
            diagnostic.file,
            diagnostic.message
        );
    }
    safe_line!("Imports analyzed: {}", analysis.imports.imports.len());
    for import in &analysis.imports.imports {
        safe_line!(
            "  [{:?}] {}:{} {}{}{}",
            import.kind,
            import.source,
            import.line,
            import.path,
            import
                .alias
                .as_ref()
                .map(|alias| format!(" as {alias}"))
                .unwrap_or_default(),
            if import.is_glob { " [glob]" } else { "" }
        );
    }
    for diagnostic in &analysis.imports.diagnostics {
        safe_line!(
            "  import diagnostic {}: {}",
            diagnostic.file,
            diagnostic.message
        );
    }
    if Report::stdout().is_some() {
        presentation::hypothesis_title("Test coverage clues");
    }
    safe_line!(
        "Potential test gaps (heuristic): {}",
        analysis.test_gaps.gaps.len()
    );
    for gap in &analysis.test_gaps.gaps {
        if let Some(report) = Report::stdout() {
            println!(
                "{}",
                report.item(
                    Mark::Uncertain,
                    &gap.symbol.name,
                    &format!(
                        "{}:{}-{}",
                        gap.symbol.file, gap.symbol.start_line, gap.symbol.end_line
                    ),
                    0
                )
            );
            println!("{}", report.item(Mark::Info, "", &gap.explanation, 2));
            continue;
        }
        safe_line!(
            "  {} {}:{}-{} — {}",
            gap.symbol.name,
            gap.symbol.file,
            gap.symbol.start_line,
            gap.symbol.end_line,
            gap.explanation
        );
    }
    for diagnostic in &analysis.test_gaps.diagnostics {
        safe_line!(
            "  test-gap diagnostic {}: {}",
            diagnostic.file,
            diagnostic.message
        );
    }
    let summary = &analysis.architecture.summary;
    if let Some(report) = Report::stdout() {
        presentation::section_title("Architecture");
        println!(
            "{}",
            report.fields(&[
                (
                    "Source files",
                    format!(
                        "{} total, {} Rust",
                        summary.total_source_files, summary.rust_files
                    )
                ),
                (
                    "Symbol coverage",
                    format!(
                        "With symbols {}, without {}",
                        summary.files_with_symbols, summary.files_without_symbols
                    )
                ),
                (
                    "Symbols",
                    format!(
                        "{} total, tests {}",
                        summary.total_symbols, summary.test_symbols
                    )
                ),
                (
                    "Modules",
                    format!(
                        "{} dependencies, {} unresolved",
                        summary.module_dependencies, summary.unresolved_modules
                    )
                ),
                (
                    "Diagnostics",
                    format!(
                        "{} total, {} parse errors, {} symbol diagnostics",
                        analysis.architecture.diagnostics.len(),
                        summary.dependency_parse_errors,
                        summary.symbol_diagnostics
                    )
                )
            ])
        );
    } else {
        safe_line!(
            "Architecture files: {} ({} Rust) | with symbols: {} | without symbols: {} | symbols: {} ({} tests) | dependencies: {} | unresolved modules: {} | parse errors: {} | symbol diagnostics: {} | total diagnostics: {}",
            summary.total_source_files,
            summary.rust_files,
            summary.files_with_symbols,
            summary.files_without_symbols,
            summary.total_symbols,
            summary.test_symbols,
            summary.module_dependencies,
            summary.unresolved_modules,
            summary.dependency_parse_errors,
            summary.symbol_diagnostics,
            analysis.architecture.diagnostics.len()
        );
    }
    for file in &analysis.architecture.files {
        let classification = if file.is_test_file {
            " [test file]"
        } else {
            ""
        };
        safe_line!("  {}{}", file.path, classification);
        for dependency in &file.dependencies {
            safe_line!("    -> {dependency}");
        }
        for symbol in &file.symbols {
            let scope = if symbol.scope.is_empty() {
                String::new()
            } else {
                format!(" [{}]", symbol.scope.join("::"))
            };
            let test = if symbol.is_test { " [test]" } else { "" };
            safe_line!(
                "    {} {}:{}-{}{}{}",
                symbol.kind,
                symbol.name,
                symbol.start_line,
                symbol.end_line,
                scope,
                test
            );
        }
    }
    for diagnostic in &analysis.architecture.diagnostics {
        safe_line!(
            "  architecture diagnostic [{}] {}: {}",
            diagnostic.category,
            diagnostic.file.as_deref().unwrap_or("<repository>"),
            diagnostic.message
        );
    }
    if Report::stdout().is_some() {
        presentation::hypothesis_title("Findings");
    }
    safe_line!(
        "Current deterministic findings: {}",
        analysis.findings.len()
    );
    for finding in &analysis.findings {
        if let Err(errors) = finding.validate() {
            safe_line!(
                "  skipping invalid finding {}: {}",
                finding.id,
                errors.join("; ")
            );
            continue;
        }
        let location = finding
            .evidence
            .first()
            .map(|e| {
                format!(
                    "{}{}",
                    e.file,
                    e.start_line
                        .map(|line| format!(":{line}"))
                        .unwrap_or_default()
                )
            })
            .unwrap_or_default();
        if let Some(report) = Report::stdout() {
            println!(
                "{}",
                report.item(
                    Mark::Finding,
                    &format!("[{:?}]", finding.category),
                    &finding.title,
                    0
                )
            );
            println!(
                "{}",
                report.fields(&[
                    ("Location", location),
                    (
                        "Assessment",
                        format!(
                            "Impact {:?}, confidence {:?}, effort {:?}",
                            finding.impact, finding.confidence, finding.effort
                        )
                    ),
                    ("Validation", format!("{:?}", finding.validation_status))
                ])
            );
        } else {
            safe_line!(
                "  [{:?}] {} — {} (impact {:?}, confidence {:?}, effort {:?}, {:?})",
                finding.category,
                finding.title,
                location,
                finding.impact,
                finding.confidence,
                finding.effort,
                finding.validation_status
            );
        }
        for evidence in &finding.evidence {
            safe_line!("    {}", evidence.explanation);
        }
    }
    println!();
    safe_line!("Analysis is static; findings and test-gap signals require human review.");
}

fn print_discovery(report: &application::DiscoveryReport) {
    terminal::presentation::section_title("HECATE — GITHUB CONTRIBUTION DISCOVERY");
    safe_line!("Repository: {}", report.github_repository.url);
    safe_line!(
        "Default branch: {} | commit: {}",
        report.github_repository.default_branch,
        report.github_repository.commit
    );
    safe_line!("Open issues analyzed: {}", report.issues.len());
    safe_line!(
        "Rust files: {} | modules: {} | symbols: {}",
        report
            .analysis
            .repository
            .source_files
            .iter()
            .filter(|path| path.ends_with(".rs"))
            .count(),
        report.analysis.module_index.modules.len(),
        report.analysis.symbols.symbols.len()
    );
    terminal::presentation::section_title("Structural analysis coverage");
    print_coverage(&report.coverage);
    if report.opportunities.is_empty() {
        println!();
        safe_line!("No open issues were returned by GitHub.");
        return;
    }
    terminal::presentation::section_title("Ranked opportunities");
    terminal::presentation::warning(
        "Rankings and matches are heuristic; review issue and code evidence before choosing.",
    );
    for (index, opportunity) in report
        .opportunities
        .iter()
        .take(DISPLAYED_OPPORTUNITY_LIMIT)
        .enumerate()
    {
        println!();
        safe_line!(
            "{}. #{} {} [{}]",
            index + 1,
            opportunity.issue.number,
            opportunity.issue.title,
            opportunity.ranking.score
        );
        safe_line!("   {}", opportunity.issue.url);
        if !opportunity.issue.body.trim().is_empty() {
            let normalized_body = opportunity
                .issue
                .body
                .chars()
                .map(|character| {
                    if character.is_control() {
                        ' '
                    } else {
                        character
                    }
                })
                .collect::<String>();
            let compact_body = normalized_body
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let preview = compact_body.chars().take(280).collect::<String>();
            safe_line!(
                "   {}{}",
                preview,
                if compact_body.chars().count() > 280 {
                    "…"
                } else {
                    ""
                }
            );
        }
        safe_line!(
            "   Updated: {} | comments: {}",
            opportunity.issue.updated_at,
            opportunity.issue.comments
        );
        if !opportunity.issue.labels.is_empty() {
            safe_line!("   Labels: {}", opportunity.issue.labels.join(", "));
        }
        safe_line!(
            "   Factor scores /100: relevance {}, impact {}, confidence {}, effort {}, risk {}",
            opportunity.ranking.relevance,
            opportunity.ranking.impact,
            opportunity.ranking.confidence,
            opportunity.ranking.effort,
            opportunity.ranking.risk
        );
        for rationale in &opportunity.ranking.rationale {
            safe_line!("   - {rationale}");
        }
        if opportunity.matches.is_empty() {
            safe_line!(
                "   No source location matched the issue text; this is not evidence that the issue lacks a code fix."
            );
        } else {
            safe_line!("   Legacy Rust discovery matches (heuristic leads):");
            for matched in &opportunity.matches {
                let symbol = matched
                    .symbol
                    .as_ref()
                    .map(|value| {
                        format!(
                            "{} ({value})",
                            matched
                                .line
                                .map(|line| format!(":{line}"))
                                .unwrap_or_default()
                        )
                    })
                    .unwrap_or_default();
                safe_line!(
                    "   - {}{} (relevance {})",
                    matched.file,
                    symbol,
                    matched.relevance
                );
                for evidence in &matched.evidence {
                    safe_line!("     {evidence}");
                }
            }
        }
        if opportunity.structural_evidence.is_empty() {
            safe_line!(
                "   Structural evidence: none recorded; this absence does not count against the issue."
            );
        } else {
            const MAX_STRUCTURAL_RECORDS: usize = 12;
            safe_line!(
                "   Structural and explicit evidence (syntax/context, not proof of issue relevance):"
            );
            for evidence in opportunity
                .structural_evidence
                .iter()
                .take(MAX_STRUCTURAL_RECORDS)
            {
                safe_line!(
                    "   Candidate: {} [{}]{}",
                    evidence
                        .file
                        .as_deref()
                        .map(|path| bounded_report_text(path, 160))
                        .as_deref()
                        .unwrap_or("<path not established>"),
                    evidence
                        .language
                        .map(|language| language.as_str())
                        .unwrap_or("language unknown"),
                    evidence
                        .declaration_id
                        .as_ref()
                        .map(|id| format!(" declaration {}", bounded_report_text(&id.0, 80)))
                        .unwrap_or_default()
                );
                for line in structural_discovery_evidence_lines(evidence) {
                    safe_line!("     {line}");
                }
            }
            if opportunity.structural_evidence.len() > MAX_STRUCTURAL_RECORDS {
                safe_line!(
                    "   {} additional structural evidence record(s) omitted from display.",
                    opportunity.structural_evidence.len() - MAX_STRUCTURAL_RECORDS
                );
            }
        }
        if opportunity.structural_evidence_truncated {
            safe_line!(
                "   Structural evidence collection reached a configured limit; this list may be incomplete."
            );
        }
        let assessment = crate::intelligence::opportunity::evaluate(
            &report.github_repository,
            opportunity,
            &report.analysis.repository.inventory,
            &report.coverage,
        );
        let source = assessment.as_ref().map_err(|e| *e);
        presentation::block(&advisory::discover(source));
        match source {
            Ok(intelligence) => {
                let rendered = opportunity_intelligence_lines(intelligence);
                for line in rendered.lines() {
                    presentation::line(line);
                }
            }
            Err(_) => safe_line!(
                "   Opportunity intelligence could not be constructed from retained evidence."
            ),
        }
    }
    println!();
    safe_line!("Plan a selected issue with: hecate plan <repository> <issue-number>");
}

const OPPORTUNITY_FINDING_DISPLAY_LIMIT: usize = 6;
const OPPORTUNITY_EVIDENCE_DISPLAY_LIMIT: usize = 3;
const OPPORTUNITY_RECOMMENDATION_DISPLAY_LIMIT: usize = 12;
const OPPORTUNITY_TEXT_DISPLAY_LIMIT: usize = 180;
const DISPLAYED_OPPORTUNITY_LIMIT: usize = 10;

fn detail_field(value: &str) -> String {
    const LIMIT: usize = OPPORTUNITY_TEXT_DISPLAY_LIMIT;
    let escaped = terminal::escape::single_line(value);
    if escaped.chars().count() <= LIMIT {
        return escaped;
    }
    // Reserve the ellipsis and keep each escaped scalar indivisible.
    let mut remaining = LIMIT - 1;
    let mut result = String::new();
    for ch in value.chars() {
        let unit = terminal::escape::single_line(ch.encode_utf8(&mut [0; 4]));
        let width = unit.chars().count();
        if width > remaining {
            break;
        }
        result.push_str(&unit);
        remaining -= width;
    }
    result.push('…');
    result
}

fn opportunity_evidence(observation: &crate::intelligence::Observation) -> Option<String> {
    use crate::intelligence::Observation;

    Some(match observation {
        Observation::PatchComparison(_)
        | Observation::CargoReview(_)
        | Observation::CargoStatedEdit(_) => return None,
        Observation::Declaration {
            language,
            path,
            range,
            declaration,
            ..
        } => format!(
            "{:?} declaration {} at {}:{}-{}",
            language, declaration.0, path, range.start_line, range.end_line
        ),
        Observation::ExactPathReference {
            reference,
            path,
            candidate_language,
            ..
        } => format!(
            "issue reference {reference} matches repository path {path} ({})",
            candidate_language
                .map(|l| l.as_str())
                .unwrap_or("language unknown")
        ),
        Observation::FilenameTokenOverlap {
            token,
            path,
            language,
        } => format!(
            "filename token {token} overlaps {path} ({})",
            language.as_str()
        ),
        Observation::PathInventory { path, detection } => {
            format!("inventory for {path}: {detection:?}")
        }
        Observation::IssueNamesIdentifier { identifier } => {
            format!("issue text names {identifier}")
        }
        Observation::IssueLabel { label } => format!("issue carries label {label:?}"),
        Observation::RelationshipReview { .. } => {
            "original-pass relationship observation".to_owned()
        }
        Observation::LocalPatternReview { .. } => {
            "original-pass local pattern observation".to_owned()
        }
        Observation::StatedEdit { edit, .. } => format!("stated edit for {}", edit.path),
        Observation::ArtifactScope { path, .. }
        | Observation::PlanLocationLookup { path, .. }
        | Observation::PlanJustificationLookup { path, .. }
        | Observation::RecordedPlanScope { path, .. }
        | Observation::PlanCandidate { path, .. } => {
            format!("plan lookup for {path}")
        }
        Observation::PatchOperation(op) => format!("patch operation for {}", op.path()),
    })
}

fn opportunity_action(action: crate::intelligence::ReviewAction) -> Option<&'static str> {
    use crate::intelligence::ReviewAction;

    Some(match action {
        ReviewAction::Patch(_) => return None,
        ReviewAction::InvestigateWhichDeclarationIsRelevant => {
            "Investigate which declaration is relevant"
        }
        ReviewAction::InvestigatePlanJustification => "Investigate plan justification",
        ReviewAction::InspectReferencedLocation => "Inspect the referenced location",
        ReviewAction::InspectFilenameMatch => {
            "Check whether the filename match relates to the issue"
        }
        ReviewAction::CheckLanguageUsage => "Check how the project uses this file",
        ReviewAction::VerifyCanonicalIssue => "Verify the canonical issue",
        ReviewAction::VerifyReportedFix => "Verify the reported fix",
    })
}

fn opportunity_intelligence_lines(report: &crate::intelligence::IntelligenceReport) -> String {
    render_opportunity_intelligence(report, false)
}

fn opportunity_uncertainty(uncertainty: &crate::intelligence::Uncertainty) -> &'static str {
    use crate::intelligence::Uncertainty;
    match uncertainty {
        Uncertainty::Evidence(value) => evidence_uncertainty_label(*value),
        Uncertainty::LegacyMetadataUnavailable => "legacy metadata is unavailable",
        Uncertainty::InventoryUnavailable => "repository inventory is unavailable",
        Uncertainty::InventoryIncomplete => "repository inventory is incomplete",
        Uncertainty::RepositoryParseIncomplete => "repository parsing is incomplete",
        Uncertainty::RepositoryExclusions => "some repository paths were excluded",
        Uncertainty::CoverageDetailsOmitted => "some coverage details were omitted",
        Uncertainty::LanguageUnverified => "language attribution is unverified",
        Uncertainty::PlanMapTruncated(_) => "input plan map was truncated",
        Uncertainty::ReportOutputTruncated => "report details were omitted",
        Uncertainty::OriginalReviewContextUnavailable => "original review context unavailable",
        Uncertainty::DiscoveryEvidenceTruncated => "discovery evidence truncated",
        Uncertainty::PathScopeUnavailable => "path has no retained scope context",
        Uncertainty::PathParseStateUnavailable => "path has no retained parse state",
    }
}

fn render_opportunity_intelligence(
    report: &crate::intelligence::IntelligenceReport,
    show_citations: bool,
) -> String {
    use crate::analysis::evidence_reporting::EvidenceUncertainty;
    use crate::intelligence::{Claim, ClaimSupport, Uncertainty};

    let mut output = String::from("   Opportunity intelligence (review leads, not verdicts):\n");
    let mut complete = vec![output.len()];
    let mut displayed_findings = Vec::new();
    if report.findings().is_empty() {
        output.push_str(
            "     No additional findings from retained evidence; missing evidence is neutral.\n",
        );
    }
    for (index, finding) in report
        .findings()
        .iter()
        .take(OPPORTUNITY_FINDING_DISPLAY_LIMIT)
        .enumerate()
    {
        let kind = match finding.support {
            ClaimSupport::DirectObservation => "Observed",
            ClaimSupport::Inferred => "Inferred lead",
            ClaimSupport::Insufficient => "Insufficient evidence",
        };
        let claim = match finding.id.claim {
            Claim::Patch(_) | Claim::CargoDeclaration | Claim::CargoLockfile => continue,
            Claim::RelationshipComparison => "relationship comparison (in-memory only)".to_owned(),
            Claim::LocalPatternComparison => "local pattern comparison (in-memory only)".to_owned(),
            Claim::IdentifierNamed => format!("issue names identifier {}", finding.id.subject),
            Claim::CandidateRelevance => format!("candidate relevance for {}", finding.id.subject),
            Claim::PathNamed => format!("issue names path {}", finding.id.subject),
            Claim::FilenameLead => format!("filename token lead for {}", finding.id.subject),
            Claim::LanguageAttribution => {
                format!("language attribution for {}", finding.id.subject)
            }
            Claim::LabelRecorded => format!("issue label {}", finding.id.subject),
            Claim::PlanJustificationUnavailable => "plan justification".to_owned(),
            Claim::IntentPathCorrespondence | Claim::IntentAlignmentToInvestigate => {
                "stated edit".to_owned()
            }
            Claim::PlanScopeLead => "scope lead".to_owned(),
            Claim::PlanCandidateRecorded => "candidate recorded in plan".to_owned(),
            Claim::PlanPathReferenceRecorded => "path reference recorded in plan".to_owned(),
        };
        if show_citations {
            // Use the same original report position as advisory::cited_check.
            let _ = write!(output, "     Opportunity/F{}  ", index + 1);
        } else {
            output.push_str("     ");
        }
        let _ = writeln!(output, "{kind}: {}", detail_field(&claim));
        if finding.impact == crate::intelligence::Impact::Unassessed {
            output.push_str("       Impact: unassessed.\n");
        }
        for evidence in finding
            .evidence
            .iter()
            .take(OPPORTUNITY_EVIDENCE_DISPLAY_LIMIT)
        {
            let Some(detail) = opportunity_evidence(evidence.record().observation()) else {
                continue;
            };
            let _ = writeln!(output, "       Evidence: {}", detail_field(&detail));
        }
        if finding.evidence.len() > OPPORTUNITY_EVIDENCE_DISPLAY_LIMIT {
            let _ = writeln!(
                output,
                "       {} additional evidence item(s) omitted.",
                finding.evidence.len() - OPPORTUNITY_EVIDENCE_DISPLAY_LIMIT
            );
        }
        for uncertainty in &finding.uncertainties {
            let label = opportunity_uncertainty(uncertainty);
            let _ = writeln!(output, "       Uncertainty: {label}");
        }
        displayed_findings.push(finding.id.clone());
        complete.push(output.len());
    }
    if report.findings().len() > OPPORTUNITY_FINDING_DISPLAY_LIMIT {
        let _ = writeln!(
            output,
            "     {} additional finding(s) omitted from display.",
            report.findings().len() - OPPORTUNITY_FINDING_DISPLAY_LIMIT
        );
    }
    let displayable_recommendations: Vec<_> = report
        .recommendations()
        .iter()
        .filter(|recommendation| {
            recommendation
                .findings
                .iter()
                .all(|finding| displayed_findings.contains(finding))
        })
        .collect();
    let omitted_for_finding_limit =
        report.recommendations().len() - displayable_recommendations.len();
    if omitted_for_finding_limit > 0 {
        let _ = writeln!(
            output,
            "     {omitted_for_finding_limit} review suggestion(s) omitted because one or more supporting findings and evidence were omitted from display."
        );
    }
    complete.push(output.len());
    for recommendation in displayable_recommendations
        .iter()
        .take(OPPORTUNITY_RECOMMENDATION_DISPLAY_LIMIT)
    {
        let Some(action) = opportunity_action(recommendation.action) else {
            continue;
        };
        for finding in &recommendation.findings {
            if displayed_findings.contains(finding) {
                let _ = writeln!(
                    output,
                    "     Review suggestion for {:?} / {}: {action}.",
                    finding.claim,
                    detail_field(&finding.subject)
                );
            }
        }
        complete.push(output.len());
    }
    if displayable_recommendations.len() > OPPORTUNITY_RECOMMENDATION_DISPLAY_LIMIT {
        let _ = writeln!(
            output,
            "     {} additional review suggestion(s) omitted from display.",
            displayable_recommendations.len() - OPPORTUNITY_RECOMMENDATION_DISPLAY_LIMIT
        );
    }
    if report.limitations().contains(&Uncertainty::Evidence(
        EvidenceUncertainty::EvidenceTruncated,
    )) {
        output.push_str(
            "     Evidence collection or display was truncated; findings may be incomplete.\n",
        );
    }
    if report
        .limitations()
        .contains(&Uncertainty::RepositoryParseIncomplete)
    {
        output.push_str(
            "     Repository coverage is incomplete; missing structural evidence is neutral.\n",
        );
    }
    if report
        .limitations()
        .contains(&Uncertainty::InventoryIncomplete)
    {
        output.push_str("     Repository inventory is incomplete.\n");
    }
    if report
        .limitations()
        .contains(&Uncertainty::InventoryUnavailable)
    {
        output.push_str("     Repository inventory is unavailable.\n");
    }
    if report
        .limitations()
        .contains(&Uncertainty::CoverageDetailsOmitted)
    {
        output.push_str("     Some repository coverage details were omitted.\n");
    }
    if report
        .limitations()
        .contains(&Uncertainty::RepositoryExclusions)
    {
        output.push_str("     Some repository paths were excluded from inspection.\n");
    }
    if report
        .limitations()
        .contains(&Uncertainty::LegacyMetadataUnavailable)
    {
        output.push_str("     Some legacy metadata is unavailable.\n");
    }
    const LIMIT: usize = 12_000;
    const NOTICE: &str = "     Additional intelligence details omitted at the display limit.\n";
    if output.chars().count() > LIMIT {
        // Cut only after an entire finding or all citations of a suggestion.
        let (cut, _) = output.char_indices().nth(LIMIT - NOTICE.len()).unwrap();
        output.truncate(complete.into_iter().rev().find(|&end| end <= cut).unwrap());
        output.push_str(NOTICE);
    }
    output
}
