use crate::application::verified_git::Error as GitError;
use crate::github::{GitHubClient, GitHubRepository};
use crate::intelligence::plan::PlanInput;
use crate::planning::ContributionPlan;
use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions as CapOpenOptions, OpenOptionsExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};
use std::fs;
#[cfg(test)]
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
mod receipts;

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum ReceiptError {
    Missing,
    Unavailable,
    NotBelowRoot,
    Unsafe,
    Corrupt,
    Conflict,
    Publication,
    #[cfg(not(windows))]
    Unsupported,
}

pub(crate) fn retained_receipt(root: &Path, path: &Path) -> Result<String, ReceiptError> {
    #[cfg(windows)]
    {
        let absolute = |p: &Path| std::path::absolute(p).map_err(|_| ReceiptError::Unavailable);
        receipts::lookup(&absolute(root)?, &absolute(path)?)
    }
    #[cfg(not(windows))]
    {
        let _ = (root, path);
        Err(ReceiptError::Unsupported)
    }
}

pub const PLAN_SCHEMA_VERSION: u32 = 1;
const WORKSPACE_SCHEMA_VERSION: u32 = 1;
const MAX_PLAN_METADATA_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePreview {
    pub path: PathBuf,
    pub checkout_path: PathBuf,
    pub branch: String,
}

pub struct WorkspaceResult {
    pub path: PathBuf,
    pub checkout_path: PathBuf,
    pub plan_path: PathBuf,
    pub branch: String,
    pub commit: String,
    pub git_status: String,
    // These are the in-process identity anchor for read-only validation. Keep them private so
    // callers can consume preparation results but cannot construct a trusted result themselves.
    workspace_capability: Dir,
    workspace_parent_capability: Dir,
    workspace_name: OsString,
    metadata_capability: Dir,
    checkout_capability: Dir,
    manifest_sha256: String,
    plan_sha256: String,
    patch_input: Option<PlanInput>,
}

/// A blocked resume carries diagnostics or bounded Git status entries, never workspace handles.
#[derive(Debug)]
pub(crate) enum ResumeBlock {
    ReceiptMismatch,
    Identity(String),
    RevisionChanged,
    GitUnavailable(GitError),
    LocalChanges(Vec<LocalChange>),
}

#[derive(Debug)]
pub(crate) struct LocalChange {
    pub index: char,
    pub worktree: char,
    pub path: String,
    pub from: Option<String>,
}

fn parse_status(bytes: &[u8]) -> Result<Vec<LocalChange>, ResumeBlock> {
    let invalid = || ResumeBlock::GitUnavailable(GitError::Protocol);
    if bytes.len() > 64 * 1024 {
        return Err(ResumeBlock::GitUnavailable(GitError::Limit));
    }
    if !bytes.is_empty() && !bytes.ends_with(&[0]) {
        return Err(invalid());
    }
    let status = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let mut records = status.split_terminator('\0');
    let mut changes = Vec::new();
    while let Some(record) = records.next() {
        let [index, worktree, b' ', ..] = record.as_bytes() else {
            return Err(invalid());
        };
        // Porcelain v1 -z folds dirty submodules into M. Ignored files aren't requested.
        let valid = matches!(
            (*index, *worktree),
            (b' ', b'M' | b'T' | b'A' | b'D' | b'R' | b'C')
                | (b'M' | b'T' | b'A' | b'R' | b'C', b' ' | b'M' | b'T' | b'D')
                | (b'D', b' ')
                | (b'A', b'A' | b'U')
                | (b'D', b'D' | b'U')
                | (b'U', b'A' | b'D' | b'U')
                | (b'?', b'?')
        );
        if record.len() == 3 || !valid {
            return Err(invalid());
        }
        // Porcelain v1 -z puts the destination first, then the original name.
        let from = if matches!(index, b'R' | b'C') || matches!(worktree, b'R' | b'C') {
            Some(
                records
                    .next()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(invalid)?
                    .to_owned(),
            )
        } else {
            None
        };
        changes.push(LocalChange {
            index: char::from(*index),
            worktree: char::from(*worktree),
            path: record[3..].to_owned(),
            from,
        });
    }
    Ok(changes)
}

impl ResumeBlock {
    pub(crate) fn message(self) -> String {
        match self {
            Self::ReceiptMismatch => "Preparation receipt mismatch. Check the workspace path and original receipt. Do not trust replacement metadata.".into(),
            Self::Identity(message) => message,
            Self::GitUnavailable(GitError::Protocol) =>
                "Git returned incomplete or undecodable status. Inspect changes manually.".into(),
            Self::GitUnavailable(GitError::Limit) =>
                "Git exceeded the 64 KiB output limit on stdout or stderr. Inspect local changes manually or prepare a separate workspace.".into(),
            Self::GitUnavailable(GitError::Timeout) =>
                "Git verification timed out. Check that the workspace is accessible and retry when Git is idle.".into(),
            Self::GitUnavailable(GitError::Unavailable) =>
                "Could not verify checkout. Check that Git is available and the workspace is on its prepared branch.".into(),
            Self::GitUnavailable(error) => git_process_error("verification", error),
            Self::RevisionChanged => {
                "Current branch or HEAD differs from preparation. Inspect the checkout manually."
                    .into()
            }
            Self::LocalChanges(entries) => {
                debug_assert!(!entries.is_empty());
                "Git reports existing changes. Preserve your work and use a clean prepared checkout.".into()
            }
        }
    }
}

impl WorkspaceResult {
    /// The contributor keeps this commitment independently of mutable workspace files.
    pub(crate) fn receipt(&self) -> Result<String, String> {
        let git = open_prepared_directory(
            &self.checkout_capability,
            OsStr::new(".git"),
            "Git directory",
        )?;
        for (dir, name) in [
            (&git, "commondir"),
            (&git, "config.worktree"),
            (&self.metadata_capability, "global-config-disabled"),
        ] {
            if !matches!(dir.symlink_metadata(name), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            {
                return Err(
                    "Unexpected Git configuration or hook path. Use a fresh preparation.".into(),
                );
            }
        }
        let hooks = open_prepared_directory(
            &self.metadata_capability,
            OsStr::new("hooks-disabled"),
            "disabled hooks",
        )?;
        if hooks
            .entries()
            .map_err(|_| "Cannot verify disabled hooks")?
            .next()
            .is_some()
        {
            return Err("The disabled hooks directory must be empty.".into());
        }
        let config = read_child_file_nofollow(&git, OsStr::new("config"), 64 * 1024)?;
        let bytes = serde_json::to_vec(&(
            "hecate-preparation-v1",
            directory_object_identity(&self.workspace_parent_capability)?,
            &self.workspace_name,
            directory_object_identity(&self.workspace_capability)?,
            directory_object_identity(&self.metadata_capability)?,
            directory_object_identity(&self.checkout_capability)?,
            directory_object_identity(&git)?,
            directory_object_identity(&hooks)?,
            metadata_sha256(&config),
            &self.manifest_sha256,
            &self.plan_sha256,
        ))
        .map_err(|_| "Could not encode workspace identity")?;
        Ok(metadata_sha256(&bytes))
    }

    pub(crate) fn resume(
        path: &Path,
        receipt: &str,
    ) -> Result<(Self, ContributionPlan), ResumeBlock> {
        let (mut result, plan) = Self::verify_preparation(path, receipt)?;
        result.require_clean(receipt, true)?;
        result.git_status = format!("## {}", result.branch);
        Ok((result, plan))
    }

    // Keep the intermediate handles private until Git eligibility is established.
    fn verify_preparation(
        path: &Path,
        receipt: &str,
    ) -> Result<(Self, ContributionPlan), ResumeBlock> {
        use ResumeBlock::Identity;
        if receipt.len() != 64 || !receipt.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Identity("Use the full preparation receipt saved outside the workspace. If unavailable, prepare in a fresh directory.".into()));
        }
        let path =
            std::path::absolute(path).map_err(|_| Identity("Invalid workspace path".into()))?;
        let parent = path
            .parent()
            .ok_or_else(|| Identity("Select the issue workspace directory".into()))?;
        let name = path
            .file_name()
            .ok_or_else(|| Identity("Missing workspace name".into()))?
            .to_owned();
        let root = Dir::open_ambient_dir(parent, ambient_authority())
            .map_err(|_| Identity("Cannot open workspace parent".into()))?;
        let workspace =
            open_prepared_directory(&root, &name, "issue workspace").map_err(Identity)?;
        let metadata =
            open_prepared_directory(&workspace, OsStr::new(".hecate"), "prepared metadata")
                .map_err(Identity)?;
        let checkout =
            open_prepared_directory(&workspace, OsStr::new("repository"), "prepared checkout")
                .map_err(Identity)?;
        let manifest =
            read_child_file_nofollow(&metadata, OsStr::new("workspace-v1.json"), 64 * 1024)
                .map_err(|reason| {
                    Identity(format!(
                        "Could not safely read the workspace manifest. {reason}"
                    ))
                })?;
        let bytes = read_child_file_nofollow(
            &metadata,
            OsStr::new("plan-v1.json"),
            MAX_PLAN_METADATA_BYTES as usize,
        )
        .map_err(|reason| {
            Identity(format!(
                "Could not safely read the saved contribution plan. {reason}"
            ))
        })?;
        let mut result = Self {
            checkout_path: path.join("repository"),
            plan_path: path.join(".hecate/plan-v1.json"),
            path,
            workspace_capability: workspace,
            workspace_parent_capability: root,
            workspace_name: name,
            metadata_capability: metadata,
            checkout_capability: checkout,
            manifest_sha256: metadata_sha256(&manifest),
            plan_sha256: metadata_sha256(&bytes),
            patch_input: None,
            branch: String::new(),
            commit: String::new(),
            git_status: String::new(),
        };
        if result.receipt().map_err(Identity)? != receipt {
            return Err(ResumeBlock::ReceiptMismatch);
        }
        let plan = decode_plan(&bytes).map_err(Identity)?;
        if plan.issue_body_sha256.is_none() {
            return Err(Identity("This older plan lacks a full issue description digest. Keep the existing workspace and prepare a fresh copy in another directory.".into()));
        }
        let verified = validate_prepared_workspace_capabilities(
            &result.workspace_parent_capability,
            &result.workspace_name,
            &result.workspace_capability,
            &result.metadata_capability,
            &result.checkout_capability,
            &result.manifest_sha256,
            &result.plan_sha256,
            &plan.repository_url,
            plan.issue_number,
            ".hecate/plan-v1.json",
        )
        .map_err(Identity)?;
        result.branch = verified.branch;
        result.commit = verified.checkout_commit;
        Ok((result, plan))
    }

    pub(crate) fn check_plan(&self, plan: &ContributionPlan) -> Result<(), String> {
        if metadata_sha256(&encode_plan(plan)?) != self.plan_sha256 {
            return Err("Plan differs from the reviewed workspace plan.".into());
        }
        Ok(())
    }

    pub(crate) fn changes(&self, receipt: &str) -> Result<Vec<String>, String> {
        Ok(self
            .inspect_git(receipt, false)
            .map_err(ResumeBlock::message)?
            .into_iter()
            .map(|e| format!("{}{} {}", e.index, e.worktree, e.path))
            .collect())
    }

    fn check_bindings(&self, receipt: &str) -> Result<(), String> {
        ensure_workspace_path_binding(
            self.path.parent().ok_or("Missing parent")?,
            &self.workspace_parent_capability,
        )?;
        ensure_directory_entry_identity(
            &self.workspace_parent_capability,
            &self.workspace_name,
            &self.workspace_capability,
            "workspace",
        )?;
        for (name, dir) in [
            (".hecate", &self.metadata_capability),
            ("repository", &self.checkout_capability),
        ] {
            ensure_directory_entry_identity(
                &self.workspace_capability,
                OsStr::new(name),
                dir,
                name,
            )?;
        }
        if self.receipt()? != receipt {
            return Err(
                "Workspace or Git configuration changed. Stop and inspect it manually.".into(),
            );
        }
        Ok(())
    }

    fn inspect_git(
        &self,
        receipt: &str,
        detect_renames: bool,
    ) -> Result<Vec<LocalChange>, ResumeBlock> {
        self.check_bindings(receipt)
            .map_err(ResumeBlock::Identity)?;
        let preview = WorkspacePreview {
            path: self.path.clone(),
            checkout_path: self.checkout_path.clone(),
            branch: self.branch.clone(),
        };
        if checkout_text(&preview, ["symbolic-ref", "HEAD"]).map_err(ResumeBlock::GitUnavailable)?
            != format!("refs/heads/{}", self.branch)
            || checkout_text(&preview, ["rev-parse", "HEAD"])
                .map_err(ResumeBlock::GitUnavailable)?
                != self.commit
        {
            return Err(ResumeBlock::RevisionChanged);
        }
        // Only a resume report needs rename pairs. Patch checks compare individual paths.
        let status = checkout_bytes(
            &preview,
            [
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                if detect_renames {
                    "--find-renames=100%"
                } else {
                    "--no-renames"
                },
                "--ignore-submodules=none",
            ],
        )
        .map_err(ResumeBlock::GitUnavailable)?;
        parse_status(&status)
    }

    pub(crate) fn check_clean(&self, receipt: &str) -> Result<(), String> {
        self.require_clean(receipt, false)
            .map_err(ResumeBlock::message)
    }

    fn require_clean(&self, receipt: &str, detect_renames: bool) -> Result<(), ResumeBlock> {
        let changes = self.inspect_git(receipt, detect_renames)?;
        if !changes.is_empty() {
            return Err(ResumeBlock::LocalChanges(changes));
        }
        Ok(())
    }

    pub(crate) fn patch_input(&self) -> Option<&PlanInput> {
        self.patch_input.as_ref()
    }

    pub(crate) fn validation_capabilities(&self) -> (&Dir, &Dir, &OsStr, &Dir, &Dir, &str, &str) {
        (
            &self.workspace_capability,
            &self.workspace_parent_capability,
            &self.workspace_name,
            &self.metadata_capability,
            &self.checkout_capability,
            &self.manifest_sha256,
            &self.plan_sha256,
        )
    }
}

impl std::fmt::Debug for WorkspaceResult {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WorkspaceResult")
            .field("path", &self.path)
            .field("checkout_path", &self.checkout_path)
            .field("plan_path", &self.plan_path)
            .field("branch", &self.branch)
            .field("commit", &self.commit)
            .field("git_status", &self.git_status)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredContributionPlan {
    pub schema_version: u32,
    pub plan: ContributionPlan,
}

#[derive(Serialize)]
struct StoredContributionPlanRef<'a> {
    schema_version: u32,
    plan: &'a ContributionPlan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WorkspaceManifest {
    schema_version: u32,
    repository_url: String,
    issue_number: u64,
    branch: String,
    base_branch: String,
    base_commit: String,
    prepared_at_unix_seconds: u64,
    checkout_path: String,
    plan_path: String,
    initial_git_status: String,
}

pub fn default_workspace_root() -> PathBuf {
    let configured = std::env::var_os("HECATE_WORKSPACE_DIR");
    let home = ["LOCALAPPDATA", "USERPROFILE", "HOME"]
        .into_iter()
        .find_map(|name| nonblank_configured_path(std::env::var_os(name)));
    workspace_root_from_config(configured, home, std::env::temp_dir())
}

fn workspace_root_from_config(
    configured: Option<OsString>,
    home: Option<PathBuf>,
    temp_dir: PathBuf,
) -> PathBuf {
    nonblank_configured_path(configured)
        .unwrap_or_else(|| home.unwrap_or(temp_dir).join(".hecate").join("workspaces"))
}

