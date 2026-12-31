use crate::analysis::analyzer::{
    AnalysisLevel, CapabilityStatus, LanguageAnalysis, LanguageId, analyzer_for, capabilities_for,
};
use crate::analysis::architecture::ArchitectureMap;
use crate::analysis::dependencies::DependencyGraph;
use crate::analysis::evidence_reporting::{EvidenceCoverageSummary, build_evidence_coverage};
use crate::analysis::findings::Finding;
use crate::analysis::import_resolution::ImportResolutionAnalysis;
use crate::analysis::module_index::ModuleIndex;
use crate::analysis::structural::StructuralAnalysis;
use crate::analysis::structural_index::StructuralIndex;
use crate::analysis::symbols::SymbolAnalysis;
use crate::analysis::test_gaps::TestGapAnalysis;
use crate::discovery::{ContributionOpportunity, discover_opportunities_with_structural};
use crate::github::{GitHubClient, GitHubIssue, GitHubRepository};
use crate::inspection::{RepositoryInfo, inspect_local};
use crate::planning::{ContributionPlan, plan_discovered_issue};
use std::path::Path;
use std::sync::Arc;

pub(crate) mod patch_review;
#[allow(dead_code)] // No automatic dependency checks.
pub(crate) mod verified_cargo;
#[allow(dead_code)] // Opt-in object capture has no automatic caller.
pub(crate) mod verified_git;

/// Only the application may attest to protected, stable custody of this store,
/// its ancestors and the trusted native Git installation for the entire borrow.
/// Neither a discovery checkout nor a caller-supplied path supplies that authority.
struct TrustedBareStore<'a> {
    repository: &'a GitHubRepository,
    directory: &'a cap_std::fs::Dir,
    path: &'a Path,
    git: &'a Path,
}

#[derive(Debug)]
pub struct RepositoryAnalysis {
    pub repository: RepositoryInfo,
    pub module_index: ModuleIndex,
    pub dependency_graph: DependencyGraph,
    pub symbols: SymbolAnalysis,
    pub test_gaps: TestGapAnalysis,
    pub imports: ImportResolutionAnalysis,
    pub architecture: ArchitectureMap,
    pub findings: Vec<Finding>,
    /// Shared structural projection for future language-aware consumers.
    #[allow(dead_code)] // Added as a parallel result; current consumers stay Rust-compatible.
    pub structural: StructuralAnalysis,
}

impl RepositoryAnalysis {
    /// Builds a borrowed index over the current aggregated structural results.
    /// The index includes the bounded inventory as separate coverage context;
    /// it performs no reads or parsing. Capability and parse-status coverage
    /// remain visible through index queries, including unsupported or empty
    /// structural results.
    #[allow(dead_code)] // Public application API for language-aware consumers.
    pub fn structural_index(&self) -> StructuralIndex<'_> {
        StructuralIndex::with_inventory(&self.structural, &self.repository.inventory)
    }
}

#[derive(Debug)]
pub struct DiscoveryReport {
    pub github_repository: GitHubRepository,
    pub analysis: RepositoryAnalysis,
    pub coverage: Arc<EvidenceCoverageSummary>,
    pub issues: Vec<GitHubIssue>,
    pub opportunities: Vec<ContributionOpportunity>,
}

