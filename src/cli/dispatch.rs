use crate::cli::Command;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Completed,
    Cancelled,
}

pub(super) fn dispatch(command: Command) -> Result<Outcome, String> {
    dispatch_with(command, &mut CliExecutor)
}

fn dispatch_with(command: Command, executor: &mut impl CommandExecutor) -> Result<Outcome, String> {
    match command {
        Command::Github => super::github_access(),
        Command::Start {
            repository,
            issue_number,
        } => executor.start(repository, issue_number),
        Command::Resume {
            workspace,
            workspace_dir,
        } => executor.resume(workspace, workspace_dir),
        Command::Inspect { repository } => executor.inspect(repository),
        Command::Discover { repository } => executor.discover(repository),
        Command::Plan {
            repository,
            issue_number,
        } => executor.plan(repository, issue_number),
        Command::Prepare {
            repository,
            issue_number,
            workspace_dir,
        } => return executor.prepare(repository, issue_number, workspace_dir),
        Command::Contribute {
            repository,
            issue_number,
            proposal,
            generate,
            workspace_dir,
        } => executor.contribute(repository, issue_number, proposal, generate, workspace_dir),
    }?;
    Ok(Outcome::Completed)
}

trait CommandExecutor {
    fn start(&mut self, repository: String, issue_number: u64) -> Result<(), String>;
    fn resume(&mut self, workspace: PathBuf, root: Option<PathBuf>) -> Result<(), String>;
    fn inspect(&mut self, repository: String) -> Result<(), String>;
    fn discover(&mut self, repository: String) -> Result<(), String>;
    fn plan(&mut self, repository: String, issue_number: u64) -> Result<(), String>;
    fn prepare(
        &mut self,
        repository: String,
        issue_number: u64,
        workspace_dir: Option<PathBuf>,
    ) -> Result<Outcome, String>;
    fn contribute(
        &mut self,
        repository: String,
        issue_number: u64,
        proposal: Option<PathBuf>,
        generate: bool,
        workspace_dir: Option<PathBuf>,
    ) -> Result<(), String>;
}

struct CliExecutor;

pub(super) fn fetch_discovery(
    repository: &str,
) -> Result<crate::application::DiscoveryReport, String> {
    crate::terminal::presentation::information(
        "Fetching repository and open issues from GitHub, then analyzing local Rust source...",
    );
    crate::application::discover_github_contributions(repository)
}

impl CommandExecutor for CliExecutor {
    fn start(&mut self, repository: String, issue_number: u64) -> Result<(), String> {
        super::guided::start(&repository, issue_number)
    }
    fn resume(&mut self, workspace: PathBuf, root: Option<PathBuf>) -> Result<(), String> {
        super::resume(&workspace, root.as_deref())
            .map_err(|error| crate::contribution_cli::safe_cli_error(&error))
    }
    fn inspect(&mut self, repository: String) -> Result<(), String> {
        if Path::new(&repository).is_dir() {
            crate::application::analyze_local_repository(Path::new(&repository))
                .map(|analysis| super::print_analysis(&analysis, None))
        } else if !repository.contains(['/', '\\', '@', ':', '?', '#']) && repository.len() <= 255 {
            // A bare directory name cannot be a repository URL or owner/repo.
            Err(format!(
                "No local directory named `{}`. Check the path or use owner/repo.",
                crate::terminal::escape::single_line(&repository)
            ))
        } else {
            crate::application::inspect_github_repository(&repository)
                .map(|(github, analysis)| super::print_analysis(&analysis, Some(&github)))
        }
    }

    fn discover(&mut self, repository: String) -> Result<(), String> {
        fetch_discovery(&repository).map(|report| super::print_discovery(&report))
    }

    fn plan(&mut self, repository: String, issue_number: u64) -> Result<(), String> {
        crate::terminal::presentation::information(&format!(
            "Fetching repository and investigating issue #{issue_number}..."
        ));
        crate::application::investigate_with_plan_intelligence(&repository, issue_number)
            .map(|review| super::print_plan_review(&review))
    }

    fn prepare(
        &mut self,
        repository: String,
        issue_number: u64,
        workspace_dir: Option<PathBuf>,
    ) -> Result<Outcome, String> {
        super::prepare_workspace(&repository, issue_number, workspace_dir.as_deref())
    }

    fn contribute(
        &mut self,
        repository: String,
        issue_number: u64,
        proposal: Option<PathBuf>,
        generate: bool,
        workspace_dir: Option<PathBuf>,
    ) -> Result<(), String> {
        super::contribute(
            &repository,
            issue_number,
            proposal.as_deref(),
            generate,
            workspace_dir.as_deref(),
        )
        .map_err(|error| crate::contribution_cli::safe_cli_error(&error))
    }
}

#[cfg(test)]
mod tests {
    use super::{CommandExecutor, Outcome, dispatch_with};
    use crate::cli::Command;
    use std::path::PathBuf;

    #[derive(Debug, PartialEq)]
    enum Invocation {
        Start(String, u64),
        Resume(PathBuf, Option<PathBuf>),
        Inspect(String),
        Discover(String),
        Plan(String, u64),
        Prepare(String, u64, Option<PathBuf>),
        Contribute(String, u64, Option<PathBuf>, bool, Option<PathBuf>),
    }