fn nonblank_configured_path(value: Option<OsString>) -> Option<PathBuf> {
    value
        .filter(|value| !value.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
}

pub(crate) fn workspace_destination(
    repository: &GitHubRepository,
    issue_number: u64,
    root: &Path,
) -> Result<WorkspacePreview, String> {
    validate_repository(repository)?;
    if issue_number == 0 {
        return Err("Issue number must be greater than zero".to_string());
    }
    let branch = format!("hecate/issue-{issue_number}");
    if root.as_os_str().is_empty() || root.to_str().is_none() {
        return Err("Workspace root must be a nonempty UTF-8 path".into());
    }
    let owner = root.join(workspace_component("owner", &repository.owner)?);
    let parent = owner.join(workspace_component("repo", &repository.name)?);
    for directory in [root, &owner, &parent] {
        match fs::symlink_metadata(directory) {
            Ok(metadata) if !metadata.is_dir() || is_reparse_file(&metadata) => {
                return Err(format!(
                    "Workspace parent must be a directory without a link or reparse point: {}",
                    directory.display()
                ));
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!(
                    "Cannot inspect workspace parent {}. Check folder permissions.",
                    directory.display()
                ));
            }
            _ => {}
        }
    }
    let path = parent.join(format!("issue-{issue_number}"));
    Ok(WorkspacePreview {
        checkout_path: path.join("repository"),
        path,
        branch,
    })
}

fn existing_destination(path: &Path) -> String {
    format!(
        "A destination already exists at {} and will not be overwritten. Preparation may be incomplete. If this is your issue folder, choose Resume to verify it with the original receipt. Otherwise keep it and prepare a separate copy with --workspace-dir.",
        path.display()
    )
}

pub fn preview_workspace(
    repository: &GitHubRepository,
    issue_number: u64,
    root: &Path,
) -> Result<WorkspacePreview, String> {
    let preview = workspace_destination(repository, issue_number, root)?;
    let path = &preview.path;
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(format!(
                "Cannot inspect workspace destination {}. Check folder permissions.",
                path.display()
            ));
        }
        Ok(_) => return Err(existing_destination(path)),
    }
    Ok(preview)
}

// Only the new-clone path hands a receipt to the store. Resume never constructs this.
struct OriginalPreparation {
    workspace: WorkspaceResult,
    receipt: String,
}

pub(crate) struct PreparedWorkspace {
    pub workspace: WorkspaceResult,
    pub receipt: String,
    pub retention: Result<(), ReceiptError>,
}

pub(crate) fn prepare_approved(
    repository: &GitHubRepository,
    issue_number: u64,
    plan: &ContributionPlan,
    input: Option<PlanInput>,
    root: &Path,
) -> Result<PreparedWorkspace, String> {
    let create =
        |plan: &ContributionPlan| create_workspace(repository, issue_number, plan, root, true);
    prepare_with(plan, input, create, |original| {
        #[cfg(windows)]
        {
            receipts::save(root, original)
        }
        #[cfg(not(windows))]
        {
            let _ = original;
            Err(ReceiptError::Unsupported)
        }
    })
}

fn prepare_with(
    plan: &ContributionPlan,
    input: Option<PlanInput>,
    create: impl FnOnce(&ContributionPlan) -> Result<WorkspaceResult, String>,
    retain: impl FnOnce(&OriginalPreparation) -> Result<(), ReceiptError>,
) -> Result<PreparedWorkspace, String> {
    let workspace = match input {
        Some(input) => create_with_input(input, create),
        None => create(plan),
    }?;
    let receipt = workspace.receipt().map_err(|_| "Workspace created but its preparation receipt could not be established. Preserve the folder and prepare a new copy elsewhere. No patch was applied.")?;
    let original = OriginalPreparation { workspace, receipt };
    #[cfg(test)]
    tests::RETENTION_CALLS.with(|calls| calls.set(calls.get() + 1));
    let retention = retain(&original);
    Ok(PreparedWorkspace {
        workspace: original.workspace,
        receipt: original.receipt,
        retention,
    })
}

fn create_with_input(
    input: PlanInput,
    create: impl FnOnce(&ContributionPlan) -> Result<WorkspaceResult, String>,
) -> Result<WorkspaceResult, String> {
    let mut workspace = create(input.generated_plan().ok_or("Expected a generated plan")?)?;
    workspace.patch_input = Some(input);
    Ok(workspace)
}

fn create_workspace(
    repository: &GitHubRepository,
    issue_number: u64,
    plan: &ContributionPlan,
    root: &Path,
    approved: bool,
) -> Result<WorkspaceResult, String> {
    if !approved {
        return Err("Workspace creation was cancelled; no files were created".to_string());
    }
    validate_repository(repository)?;
    validate_plan_for_repository(plan, repository, issue_number)?;
    let preview = preview_workspace(repository, issue_number, root)?;
    let source_url = format!(
        "https://github.com/{}/{}.git",
        repository.owner, repository.name
    );
    create_workspace_from_source(repository, plan, &preview, &source_url)
}

fn create_workspace_from_source(
    repository: &GitHubRepository,
    plan: &ContributionPlan,
    preview: &WorkspacePreview,
    source_url: &str,
) -> Result<WorkspaceResult, String> {
    validate_branch_name(&repository.default_branch)?;
    validate_branch_name(&preview.branch)?;
    ensure_remote_branch_available(source_url, &preview.branch)?;
    let parent_path = preview
        .path
        .parent()
        .ok_or_else(|| "Workspace path has no parent directory".to_string())?;
    let workspace_name = preview
        .path
        .file_name()
        .ok_or_else(|| "Workspace path has no final component".to_string())?
        .to_os_string();
    fs::create_dir_all(parent_path).map_err(|_| {
        format!(
            "Could not create workspace parent at {}. Check folder permissions.",
            parent_path.display()
        )
    })?;
    // Keep the selected parent open before creating the issue directory and perform creation
    // relative to this handle. The local-CLI threat model excludes a malicious concurrent actor
    // with write access to this parent; mkdir and subsequent no-follow open are not atomic.
    let workspace_parent_capability = Dir::open_ambient_dir(parent_path, ambient_authority())
        .map_err(|_| {
            format!(
                "Could not open selected workspace parent at {}. Check folder permissions.",
                parent_path.display()
            )
        })?;
    workspace_parent_capability
        .create_dir(Path::new(&workspace_name))
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                existing_destination(&preview.path)
            } else {
                format!(
                    "Could not reserve workspace {}. Check folder permissions.",
                    preview.path.display()
                )
            }
        })?;
    // Acquire the exclusive child through its retained parent without following a symlink or
    // reparse point, then bind the entry to this open handle.
    let workspace_capability = open_prepared_directory(
        &workspace_parent_capability,
        &workspace_name,
        "new workspace",
    )?;

    workspace_capability.create_dir(".hecate").map_err(|_| {
        format!(
            "Workspace was reserved at {}, but metadata directory creation failed.",
            preview.path.display()
        )
    })?;
    let metadata_capability = open_prepared_directory(
        &workspace_capability,
        OsStr::new(".hecate"),
        "workspace metadata",
    )?;
    metadata_capability
        .create_dir("hooks-disabled")
        .map_err(|_| {
            format!(
                "Workspace was reserved at {}, but Git hook isolation could not be prepared.",
                preview.path.display()
            )
        })?;

    ensure_preparation_bindings(
        parent_path,
        &workspace_parent_capability,
        &workspace_name,
        &workspace_capability,
        &metadata_capability,
        None,
        "before Git clone",
    )?;
    let clone = git_workspace_command(
        None,
        &preview.path.join(".hecate"),
        [
            "clone",
            "--single-branch",
            "--branch",
            repository.default_branch.as_str(),
            source_url,
            preview.checkout_path.to_str().ok_or_else(|| {
                format!(
                    "Workspace path is not valid UTF-8: {}",
                    preview.checkout_path.display()
                )
            })?,
        ],
    );
    let clone_output = match clone {
        Ok(output) => output,
        Err(error) => {
            let error = git_process_error("clone", error);
            return Err(format!(
                "Git clone failed; the reserved workspace was kept for inspection at {}: {error}",
                preview.path.display()
            ));
        }
    };
    ensure_success("clone repository", clone_output).map_err(|error| {
        format!(
            "{error}; the reserved workspace was kept for inspection at {}",
            preview.path.display()
        )
    })?;
    ensure_preparation_bindings(
        parent_path,
        &workspace_parent_capability,
        &workspace_name,
        &workspace_capability,
        &metadata_capability,
        None,
        "after Git clone",
    )?;

    let checkout_capability =
        open_dir_child_nofollow(&workspace_capability, OsStr::new("repository"))
            .map_err(|_| "Could not safely open the new checkout")?;
    ensure_directory_entry_identity(
        &workspace_capability,
        OsStr::new("repository"),
        &checkout_capability,
        "new checkout",
    )?;

    ensure_preparation_bindings(
        parent_path,
        &workspace_parent_capability,
        &workspace_name,
        &workspace_capability,
        &metadata_capability,
        Some(&checkout_capability),
        "before branch creation",
    )?;
    let switch = git_workspace_command(
        Some(&preview.checkout_path),
        &preview.path.join(".hecate"),
        [
            "switch",
            "--create",
            preview.branch.as_str(),
            repository.commit.as_str(),
        ],
    )
    .map_err(|error| {
        format!(
            "Could not create contribution branch; workspace remains at {}: {}",
            preview.path.display(),
            git_process_error("switch", error)
        )
    })?;
    ensure_success("create contribution branch", switch)
        .map_err(|error| format!("{error}; workspace remains at {}", preview.path.display()))?;
    ensure_preparation_bindings(
        parent_path,
        &workspace_parent_capability,
        &workspace_name,
        &workspace_capability,
        &metadata_capability,
        Some(&checkout_capability),
        "after branch creation",
    )?;

    ensure_preparation_bindings(
        parent_path,
        &workspace_parent_capability,
        &workspace_name,
        &workspace_capability,
        &metadata_capability,
        Some(&checkout_capability),
        "before reading Git status",
    )?;
    let origin = preparation_text(preview, ["config", "--local", "--get", "remote.origin.url"])?;
    ensure_preparation_bindings(
        parent_path,
        &workspace_parent_capability,
        &workspace_name,
        &workspace_capability,
        &metadata_capability,
        Some(&checkout_capability),
        "after reading Git origin",
    )?;
    if origin != source_url
        && !(Path::new(source_url).is_absolute() && Path::new(&origin) == Path::new(source_url))
    {
        return Err(format!(
            "Checkout origin differs from the selected source. Inspect {}",
            preview.path.display()
        ));
    }
    let commit = preparation_text(preview, ["rev-parse", "HEAD"])?;
    ensure_preparation_bindings(
        parent_path,
        &workspace_parent_capability,
        &workspace_name,
        &workspace_capability,
        &metadata_capability,
        Some(&checkout_capability),
        "after reading Git commit",
    )?;
    if !commit.eq_ignore_ascii_case(&repository.commit) {
        return Err(format!(
            "Prepared branch is at commit {commit}, not the analyzed repository commit {}; workspace remains at {}",
            repository.commit,
            preview.path.display()
        ));
    }
    let branch = preparation_text(preview, ["branch", "--show-current"])?;
    ensure_preparation_bindings(
        parent_path,
        &workspace_parent_capability,
        &workspace_name,
        &workspace_capability,
        &metadata_capability,
        Some(&checkout_capability),
        "after reading Git branch",
    )?;
    if branch != preview.branch {
        return Err(format!(
            "Checkout is not on the previewed branch {}. Inspect {}",
            preview.branch,
            preview.path.display()
        ));
    }
    let git_status = verify_clean_checkout(preview)?;
    ensure_preparation_bindings(
        parent_path,
        &workspace_parent_capability,
        &workspace_name,
        &workspace_capability,
        &metadata_capability,
        Some(&checkout_capability),
        "after reading Git status",
    )?;
    let plan_path = preview.path.join(".hecate").join("plan-v1.json");
    let expected_plan_bytes = encode_plan(plan)?;
    write_child_new(
        &metadata_capability,
        OsStr::new("plan-v1.json"),
        &expected_plan_bytes,
    )?;
    verify_child_bytes(
        &metadata_capability,
        OsStr::new("plan-v1.json"),
        &expected_plan_bytes,
        MAX_PLAN_METADATA_BYTES as usize,
    )?;
    let prepared_at_unix_seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("System clock error while recording workspace: {error}"))?
        .as_secs();
    let manifest = WorkspaceManifest {
        schema_version: WORKSPACE_SCHEMA_VERSION,
        repository_url: repository.url.clone(),
        issue_number: plan.issue_number,
        branch: branch.clone(),
        base_branch: repository.default_branch.clone(),
        base_commit: commit.clone(),
        prepared_at_unix_seconds,
        checkout_path: "repository".to_string(),
        plan_path: ".hecate/plan-v1.json".to_string(),
        initial_git_status: git_status.clone(),
    };
    let expected_manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| format!("Could not serialize workspace manifest: {error}"))?;
    write_child_new(
        &metadata_capability,
        OsStr::new("workspace-v1.json"),
        &expected_manifest_bytes,
    )
    .map_err(|error| {
        format!(
            "Workspace remains at {}, but its audit manifest could not be written: {error}",
            preview.path.display()
        )
    })?;

    verify_child_bytes(
        &metadata_capability,
        OsStr::new("workspace-v1.json"),
        &expected_manifest_bytes,
        64 * 1024,
    )?;
    verify_child_bytes(
        &metadata_capability,
        OsStr::new("plan-v1.json"),
        &expected_plan_bytes,
        MAX_PLAN_METADATA_BYTES as usize,
    )?;
    ensure_workspace_path_binding(parent_path, &workspace_parent_capability)?;
    ensure_directory_entry_identity(
        &workspace_parent_capability,
        &workspace_name,
        &workspace_capability,
        "workspace before identity issuance",
    )?;
    ensure_directory_entry_identity(
        &workspace_capability,
        OsStr::new("repository"),
        &checkout_capability,
        "checkout before identity issuance",
    )?;
    ensure_directory_entry_identity(
        &workspace_capability,
        OsStr::new(".hecate"),
        &metadata_capability,
        "metadata before identity issuance",
    )?;

    Ok(WorkspaceResult {
        path: preview.path.clone(),
        checkout_path: preview.checkout_path.clone(),
        plan_path,
        branch,
        commit,
        git_status,
        workspace_capability,
        workspace_parent_capability,
        workspace_name,
        metadata_capability,
        checkout_capability,
        manifest_sha256: metadata_sha256(&expected_manifest_bytes),
        plan_sha256: metadata_sha256(&expected_plan_bytes),
        patch_input: None,
    })
}

#[cfg(test)]
pub(crate) fn preview_workspace_for_tests(
    repository: &GitHubRepository,
    issue_number: u64,
    root: &Path,
) -> Result<WorkspacePreview, String> {
    preview_workspace(repository, issue_number, root)
}

#[cfg(test)]
pub(crate) fn create_workspace_from_source_for_tests(
    repository: &GitHubRepository,
    plan: &ContributionPlan,
    preview: &WorkspacePreview,
    source_url: &str,
) -> Result<WorkspaceResult, String> {
    create_workspace_from_source(repository, plan, preview, source_url)
}

#[cfg(test)]
pub fn save_plan(path: &Path, plan: &ContributionPlan) -> Result<(), String> {
    write_json_bytes_new(path, &encode_plan(plan)?)
}

pub(crate) fn encode_plan(plan: &ContributionPlan) -> Result<Vec<u8>, String> {
    if plan.change_justification_format
        != Some(crate::planning::PlanChangeJustificationFormat::TruncationReasonsV1)
    {
        return Err("Newly encoded plans must use current change-justification metadata".into());
    }
    validate_plan(plan)?;
    let stored = StoredContributionPlanRef {
        schema_version: PLAN_SCHEMA_VERSION,
        plan,
    };
    let mut writer = LimitedPlanWriter {
        bytes: Vec::with_capacity(64 * 1024),
        limit: MAX_PLAN_METADATA_BYTES as usize,
        exceeded: false,
    };
    if let Err(error) = serde_json::to_writer(&mut writer, &stored) {
        if writer.exceeded {
            return Err("Serialized contribution plan exceeds the 2 MiB metadata limit".into());
        }
        return Err(format!("Could not serialize contribution plan: {error}"));
    }
    Ok(writer.bytes)
}

