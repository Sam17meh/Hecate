use crate::analysis::analyzer::capabilities_for;
use crate::analysis::evidence_reporting::{
    EvidenceCoverageSummary, EvidenceSource, EvidenceUncertainty, IssueLink, ObservedFact,
    evidence_source_label, evidence_uncertainty_label, issue_link_label, observed_fact_label,
};
use crate::{agent, application, contribution_cli, github, planning, terminal, workspace};
use clap::{CommandFactory, Parser};
use std::path::Path;
use std::{env, fmt::Write as FmtWrite, io::IsTerminal};

macro_rules! safe_line {
    ($($argument:tt)*) => {{
        let line = format!($($argument)*);
        println!("{}", terminal::escape::single_line(&line));
    }};
}

#[derive(Parser, Debug)]
#[command(
    name = "hecate",
    version,
    about = "Repository intelligence for open-source contributors"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    /// Inspect a local directory or public GitHub repository
    Inspect { repository: String },
    /// Find and rank contribution opportunities from a public repository's open issues
    Discover { repository: String },
    /// Investigate a discovered issue and prepare an evidence-backed contribution plan
    Plan {
        repository: String,
        issue_number: u64,
    },
    /// Review an issue plan, request confirmation, and create an isolated local Git clone
    Prepare {
        repository: String,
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

    let cli = Cli::parse();
    if let Err(error) = dispatch::dispatch(cli.command) {
        terminal::presentation::error(&error);
        std::process::exit(1);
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
    dispatch::dispatch(command)
}

pub(crate) fn help_text() -> String {
    Cli::command().render_help().to_string()
}

mod dispatch;

#[cfg(test)]
mod startup_tests {
    use super::{StartupMode, startup_mode};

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
    fn plan_and_prepare_show_intelligence_while_contribute_suppresses_full_display() {
        const MODE: &str = "HECATE_TEST_PLAN_DISPLAY_MODE";
        if let Ok(mode) = std::env::var(MODE) {
            let discovery = crate::intelligence::plan::tests::discovery();
            let plan = planning::plan_discovered_issue(&discovery, 1).unwrap();
            let coverage = build_evidence_coverage(&discovery.analysis.structural_index());
            let result = if mode == "unavailable" {
                Err("original snapshot unavailable".into())
            } else {
                crate::intelligence::plan::PlanInput::generate(&discovery, 1)
                    .and_then(|input| application::evaluate_generated_plan(&input))
            };
            if mode == "plan" {
                print_plan(&plan, &coverage, &result);
            } else {
                print_plan_if_requested(mode != "contribute", &plan, &coverage, &result);
            }
            return;
        }
        let mut displays = Vec::new();
        for mode in ["plan", "prepare", "contribute", "unavailable"] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "cli::evidence_reporting_tests::plan_and_prepare_show_intelligence_while_contribute_suppresses_full_display", "--nocapture"])
                .env(MODE, mode)
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let text = String::from_utf8(output.stdout).unwrap();
            if mode == "contribute" {
                assert!(!text.contains("Plan Intelligence"));
                assert!(!text.contains("Expected outcome"));
            } else {
                let map = text.find("Change justification map").unwrap();
                let intelligence = text.find("Plan Intelligence").unwrap();
                let coverage = text.find("Structural analysis coverage").unwrap();
                assert!(map < intelligence && intelligence < coverage);
                assert!(text.contains("Expected outcome"));
                if mode == "unavailable" {
                    assert!(text.contains("Review unavailable"));
                }
                displays.push(text);
            }
        }
        // The additive section leaves the preceding generated-plan display intact.
        let prefix = |text: &str| {
            text[text.find("Repository:").unwrap()..text.find("Plan Intelligence").unwrap()]
                .to_owned()
        };
        assert_eq!(prefix(&displays[0]), prefix(&displays[1]));
        assert_eq!(prefix(&displays[0]), prefix(&displays[2]));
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
        let lines = evidence_coverage_lines(&summary);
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
) -> Result<(), String> {
    prepare_workspace_with_proposal(
        repository_input,
        issue_number,
        workspace_root,
        true,
        false,
        false,
    )
    .map(|_| ())
}