pub fn analyze_local_repository(path: &Path) -> Result<RepositoryAnalysis, String> {
    let repository =
        inspect_local(path).map_err(|error| format!("Repository inspection failed: {error}"))?;
    let language = LanguageId::Rust;
    let capabilities = capabilities_for(language);
    for level in [
        AnalysisLevel::LanguageAndEcosystemDetection,
        AnalysisLevel::Structural,
        AnalysisLevel::RepositoryIntelligence,
    ] {
        if capabilities.at(level) == CapabilityStatus::Unsupported {
            return Err(format!(
                "{} analysis is unavailable at level {level:?}",
                language.as_str()
            ));
        }
    }
    let analyzer = analyzer_for(language).ok_or_else(|| {
        format!(
            "No built-in analyzer is registered for {}",
            language.as_str()
        )
    })?;
    let LanguageAnalysis::Rust(rust_analysis) = analyzer.analyze(&repository)? else {
        return Err("Rust analyzer returned a non-Rust result".to_string());
    };
    let mut structural = rust_analysis.structural;
    if capabilities_for(LanguageId::Python).at(AnalysisLevel::Structural)
        == CapabilityStatus::Supported
    {
        let python_analyzer = analyzer_for(LanguageId::Python).ok_or_else(|| {
            "Python structural capability is reported without a registered analyzer".to_string()
        })?;
        let LanguageAnalysis::Python(python_analysis) = python_analyzer.analyze(&repository)?
        else {
            return Err("Python analyzer returned a non-Python result".to_string());
        };
        structural.append(python_analysis.structural);
    }
    for language in [
        LanguageId::Java,
        LanguageId::JavaScript,
        LanguageId::TypeScript,
        LanguageId::C,
        LanguageId::Cpp,
        LanguageId::CSharp,
        LanguageId::Php,
        LanguageId::Ruby,
        LanguageId::Kotlin,
        LanguageId::Swift,
        LanguageId::Dart,
        LanguageId::Shell,
        LanguageId::Lua,
        LanguageId::Scala,
        LanguageId::R,
    ] {
        if capabilities_for(language).at(AnalysisLevel::Structural) == CapabilityStatus::Unsupported
        {
            continue;
        }
        let analyzer = analyzer_for(language).ok_or_else(|| {
            format!("{language:?} structural capability is reported without a registered analyzer")
        })?;
        let LanguageAnalysis::Structural(language_analysis) = analyzer.analyze(&repository)? else {
            return Err(format!(
                "{} analyzer returned an incompatible result",
                language.as_str()
            ));
        };
        structural.append(language_analysis);
    }
    Ok(RepositoryAnalysis {
        repository,
        module_index: rust_analysis.module_index,
        dependency_graph: rust_analysis.dependency_graph,
        symbols: rust_analysis.symbols,
        test_gaps: rust_analysis.test_gaps,
        imports: rust_analysis.imports,
        architecture: rust_analysis.architecture,
        findings: rust_analysis.findings,
        structural,
    })
}

pub fn inspect_github_repository(
    input: &str,
) -> Result<(GitHubRepository, RepositoryAnalysis), String> {
    let client = GitHubClient::new()?;
    let repository = client.repository(input)?;
    let checkout = client.source_checkout(&repository)?;
    let analysis = analyze_local_repository(&checkout)?;
    Ok((repository, analysis))
}

pub fn discover_github_contributions(input: &str) -> Result<DiscoveryReport, String> {
    let client = GitHubClient::new()?;
    let github_repository = client.repository(input)?;
    let checkout = client.source_checkout(&github_repository)?;
    let analysis = analyze_local_repository(&checkout)?;
    let issues = client.open_issues(&github_repository)?;
    Ok(discovery_report(github_repository, analysis, issues))
}

pub(crate) type GuidedIssue = (
    DiscoveryReport,
    crate::intelligence::plan::PlanReview,
    crate::github::activity::Activity,
);

pub(crate) fn guided_issue(
    input: &str,
    number: u64,
    expected_id: Option<u64>,
) -> Result<GuidedIssue, String> {
    let client = GitHubClient::new()?;
    guided_issue_with(&client, input, number, expected_id)
}

pub(crate) fn guided_issue_with(
    client: &GitHubClient,
    input: &str,
    number: u64,
    expected_id: Option<u64>,
) -> Result<GuidedIssue, String> {
    let repo = client
        .repository_with_id(input, expected_id)
        .map_err(|e| format!("Could not verify the repository and revision. {e}"))?;
    let (issue, mut activity) = client
        .activity_issue(&repo, number)
        .map_err(|e| format!("Repository checked. Could not verify issue #{number}. {e}"))?;
    let source = client
        .source_checkout(&repo)
        .map_err(|e| format!("Repository and issue checked. Could not retrieve the code. {e}"))?;
    let analysis = analyze_local_repository(&source)?;
    let report = discovery_report(repo, analysis, vec![issue]);
    let review = guided_review(&report, number)?;
    collect_review_activity(
        client,
        &report.github_repository,
        &report.issues[0],
        &review,
        &mut activity,
    );
    Ok((report, review, activity))
}

pub(crate) fn guided_review(
    report: &DiscoveryReport,
    number: u64,
) -> Result<crate::intelligence::plan::PlanReview, String> {
    crate::intelligence::plan::PlanReview::generate(report, number).map_err(|e| {
        format!("{e}. Check the repository and issue number. Choose an open issue, or use hecate discover to find one.")
    })
}

