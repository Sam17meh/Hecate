use crate::analysis::analyzer::{
    AnalysisLevel, CapabilityStatus, LanguageAnalysis, LanguageId, analyzer_for, capabilities_for,
};
use crate::analysis::architecture::ArchitectureMap;
use crate::analysis::dependencies::DependencyGraph;
use crate::analysis::findings::Finding;
use crate::analysis::import_resolution::ImportResolutionAnalysis;
use crate::analysis::module_index::ModuleIndex;
use crate::analysis::structural::StructuralAnalysis;
use crate::analysis::symbols::SymbolAnalysis;
use crate::analysis::test_gaps::TestGapAnalysis;
use crate::discovery::{ContributionOpportunity, discover_opportunities};
use crate::github::{GitHubClient, GitHubIssue, GitHubRepository};
use crate::inspection::{RepositoryInfo, inspect_local};
use crate::planning::{ContributionPlan, plan_discovered_issue};
use std::path::Path;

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

#[derive(Debug)]
pub struct DiscoveryReport {
    pub github_repository: GitHubRepository,
    pub analysis: RepositoryAnalysis,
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
    let opportunities = discover_opportunities(
        &issues,
        &analysis.repository,
        &analysis.module_index,
        &analysis.symbols,
        &analysis.imports,
        &analysis.architecture,
    );
    Ok(DiscoveryReport {
        github_repository,
        analysis,
        issues,
        opportunities,
    })
}

pub fn plan_github_issue(input: &str, issue_number: u64) -> Result<ContributionPlan, String> {
    investigate_github_issue(input, issue_number).map(|(_, plan)| plan)
}

pub fn investigate_github_issue(
    input: &str,
    issue_number: u64,
) -> Result<(GitHubRepository, ContributionPlan), String> {
    let report = discover_github_contributions(input)?;
    let plan = plan_discovered_issue(&report, issue_number)?;
    Ok((report.github_repository, plan))
}