struct PreparedContribution {
    repository: github::GitHubRepository,
    plan: planning::ContributionPlan,
    workspace: workspace::WorkspaceResult,
}

fn prepare_workspace_with_proposal(
    repository_input: &str,
    issue_number: u64,
    workspace_root: Option<&Path>,
    display_full_plan: bool,
    applying_proposal: bool,
    model_generation: bool,
) -> Result<Option<PreparedContribution>, String> {
    terminal::presentation::information(
        "Verifying the open issue and generating its contribution plan...",
    );
    let (repository, plan, evidence_coverage, bound_input) =
        application::investigate_with_plan_input(repository_input, issue_number)?;
    let (intelligence, patch_input) = if display_full_plan {
        (
            bound_input.and_then(|input| application::evaluate_generated_plan(&input)),
            None,
        )
    } else {
        (
            Err("Full plan display is disabled".into()),
            bound_input.ok(),
        )
    };
    print_plan_if_requested(display_full_plan, &plan, &evidence_coverage, &intelligence);
    let default_root;
    let root = if let Some(root) = workspace_root {
        root
    } else {
        default_root = workspace::default_workspace_root();
        &default_root
    };
    let preview = workspace::preview_workspace(&repository, issue_number, root)?;
    terminal::presentation::section_title("HECATE — ISOLATED WORKSPACE PREPARATION");
    println!(
        "Repository: {}",
        contribution_cli::safe_cli_error(&repository.url)
    );
    println!(
        "Issue: #{} {}",
        plan.issue_number,
        contribution_cli::safe_cli_error(&plan.issue_title)
    );
    println!(
        "Base branch: {}",
        contribution_cli::safe_cli_error(&repository.default_branch)
    );
    println!(
        "New branch: {}",
        contribution_cli::safe_cli_error(&preview.branch)
    );
    println!(
        "Workspace: {}",
        contribution_cli::safe_cli_error(&preview.path.display().to_string())
    );
    println!(
        "Git checkout: {}",
        contribution_cli::safe_cli_error(&preview.checkout_path.display().to_string())
    );
    println!(
        "Plan metadata: .hecate/plan-v1.json (version {})",
        workspace::PLAN_SCHEMA_VERSION
    );
    if applying_proposal && model_generation {
        println!(
            "\nThis creates a new local clone and branch. HECATE will send the contribution plan and read-only repository excerpts to the configured model provider to generate an untrusted proposal. HECATE will validate it, show the complete diff, and require separate full-hash approval before applying it. It will not run tests, commit, push, or create a pull request."
        );
    } else if applying_proposal {
        println!(
            "\nThis creates a new local clone and branch. HECATE will validate the supplied proposal, show its complete diff, and require separate full-hash approval before applying it. It will not run tests, commit, push, or create a pull request."
        );
    } else {
        println!(
            "\nThis creates a local clone and branch. HECATE will not edit source files, push, or create a pull request."
        );
    }
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let result =
        contribution_cli::confirm_and_create_workspace(
            &mut input,
            &mut output,
            || match patch_input {
                Some(input) => {
                    workspace::create_for_patch(&repository, issue_number, input, root, true)
                }
                None => workspace::create_workspace(&repository, issue_number, &plan, root, true),
            },
        )?;
    let Some(result) = result else {
        return Ok(None);
    };
    terminal::presentation::success("Workspace created successfully.");
    println!(
        "Branch: {}",
        contribution_cli::safe_cli_error(&result.branch)
    );
    println!(
        "Checkout: {}",
        contribution_cli::safe_cli_error(&result.checkout_path.display().to_string())
    );
    println!(
        "Workspace metadata: {}",
        contribution_cli::safe_cli_error(&result.path.join(".hecate").display().to_string())
    );
    println!(
        "Base commit: {}",
        contribution_cli::safe_cli_error(&result.commit)
    );
    println!(
        "Git status: {}",
        contribution_cli::safe_cli_error(&result.git_status)
    );
    if !applying_proposal {
        println!("No changes have been made to the cloned source tree.");
    }
    Ok(Some(PreparedContribution {
        repository,
        plan,
        workspace: result,
    }))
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
    let provider_config =
        if generate {
            Some(agent::OpenAiCompatibleConfig::from_env().map_err(|error| {
                format!("Model provider configuration failed: {}", error.message)
            })?)
        } else {
            None
        };

    let Some(prepared) = prepare_workspace_with_proposal(
        repository_input,
        issue_number,
        workspace_root,
        false,
        true,
        generate,
    )?
    else {
        return Ok(());
    };
    let context = agent::session::ContributionContext {
        repository_url: prepared.repository.url.clone(),
        issue_number,
        issue_title: prepared.plan.issue_title.clone(),
        plan: agent::session::ContributionPlanReference {
            artifact_id: ".hecate/plan-v1.json".into(),
            repository_url: prepared.plan.repository_url.clone(),
            issue_number,
            schema_version: workspace::PLAN_SCHEMA_VERSION,
            review_status: agent::session::PlanReviewStatus::Approved,
        },
    };
    let session_id = contribution_cli::new_cli_session_id()?;
    let proposal = if let Some(proposal) = proposal {
        proposal
    } else {
        let config = provider_config.ok_or_else(|| "A proposal source is required".to_string())?;
        let provider = agent::OpenAiCompatibleProvider::new(config).map_err(|error| {
            format!(
                "Could not initialize configured model provider: {}",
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
                "{error}. No patch was applied. Prepared workspace was preserved at {}",
                contribution_cli::safe_cli_error(&prepared.workspace.path.display().to_string())
            )
        })?;
        println!(
            "Proposal generated after {} model iteration(s) and {} read-only tool call(s).",
            generated.summary.model_iterations, generated.summary.tool_calls
        );
        generated.proposal
    };
    let report = contribution_cli::validate_approve_apply(
        &prepared.workspace,
        &context,
        &proposal,
        &session_id,
        None, // Neither proposal source supplies accepted change intent.
        &mut std::io::stdout(),
        agent::patch_approval::approve_interactively,
        agent::patch_application::apply_approved_patch,
    )
    .map_err(|error| {
        format!(
            "{error}. Prepared workspace was preserved at {}",
            prepared.workspace.path.display()
        )
    })?;
    contribution_cli::report_application(&report)
}