pub(crate) fn collect_review_activity(
    client: &GitHubClient,
    repo: &GitHubRepository,
    issue: &GitHubIssue,
    review: &crate::intelligence::plan::PlanReview,
    activity: &mut crate::github::activity::Activity,
) {
    let path =
        crate::intelligence::readiness::implementation_path(review.plan()).unwrap_or_default();
    client.collect_activity(repo, issue, path, activity);
}

pub(crate) fn review_activity(
    repo: &GitHubRepository,
    issue: &GitHubIssue,
    review: &crate::intelligence::plan::PlanReview,
) -> crate::github::activity::Activity {
    let client = match GitHubClient::new() {
        Ok(client) => client,
        Err(error) => {
            let mut activity = crate::github::activity::Activity::unavailable();
            activity.recovery = Some(error);
            return activity;
        }
    };
    if let Err(error) = client.check_public(repo) {
        let mut activity = crate::github::activity::Activity::unavailable();
        activity.recovery = Some(error.to_string());
        return activity;
    }
    let (current, mut activity) = match client.activity_issue(repo, issue.number) {
        Ok(pair) => pair,
        Err(error) => {
            let mut activity = crate::github::activity::Activity::unavailable();
            activity.recovery = Some(error);
            return activity;
        }
    };
    if &current == issue {
        collect_review_activity(&client, repo, &current, review, &mut activity);
    } else {
        activity
            .gaps
            .insert("issue changed since discovery, refresh before preparing");
        client.collect_activity(repo, &current, None, &mut activity);
    }
    activity
}

fn discovery_report(
    github_repository: GitHubRepository,
    analysis: RepositoryAnalysis,
    issues: Vec<GitHubIssue>,
) -> DiscoveryReport {
    let structural_index = analysis.structural_index();
    let opportunities = discover_opportunities_with_structural(
        &issues,
        &analysis.repository,
        &analysis.module_index,
        &analysis.symbols,
        &analysis.imports,
        &analysis.architecture,
        &structural_index,
    );
    DiscoveryReport {
        github_repository,
        coverage: Arc::new(build_evidence_coverage(&structural_index)),
        analysis,
        issues,
        opportunities,
    }
}

#[allow(dead_code)] // Compatibility API for callers that only need serialized plan data.
pub fn plan_github_issue(input: &str, issue_number: u64) -> Result<ContributionPlan, String> {
    investigate_github_issue(input, issue_number).map(|(_, plan)| plan)
}

#[allow(dead_code)] // Compatibility API that predates report coverage output.
pub fn investigate_github_issue(
    input: &str,
    issue_number: u64,
) -> Result<(GitHubRepository, ContributionPlan), String> {
    investigate_github_issue_with_coverage(input, issue_number)
        .map(|(repository, plan, _coverage)| (repository, plan))
}

/// Returns the same repository and plan as `investigate_github_issue`, plus a
/// borrowed-index coverage snapshot for report rendering. Coverage is computed
/// from the analysis already produced for the issue investigation.
pub fn investigate_github_issue_with_coverage(
    input: &str,
    issue_number: u64,
) -> Result<(GitHubRepository, ContributionPlan, EvidenceCoverageSummary), String> {
    let report = discover_github_contributions(input)?;
    let plan = plan_discovered_issue(&report, issue_number)?;
    let coverage = Arc::unwrap_or_clone(report.coverage);
    Ok((report.github_repository, plan, coverage))
}

pub(crate) fn investigate_with_plan_intelligence(
    input: &str,
    issue_number: u64,
) -> Result<crate::intelligence::plan::PlanReview, String> {
    let discovery = discover_github_contributions(input)?;
    crate::intelligence::plan::PlanReview::generate(&discovery, issue_number)
}