struct LimitedPlanWriter {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl Write for LimitedPlanWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let remaining = self.limit.saturating_sub(self.bytes.len());
        if bytes.len() > remaining {
            self.exceeded = true;
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "contribution plan size limit exceeded",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
pub fn load_plan(path: &Path) -> Result<ContributionPlan, String> {
    let metadata = fs::metadata(path)
        .map_err(|error| format!("Could not inspect stored contribution plan: {error}"))?;
    if metadata.len() > MAX_PLAN_METADATA_BYTES {
        return Err("Stored contribution plan exceeds the 2 MiB metadata limit".into());
    }
    let mut content = Vec::with_capacity(metadata.len() as usize);
    OpenOptions::new()
        .read(true)
        .open(path)
        .and_then(|file| {
            file.take(MAX_PLAN_METADATA_BYTES + 1)
                .read_to_end(&mut content)
        })
        .map_err(|error| format!("Could not read stored contribution plan: {error}"))?;
    if content.len() as u64 > MAX_PLAN_METADATA_BYTES {
        return Err("Stored contribution plan exceeds the 2 MiB metadata limit".into());
    }
    decode_plan(&content)
}

pub(crate) fn decode_plan(content: &[u8]) -> Result<ContributionPlan, String> {
    if content.len() as u64 > MAX_PLAN_METADATA_BYTES {
        return Err("Stored contribution plan exceeds the 2 MiB metadata limit".into());
    }
    let stored: StoredContributionPlan = serde_json::from_slice(content)
        .map_err(|error| format!("Could not decode stored contribution plan: {error}"))?;
    if stored.schema_version != PLAN_SCHEMA_VERSION {
        return Err(format!(
            "Unsupported contribution plan schema version {}; expected {}",
            stored.schema_version, PLAN_SCHEMA_VERSION
        ));
    }
    validate_plan(&stored.plan)?;
    Ok(stored.plan)
}

/// Validate that a tool session points at the checkout and approved plan recorded when HECATE
/// prepared this workspace. The returned path is canonical and is suitable for capability roots.
pub fn validate_prepared_workspace(
    checkout_path: &Path,
    repository_url: &str,
    issue_number: u64,
    plan_artifact_id: &str,
) -> Result<PathBuf, String> {
    let checkout = fs::canonicalize(checkout_path)
        .map_err(|error| format!("Could not resolve approved workspace checkout: {error}"))?;
    let workspace = checkout
        .parent()
        .ok_or_else(|| "Workspace checkout has no workspace parent".to_string())?;
    let workspace = fs::canonicalize(workspace)
        .map_err(|error| format!("Could not resolve approved workspace: {error}"))?;
    let workspace_dir = Dir::open_ambient_dir(&workspace, ambient_authority())
        .map_err(|error| format!("Could not open prepared workspace metadata root: {error}"))?;
    let metadata_type = workspace_dir
        .symlink_metadata(".hecate")
        .map_err(|error| format!("Could not inspect workspace metadata directory: {error}"))?;
    if metadata_type.file_type().is_symlink() || !metadata_type.is_dir() {
        return Err("Workspace metadata directory is not a regular directory".into());
    }
    let manifest_type = workspace_dir
        .symlink_metadata(".hecate/workspace-v1.json")
        .map_err(|error| format!("Could not inspect workspace approval manifest: {error}"))?;
    if manifest_type.file_type().is_symlink() || !manifest_type.is_file() {
        return Err("Workspace approval manifest is not a regular file".into());
    }
    let manifest_bytes =
        read_workspace_metadata(&workspace_dir, ".hecate/workspace-v1.json", 64 * 1024)?;
    let manifest: WorkspaceManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("Could not decode workspace approval manifest: {error}"))?;
    if manifest.schema_version != WORKSPACE_SCHEMA_VERSION
        || manifest.checkout_path != "repository"
        || manifest.plan_path != ".hecate/plan-v1.json"
        || manifest.issue_number != issue_number
        || manifest.plan_path != plan_artifact_id
    {
        return Err(
            "Workspace manifest does not match the approved issue and plan reference".into(),
        );
    }
    let (expected_owner, expected_name) = GitHubClient::parse_repository(repository_url)?;
    let (manifest_owner, manifest_name) = GitHubClient::parse_repository(&manifest.repository_url)?;
    if !expected_owner.eq_ignore_ascii_case(&manifest_owner)
        || !expected_name.eq_ignore_ascii_case(&manifest_name)
    {
        return Err("Workspace manifest belongs to a different GitHub repository".into());
    }
    let expected_checkout = fs::canonicalize(workspace.join("repository"))
        .map_err(|error| format!("Could not validate workspace checkout: {error}"))?;
    if checkout != expected_checkout {
        return Err("Requested checkout does not match the workspace manifest".into());
    }
    let plan_type = workspace_dir
        .symlink_metadata(&manifest.plan_path)
        .map_err(|error| format!("Could not inspect stored contribution plan: {error}"))?;
    if plan_type.file_type().is_symlink() || !plan_type.is_file() {
        return Err("Stored contribution plan is not a regular file".into());
    }
    let plan_bytes = read_workspace_metadata(
        &workspace_dir,
        &manifest.plan_path,
        MAX_PLAN_METADATA_BYTES as usize,
    )?;
    let plan = decode_plan(&plan_bytes)?;
    if plan.issue_number != issue_number {
        return Err("Stored contribution plan does not match the selected issue".into());
    }
    let (plan_owner, plan_name) = GitHubClient::parse_repository(&plan.repository_url)?;
    if !expected_owner.eq_ignore_ascii_case(&plan_owner)
        || !expected_name.eq_ignore_ascii_case(&plan_name)
    {
        return Err("Stored contribution plan belongs to a different repository".into());
    }
    Ok(checkout)
}

/// Validate metadata through the exact capabilities retained by workspace preparation. The
/// checkout entry is opened relative to the held workspace handle and compared with the held
/// checkout handle; no path lookup is used to re-establish either identity.
pub(crate) fn validate_prepared_workspace_capabilities(
    workspace_parent_capability: &Dir,
    workspace_name: &OsStr,
    workspace_capability: &Dir,
    metadata_capability: &Dir,
    checkout_capability: &Dir,
    expected_manifest_sha256: &str,
    expected_plan_sha256: &str,
    repository_url: &str,
    issue_number: u64,
    plan_artifact_id: &str,
) -> Result<VerifiedWorkspaceMetadata, String> {
    ensure_directory_entry_identity(
        workspace_parent_capability,
        workspace_name,
        workspace_capability,
        "prepared workspace",
    )?;
    ensure_directory_entry_identity(
        workspace_capability,
        OsStr::new(".hecate"),
        metadata_capability,
        "prepared metadata",
    )?;
    let metadata_dir = metadata_capability;
    let manifest_bytes =
        read_child_file_nofollow(&metadata_dir, OsStr::new("workspace-v1.json"), 64 * 1024)?;
    let manifest: WorkspaceManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|_| "Could not decode prepared workspace manifest".to_string())?;
    if metadata_sha256(&manifest_bytes) != expected_manifest_sha256 {
        return Err("Prepared workspace manifest changed after workspace creation".into());
    }
    if manifest.schema_version != WORKSPACE_SCHEMA_VERSION
        || manifest.checkout_path != "repository"
        || manifest.plan_path != ".hecate/plan-v1.json"
        || manifest.issue_number != issue_number
        || manifest.plan_path != plan_artifact_id
    {
        return Err(
            "Workspace manifest does not match the approved issue and plan reference".into(),
        );
    }
    let (expected_owner, expected_name) = GitHubClient::parse_repository(repository_url)?;
    let (manifest_owner, manifest_name) = GitHubClient::parse_repository(&manifest.repository_url)?;
    if !expected_owner.eq_ignore_ascii_case(&manifest_owner)
        || !expected_name.eq_ignore_ascii_case(&manifest_name)
    {
        return Err("Workspace manifest belongs to a different GitHub repository".into());
    }
    let checkout_entry = open_dir_child_nofollow(workspace_capability, OsStr::new("repository"))
        .map_err(|_| "Prepared checkout entry is missing or unsafe".to_string())?;
    if !same_directory_object(&checkout_entry, checkout_capability)? {
        return Err("Prepared checkout capability does not match its workspace entry".into());
    }
    let plan_bytes = read_child_file_nofollow(
        &metadata_dir,
        OsStr::new("plan-v1.json"),
        MAX_PLAN_METADATA_BYTES as usize,
    )?;
    let plan = decode_plan(&plan_bytes)?;
    if metadata_sha256(&plan_bytes) != expected_plan_sha256 {
        return Err("Approved contribution plan changed after workspace creation".into());
    }
    if plan.issue_number != issue_number {
        return Err("Stored contribution plan does not match the selected issue".into());
    }
    let (plan_owner, plan_name) = GitHubClient::parse_repository(&plan.repository_url)?;
    if !expected_owner.eq_ignore_ascii_case(&plan_owner)
        || !expected_name.eq_ignore_ascii_case(&plan_name)
    {
        return Err("Stored contribution plan belongs to a different repository".into());
    }
    Ok(VerifiedWorkspaceMetadata {
        branch: manifest.branch,
        checkout_commit: manifest.base_commit,
    })
}

/// Metadata parsed from the manifest only after its bytes and workspace capabilities have been
/// verified against the preparation-time identity anchor.
pub(crate) struct VerifiedWorkspaceMetadata {
    pub(crate) branch: String,
    pub(crate) checkout_commit: String,
}

fn ensure_workspace_path_binding(path: &Path, expected_parent: &Dir) -> Result<(), String> {
    let observed = Dir::open_ambient_dir(path, ambient_authority())
        .map_err(|_| "Selected workspace parent path is no longer available".to_string())?;
    if !same_directory_object(&observed, expected_parent)? {
        return Err("Selected workspace parent path changed during preparation".into());
    }
    Ok(())
}

fn ensure_preparation_bindings(
    parent_path: &Path,
    parent: &Dir,
    workspace_name: &OsStr,
    workspace: &Dir,
    metadata: &Dir,
    checkout: Option<&Dir>,
    stage: &str,
) -> Result<(), String> {
    ensure_workspace_path_binding(parent_path, parent)?;
    ensure_directory_entry_identity(
        parent,
        workspace_name,
        workspace,
        &format!("workspace {stage}"),
    )?;
    ensure_directory_entry_identity(
        workspace,
        OsStr::new(".hecate"),
        metadata,
        &format!("metadata {stage}"),
    )?;
    if let Some(checkout) = checkout {
        ensure_directory_entry_identity(
            workspace,
            OsStr::new("repository"),
            checkout,
            &format!("checkout {stage}"),
        )?;
    }
    Ok(())
}

fn ensure_directory_entry_identity(
    parent: &Dir,
    name: &OsStr,
    expected: &Dir,
    label: &str,
) -> Result<(), String> {
    let observed = open_dir_child_nofollow(parent, name)
        .map_err(|_| format!("{label} entry is missing or unsafe"))?;
    if !same_directory_object(&observed, expected)? {
        return Err(format!(
            "{label} entry no longer identifies its retained directory"
        ));
    }
    Ok(())
}

fn open_prepared_directory(parent: &Dir, name: &OsStr, label: &str) -> Result<Dir, String> {
    let directory = open_dir_child_nofollow(parent, name)
        .map_err(|_| format!("Could not safely open {label} directory"))?;
    ensure_directory_entry_identity(parent, name, &directory, label)?;
    Ok(directory)
}

fn write_child_new(parent: &Dir, name: &OsStr, bytes: &[u8]) -> Result<(), String> {
    let mut options = CapOpenOptions::new();
    options.write(true).create_new(true);
    let mut file = parent
        .open_with(Path::new(name), &options)
        .map_err(|_| "Could not create HECATE metadata file exclusively")?;
    file.write_all(bytes).map_err(|_| {
        "Could not finish writing HECATE metadata. Check permissions and free space.".into()
    })
}

fn verify_child_bytes(
    parent: &Dir,
    name: &OsStr,
    expected: &[u8],
    limit: usize,
) -> Result<(), String> {
    let actual = read_child_file_nofollow(parent, name, limit)?;
    if actual != expected {
        return Err("Prepared metadata differs from its in-memory expected bytes".into());
    }
    Ok(())
}

fn metadata_sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Open a single directory component without following a symlink or reparse point.
pub(crate) fn open_dir_child_nofollow(parent: &Dir, name: &OsStr) -> std::io::Result<Dir> {
    let mut options = CapOpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::DIRECTORY).bits() as i32);
    #[cfg(windows)]
    {
        options
            .custom_flags(
                windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT
                    | windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS,
            )
            .share_mode(
                windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ
                    | windows_sys::Win32::Storage::FileSystem::FILE_SHARE_WRITE,
            );
    }
    #[cfg(not(any(unix, windows)))]
    return Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "No no-follow directory open is available on this platform",
    ));

    let file = parent.open_with(Path::new(name), &options)?.into_std();
    let metadata = file.metadata()?;
    if !metadata.is_dir() || is_reparse_file(&metadata) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Directory component is not a regular directory",
        ));
    }
    Ok(Dir::from_std_file(file))
}

/// Open a single regular file component without following symlinks/reparse points.
pub(crate) fn open_file_child_nofollow(
    parent: &Dir,
    name: &OsStr,
) -> std::io::Result<std::fs::File> {
    let mut options = CapOpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    #[cfg(windows)]
    options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    #[cfg(not(any(unix, windows)))]
    return Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "No no-follow file open is available on this platform",
    ));

    let file = parent.open_with(Path::new(name), &options)?.into_std();
    let metadata = file.metadata()?;
    if !metadata.is_file() || is_reparse_file(&metadata) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "File component is not a regular non-reparse file",
        ));
    }
    Ok(file)
}

pub(crate) fn read_child_file_nofollow(
    parent: &Dir,
    name: &OsStr,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let mut file = open_file_child_nofollow(parent, name)
        .map_err(|_| "Could not safely open workspace metadata file".to_string())?;
    let metadata = file
        .metadata()
        .map_err(|_| "Could not inspect workspace metadata handle".to_string())?;
    if metadata.len() > limit as u64 {
        return Err(format!("Workspace metadata exceeds the {limit}-byte limit"));
    }
    let mut bytes = Vec::with_capacity(metadata.len().min(limit as u64) as usize);
    Read::by_ref(&mut file)
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read workspace metadata handle".to_string())?;
    if bytes.len() > limit {
        return Err(format!("Workspace metadata exceeds the {limit}-byte limit"));
    }
    Ok(bytes)
}