    #[derive(Default)]
    struct RecordingExecutor(Vec<Invocation>);

    impl CommandExecutor for RecordingExecutor {
        fn start(&mut self, repository: String, issue_number: u64) -> Result<(), String> {
            self.0.push(Invocation::Start(repository, issue_number));
            Ok(())
        }
        fn resume(&mut self, workspace: PathBuf, root: Option<PathBuf>) -> Result<(), String> {
            self.0.push(Invocation::Resume(workspace, root));
            Ok(())
        }
        fn inspect(&mut self, repository: String) -> Result<(), String> {
            self.0.push(Invocation::Inspect(repository));
            Ok(())
        }

        fn discover(&mut self, repository: String) -> Result<(), String> {
            self.0.push(Invocation::Discover(repository));
            Ok(())
        }

        fn plan(&mut self, repository: String, issue_number: u64) -> Result<(), String> {
            self.0.push(Invocation::Plan(repository, issue_number));
            Ok(())
        }

        fn prepare(
            &mut self,
            repository: String,
            issue_number: u64,
            workspace_dir: Option<PathBuf>,
        ) -> Result<Outcome, String> {
            self.0
                .push(Invocation::Prepare(repository, issue_number, workspace_dir));
            Ok(Outcome::Cancelled)
        }

        fn contribute(
            &mut self,
            repository: String,
            issue_number: u64,
            proposal: Option<PathBuf>,
            generate: bool,
            workspace_dir: Option<PathBuf>,
        ) -> Result<(), String> {
            self.0.push(Invocation::Contribute(
                repository,
                issue_number,
                proposal,
                generate,
                workspace_dir,
            ));
            Ok(())
        }
    }

    #[test]
    fn each_typed_command_reaches_the_shared_dispatcher_with_values_intact() {
        let mut executor = RecordingExecutor::default();
        let workspace = PathBuf::from("workspace root");
        let proposal = PathBuf::from("proposal.json");
        let commands = [
            Command::Start {
                repository: "owner/repo".into(),
                issue_number: 42,
            },
            Command::Resume {
                workspace: workspace.clone(),
                workspace_dir: Some("alternate".into()),
            },
            Command::Inspect {
                repository: "local repo".into(),
            },
            Command::Discover {
                repository: "owner/repo".into(),
            },
            Command::Plan {
                repository: "owner/repo".into(),
                issue_number: 17,
            },
            Command::Prepare {
                repository: "owner/repo".into(),
                issue_number: 18,
                workspace_dir: Some(workspace.clone()),
            },
            Command::Contribute {
                repository: "owner/repo".into(),
                issue_number: 19,
                proposal: Some(proposal.clone()),
                generate: false,
                workspace_dir: Some(workspace.clone()),
            },
            Command::Contribute {
                repository: "owner/repo".into(),
                issue_number: 20,
                proposal: None,
                generate: true,
                workspace_dir: None,
            },
        ];

        for command in commands {
            let expected = if matches!(command, Command::Prepare { .. }) {
                Outcome::Cancelled
            } else {
                Outcome::Completed
            };
            assert_eq!(dispatch_with(command, &mut executor).unwrap(), expected);
        }

        assert_eq!(
            executor.0,
            vec![
                Invocation::Start("owner/repo".into(), 42),
                Invocation::Resume(workspace.clone(), Some("alternate".into())),
                Invocation::Inspect("local repo".into()),
                Invocation::Discover("owner/repo".into()),
                Invocation::Plan("owner/repo".into(), 17),
                Invocation::Prepare("owner/repo".into(), 18, Some(workspace.clone())),
                Invocation::Contribute(
                    "owner/repo".into(),
                    19,
                    Some(proposal),
                    false,
                    Some(workspace)
                ),
                Invocation::Contribute("owner/repo".into(), 20, None, true, None),
            ]
        );
    }

    #[test]
    fn dispatcher_returns_executor_errors_unchanged() {
        struct FailingExecutor;
        impl CommandExecutor for FailingExecutor {
            fn start(&mut self, _: String, _: u64) -> Result<(), String> {
                unreachable!()
            }
            fn resume(&mut self, _: PathBuf, _: Option<PathBuf>) -> Result<(), String> {
                unreachable!()
            }
            fn inspect(&mut self, _: String) -> Result<(), String> {
                Err("execution failed".into())
            }
            fn discover(&mut self, _: String) -> Result<(), String> {
                unreachable!()
            }
            fn plan(&mut self, _: String, _: u64) -> Result<(), String> {
                unreachable!()
            }
            fn prepare(
                &mut self,
                _: String,
                _: u64,
                _: Option<PathBuf>,
            ) -> Result<Outcome, String> {
                unreachable!()
            }
            fn contribute(
                &mut self,
                _: String,
                _: u64,
                _: Option<PathBuf>,
                _: bool,
                _: Option<PathBuf>,
            ) -> Result<(), String> {
                unreachable!()
            }
        }

        assert_eq!(
            dispatch_with(
                Command::Inspect {
                    repository: "repo".into()
                },
                &mut FailingExecutor
            ),
            Err("execution failed".into())
        );
    }
}