#[cfg(test)]
pub(crate) fn evaluate_generated_plan(
    input: &crate::intelligence::plan::PlanInput,
) -> Result<crate::intelligence::IntelligenceReport, String> {
    crate::intelligence::plan::evaluate(input).map_err(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::analyzer::{LanguageAnalyzer, RustAnalyzer};
    use crate::analysis::structural::{ParseStatus, StructuralAnalysis};
    use crate::analysis::structural_index::DiagnosticAttribution;
    use std::fmt::Debug;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static FIXTURE_ID: AtomicUsize = AtomicUsize::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let id = FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "hecate-application-structural-index-{}-{id}",
                std::process::id()
            ));
            fs::create_dir(&root).expect("create isolated application test fixture");
            Self(root)
        }

        fn put(&self, path: &str, contents: &str) {
            let path = self.0.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, contents).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn assert_debug_eq<T: Debug, U: Debug>(expected: &T, actual: &U) {
        assert_eq!(format!("{expected:?}"), format!("{actual:?}"));
    }

    fn mixed_language_fixture() -> Fixture {
        let fixture = Fixture::new();
        fixture.put("src/lib.rs", "pub fn rust_api() -> u8 { 1 }\n");
        fixture.put(
            "src/app.py",
            "def python_api(value: int) -> int:\n    return value\n",
        );
        fixture.put("web/app.js", "function broken( {\n");
        fixture.put("src/App.java", "package sample; public class App {}\n");
        fixture.put("cmd/main.go", "package main\nfunc main() {}\n");
        fixture
    }

    #[test]
    fn application_exposes_aggregated_index_inventory_and_diagnostics_without_changing_rust_outputs()
     {
        let fixture = mixed_language_fixture();
        let repository = inspect_local(&fixture.0).unwrap();
        let LanguageAnalysis::Rust(expected_rust) = RustAnalyzer.analyze(&repository).unwrap()
        else {
            panic!("Rust analyzer returned an incompatible result");
        };
        let analysis = analyze_local_repository(&fixture.0).unwrap();

        assert_debug_eq(&expected_rust.module_index, &analysis.module_index);
        assert_debug_eq(&expected_rust.dependency_graph, &analysis.dependency_graph);
        assert_debug_eq(&expected_rust.symbols, &analysis.symbols);
        assert_debug_eq(&expected_rust.test_gaps, &analysis.test_gaps);
        assert_debug_eq(&expected_rust.imports, &analysis.imports);
        assert_debug_eq(&expected_rust.architecture, &analysis.architecture);
        assert_debug_eq(&expected_rust.findings, &analysis.findings);

        let index = analysis.structural_index();
        for (language, path) in [
            (LanguageId::Rust, "src/lib.rs"),
            (LanguageId::Python, "src/app.py"),
            (LanguageId::JavaScript, "web/app.js"),
            (LanguageId::Java, "src/App.java"),
        ] {
            let query = index.files(language, path);
            assert_eq!(query.matches.len(), 1, "missing {language:?} file {path}");
            assert_eq!(query.matches[0].language, language);
            assert!(query.coverage.inventory_available);
            assert_eq!(query.coverage.files[0].path, path);
            assert_eq!(query.coverage.files[0].inventory_records.len(), 1);
        }

        let javascript = index.files(LanguageId::JavaScript, "web/app.js");
        assert_eq!(javascript.matches[0].parse_status, ParseStatus::Partial);
        let diagnostics =
            index.diagnostics_for_file_in_language(LanguageId::JavaScript, "web/app.js");
        assert!(!diagnostics.diagnostics.is_empty());
        assert_eq!(
            diagnostics.attribution,
            DiagnosticAttribution::Unique(LanguageId::JavaScript)
        );
    }

    #[test]
    fn empty_structural_results_keep_inventory_candidates_and_unsupported_status_explicit() {
        let fixture = mixed_language_fixture();
        let mut analysis = analyze_local_repository(&fixture.0).unwrap();
        analysis.structural = StructuralAnalysis::default();

        let index = analysis.structural_index();
        let partial = index.coverage(LanguageId::JavaScript);
        assert_eq!(partial.capabilities.structural, CapabilityStatus::Partial);
        assert!(partial.inventory_available);
        assert!(partial.files.iter().any(|file| {
            file.path == "web/app.js"
                && file.structural_files.is_empty()
                && file.inventory_records.len() == 1
        }));

        let unsupported = index.coverage(LanguageId::Go);
        assert_eq!(
            unsupported.capabilities.detection,
            CapabilityStatus::Supported
        );
        assert_eq!(
            unsupported.capabilities.structural,
            CapabilityStatus::Unsupported
        );
        assert!(unsupported.files.iter().any(|file| {
            file.path == "cmd/main.go"
                && file.structural_files.is_empty()
                && file.inventory_records.len() == 1
        }));
    }
}