fn same_directory_object(left: &Dir, right: &Dir) -> Result<bool, String> {
    let left = left
        .try_clone()
        .map(Dir::into_std_file)
        .map_err(|_| "Could not inspect prepared directory handle".to_string())?;
    let right = right
        .try_clone()
        .map(Dir::into_std_file)
        .map_err(|_| "Could not inspect prepared directory handle".to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let left = left
            .metadata()
            .map_err(|_| "Could not inspect prepared directory handle".to_string())?;
        let right = right
            .metadata()
            .map_err(|_| "Could not inspect prepared directory handle".to_string())?;
        let left = unix_file_identity(left.dev(), left.ino())?;
        let right = unix_file_identity(right.dev(), right.ino())?;
        Ok(left == right)
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::HANDLE;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
        };
        let mut left_info = std::mem::MaybeUninit::<FILE_ID_INFO>::uninit();
        let mut right_info = std::mem::MaybeUninit::<FILE_ID_INFO>::uninit();
        let left_ok = unsafe {
            GetFileInformationByHandleEx(
                left.as_raw_handle() as HANDLE,
                FileIdInfo,
                left_info.as_mut_ptr().cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        };
        let right_ok = unsafe {
            GetFileInformationByHandleEx(
                right.as_raw_handle() as HANDLE,
                FileIdInfo,
                right_info.as_mut_ptr().cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if left_ok == 0 || right_ok == 0 {
            return Err("Could not determine prepared directory handle identity".into());
        }
        let left_info = unsafe { left_info.assume_init() };
        let right_info = unsafe { right_info.assume_init() };
        windows_file_ids_match(
            left_info.VolumeSerialNumber,
            left_info.FileId.Identifier,
            right_info.VolumeSerialNumber,
            right_info.FileId.Identifier,
        )
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (left, right);
        Err("Stable directory identity is unavailable on this platform".into())
    }
}

/// Return an opaque in-process description of the object referenced by a retained directory
/// capability. It is useful for binding an approval to live handles, not for reconstructing trust
/// from a path after the process exits.
pub(crate) fn directory_object_identity(directory: &Dir) -> Result<String, String> {
    let file = directory
        .try_clone()
        .map(Dir::into_std_file)
        .map_err(|_| "Could not inspect prepared directory handle".to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = file
            .metadata()
            .map_err(|_| "Could not inspect prepared directory handle".to_string())?;
        unix_file_identity(metadata.dev(), metadata.ino())
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::HANDLE;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
        };
        let mut info = std::mem::MaybeUninit::<FILE_ID_INFO>::uninit();
        let succeeded = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle() as HANDLE,
                FileIdInfo,
                info.as_mut_ptr().cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if succeeded == 0 {
            return Err("Could not determine prepared directory handle identity".into());
        }
        let info = unsafe { info.assume_init() };
        if info.VolumeSerialNumber == 0 || info.FileId.Identifier == [0; 16] {
            return Err("Filesystem did not provide a usable prepared directory identity".into());
        }
        let id = info
            .FileId
            .Identifier
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Ok(format!("windows:{}:{id}", info.VolumeSerialNumber))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        Err("Stable directory identity is unavailable on this platform".into())
    }
}

/// Identify the exact opened regular file object without resolving its path again.
pub(crate) fn file_object_identity(file: &std::fs::File) -> Result<String, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = file
            .metadata()
            .map_err(|_| "Could not inspect opened file identity".to_string())?;
        if !metadata.is_file() {
            return Err("Opened object is not a regular file".into());
        }
        unix_file_identity(metadata.dev(), metadata.ino())
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::HANDLE;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
        };
        let metadata = file
            .metadata()
            .map_err(|_| "Could not inspect opened file identity".to_string())?;
        if !metadata.is_file() || is_reparse_file(&metadata) {
            return Err("Opened object is not a regular non-reparse file".into());
        }
        let mut info = std::mem::MaybeUninit::<FILE_ID_INFO>::uninit();
        // SAFETY: `file` is an open handle and `info` has the API's expected layout.
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle() as HANDLE,
                FileIdInfo,
                info.as_mut_ptr().cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        } == 0
        {
            return Err("Could not determine opened file identity".into());
        }
        let info = unsafe { info.assume_init() };
        if info.VolumeSerialNumber == 0 || info.FileId.Identifier == [0; 16] {
            return Err("Filesystem did not provide usable opened file identity".into());
        }
        let id = info
            .FileId
            .Identifier
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Ok(format!("windows:{}:{id}", info.VolumeSerialNumber))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        Err("Stable opened file identity is unavailable on this platform".into())
    }
}

#[cfg(unix)]
fn unix_file_identity(device: u64, inode: u64) -> Result<String, String> {
    if device == 0 || inode == 0 {
        return Err("Filesystem did not provide a usable prepared directory identity".into());
    }
    Ok(format!("unix:{device}:{inode}"))
}

#[cfg(windows)]
fn windows_file_ids_match(
    left_volume: u64,
    left_id: [u8; 16],
    right_volume: u64,
    right_id: [u8; 16],
) -> Result<bool, String> {
    if left_volume == 0 || right_volume == 0 || left_id == [0; 16] || right_id == [0; 16] {
        return Err("Filesystem did not provide a usable prepared directory identity".into());
    }
    Ok(left_volume == right_volume && left_id == right_id)
}

#[cfg(windows)]
pub(crate) fn is_reparse_file(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes()
        & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
        != 0
}

#[cfg(not(windows))]
pub(crate) fn is_reparse_file(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn read_workspace_metadata(root: &Dir, relative: &str, limit: usize) -> Result<Vec<u8>, String> {
    let metadata = root
        .symlink_metadata(relative)
        .map_err(|error| format!("Could not inspect workspace metadata file: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("Workspace metadata path is not a regular file".into());
    }
    if metadata.len() > limit as u64 {
        return Err(format!("Workspace metadata exceeds the {limit}-byte limit"));
    }
    let mut content = Vec::with_capacity(metadata.len() as usize);
    root.open(relative)
        .and_then(|file| file.take(limit as u64 + 1).read_to_end(&mut content))
        .map_err(|error| format!("Could not read workspace metadata file: {error}"))?;
    if content.len() > limit {
        return Err(format!("Workspace metadata exceeds the {limit}-byte limit"));
    }
    Ok(content)
}

#[cfg(test)]
fn write_json_bytes_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| {
            format!(
                "Could not create metadata file {} without overwriting: {error}",
                path.display()
            )
        })?;
    file.write_all(&bytes)
        .map_err(|error| format!("Could not write metadata file {}: {error}", path.display()))
}

fn validate_plan(plan: &ContributionPlan) -> Result<(), String> {
    if plan.issue_number == 0 {
        return Err("Stored plan has an invalid zero issue number".to_string());
    }
    if plan
        .issue_body_sha256
        .as_ref()
        .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(
            "Invalid issue description digest in stored plan. Prepare a fresh copy.".into(),
        );
    }
    if plan.issue_title.trim().is_empty() {
        return Err("Stored plan has an empty issue title".to_string());
    }
    let (owner, name) = GitHubClient::parse_repository(&plan.repository_url)?;
    if !valid_component(&owner) || !valid_component(&name) {
        return Err("Stored plan has an invalid GitHub repository URL".to_string());
    }
    if plan.change_justifications.len() > crate::planning::MAX_CHANGE_JUSTIFICATIONS {
        return Err("Stored plan exceeds the change-justification candidate limit".into());
    }
    match plan.change_justification_format {
        Some(crate::planning::PlanChangeJustificationFormat::TruncationReasonsV1) => {
            let reasons = plan
                .change_justifications_truncation_reasons
                .as_ref()
                .ok_or_else(|| {
                    "Current change-justification metadata is missing truncation reasons"
                        .to_string()
                })?;
            let unique: std::collections::BTreeSet<_> = reasons.iter().copied().collect();
            if reasons.len() > 4
                || unique.len() != reasons.len()
                || plan.change_justifications_truncated != !reasons.is_empty()
                || (unique.contains(&crate::planning::PlanTruncationReason::CandidateLimit)
                    && plan.change_justifications.len()
                        != crate::planning::MAX_CHANGE_JUSTIFICATIONS)
            {
                return Err(
                    "Stored plan has inconsistent change-justification truncation metadata".into(),
                );
            }
        }
        None => {
            if plan.change_justifications_truncation_reasons.is_some() {
                return Err(
                    "Legacy plan contains truncation reasons without a current-format marker"
                        .into(),
                );
            }
        }
    }
    if plan.change_justifications_truncated && plan.change_justifications.is_empty() {
        return Err(
            "Stored plan claims change-justification truncation without retained evidence".into(),
        );
    }
    for candidate in &plan.change_justifications {
        crate::planning::validate_change_justification(candidate)?;
    }
    Ok(())
}

fn validate_plan_for_repository(
    plan: &ContributionPlan,
    repository: &GitHubRepository,
    issue_number: u64,
) -> Result<(), String> {
    validate_plan(plan)?;
    if plan.issue_number != issue_number {
        return Err(format!(
            "Plan issue #{} does not match requested issue #{issue_number}",
            plan.issue_number
        ));
    }
    let (plan_owner, plan_name) = GitHubClient::parse_repository(&plan.repository_url)?;
    if !plan_owner.eq_ignore_ascii_case(&repository.owner)
        || !plan_name.eq_ignore_ascii_case(&repository.name)
    {
        return Err("Contribution plan repository does not match the selected repository".into());
    }
    Ok(())
}

pub(crate) fn validate_repository(repository: &GitHubRepository) -> Result<(), String> {
    if !valid_component(&repository.owner) || !valid_component(&repository.name) {
        return Err("Invalid GitHub owner or repository name".to_string());
    }
    if repository.default_branch.is_empty()
        || repository.commit.len() != 40
        || !repository
            .commit
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("GitHub repository is missing its default branch or commit".to_string());
    }
    let (owner, name) = GitHubClient::parse_repository(&repository.url)?;
    if !owner.eq_ignore_ascii_case(&repository.owner)
        || !name.eq_ignore_ascii_case(&repository.name)
    {
        return Err("GitHub repository URL does not match its owner/name metadata".to_string());
    }
    Ok(())
}

fn workspace_component(prefix: &str, value: &str) -> Result<String, String> {
    if valid_component(value) {
        Ok(format!("{prefix}-{value}"))
    } else {
        Err(format!("Invalid repository path component: {value}"))
    }
}

fn valid_component(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.len() <= 100
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn validate_branch_name(branch: &str) -> Result<(), String> {
    let output = git_command(None, ["check-ref-format", "--branch", branch])?;
    ensure_success("validate branch name", output).map(|_| ())
}

fn ensure_remote_branch_available(source_url: &str, branch: &str) -> Result<(), String> {
    let reference = format!("refs/heads/{branch}");
    let output = git_command(
        None,
        ["ls-remote", "--heads", source_url, reference.as_str()],
    )
    .map_err(|error| format!("Could not check for a remote branch-name collision: {error}"))?;
    let output = ensure_success("check remote branch names", output)?;
    if !output.stdout.is_empty() {
        return Err(format!(
            "Remote branch `{branch}` already exists; choose a different issue workspace branch before preparing"
        ));
    }
    Ok(())
}

fn preparation_text<const N: usize>(
    preview: &WorkspacePreview,
    args: [&str; N],
) -> Result<String, String> {
    checkout_text(preview, args).map_err(|error| {
        format!(
            "{}. Inspect {}",
            git_process_error(args[0], error),
            preview.path.display()
        )
    })
}

fn checkout_text<const N: usize>(
    preview: &WorkspacePreview,
    args: [&str; N],
) -> Result<String, GitError> {
    Ok(String::from_utf8_lossy(&checkout_bytes(preview, args)?)
        .trim_end_matches(['\r', '\n'])
        .to_owned())
}

fn checkout_bytes<const N: usize>(
    preview: &WorkspacePreview,
    args: [&str; N],
) -> Result<Vec<u8>, GitError> {
    let output = git_workspace_command(
        Some(&preview.checkout_path),
        &preview.path.join(".hecate"),
        args,
    )?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err(GitError::Unavailable);
    }
    Ok(output.stdout)
}

fn verify_clean_checkout(preview: &WorkspacePreview) -> Result<String, String> {
    let status = preparation_text(
        preview,
        [
            "status",
            "--porcelain=v1",
            "--branch",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ],
    )?;
    let expected = format!("## {}", preview.branch);
    if status.lines().next() != Some(expected.as_str()) {
        return Err(format!(
            "Git status did not confirm the previewed branch. Inspect {}",
            preview.checkout_path.display()
        ));
    }
    if status != expected {
        let changes = if status.lines().skip(1).any(|line| !line.starts_with("?? ")) {
            "Git reported tracked changes. Review the diff before drawing conclusions about source edits."
        } else {
            "Git reported untracked files. Review them before continuing."
        };
        return Err(format!(
            "Checkout is not clean. {changes} Preparation stopped. Inspect the retained checkout at {}",
            preview.checkout_path.display()
        ));
    }
    Ok(status)
}