fn print_plan(
    plan: &planning::ContributionPlan,
    coverage: &EvidenceCoverageSummary,
    intelligence: &Result<crate::intelligence::IntelligenceReport, String>,
) {
    terminal::presentation::section_title("HECATE — CONTRIBUTION PLAN (FOR HUMAN REVIEW)");
    safe_line!("Repository: {}", plan.repository_url);
    safe_line!("Issue: #{} {}", plan.issue_number, plan.issue_title);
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
    terminal::presentation::section_title("Expected outcome");
    safe_line!("  {}", plan.expected_outcome);
    terminal::presentation::section_title("Problem interpretation (hypothesis)");
    safe_line!("  {}", plan.interpretation);
    terminal::presentation::section_title("Relevant code evidence");
    if plan.locations.is_empty() {
        safe_line!(
            "  No relevant code location was identified. Treat the issue as unlocated; inspect manually before implementation."
        );
    }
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
    terminal::presentation::section_title("Relevant repository documentation");
    if plan.documents.is_empty() {
        safe_line!("  No relevant documentation excerpt found (or documentation is unavailable).");
    }
    for document in &plan.documents {
        safe_line!("  {} —", document.path);
        terminal::presentation::multiline_block("    ", &document.excerpt);
    }
    terminal::presentation::section_title("Proposed steps");
    for (index, step) in plan.steps.iter().enumerate() {
        safe_line!("  {}. {}", index + 1, step);
    }
    terminal::presentation::section_title("Tests and validation");
    for test in &plan.test_recommendations {
        safe_line!("  - {test}");
    }
    for command in &plan.validation_commands {
        safe_line!("  - Run: {command}");
    }
    terminal::presentation::section_title("Risks and assumptions");
    for item in &plan.risks_and_assumptions {
        safe_line!("  - {item}");
    }
    terminal::presentation::section_title("Unresolved questions");
    if plan.unresolved_questions.is_empty() {
        safe_line!(
            "  None identified from available issue and repository evidence; confirm acceptance criteria with maintainers."
        );
    }
    for question in &plan.unresolved_questions {
        safe_line!("  - {question}");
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
    println!("{}", plan_intelligence_text(intelligence));
    terminal::presentation::section_title("Structural analysis coverage");
    for line in evidence_coverage_lines(coverage) {
        safe_line!("  {line}");
    }
    println!();
    safe_line!(
        "This is a heuristic investigation plan, not a confirmed diagnosis or code change. Review it and select/approve any future implementation yourself."
    );
}

fn print_plan_if_requested(
    display_full_plan: bool,
    plan: &planning::ContributionPlan,
    coverage: &EvidenceCoverageSummary,
    intelligence: &Result<crate::intelligence::IntelligenceReport, String>,
) {
    if display_full_plan {
        print_plan(plan, coverage, intelligence);
    }
}

pub(crate) fn plan_intelligence_text(
    result: &Result<crate::intelligence::IntelligenceReport, String>,
) -> String {
    use crate::intelligence::{
        Claim, Observation, PlanCitation, PlanLookupOutcome, ReviewAction, Uncertainty,
    };
    const MAX_SECTION: usize = 12_000;
    const RESERVED_NOTICE: usize = 300;
    let mut output = String::from("Plan Intelligence\n");
    let report = match result {
        Ok(report) => report,
        Err(_) => {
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
    let safe = |value: &str| terminal::escape::single_line(&bounded_report_text(value, 180));
    let mut visible = Vec::new();
    let mut omitted_evidence = 0;
    for finding in report.findings().iter().take(6) {
        let label = match finding.id.claim {
            Claim::PlanPathReferenceRecorded => "Recorded issue reference",
            Claim::PlanScopeLead => "Inferred scope lead to investigate",
            Claim::PlanCandidateRecorded => "Recorded plan context",
            Claim::PlanJustificationUnavailable => "Justification to investigate",
            _ => continue,
        };
        let mut block = format!(
            "  F{} {label}: {}\n    Impact: unassessed.\n",
            visible.len() + 1,
            safe(&finding.id.subject)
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
                            safe(reference)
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
        if output.chars().count() + block.chars().count() > MAX_SECTION - RESERVED_NOTICE {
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
        if output.chars().count() + line.chars().count() > MAX_SECTION - RESERVED_NOTICE {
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
    for entry in entries.iter().take(MAX_RENDERED_CANDIDATES) {
        let path = entry.path.as_deref().unwrap_or("<path not established>");
        let language = entry
            .language
            .map(|language| language.as_str())
            .unwrap_or("language unknown");
        lines.push(format!(
            "Candidate: {path} [{language}] — {}",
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
        for evidence in entry
            .evidence
            .iter()
            .take(MAX_RENDERED_EVIDENCE_PER_CANDIDATE)
        {
            lines.push(format!("Evidence: {}", change_evidence_label(evidence)));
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

fn evidence_coverage_lines(summary: &EvidenceCoverageSummary) -> Vec<String> {
    const MAX_LANGUAGES: usize = 32;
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
    for language in summary.languages.iter().take(MAX_LANGUAGES) {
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
    safe_line!("Rust symbols: {}", analysis.symbols.symbols.len());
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
    safe_line!(
        "Potential test gaps (heuristic): {}",
        analysis.test_gaps.gaps.len()
    );
    for gap in &analysis.test_gaps.gaps {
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
    let structural_index = report.analysis.structural_index();
    let coverage = crate::analysis::evidence_reporting::build_evidence_coverage(&structural_index);
    terminal::presentation::section_title("Structural analysis coverage");
    for line in evidence_coverage_lines(&coverage) {
        safe_line!("  {line}");
    }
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
        match crate::intelligence::opportunity::evaluate(
            &report.github_repository,
            opportunity,
            &report.analysis.repository.inventory,
            &coverage,
        ) {
            Ok(intelligence) => {
                let rendered = opportunity_intelligence_lines(&intelligence);
                for line in rendered.lines() {
                    println!("{line}");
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

fn opportunity_intelligence_lines(report: &crate::intelligence::IntelligenceReport) -> String {
    use crate::analysis::evidence_reporting::{EvidenceUncertainty, evidence_uncertainty_label};
    use crate::intelligence::{Claim, ClaimSupport, Observation, ReviewAction, Uncertainty};

    let mut output = String::from("   Opportunity intelligence (review leads, not verdicts):\n");
    let mut displayed_findings = Vec::new();
    if report.findings().is_empty() {
        output.push_str(
            "     No additional findings from retained evidence; missing evidence is neutral.\n",
        );
    }
    for finding in report
        .findings()
        .iter()
        .take(OPPORTUNITY_FINDING_DISPLAY_LIMIT)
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
        let _ = writeln!(
            output,
            "     {kind}: {}",
            bounded_report_text(&claim, OPPORTUNITY_TEXT_DISPLAY_LIMIT)
        );
        if finding.impact == crate::intelligence::Impact::Unassessed {
            output.push_str("       Impact: unassessed.\n");
        }
        for evidence in finding
            .evidence
            .iter()
            .take(OPPORTUNITY_EVIDENCE_DISPLAY_LIMIT)
        {
            let detail = match evidence.record().observation() {
                Observation::PatchComparison(_)
                | Observation::CargoReview(_)
                | Observation::CargoStatedEdit(_) => continue,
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
            };
            let detail = bounded_report_text(&detail, OPPORTUNITY_TEXT_DISPLAY_LIMIT);
            let escaped = terminal::escape::single_line(&detail);
            let _ = writeln!(output, "       Evidence: {escaped}");
        }
        if finding.evidence.len() > OPPORTUNITY_EVIDENCE_DISPLAY_LIMIT {
            let _ = writeln!(
                output,
                "       {} additional evidence item(s) omitted.",
                finding.evidence.len() - OPPORTUNITY_EVIDENCE_DISPLAY_LIMIT
            );
        }
        for uncertainty in &finding.uncertainties {
            let label = match uncertainty {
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
                Uncertainty::OriginalReviewContextUnavailable => {
                    "original review context unavailable"
                }
                Uncertainty::DiscoveryEvidenceTruncated => "discovery evidence truncated",
                Uncertainty::PathScopeUnavailable => "path has no retained scope context",
                Uncertainty::PathParseStateUnavailable => "path has no retained parse state",
            };
            let _ = writeln!(output, "       Uncertainty: {label}");
        }
        displayed_findings.push(finding.id.clone());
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
    for recommendation in displayable_recommendations
        .iter()
        .take(OPPORTUNITY_RECOMMENDATION_DISPLAY_LIMIT)
    {
        let action = match recommendation.action {
            ReviewAction::Patch(_) => continue,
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
        };
        for finding in &recommendation.findings {
            if displayed_findings.contains(finding) {
                let subject = bounded_report_text(&finding.subject, OPPORTUNITY_TEXT_DISPLAY_LIMIT);
                let _ = writeln!(
                    output,
                    "     Review suggestion for {:?} / {}: {action}.",
                    finding.claim,
                    terminal::escape::single_line(&subject)
                );
            }
        }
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
    let escaped = terminal::escape::multiline(&output);
    bounded_report_text(&escaped, 12_000)
}