#[cfg(test)]
fn git_text<const N: usize>(directory: &Path, args: [&str; N]) -> Result<String, String> {
    let output = git_command(Some(directory), args)?;
    let output = ensure_success("read Git workspace state", output)?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn git_command<const N: usize>(
    directory: Option<&Path>,
    args: [&str; N],
) -> Result<Output, String> {
    let mut command = Command::new("git");
    command.args(args);
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    command.env("GIT_TERMINAL_PROMPT", "0");
    run_workspace_git(&mut command, args[0]).map_err(|error| git_process_error(args[0], error))
}

fn git_workspace_command<const N: usize>(
    directory: Option<&Path>,
    metadata_dir: &Path,
    args: [&str; N],
) -> Result<Output, GitError> {
    let metadata_dir = fs::canonicalize(metadata_dir).map_err(|_| GitError::InvalidPath)?;
    let hooks_path = metadata_dir.join("hooks-disabled");
    let isolated_global_config = metadata_dir.join("global-config-disabled");
    let mut command = Command::new("git");
    command
        .arg("-c")
        .arg(format!("core.hooksPath={}", hooks_path.display()))
        .args(["-c", "core.fsmonitor=false"])
        .args(args);
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env("GIT_CONFIG_COUNT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", isolated_global_config)
        .env("GIT_LFS_SKIP_SMUDGE", "1");
    run_workspace_git(&mut command, args[0])
}

fn run_workspace_git(command: &mut Command, operation: &str) -> Result<Output, GitError> {
    for secret in ["GITHUB_TOKEN", "GH_TOKEN", "HECATE_API_KEY"] {
        command.env_remove(secret);
    }
    if operation == "status" {
        // Avoid writing an optional index refresh while inspecting a checkout.
        command.env("GIT_OPTIONAL_LOCKS", "0");
    }
    #[cfg(test)]
    tests::GIT_CALLS.with(|calls| calls.set(calls.get() + 1));
    let seconds = match operation {
        "clone" => 300,
        "ls-remote" => 60,
        _ => 30,
    };
    crate::application::verified_git::capture_workspace(
        command,
        Duration::from_secs(seconds),
        &crate::agent::CancellationToken::default(),
    )
}

fn git_process_error(operation: &str, error: GitError) -> String {
    let reason = match error {
        GitError::InvalidPath => "could not resolve the isolated Git configuration directory",
        GitError::Timeout => "timed out. Check your connection and repository size before retrying",
        GitError::Cancelled => "was cancelled",
        GitError::Limit => "exceeded the 64 KiB output limit on stdout or stderr",
        GitError::CleanupFailed { .. }
        | GitError::TerminationFailed
        | GitError::ReapFailed
        | GitError::AccountingFailed => {
            "cleanup could not be confirmed. Check for running Git processes and inspect the workspace before retrying"
        }
        GitError::Unsupported => "could not be isolated on this system",
        _ => "could not run. Check that Git is installed and accessible",
    };
    format!("Git {operation} {reason}.")
}

fn ensure_success(operation: &str, output: Output) -> Result<Output, String> {
    if output.status.success() {
        return Ok(output);
    }
    Err(format!("Git could not {operation} ({}).", output.status))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::planning::ContributionPlan;
    use std::sync::atomic::{AtomicUsize, Ordering};

    thread_local! {
        pub(crate) static GIT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        pub(crate) static RETENTION_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(crate) fn test_root() -> PathBuf {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        std::env::temp_dir().join(format!(
            "hecate-workspace-test-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn workspace_child_does_not_receive_provider_credentials() {
        const CHILD: &str = "workspace-credentials-child";
        let keys = ["GITHUB_TOKEN", "GH_TOKEN", "HECATE_API_KEY"];
        if std::env::args_os().any(|arg| arg == CHILD) {
            assert!(keys.iter().all(|key| std::env::var_os(key).is_none()));
            assert_eq!(std::env::var("HECATE_TEST_KEEP").unwrap(), "present");
            println!("isolation checked");
            return;
        }
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                CHILD,
                "--nocapture",
            ])
            .env("HECATE_TEST_KEEP", "present");
        for key in keys {
            command.env(key, "synthetic");
        }
        let result = run_workspace_git(&mut command, "status").unwrap();
        assert!(result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("isolation checked"));
    }

    #[test]
    fn bounded_workspace_git_stops_stalls_and_caps_both_pipes() {
        use crate::agent::CancellationToken;
        use crate::application::verified_git::{Error, capture_workspace};
        // Re-enter only this test to simulate Git without relying on a shell or network.
        if let Ok(mode) = std::env::var("HECATE_TEST_WORKSPACE_CHILD") {
            match mode.as_str() {
                "launcher" => {
                    // Leave the descendant holding both pipes after the launcher exits.
                    let _descendant = Command::new(std::env::current_exe().unwrap())
                        .args(std::env::args_os().skip(1))
                        .env("HECATE_TEST_WORKSPACE_CHILD", "stall")
                        .spawn()
                        .unwrap();
                    return;
                }
                "stall" => {
                    fs::File::create_new("started").unwrap();
                    std::thread::sleep(Duration::from_secs(30));
                }
                "stderr" | "stdout" | "fast-exit" => {
                    if mode == "stdout" {
                        std::io::stdout().write_all(&[b'o'; 65537]).unwrap();
                    } else {
                        std::io::stderr().write_all(&[b'e'; 65537]).unwrap();
                    }
                    if mode == "fast-exit" {
                        std::process::exit(0);
                    }
                }
                "both" => {
                    std::io::stderr().write_all(&[b'e'; 32768]).unwrap();
                    std::io::stdout().write_all(&[b'o'; 32768]).unwrap();
                    std::process::exit(17);
                }
                _ => panic!("Unknown test case"),
            }
            return;
        }
        let root = test_root();
        fs::create_dir(&root).unwrap();
        let cancel = CancellationToken::default();
        let run = |mode: &str, seconds| {
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.current_dir(&root)
                .args([
                    "--exact",
                    "workspace::tests::bounded_workspace_git_stops_stalls_and_caps_both_pipes",
                    "--nocapture",
                ])
                .env("HECATE_TEST_WORKSPACE_CHILD", mode);
            capture_workspace(&mut cmd, Duration::from_secs(seconds), &cancel)
        };
        let output = run("both", 10).unwrap();
        assert_eq!(output.status.code(), Some(17));
        assert!(output.stdout.ends_with(&[b'o'; 32768]));
        assert!(output.stderr.ends_with(&[b'e'; 32768]));
        for mode in ["stdout", "stderr", "fast-exit"] {
            assert_eq!(run(mode, 10).unwrap_err(), Error::Limit, "{mode}");
        }
        for mode in ["stall", "launcher"] {
            let start = std::time::Instant::now();
            let error = run(mode, 3).unwrap_err();
            fs::remove_file(root.join("started")).unwrap();
            // Unconfirmed cleanup is a distinct error.
            assert_eq!(error, Error::Timeout, "{mode}");
            assert!(git_process_error("clone", error).contains("Git clone timed out"));
            assert!(start.elapsed() < Duration::from_secs(10));
        }
        cancel.cancel();
        assert_eq!(run("stall", 10).unwrap_err(), Error::Cancelled);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn blank_workspace_directory_configuration_uses_established_default() {
        let home = PathBuf::from(r"C:\Users\Test User");
        let expected = home.join(".hecate").join("workspaces");
        for blank in [OsString::new(), OsString::from(" \t ")] {
            assert_eq!(
                workspace_root_from_config(
                    Some(blank),
                    Some(home.clone()),
                    PathBuf::from(r"C:\Temp")
                ),
                expected
            );
        }
        assert_eq!(
            workspace_root_from_config(None, Some(home.clone()), PathBuf::from(r"C:\Temp")),
            expected
        );
        assert_ne!(expected, std::env::current_dir().unwrap());
    }

    #[test]
    fn nonblank_workspace_directory_preserves_spaces_and_unicode() {
        let configured = PathBuf::from(r"C:\Users\Public\Hecate Workspace-λ");
        assert_eq!(
            workspace_root_from_config(
                Some(configured.clone().into_os_string()),
                None,
                PathBuf::from(r"C:\Temp")
            ),
            configured
        );
    }

    fn repository() -> GitHubRepository {
        GitHubRepository {
            id: None,
            owner: "example-owner".into(),
            name: "example-repo".into(),
            default_branch: "main".into(),
            commit: "a".repeat(40),
            url: "https://github.com/example-owner/example-repo".into(),
        }
    }

    fn plan() -> ContributionPlan {
        ContributionPlan {
            repository_url: "https://github.com/example-owner/example-repo".into(),
            issue_number: 123,
            issue_title: "Fix the example behavior".into(),
            issue_url: "https://github.com/example-owner/example-repo/issues/123".into(),
            labels: vec!["bug".into()],
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-02T00:00:00Z".into(),
            comments: 0,
            expected_outcome: "The behavior is corrected".into(),
            interpretation: "A reported behavior requires investigation".into(),
            issue_body_sha256: Some(crate::planning::issue_body_digest("")),
            locations: vec![],
            documents: vec![],
            steps: vec!["Review the behavior".into()],
            test_recommendations: vec!["Add a regression test".into()],
            validation_commands: vec!["cargo test".into()],
            risks_and_assumptions: vec!["This is a hypothesis".into()],
            unresolved_questions: vec!["What is expected?".into()],
            change_justifications: vec![],
            change_justifications_truncated: false,
            change_justifications_truncation_reasons: Some(vec![]),
            change_justification_format: Some(
                crate::planning::PlanChangeJustificationFormat::TruncationReasonsV1,
            ),
        }
    }

    fn heuristic_candidate(path: &str) -> crate::planning::ChangeJustification {
        crate::planning::ChangeJustification {
            path: Some(path.into()),
            language: Some(crate::analysis::analyzer::LanguageId::Rust),
            declaration_id: None,
            symbol_id: None,
            symbol_name: None,
            relationship_target_id: None,
            line: None,
            source_range: None,
            roles: vec![crate::planning::ChangeCandidateRole::StructuralFile],
            evidence: vec![crate::planning::ChangeEvidence::FilenameHeuristic {
                detail: "cache".into(),
            }],
            support: crate::planning::CandidateSupport::Heuristic,
            uncertainties: vec![crate::planning::PlanUncertainty::HeuristicEvidence],
            evidence_truncated: false,
        }
    }

    fn explicit_relationship(
        target_id: Option<&str>,
        target_declaration_id: Option<&str>,
        target_candidates: &[&str],
        target_path: Option<&str>,
        resolution: crate::planning::PlanRelationshipResolution,
        target_analysis: crate::planning::PlanTargetAnalysis,
    ) -> crate::planning::ChangeEvidence {
        crate::planning::ChangeEvidence::ExplicitRelationship {
            kind: crate::planning::PlanRelationshipKind::ImportTarget,
            source_id: "source:1".into(),
            target_id: target_id.map(str::to_owned),
            target_declaration_id: target_declaration_id.map(str::to_owned),
            target_candidates: target_candidates.iter().map(|id| (*id).into()).collect(),
            target_path: target_path.map(str::to_owned),
            resolution,
            target_analysis,
            details: crate::planning::PlanRelationshipDetails::RustImport,
        }
    }

    fn relationship_candidate(
        path: Option<&str>,
        target_id: Option<&str>,
        declaration_id: Option<&str>,
        evidence: Vec<crate::planning::ChangeEvidence>,
        uncertainties: Vec<crate::planning::PlanUncertainty>,
    ) -> crate::planning::ChangeJustification {
        crate::planning::ChangeJustification {
            path: path.map(str::to_owned),
            language: Some(crate::analysis::analyzer::LanguageId::Rust),
            declaration_id: declaration_id.map(str::to_owned),
            symbol_id: None,
            symbol_name: None,
            relationship_target_id: target_id.map(str::to_owned),
            line: None,
            source_range: None,
            roles: vec![crate::planning::ChangeCandidateRole::ExplicitRelationshipCandidate],
            evidence,
            support: crate::planning::CandidateSupport::ExplicitRelationshipContext,
            uncertainties,
            evidence_truncated: false,
        }
    }

    fn git(directory: &Path, args: &[&str]) -> Output {
        Command::new("git")
            .args(args)
            .current_dir(directory)
            .output()
            .expect("Git should be installed for workspace tests")
    }

    fn init_source_repository() -> PathBuf {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        assert!(git(&root, &["init", "-b", "main"]).status.success());
        assert!(
            git(&root, &["config", "user.name", "Hecate Test"])
                .status
                .success()
        );
        assert!(
            git(&root, &["config", "user.email", "hecate@example.invalid"])
                .status
                .success()
        );
        fs::write(root.join("README.md"), "original source").unwrap();
        assert!(git(&root, &["add", "README.md"]).status.success());
        assert!(git(&root, &["commit", "-m", "initial"]).status.success());
        root
    }

    pub(crate) fn resume_fixture() -> (PathBuf, WorkspaceResult, String) {
        let root = init_source_repository();
        let mut repo = repository();
        repo.commit = git_text(&root, ["rev-parse", "HEAD"]).unwrap();
        let preview = preview_workspace(&repo, 123, &root.join("workspaces")).unwrap();
        let ws =
            create_workspace_from_source(&repo, &plan(), &preview, root.to_str().unwrap()).unwrap();
        let receipt = ws.receipt().unwrap();
        (root, ws, receipt)
    }

    #[test]
    fn failed_retention_keeps_the_original_receipt_and_clean_session() {
        let (root, ws, expected) = resume_fixture();
        let mut captured = None;
        let prepared = prepare_with(
            &plan(),
            None,
            |_| Ok(ws),
            |original| {
                captured = Some(original.receipt.as_ptr());
                Err(ReceiptError::Publication)
            },
        )
        .unwrap();
        assert_eq!(prepared.retention, Err(ReceiptError::Publication));
        assert_eq!(captured, Some(prepared.receipt.as_ptr()));
        assert_eq!(prepared.receipt, expected);
        prepared.workspace.check_clean(&prepared.receipt).unwrap();
        WorkspaceResult::resume(&prepared.workspace.path, &prepared.receipt).unwrap();
        drop(prepared);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_confirmed_plain_and_patch_preparations_retain_once() {
        for patch in [false, true] {
            let source = init_source_repository();
            let mut discovery = crate::intelligence::plan::tests::discovery();
            discovery.github_repository.commit = git_text(&source, ["rev-parse", "HEAD"]).unwrap();
            let repo = &discovery.github_repository;
            let preview = preview_workspace(repo, 1, &source.join("workspaces")).unwrap();
            let mut saved = Vec::new();
            let mut confirm = |mut response: &[u8]| {
                crate::contribution_cli::confirm_and_create_workspace(
                    &mut response,
                    &mut Vec::new(),
                    || {
                        let input = PlanInput::generate(&discovery, 1).unwrap();
                        let plan = input.generated_plan().unwrap().clone();
                        prepare_with(
                            &plan,
                            patch.then_some(input),
                            |plan| {
                                create_workspace_from_source(
                                    repo,
                                    plan,
                                    &preview,
                                    source.to_str().unwrap(),
                                )
                            },
                            |original| {
                                saved.push(original.receipt.clone());
                                Ok(())
                            },
                        )
                    },
                )
            };
            assert!(confirm(b"no\n").unwrap().is_none());
            assert!(!preview.path.exists());
            let prepared = confirm(b"yes\n").unwrap().unwrap();
            assert_eq!(prepared.workspace.patch_input.is_some(), patch);
            assert_eq!(saved, [prepared.receipt]);
            assert_eq!(saved[0], prepared.workspace.receipt().unwrap());
            drop(prepared.workspace);
            fs::remove_dir_all(source).unwrap();
        }
    }

    #[test]
    fn incomplete_preparation_never_prompts_or_starts_git() {
        let (root, ws, receipt) = resume_fixture();
        let path = ws.path.clone();
        drop(ws);
        let metadata = path.join(".hecate");
        let blocked = |expected: &str| {
            let message = crate::cli::blocked_resume_without_prompt(&path, &receipt);
            assert!(message.contains(expected), "{message}");
        };
        GIT_CALLS.with(|calls| calls.set(0));
        let hook = metadata.join("hooks-disabled/unexpected");
        fs::write(&hook, "test").unwrap();
        blocked("hooks");
        fs::remove_file(hook).unwrap();
        fs::remove_file(metadata.join("plan-v1.json")).unwrap();
        blocked("saved contribution plan");
        fs::remove_file(metadata.join("workspace-v1.json")).unwrap();
        blocked("workspace manifest");
        fs::rename(&metadata, path.join("missing-metadata")).unwrap();
        blocked("prepared metadata");
        GIT_CALLS.with(|calls| assert_eq!(calls.get(), 0));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resume_identity_failures_never_start_git() {
        let (root, ws, receipt) = resume_fixture();
        let (other_root, other, foreign) = resume_fixture();
        GIT_CALLS.with(|calls| calls.set(0));
        for invalid in ["", "short", &"z".repeat(64)] {
            assert!(matches!(
                WorkspaceResult::resume(&ws.path, invalid),
                Err(ResumeBlock::Identity(_))
            ));
            assert!(
                crate::cli::blocked_resume_without_prompt(&ws.path, invalid)
                    .contains("full preparation receipt")
            );
        }
        assert!(matches!(
            WorkspaceResult::resume(&ws.path, &foreign),
            Err(ResumeBlock::ReceiptMismatch)
        ));
        fs::write(&ws.plan_path, b"{}").unwrap();
        assert!(matches!(
            WorkspaceResult::resume(&ws.path, &receipt),
            Err(ResumeBlock::ReceiptMismatch)
        ));
        GIT_CALLS.with(|calls| assert_eq!(calls.get(), 0));
        drop((ws, other));
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(other_root).unwrap();
    }

    #[test]
    fn resume_only_releases_clean_workspaces_and_preserves_local_changes() {
        let (root, ws, receipt) = resume_fixture();
        let checkout = &ws.checkout_path;
        let tracked = checkout.join("README.md");
        let index = checkout.join(".git/index");
        // A stale index timestamp normally lets status refresh the index.
        OpenOptions::new()
            .write(true)
            .open(&tracked)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();
        let original_index = fs::read(&index).unwrap();
        let (clean, stored) = WorkspaceResult::resume(&ws.path, &receipt).unwrap();
        assert_eq!(stored, plan());
        assert_eq!(clean.commit, ws.commit);
        assert_eq!(fs::read(&index).unwrap(), original_index);
        drop(clean);

        let dirty = |expected: &[&str]| {
            let before = fs::read(&index).unwrap();
            let Err(ResumeBlock::LocalChanges(entries)) =
                WorkspaceResult::resume(&ws.path, &receipt)
            else {
                panic!("expected status entries only");
            };
            assert_eq!(entries.len(), expected.len());
            for (entry, expected) in entries.iter().zip(expected) {
                assert_eq!(
                    &format!("{}{} {}", entry.index, entry.worktree, entry.path),
                    expected
                );
                assert!(entry.from.is_none());
            }
            assert_eq!(ws.changes(&receipt).unwrap(), expected);
            assert!(ws.check_clean(&receipt).is_err());
            assert_eq!(fs::read(&index).unwrap(), before);
        };
        fs::write(&tracked, "local").unwrap();
        dirty(&[" M README.md"]);
        assert!(git(checkout, &["add", "README.md"]).status.success());
        dirty(&["M  README.md"]);
        assert_eq!(fs::read_to_string(&tracked).unwrap(), "local");
        fs::remove_file(&tracked).unwrap();
        dirty(&["MD README.md"]);
        fs::write(checkout.join("my notes"), "keep").unwrap();
        dirty(&["MD README.md", "?? my notes"]);
        assert!(!tracked.exists());
        assert_eq!(
            fs::read_to_string(checkout.join("my notes")).unwrap(),
            "keep"
        );
        drop(ws);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resume_status_decoding_is_strict_and_preserves_valid_unicode() {
        for invalid in [
            &b"?? bad\xff\0"[..],
            b" M incomplete",
            b"R  destination\0",
            b"?? \0",
            b"\0",
            b"\x1bM bad\0",
            b" M ok\0?? invalid\xff\0",
        ] {
            assert!(matches!(
                parse_status(invalid),
                Err(ResumeBlock::GitUnavailable(_))
            ));
        }
        let entries = parse_status("?? name\u{fffd}\n.txt\0".as_bytes()).unwrap();
        assert_eq!(entries[0].path, "name\u{fffd}\n.txt");
        assert!(parse_status(b"").unwrap().is_empty());
    }

    #[test]
    fn resume_status_validates_pairs_and_reads_both_unquoted_names() {
        for pair in [
            "RR", "RC", "CR", "CC", "MR", "DA", "DM", "MU", "U ", " U", "!!", "?M", "A?", "  ",
        ] {
            let tail = if pair.contains(['R', 'C']) {
                "source\0"
            } else {
                ""
            };
            let status = format!("{pair} name\0{tail}");
            assert!(
                matches!(
                    parse_status(status.as_bytes()),
                    Err(ResumeBlock::GitUnavailable(GitError::Protocol))
                ),
                "{pair}"
            );
        }
        for pair in [
            " M", " A", " T", " D", "D ", "MM", "MT", "TD", "AM", "DD", "AU", "UD", "UA", "DU",
            "AA", "UU", "??",
        ] {
            assert_eq!(
                parse_status(format!("{pair} path\0").as_bytes())
                    .unwrap()
                    .len(),
                1
            );
        }
        for pair in ["R ", "RM", "RD", "RT", " C", " R", "C ", "CM"] {
            let from = "?? old \"name\"\t\\\n ";
            let to = " 新  \x1b[2J.txt ";
            let status = format!("{pair} {to}\0{from}\0?? next\0");
            let entries = parse_status(status.as_bytes()).unwrap();
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[0].path, to);
            assert_eq!(entries[0].from.as_deref(), Some(from));
            assert_eq!(entries[1].path, "next");
        }
    }

    #[test]
    fn resume_status_accepts_exact_capture_limit_only() {
        let mut status = b"?? file\0".repeat(8192);
        assert_eq!(parse_status(&status).unwrap().len(), 8192);
        status.insert(3, b'x');
        assert!(matches!(
            parse_status(&status),
            Err(ResumeBlock::GitUnavailable(GitError::Limit))
        ));
    }

    #[test]
    fn resume_detached_head_fails_symbolic_ref_even_at_the_prepared_commit() {
        let (root, ws, receipt) = resume_fixture();
        assert!(
            git(&ws.checkout_path, &["switch", "--detach", &ws.commit])
                .status
                .success()
        );
        assert!(matches!(
            WorkspaceResult::resume(&ws.path, &receipt),
            Err(ResumeBlock::GitUnavailable(GitError::Unavailable))
        ));
        assert!(
            crate::cli::blocked_resume_without_prompt(&ws.path, &receipt)
                .contains("prepared branch")
        );
        drop(ws);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resume_reports_dirty_submodule_as_modified() {
        let (root, ws, receipt) = resume_fixture();
        let dir = &ws.checkout_path;
        // Stage a local gitlink without changing the receipt-bound Git configuration.
        assert!(
            git(
                dir,
                &["clone", "--no-local", root.to_str().unwrap(), "module"]
            )
            .status
            .success()
        );
        assert!(
            git(
                dir,
                &[
                    "update-index",
                    "--add",
                    "--cacheinfo",
                    "160000",
                    &ws.commit,
                    "module"
                ]
            )
            .status
            .success()
        );
        let file = dir.join("module/README.md");
        fs::write(&file, "local edit").unwrap();
        let Err(ResumeBlock::LocalChanges(entries)) = WorkspaceResult::resume(&ws.path, &receipt)
        else {
            panic!("dirty gitlink must block resume");
        };
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "module");
        assert_eq!((entries[0].index, entries[0].worktree), ('A', 'M'));
        assert_eq!(fs::read_to_string(file).unwrap(), "local edit");
        drop(ws);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resume_reports_staged_addition_and_unstaged_deletion_without_writes() {
        let (root, ws, receipt) = resume_fixture();
        let dir = &ws.checkout_path;
        fs::remove_file(dir.join("README.md")).unwrap();
        fs::write(dir.join("added.txt"), "local addition").unwrap();
        assert!(git(dir, &["add", "added.txt"]).status.success());
        let index = fs::read(dir.join(".git/index")).unwrap();
        let Err(ResumeBlock::LocalChanges(changes)) = WorkspaceResult::resume(&ws.path, &receipt)
        else {
            panic!("local changes must block resume");
        };
        assert_eq!(changes.len(), 2);
        assert!(
            changes
                .iter()
                .any(|e| e.path == "README.md" && e.index == ' ' && e.worktree == 'D')
        );
        assert!(
            changes
                .iter()
                .any(|e| e.path == "added.txt" && e.index == 'A' && e.worktree == ' ')
        );
        assert_eq!(fs::read(dir.join(".git/index")).unwrap(), index);
        assert_eq!(
            fs::read_to_string(dir.join("added.txt")).unwrap(),
            "local addition"
        );
        assert!(!dir.join("README.md").exists());
        drop(ws);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resume_rejects_non_utf8_git_paths_without_touching_them() {
        // Exercise porcelain -z decoding even on filesystems that reject the name.
        assert!(matches!(
            parse_status(b"?? notes-\xff\0"),
            Err(ResumeBlock::GitUnavailable(GitError::Protocol))
        ));

        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let (root, ws, receipt) = resume_fixture();
            let path = ws.checkout_path.join(OsStr::from_bytes(b"notes-\xff"));
            let readme = ws.checkout_path.join("README.md");
            let before = fs::read(&readme).unwrap();
            match fs::File::create_new(&path) {
                Ok(mut file) => {
                    file.write_all(b"keep").unwrap();
                    drop(file);
                    assert!(matches!(
                        WorkspaceResult::resume(&ws.path, &receipt),
                        Err(ResumeBlock::GitUnavailable(GitError::Protocol))
                    ));
                    assert_eq!(fs::read(&path).unwrap(), b"keep");
                }
                Err(e) if e.raw_os_error() == Some(rustix::io::Errno::ILSEQ.raw_os_error()) => {}
                Err(e) => panic!("unexpected invalid-name fixture error: {e}"),
            }
            assert_eq!(fs::read(&readme).unwrap(), before);
            drop(ws);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn resume_reports_exact_rename_and_untracked_without_changing_the_index() {
        let (root, ws, receipt) = resume_fixture();
        let dir = &ws.checkout_path;
        assert!(
            git(dir, &["mv", "README.md", "new name.md"])
                .status
                .success()
        );
        fs::write(dir.join("notes"), "keep").unwrap();
        let index = fs::read(dir.join(".git/index")).unwrap();
        let Err(ResumeBlock::LocalChanges(changes)) = WorkspaceResult::resume(&ws.path, &receipt)
        else {
            panic!("expected restricted status only");
        };
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].index, 'R');
        assert_eq!(changes[0].from.as_deref(), Some("README.md"));
        assert_eq!(changes[0].path, "new name.md");
        assert_eq!(changes[1].index, '?');
        assert_eq!(changes[1].path, "notes");
        assert_eq!(fs::read(dir.join(".git/index")).unwrap(), index);
        assert_eq!(
            fs::read_to_string(dir.join("new name.md")).unwrap(),
            "original source"
        );
        assert_eq!(fs::read_to_string(dir.join("notes")).unwrap(), "keep");
        assert!(!dir.join("README.md").exists());
        drop(ws);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resume_rejects_changed_revision_and_branch_even_when_clean() {
        let (root, ws, receipt) = resume_fixture();
        let checkout = &ws.checkout_path;
        for args in [
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "different revision",
            ][..],
            &["switch", "-c", "other", &ws.commit],
        ] {
            assert!(git(checkout, args).status.success());
            assert!(matches!(
                WorkspaceResult::resume(&ws.path, &receipt),
                Err(ResumeBlock::RevisionChanged)
            ));
            assert!(
                crate::cli::blocked_resume_without_prompt(&ws.path, &receipt)
                    .contains("branch or base commit")
            );
        }
        drop(ws);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resume_status_overflow_and_failure_are_never_clean_or_dirty() {
        let (root, ws, receipt) = resume_fixture();
        let checkout = &ws.checkout_path;
        // Populate the fixture index without creating thousands of files on disk.
        let blob = git_text(checkout, ["rev-parse", "HEAD:README.md"]).unwrap();
        let mut child = Command::new("git")
            .current_dir(checkout)
            .args(["update-index", "--index-info"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        for i in 0..1100 {
            writeln!(input, "100644 {blob}\tfile-{i:060}").unwrap();
        }
        drop(input);
        assert!(child.wait().unwrap().success());
        let inspect = || {
            GIT_CALLS.with(|calls| calls.set(0));
            let Err(ResumeBlock::GitUnavailable(error)) =
                WorkspaceResult::resume(&ws.path, &receipt)
            else {
                panic!("expected failed Git inspection");
            };
            GIT_CALLS.with(|calls| assert_eq!(calls.get(), 3));
            error
        };
        assert_eq!(inspect(), GitError::Limit);
        assert!(crate::cli::blocked_resume_without_prompt(&ws.path, &receipt).contains("64 KiB"));
        fs::write(checkout.join(".git/index"), "broken index").unwrap();
        assert_eq!(inspect(), GitError::Unavailable);
        assert!(
            crate::cli::blocked_resume_without_prompt(&ws.path, &receipt)
                .contains("Could not verify checkout")
        );
        drop(ws);
        fs::remove_dir_all(root).unwrap();
    }

    pub(crate) fn patch_fixture(
        discovery: &mut crate::application::DiscoveryReport,
    ) -> (PathBuf, WorkspaceResult) {
        patch_fixture_with(discovery, |d| PlanInput::generate(d, 1).unwrap())
    }

    pub(crate) fn patch_fixture_with(
        discovery: &mut crate::application::DiscoveryReport,
        generate: impl FnOnce(&crate::application::DiscoveryReport) -> PlanInput,
    ) -> (PathBuf, WorkspaceResult) {
        let source = init_source_repository();
        discovery.github_repository.commit = git_text(&source, ["rev-parse", "HEAD"]).unwrap();
        let repo = &discovery.github_repository;
        let preview = preview_workspace(repo, 1, &source.join("workspaces")).unwrap();
        let input = generate(discovery);
        let workspace = create_with_input(input, |plan| {
            create_workspace_from_source(repo, plan, &preview, source.to_str().unwrap())
        })
        .unwrap();
        (source, workspace)
    }

    #[test]
    fn only_explicit_consent_prepares_the_selected_guided_plan() {
        let source = init_source_repository();
        let root = test_root();
        let mut d = crate::intelligence::plan::tests::discovery();
        d.github_repository.commit = git_text(&source, ["rev-parse", "HEAD"]).unwrap();
        let mut second = d.opportunities[0].clone();
        second.matches.remove(0);
        second.issue.labels = vec!["second".into()];
        d.opportunities.push(second);
        let mut selected = crate::intelligence::plan::GuidedOpportunity::displayed(&d, 2)
            .nth(1)
            .unwrap();
        let plan = selected.review().plan();
        assert_eq!(plan.labels, ["second"]);
        let repo = &d.github_repository;
        let preview = preview_workspace(repo, plan.issue_number, &root).unwrap();
        let confirm = |mut response: &[u8]| {
            crate::contribution_cli::confirm_and_create_workspace(
                &mut response,
                &mut Vec::new(),
                || create_workspace_from_source(repo, plan, &preview, source.to_str().unwrap()),
            )
        };
        for response in ["", "\n", "no\n", "yesterday\n", "1\n"] {
            assert!(confirm(response.as_bytes()).unwrap().is_none());
            assert!(!root.exists());
        }
        let workspace = confirm(b"yes\n").unwrap().unwrap();
        assert_eq!(workspace.path, preview.path);
        assert_eq!(workspace.checkout_path, preview.checkout_path);
        assert_eq!(workspace.branch, preview.branch);
        assert_eq!(workspace.commit, repo.commit);
        assert_eq!(
            fs::read(&workspace.plan_path).unwrap(),
            encode_plan(plan).unwrap()
        );
        assert_eq!(load_plan(&workspace.plan_path).unwrap(), *plan);
        assert!(preview_workspace(repo, plan.issue_number, &root).is_err());
        assert!(git(&source, &["status", "--porcelain"]).stdout.is_empty());
        drop(workspace);
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(source);
    }

    #[test]
    fn verification_rejects_untracked_tracked_and_wrong_branch_states_without_cleanup() {
        let source = init_source_repository();
        let root = test_root();
        let mut repo = repository();
        repo.commit = git_text(&source, ["rev-parse", "HEAD"]).unwrap();
        let preview = preview_workspace(&repo, 123, &root).unwrap();
        let result =
            create_workspace_from_source(&repo, &plan(), &preview, source.to_str().unwrap())
                .unwrap();
        assert_eq!(verify_clean_checkout(&preview).unwrap(), result.git_status);
        let checkout = &result.checkout_path;
        fs::write(checkout.join("extra"), "untracked").unwrap();
        assert!(
            verify_clean_checkout(&preview)
                .unwrap_err()
                .contains("untracked files")
        );
        fs::write(checkout.join("README.md"), "modified").unwrap();
        assert!(
            verify_clean_checkout(&preview)
                .unwrap_err()
                .contains("tracked changes")
        );
        assert!(git(checkout, &["switch", "main"]).status.success());
        assert!(
            verify_clean_checkout(&preview)
                .unwrap_err()
                .contains("previewed branch")
        );
        assert_eq!(
            fs::read_to_string(checkout.join("README.md")).unwrap(),
            "modified"
        );
        assert_eq!(
            fs::read_to_string(checkout.join("extra")).unwrap(),
            "untracked"
        );
        drop(result);
        let _ = fs::remove_dir_all(source);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn missing_analyzed_commit_never_falls_back_to_the_default_branch() {
        let source = init_source_repository();
        let root = test_root();
        let repo = repository();
        let preview = preview_workspace(&repo, 123, &root).unwrap();
        let error =
            create_workspace_from_source(&repo, &plan(), &preview, source.to_str().unwrap())
                .unwrap_err();
        assert!(
            error.contains("create contribution branch")
                && error.contains(&preview.path.display().to_string())
        );
        assert!(preview.checkout_path.is_dir());
        assert!(!preview.path.join(".hecate/workspace-v1.json").exists());
        assert!(preview_workspace(&repo, 123, &root).is_err());
        let _ = fs::remove_dir_all(source);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn creates_isolated_checkout_branch_plan_and_audit_manifest() {
        let source = init_source_repository();
        let root = test_root();
        let mut repository = repository();
        repository.commit = git_text(&source, ["rev-parse", "HEAD"]).unwrap();
        let plan = plan();
        let preview = preview_workspace(&repository, 123, &root).unwrap();
        let result =
            create_workspace_from_source(&repository, &plan, &preview, source.to_str().unwrap())
                .unwrap();

        assert_eq!(result.branch, "hecate/issue-123");
        assert_eq!(
            String::from_utf8_lossy(
                &git(&result.checkout_path, &["branch", "--show-current"]).stdout
            )
            .trim(),
            "hecate/issue-123"
        );
        assert!(result.git_status.contains("## hecate/issue-123"));
        assert_eq!(
            fs::read_to_string(source.join("README.md")).unwrap(),
            "original source"
        );
        assert!(git(&source, &["status", "--porcelain"]).stdout.is_empty());
        assert_eq!(
            git(&source, &["branch", "--show-current"]).stdout,
            b"main\n"
        );
        assert_eq!(load_plan(&result.plan_path).unwrap(), plan);
        assert!(result.path.join(".hecate/workspace-v1.json").is_file());
        assert_eq!(
            fs::read(&result.plan_path).unwrap(),
            encode_plan(&plan).unwrap()
        );
        let manifest_on_disk = fs::read(result.path.join(".hecate/workspace-v1.json")).unwrap();
        assert_eq!(metadata_sha256(&manifest_on_disk), result.manifest_sha256);
        assert_eq!(
            metadata_sha256(&fs::read(&result.plan_path).unwrap()),
            result.plan_sha256
        );
        drop(result);
        let _ = fs::remove_dir_all(source);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn directory_identity_uses_the_retained_handles() {
        let root = test_root();
        fs::create_dir_all(root.join("left")).unwrap();
        fs::create_dir_all(root.join("right")).unwrap();
        let left = Dir::open_ambient_dir(&root.join("left"), ambient_authority()).unwrap();
        let right = Dir::open_ambient_dir(&root.join("right"), ambient_authority()).unwrap();
        assert!(same_directory_object(&left, &left).unwrap());
        assert!(!same_directory_object(&left, &right).unwrap());
        drop((left, right));
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn unix_directory_identity_rejects_zero_device_or_inode() {
        assert!(unix_file_identity(0, 7).is_err());
        assert!(unix_file_identity(7, 0).is_err());
        assert_eq!(unix_file_identity(7, 9).unwrap(), "unix:7:9");
    }

    #[cfg(windows)]
    #[test]
    fn rejects_unavailable_windows_file_identity_values() {
        let nonzero = [1u8; 16];
        assert!(windows_file_ids_match(1, nonzero, 1, nonzero).unwrap());
        assert!(!windows_file_ids_match(1, nonzero, 1, [2u8; 16]).unwrap());
        assert!(windows_file_ids_match(0, nonzero, 0, nonzero).is_err());
        assert!(windows_file_ids_match(1, [0; 16], 1, [0; 16]).is_err());
    }

    #[test]
    fn expected_metadata_bytes_are_authoritative_and_substitutions_fail() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let metadata = root.join("metadata");
        fs::create_dir(&metadata).unwrap();
        let metadata_cap = Dir::open_ambient_dir(&metadata, ambient_authority()).unwrap();
        let expected = b"expected approved plan bytes";
        write_child_new(&metadata_cap, OsStr::new("plan.json"), expected).unwrap();
        verify_child_bytes(&metadata_cap, OsStr::new("plan.json"), expected, 1024).unwrap();
        fs::write(metadata.join("plan.json"), b"substituted plan bytes").unwrap();
        assert!(
            verify_child_bytes(&metadata_cap, OsStr::new("plan.json"), expected, 1024).is_err()
        );
        assert_ne!(
            metadata_sha256(expected),
            metadata_sha256(b"substituted plan bytes")
        );

        fs::write(metadata.join("manifest.json"), b"attacker pre-created file").unwrap();
        assert!(
            write_child_new(
                &metadata_cap,
                OsStr::new("manifest.json"),
                b"expected manifest"
            )
            .is_err()
        );
        drop(metadata_cap);
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_substitution_between_workspace_create_and_open() {
        use std::os::unix::fs::symlink;
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let parent = Dir::open_ambient_dir(&root, ambient_authority()).unwrap();
        parent.create_dir("issue").unwrap();
        let target = root.join("outside");
        fs::create_dir(&target).unwrap();
        fs::rename(root.join("issue"), root.join("created-issue")).unwrap();
        symlink(&target, root.join("issue")).unwrap();
        assert!(preview_workspace(&repository(), 123, &root.join("issue")).is_err());

        assert!(open_prepared_directory(&parent, OsStr::new("issue"), "workspace").is_err());
        assert!(
            fs::symlink_metadata(root.join("issue"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(target.is_dir());
        drop(parent);
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn detects_workspace_entry_replacement_without_deleting_the_replacement() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let parent = Dir::open_ambient_dir(&root, ambient_authority()).unwrap();
        parent.create_dir("issue").unwrap();
        let workspace = open_prepared_directory(&parent, OsStr::new("issue"), "workspace").unwrap();
        fs::rename(root.join("issue"), root.join("original")).unwrap();
        fs::create_dir(root.join("issue")).unwrap();
        fs::write(root.join("issue/attacker-data"), b"preserve me").unwrap();
        assert!(
            ensure_directory_entry_identity(
                &parent,
                OsStr::new("issue"),
                &workspace,
                "workspace at final issuance",
            )
            .is_err()
        );
        assert_eq!(
            fs::read(root.join("issue/attacker-data")).unwrap(),
            b"preserve me"
        );
        drop((workspace, parent));
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn lifecycle_checks_reject_checkout_and_metadata_entry_substitution() {
        let root = test_root();
        fs::create_dir_all(root.join("workspace/repository")).unwrap();
        fs::create_dir(root.join("workspace/.hecate")).unwrap();
        let parent = Dir::open_ambient_dir(&root, ambient_authority()).unwrap();
        let workspace =
            open_prepared_directory(&parent, OsStr::new("workspace"), "workspace").unwrap();
        let checkout =
            open_prepared_directory(&workspace, OsStr::new("repository"), "checkout").unwrap();
        let metadata =
            open_prepared_directory(&workspace, OsStr::new(".hecate"), "metadata").unwrap();

        fs::rename(
            root.join("workspace/repository"),
            root.join("workspace/repository-original"),
        )
        .unwrap();
        fs::create_dir(root.join("workspace/repository")).unwrap();
        fs::write(
            root.join("workspace/repository/replacement-marker"),
            b"preserve",
        )
        .unwrap();
        assert!(
            ensure_directory_entry_identity(
                &workspace,
                OsStr::new("repository"),
                &checkout,
                "checkout before issuance",
            )
            .is_err()
        );

        fs::rename(
            root.join("workspace/.hecate"),
            root.join("workspace/metadata-original"),
        )
        .unwrap();
        fs::create_dir(root.join("workspace/.hecate")).unwrap();
        fs::write(
            root.join("workspace/.hecate/replacement-marker"),
            b"preserve",
        )
        .unwrap();
        assert!(
            ensure_directory_entry_identity(
                &workspace,
                OsStr::new(".hecate"),
                &metadata,
                "metadata before issuance",
            )
            .is_err()
        );
        assert_eq!(
            fs::read(root.join("workspace/repository/replacement-marker")).unwrap(),
            b"preserve"
        );
        assert_eq!(
            fs::read(root.join("workspace/.hecate/replacement-marker")).unwrap(),
            b"preserve"
        );

        drop((metadata, checkout, workspace, parent));
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn rejects_junction_substitution_between_workspace_create_and_open() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let parent = Dir::open_ambient_dir(&root, ambient_authority()).unwrap();
        parent.create_dir("issue").unwrap();
        let target = root.join("outside");
        fs::create_dir(&target).unwrap();
        fs::remove_dir(root.join("issue")).unwrap();
        let output = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:HECATE_TEST_JUNCTION -Target $env:HECATE_TEST_JUNCTION_TARGET | Out-Null",
            ])
            .env("HECATE_TEST_JUNCTION", root.join("issue"))
            .env("HECATE_TEST_JUNCTION_TARGET", &target)
            .output()
            .expect("junction creator must start");
        assert!(
            output.status.success(),
            "junction setup failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(preview_workspace(&repository(), 123, &root.join("issue")).is_err());
        assert!(open_prepared_directory(&parent, OsStr::new("issue"), "workspace").is_err());
        assert!(root.join("issue").exists());
        drop(parent);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_to_overwrite_existing_workspace() {
        let root = test_root();
        let repository = repository();
        let preview = preview_workspace(&repository, 123, &root).unwrap();
        fs::create_dir_all(&preview.path).unwrap();
        fs::write(preview.path.join("user-data.txt"), "keep").unwrap();
        let error = create_workspace(&repository, 123, &plan(), &root, true).unwrap_err();
        assert!(error.contains("will not be overwritten"));
        assert!(error.contains("Resume") && error.contains("--workspace-dir"));
        assert_eq!(
            fs::read_to_string(preview.path.join("user-data.txt")).unwrap(),
            "keep"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_remote_branch_name_collision_before_creating_workspace() {
        let source = init_source_repository();
        assert!(
            git(&source, &["branch", "hecate/issue-123"])
                .status
                .success()
        );
        let root = test_root();
        let mut repository = repository();
        repository.commit = git_text(&source, ["rev-parse", "HEAD"]).unwrap();
        let preview = preview_workspace(&repository, 123, &root).unwrap();
        let error =
            create_workspace_from_source(&repository, &plan(), &preview, source.to_str().unwrap())
                .unwrap_err();
        assert!(error.contains("already exists"));
        assert!(!preview.path.exists());
        let _ = fs::remove_dir_all(source);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_invalid_repository_information() {
        let root = test_root();
        assert!(preview_workspace(&repository(), 123, Path::new("")).is_err());
        assert!(preview_workspace(&repository(), 0, &root).is_err());
        let mut invalid = repository();
        invalid.owner = "../outside".into();
        assert!(preview_workspace(&invalid, 123, &root).is_err());
        assert!(!root.exists());
    }

    #[test]
    fn reports_git_clone_failure_and_keeps_reserved_workspace() {
        let source = init_source_repository();
        let mut repository = repository();
        repository.default_branch = "missing-branch".into();
        let root = test_root();
        let preview = preview_workspace(&repository, 123, &root).unwrap();
        let error =
            create_workspace_from_source(&repository, &plan(), &preview, source.to_str().unwrap())
                .unwrap_err();
        assert!(error.contains("Git could not clone repository"));
        assert!(!error.contains("fatal:"));
        assert!(preview.path.is_dir());
        let notes = preview.path.join("notes.txt");
        fs::write(&notes, "keep").unwrap();
        GIT_CALLS.with(|calls| calls.set(0));
        let retry = prepare_with(
            &plan(),
            None,
            |p| create_workspace(&repository, 123, p, &root, true),
            |_| panic!("must not publish a receipt after failed setup"),
        );
        assert!(matches!(retry, Err(message) if message.contains("already exists")));
        let blocked = crate::cli::blocked_resume_without_prompt(&preview.path, &"a".repeat(64));
        assert!(blocked.contains("preserve your files") && blocked.contains("new copy"));
        GIT_CALLS.with(|calls| assert_eq!(calls.get(), 0));
        assert_eq!(fs::read_to_string(notes).unwrap(), "keep");
        assert!(!preview.path.join(".hecate/plan-v1.json").exists());
        assert!(!preview.path.join(".hecate/workspace-v1.json").exists());
        let _ = fs::remove_dir_all(source);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_description_is_readable_but_cannot_resume() {
        let mut old = plan();
        old.issue_body_sha256 = Some("invalid".into());
        assert!(
            encode_plan(&old)
                .unwrap_err()
                .contains("description digest")
        );
        old.issue_body_sha256 = None;
        let source = init_source_repository();
        let root = test_root();
        let mut repo = repository();
        repo.commit = git_text(&source, ["rev-parse", "HEAD"]).unwrap();
        let preview = preview_workspace(&repo, 123, &root).unwrap();
        let ws =
            create_workspace_from_source(&repo, &old, &preview, source.to_str().unwrap()).unwrap();
        assert_eq!(load_plan(&ws.plan_path).unwrap(), old);
        let receipt = ws.receipt().unwrap();
        GIT_CALLS.with(|calls| calls.set(0));
        let err = WorkspaceResult::resume(&ws.path, &receipt)
            .unwrap_err()
            .message();
        assert!(err.contains("older plan") && err.contains("fresh copy"));
        assert!(crate::cli::blocked_resume_without_prompt(&ws.path, &receipt).contains(&err));
        GIT_CALLS.with(|calls| assert_eq!(calls.get(), 0));
        assert!(ws.plan_path.exists());
        drop(ws);
        let _ = fs::remove_dir_all(source);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cancellation_creates_nothing_and_plan_files_are_versioned_and_validated() {
        let root = test_root();
        let error = create_workspace(&repository(), 123, &plan(), &root, false).unwrap_err();
        assert!(error.contains("cancelled"));
        assert!(!root.exists());

        let metadata = test_root();
        fs::create_dir_all(&metadata).unwrap();
        let plan_path = metadata.join("plan.json");
        save_plan(&plan_path, &plan()).unwrap();
        let stored: StoredContributionPlan =
            serde_json::from_slice(&fs::read(&plan_path).unwrap()).unwrap();
        assert_eq!(stored.schema_version, PLAN_SCHEMA_VERSION);
        assert_eq!(load_plan(&plan_path).unwrap(), plan());
        let _ = fs::remove_dir_all(metadata);
    }

    #[test]
    fn schema_v1_plan_without_change_map_fields_loads_with_safe_defaults() {
        let stored = StoredContributionPlan {
            schema_version: PLAN_SCHEMA_VERSION,
            plan: plan(),
        };
        let mut value = serde_json::to_value(stored).unwrap();
        let plan_value = value["plan"].as_object_mut().unwrap();
        assert!(!plan_value.contains_key("change_justifications"));
        assert!(!plan_value.contains_key("change_justifications_truncated"));
        assert!(plan_value.contains_key("change_justifications_truncation_reasons"));
        assert!(plan_value.contains_key("change_justification_format"));
        plan_value.remove("change_justifications");
        plan_value.remove("change_justifications_truncated");
        plan_value.remove("change_justifications_truncation_reasons");
        plan_value.remove("change_justification_format");

        let decoded = decode_plan(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(decoded.change_justifications.is_empty());
        assert!(!decoded.change_justifications_truncated);
        assert_eq!(decoded.change_justifications_truncation_reasons, None);
        assert_eq!(decoded.change_justification_format, None);
        assert_eq!(PLAN_SCHEMA_VERSION, 1);
    }

    #[test]
    fn validates_change_justification_bounds_and_relative_paths() {
        let mut invalid_path = plan();
        invalid_path
            .change_justifications
            .push(crate::planning::ChangeJustification {
                path: Some("../outside.rs".into()),
                language: Some(crate::analysis::analyzer::LanguageId::Rust),
                declaration_id: None,
                symbol_id: None,
                symbol_name: None,
                relationship_target_id: None,
                line: None,
                source_range: None,
                roles: vec![],
                evidence: vec![],
                support: crate::planning::CandidateSupport::Insufficient,
                uncertainties: vec![],
                evidence_truncated: false,
            });
        assert!(
            validate_plan(&invalid_path)
                .unwrap_err()
                .contains("invalid change-justification path")
        );

        let mut too_many = plan();
        too_many.change_justifications = vec![
            crate::planning::ChangeJustification {
                path: None,
                language: None,
                declaration_id: None,
                symbol_id: None,
                symbol_name: None,
                relationship_target_id: None,
                line: None,
                source_range: None,
                roles: vec![],
                evidence: vec![],
                support: crate::planning::CandidateSupport::Insufficient,
                uncertainties: vec![],
                evidence_truncated: false,
            };
            crate::planning::MAX_CHANGE_JUSTIFICATIONS + 1
        ];
        assert!(
            validate_plan(&too_many)
                .unwrap_err()
                .contains("candidate limit")
        );
    }

    #[test]
    fn rejects_windows_absolute_unc_and_malformed_repository_paths_on_encode_and_decode() {
        for invalid in [
            "/etc/passwd",
            "C:/repo/src/lib.rs",
            "\\\\server\\share\\file.rs",
            "src//file.rs",
            "src/./file.rs",
            "src/../outside.rs",
        ] {
            let mut invalid_plan = plan();
            invalid_plan
                .change_justifications
                .push(heuristic_candidate(invalid));
            assert!(
                encode_plan(&invalid_plan).is_err(),
                "encode accepted {invalid:?}"
            );

            let malformed_bytes = serde_json::to_vec(&StoredContributionPlan {
                schema_version: PLAN_SCHEMA_VERSION,
                plan: invalid_plan,
            })
            .unwrap();
            assert!(
                decode_plan(&malformed_bytes).is_err(),
                "decode accepted {invalid:?}"
            );
        }
    }

    #[test]
    fn rejects_inconsistent_support_ranges_and_relationship_resolution() {
        let mut wrong_support = plan();
        let mut candidate = heuristic_candidate("src/cache.rs");
        candidate.support = crate::planning::CandidateSupport::DirectIssueReference;
        wrong_support.change_justifications.push(candidate);
        assert!(
            encode_plan(&wrong_support)
                .unwrap_err()
                .contains("support classification")
        );

        let mut invalid_range = plan();
        let mut candidate = heuristic_candidate("src/cache.rs");
        candidate.source_range = Some(crate::planning::PlanSourceRange {
            start_line: 3,
            start_column: Some(5),
            start_byte: Some(20),
            end_line: 3,
            end_column: Some(4),
            end_byte: Some(21),
            precision: crate::planning::PlanRangePrecision::Exact,
        });
        invalid_range.change_justifications.push(candidate);
        assert!(
            encode_plan(&invalid_range)
                .unwrap_err()
                .contains("invalid change-justification range")
        );

        let mut invalid_relationship = plan();
        let mut candidate = heuristic_candidate("src/cache.rs");
        candidate.roles = vec![crate::planning::ChangeCandidateRole::ExplicitRelationshipCandidate];
        candidate.evidence = vec![crate::planning::ChangeEvidence::ExplicitRelationship {
            kind: crate::planning::PlanRelationshipKind::ImportTarget,
            source_id: "source:1".into(),
            target_id: None,
            target_declaration_id: None,
            target_candidates: vec!["target:1".into()],
            target_path: None,
            resolution: crate::planning::PlanRelationshipResolution::RecordedTarget,
            target_analysis: crate::planning::PlanTargetAnalysis::Unknown,
            details: crate::planning::PlanRelationshipDetails::RustImport,
        }];
        candidate.support = crate::planning::CandidateSupport::ExplicitRelationshipContext;
        candidate.uncertainties = vec![crate::planning::PlanUncertainty::AmbiguousCandidates];
        invalid_relationship.change_justifications.push(candidate);
        let bytes = serde_json::to_vec(&StoredContributionPlan {
            schema_version: PLAN_SCHEMA_VERSION,
            plan: invalid_relationship,
        })
        .unwrap();
        assert!(
            decode_plan(&bytes)
                .unwrap_err()
                .contains("internally inconsistent relationship")
        );
    }

    #[test]
    fn validates_relationship_candidate_identity_and_preserves_unresolved_states() {
        use crate::planning::{
            PlanRelationshipResolution as Resolution, PlanTargetAnalysis as TargetAnalysis,
            PlanUncertainty as Uncertainty,
        };

        let unknown = TargetAnalysis::Unknown;
        let invalid_candidates = [
            relationship_candidate(
                Some("src/target.rs"),
                Some("target:a"),
                None,
                vec![explicit_relationship(
                    Some("target:b"),
                    None,
                    &[],
                    Some("src/target.rs"),
                    Resolution::RecordedTarget,
                    unknown,
                )],
                vec![Uncertainty::TargetAnalysisUnavailable],
            ),
            relationship_candidate(
                Some("src/target.rs"),
                Some("decl:a"),
                Some("decl:b"),
                vec![explicit_relationship(
                    Some("decl:a"),
                    Some("decl:a"),
                    &[],
                    Some("src/target.rs"),
                    Resolution::RecordedTarget,
                    unknown,
                )],
                vec![Uncertainty::TargetAnalysisUnavailable],
            ),
            relationship_candidate(
                Some("src/wrong.rs"),
                Some("target:a"),
                None,
                vec![explicit_relationship(
                    Some("target:a"),
                    None,
                    &[],
                    Some("src/target.rs"),
                    Resolution::RecordedTarget,
                    unknown,
                )],
                vec![Uncertainty::TargetAnalysisUnavailable],
            ),
            relationship_candidate(
                Some("src/target.rs"),
                Some("target:a"),
                None,
                vec![
                    explicit_relationship(
                        Some("target:a"),
                        None,
                        &[],
                        Some("src/target.rs"),
                        Resolution::RecordedTarget,
                        unknown,
                    ),
                    explicit_relationship(
                        Some("target:b"),
                        None,
                        &[],
                        Some("src/target.rs"),
                        Resolution::RecordedTarget,
                        unknown,
                    ),
                ],
                vec![Uncertainty::TargetAnalysisUnavailable],
            ),
            relationship_candidate(
                None,
                Some("target:a"),
                None,
                vec![
                    explicit_relationship(
                        Some("target:a"),
                        None,
                        &[],
                        Some("src/one.rs"),
                        Resolution::RecordedTarget,
                        unknown,
                    ),
                    explicit_relationship(
                        Some("target:a"),
                        None,
                        &[],
                        Some("src/two.rs"),
                        Resolution::RecordedTarget,
                        unknown,
                    ),
                ],
                vec![Uncertainty::TargetAnalysisUnavailable],
            ),
        ];
        for candidate in invalid_candidates {
            let mut stored = plan();
            stored.change_justifications.push(candidate);
            assert!(validate_plan(&stored).is_err());
        }

        let mut unresolved = plan();
        unresolved
            .change_justifications
            .push(relationship_candidate(
                Some("src/target.rs"),
                None,
                None,
                vec![explicit_relationship(
                    None,
                    None,
                    &[],
                    Some("src/target.rs"),
                    Resolution::Unresolved,
                    unknown,
                )],
                vec![
                    Uncertainty::UnresolvedRelationship,
                    Uncertainty::TargetAnalysisUnavailable,
                ],
            ));
        assert!(validate_plan(&unresolved).is_ok());

        let mut ambiguous = plan();
        ambiguous.change_justifications.push(relationship_candidate(
            None,
            Some("target:a"),
            None,
            vec![explicit_relationship(
                None,
                None,
                &["target:a", "target:b"],
                None,
                Resolution::AmbiguousCandidates,
                unknown,
            )],
            vec![
                Uncertainty::AmbiguousCandidates,
                Uncertainty::TargetAnalysisUnavailable,
            ],
        ));
        assert!(validate_plan(&ambiguous).is_ok());

        let mut declaration = plan();
        declaration
            .change_justifications
            .push(relationship_candidate(
                Some("src/target.rs"),
                Some("decl:a"),
                Some("decl:a"),
                vec![explicit_relationship(
                    Some("decl:a"),
                    Some("decl:a"),
                    &[],
                    Some("src/target.rs"),
                    Resolution::RecordedTarget,
                    unknown,
                )],
                vec![Uncertainty::TargetAnalysisUnavailable],
            ));
        assert!(validate_plan(&declaration).is_ok());
    }

    #[test]
    fn enforces_candidate_and_plan_truncation_metadata_independently() {
        use crate::planning::{CandidateSupport, PlanTruncationReason, PlanUncertainty};

        let mut local_only = plan();
        let mut candidate = heuristic_candidate("src/cache.rs");
        candidate.evidence_truncated = true;
        candidate
            .uncertainties
            .push(PlanUncertainty::EvidenceTruncated);
        local_only.change_justifications.push(candidate.clone());
        assert!(!local_only.change_justifications_truncated);
        assert!(validate_plan(&local_only).is_ok());

        let mut missing_uncertainty = plan();
        candidate.uncertainties.pop();
        missing_uncertainty
            .change_justifications
            .push(candidate.clone());
        assert!(validate_plan(&missing_uncertainty).is_err());

        let mut false_uncertainty = plan();
        candidate.evidence_truncated = false;
        candidate
            .uncertainties
            .push(PlanUncertainty::EvidenceTruncated);
        false_uncertainty.change_justifications.push(candidate);
        assert!(validate_plan(&false_uncertainty).is_err());

        let mut collection = plan();
        collection.change_justifications =
            vec![heuristic_candidate("src/cache.rs"); crate::planning::MAX_CHANGE_JUSTIFICATIONS];
        collection.change_justifications_truncated = true;
        collection.change_justifications_truncation_reasons =
            Some(vec![PlanTruncationReason::CandidateLimit]);
        assert!(validate_plan(&collection).is_ok());

        let mut inconsistent = collection.clone();
        inconsistent.change_justifications_truncated = false;
        assert!(validate_plan(&inconsistent).is_err());
        let mut duplicate_reason = collection;
        duplicate_reason.change_justifications_truncation_reasons = Some(vec![
            PlanTruncationReason::CandidateLimit,
            PlanTruncationReason::CandidateLimit,
        ]);
        assert!(validate_plan(&duplicate_reason).is_err());

        let mut no_evidence = plan();
        no_evidence.change_justifications_truncated = true;
        no_evidence.change_justifications_truncation_reasons =
            Some(vec![PlanTruncationReason::UpstreamStructuralEvidence]);
        assert!(validate_plan(&no_evidence).is_err());
        assert_eq!(
            CandidateSupport::Heuristic,
            heuristic_candidate("src/a").support
        );
    }

    #[test]
    fn current_truncation_format_requires_consistent_reasons_on_encode_and_decode() {
        use crate::planning::PlanTruncationReason;

        let mut valid = plan();
        valid
            .change_justifications
            .push(heuristic_candidate("src/cache.rs"));
        valid.change_justifications_truncated = true;
        valid.change_justifications_truncation_reasons =
            Some(vec![PlanTruncationReason::UpstreamStructuralEvidence]);
        assert!(encode_plan(&valid).is_ok());
        let bytes = encode_plan(&valid).unwrap();
        assert!(decode_plan(&bytes).is_ok());

        let mut missing_reasons = valid.clone();
        missing_reasons.change_justifications_truncation_reasons = None;
        assert!(encode_plan(&missing_reasons).is_err());
        let malformed = serde_json::to_vec(&StoredContributionPlan {
            schema_version: PLAN_SCHEMA_VERSION,
            plan: missing_reasons,
        })
        .unwrap();
        assert!(decode_plan(&malformed).is_err());

        let mut empty_reasons = valid.clone();
        empty_reasons.change_justifications_truncation_reasons = Some(vec![]);
        assert!(encode_plan(&empty_reasons).is_err());
        let malformed = serde_json::to_vec(&StoredContributionPlan {
            schema_version: PLAN_SCHEMA_VERSION,
            plan: empty_reasons,
        })
        .unwrap();
        assert!(decode_plan(&malformed).is_err());

        let mut reasons_without_truncation = plan();
        reasons_without_truncation.change_justifications_truncation_reasons =
            Some(vec![PlanTruncationReason::UpstreamStructuralEvidence]);
        assert!(encode_plan(&reasons_without_truncation).is_err());
        let malformed = serde_json::to_vec(&StoredContributionPlan {
            schema_version: PLAN_SCHEMA_VERSION,
            plan: reasons_without_truncation,
        })
        .unwrap();
        assert!(decode_plan(&malformed).is_err());
    }

    #[test]
    fn current_truncation_metadata_without_its_format_marker_is_rejected() {
        let mut current = plan();
        current
            .change_justifications
            .push(heuristic_candidate("src/cache.rs"));
        current.change_justification_format = None;
        let malformed = serde_json::to_vec(&StoredContributionPlan {
            schema_version: PLAN_SCHEMA_VERSION,
            plan: current.clone(),
        })
        .unwrap();
        assert!(decode_plan(&malformed).is_err());
        assert!(encode_plan(&current).is_err());
    }

    #[test]
    fn legacy_schema_v1_change_map_without_truncation_reasons_still_loads() {
        let mut legacy = plan();
        legacy
            .change_justifications
            .push(heuristic_candidate("src/cache.rs"));
        legacy.change_justifications_truncated = true;
        legacy.change_justifications_truncation_reasons = None;
        legacy.change_justification_format = None;
        let bytes = serde_json::to_vec(&StoredContributionPlan {
            schema_version: PLAN_SCHEMA_VERSION,
            plan: legacy.clone(),
        })
        .unwrap();

        let decoded = decode_plan(&bytes).unwrap();
        assert_eq!(decoded.change_justifications, legacy.change_justifications);
        assert!(decoded.change_justifications_truncated);
        assert_eq!(decoded.change_justifications_truncation_reasons, None);
        assert_eq!(decoded.change_justification_format, None);
        assert!(encode_plan(&decoded).is_err());
    }

    #[test]
    fn validates_known_target_parse_and_capability_combinations() {
        use crate::planning::{
            PlanCapabilityStatus as Capability, PlanParseStatus as Parse,
            PlanRelationshipResolution as Resolution, PlanTargetAnalysis as TargetAnalysis,
            PlanUncertainty as Uncertainty,
        };

        let valid = [
            (
                Parse::NotParsed,
                Capability::Unsupported,
                vec![Uncertainty::NotParsed, Uncertainty::UnsupportedLanguage],
            ),
            (
                Parse::NotParsed,
                Capability::Supported,
                vec![Uncertainty::NotParsed],
            ),
            (
                Parse::Partial,
                Capability::Partial,
                vec![
                    Uncertainty::PartialParse,
                    Uncertainty::StructuralCapabilityPartial,
                ],
            ),
            (
                Parse::Failed,
                Capability::Supported,
                vec![Uncertainty::ParseFailed],
            ),
            (
                Parse::Complete,
                Capability::Partial,
                vec![Uncertainty::StructuralCapabilityPartial],
            ),
        ];
        for (parse_status, capability, uncertainties) in valid {
            let mut stored = plan();
            stored.change_justifications.push(relationship_candidate(
                Some("src/target.rs"),
                Some("target:a"),
                None,
                vec![explicit_relationship(
                    Some("target:a"),
                    None,
                    &[],
                    Some("src/target.rs"),
                    Resolution::RecordedTarget,
                    TargetAnalysis::Known {
                        parse_status,
                        capability,
                    },
                )],
                uncertainties,
            ));
            assert!(
                validate_plan(&stored).is_ok(),
                "accepted pair {parse_status:?}/{capability:?}"
            );
        }

        for (parse_status, capability) in [
            (Parse::Complete, Capability::Unsupported),
            (Parse::Partial, Capability::Unsupported),
            (Parse::Failed, Capability::Unsupported),
        ] {
            let mut stored = plan();
            stored.change_justifications.push(relationship_candidate(
                Some("src/target.rs"),
                Some("target:a"),
                None,
                vec![explicit_relationship(
                    Some("target:a"),
                    None,
                    &[],
                    Some("src/target.rs"),
                    Resolution::RecordedTarget,
                    TargetAnalysis::Known {
                        parse_status,
                        capability,
                    },
                )],
                vec![],
            ));
            assert!(
                validate_plan(&stored).is_err(),
                "accepted impossible pair {parse_status:?}/{capability:?}"
            );
        }
    }

    #[test]
    fn enforces_nested_evidence_and_serialized_size_limits_before_writing() {
        let mut too_many_evidence = plan();
        let mut candidate = heuristic_candidate("src/cache.rs");
        candidate.evidence = vec![
            crate::planning::ChangeEvidence::FilenameHeuristic {
                detail: "cache".into(),
            };
            crate::planning::MAX_CHANGE_EVIDENCE_PER_CANDIDATE + 1
        ];
        too_many_evidence.change_justifications.push(candidate);
        assert!(
            encode_plan(&too_many_evidence)
                .unwrap_err()
                .contains("per-candidate evidence limit")
        );

        let mut too_large = plan();
        too_large.interpretation = "x".repeat(MAX_PLAN_METADATA_BYTES as usize + 1);
        let error = encode_plan(&too_large).unwrap_err();
        assert!(error.contains("2 MiB metadata limit"));

        let oversized_bytes = vec![b' '; MAX_PLAN_METADATA_BYTES as usize + 1];
        assert!(
            decode_plan(&oversized_bytes)
                .unwrap_err()
                .contains("2 MiB metadata limit")
        );
    }

    #[test]
    fn load_rejects_unknown_schema_and_invalid_plan() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let path = root.join("plan.json");
        let mut stored = StoredContributionPlan {
            schema_version: PLAN_SCHEMA_VERSION + 1,
            plan: plan(),
        };
        fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();
        assert!(
            load_plan(&path)
                .unwrap_err()
                .contains("Unsupported contribution plan schema")
        );
        stored.schema_version = PLAN_SCHEMA_VERSION;
        stored.plan.issue_title.clear();
        fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();
        assert!(load_plan(&path).unwrap_err().contains("empty issue title"));
        let _ = fs::remove_dir_all(root);
    }
}
