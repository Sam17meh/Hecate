pub(crate) mod activity;
mod limits;
mod transport;
use flate2::bufread::GzDecoder;
use reqwest::blocking::{Client, Response};
use transport::{Authentication, Error};

use serde::Deserialize;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const MAX_SOURCE_ARCHIVE_BYTES: u64 = 200 * 1024 * 1024;
const MAX_EXTRACTED_SOURCE_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_GITHUB_JSON_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_GITHUB_ERROR_RESPONSE_BYTES: u64 = 4 * 1024;
const MAX_GITHUB_ISSUES_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_GITHUB_ISSUES: usize = 10_000;

/// Local configuration only. This says nothing about GitHub accepting a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GitHubAccess {
    Anonymous,
    Configured(TokenSource),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenSource {
    GitHubToken,
    GhToken,
}

impl TokenSource {
    fn variable(self) -> &'static str {
        match self {
            Self::GitHubToken => "GITHUB_TOKEN",
            Self::GhToken => "GH_TOKEN",
        }
    }
}

impl std::fmt::Display for GitHubAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Anonymous => f.write_str("Anonymous"),
            Self::Configured(source) => write!(f, "Configured via {}", source.variable()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubRepository {
    pub id: Option<u64>,
    pub owner: String,
    pub name: String,
    pub default_branch: String,
    pub commit: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubIssue {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub url: String,
    pub comments: u64,
    pub created_at: String,
    pub updated_at: String,
}

pub struct GitHubClient {
    auth: Authentication,
    archive_origin: String,
    identity: RefCell<Option<(String, u64)>>,
    http: Client,
    api_base: String,
    cache_dir: PathBuf,
    limits: Arc<Mutex<limits::Limits>>,
    responses: RefCell<BTreeMap<String, Vec<u8>>>,
}

impl std::fmt::Debug for GitHubClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitHubClient")
            .field("access", &self.access())
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Owner {
    login: String,
}

#[derive(Deserialize)]
struct RepositoryResponse {
    id: Option<u64>,
    owner: Owner,
    full_name: Option<String>,
    private: Option<bool>,
    visibility: Option<String>,
    name: String,
    html_url: String,
    default_branch: String,
}

#[derive(Deserialize)]
struct CommitResponse {
    sha: String,
}

#[derive(Deserialize)]
struct IssueResponse {
    number: u64,
    title: String,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    comments: u64,
    created_at: String,
    updated_at: String,
    #[serde(default)]
    labels: Vec<LabelResponse>,
    pull_request: Option<serde_json::Value>,
}

impl From<IssueResponse> for GitHubIssue {
    fn from(issue: IssueResponse) -> Self {
        Self {
            number: issue.number,
            title: issue.title,
            body: issue.body.unwrap_or_default(),
            labels: issue.labels.into_iter().map(|label| label.name).collect(),
            url: issue.html_url,
            comments: issue.comments,
            created_at: issue.created_at,
            updated_at: issue.updated_at,
        }
    }
}

#[derive(Deserialize)]
struct LabelResponse {
    name: String,
}

impl GitHubClient {
    /// Inspect this client's original selection without reading the environment or contacting GitHub.
    pub(crate) fn access(&self) -> GitHubAccess {
        match &self.auth {
            Authentication::Anonymous => GitHubAccess::Anonymous,
            Authentication::Bearer(source, _) => GitHubAccess::Configured(*source),
        }
    }

    pub fn new() -> Result<Self, String> {
        let cache_dir = cache_dir_from_config(std::env::var_os("HECATE_CACHE_DIR"));
        static LIMITS: OnceLock<Arc<Mutex<limits::Limits>>> = OnceLock::new();
        let mut client = Self::build(
            transport::API.to_owned(),
            cache_dir,
            Authentication::environment()?,
        )?;
        client.limits = LIMITS.get_or_init(Default::default).clone();
        Ok(client)
    }

    #[cfg(test)]
    fn with_config(api_base: String, cache_dir: PathBuf) -> Result<Self, String> {
        Self::build(api_base, cache_dir, Authentication::Anonymous)
    }

    fn build(api_base: String, cache_dir: PathBuf, auth: Authentication) -> Result<Self, String> {
        #[cfg(not(test))]
        if api_base != transport::API {
            return Err(Error::UnexpectedRedirect.into());
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(transport::TIMEOUT)
            .build()
            .map_err(|_| "Could not initialize GitHub client")?;
        Ok(Self {
            auth,
            archive_origin: transport::ARCHIVES.to_owned(),
            identity: Default::default(),
            http,
            api_base,
            cache_dir,
            limits: Default::default(),
            responses: Default::default(),
        })
    }

    pub fn parse_repository(input: &str) -> Result<(String, String), String> {
        Self::parse_target(input).map_err(String::from)
    }

    fn parse_target(input: &str) -> Result<(String, String), Error> {
        let value = input.trim();
        // Split before URL normalization can remove dot segments or reinterpret backslashes.
        let path = if let Some((scheme, rest)) = value.split_once("://") {
            let (host, path) = rest.split_once('/').ok_or(Error::InvalidRepository)?;
            if !scheme.eq_ignore_ascii_case("https")
                || !(host.eq_ignore_ascii_case("github.com")
                    || host.eq_ignore_ascii_case("github.com:443"))
            {
                return Err(Error::InvalidRepository);
            }
            path.strip_suffix('/').unwrap_or(path)
        } else {
            value
        };
        let (owner, name) = path.split_once('/').ok_or(Error::InvalidRepository)?;
        let name = name.strip_suffix(".git").unwrap_or(name);
        if !valid_segment(owner)
            || !valid_segment(name)
            || owner.starts_with('-')
            || owner.ends_with('-')
            || owner.contains(['.', '_'])
        {
            return Err(Error::InvalidRepository);
        }
        Ok((owner.to_owned(), name.to_owned()))
    }

    pub(crate) fn check_budget(&self, search: bool, needed: u64) -> Result<(), Error> {
        self.limits
            .lock()
            .unwrap()
            .check(search, needed, limits::now())
            .map_err(|e| e.for_anonymous_request(matches!(self.auth, Authentication::Anonymous)))
    }

    fn json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, Error> {
        self.json_with_limit(url, MAX_GITHUB_JSON_RESPONSE_BYTES)
            .map(|(value, _)| value)
    }

    fn json_with_limit<T: for<'de> Deserialize<'de>>(
        &self,
        url: &str,
        limit: u64,
    ) -> Result<(T, u64), Error> {
        let decode =
            |bytes: &[u8]| serde_json::from_slice(bytes).map_err(|_| Error::InvalidResponse);
        if let Some(bytes) = self.responses.borrow().get(url) {
            if bytes.len() as u64 > limit {
                return Err(Error::TooLarge(limit));
            }
            return Ok((decode(bytes)?, bytes.len() as u64));
        }
        let bytes = read_response_limited(self.request(url)?, limit)?;
        let length = bytes.len() as u64;
        let value = decode(&bytes)?;
        let mut cache = self.responses.borrow_mut();
        // Bound retained JSON even for repository-wide issue pagination.
        if cache.len() < 64
            && cache.values().map(|v| v.len()).sum::<usize>() + bytes.len() <= 56 * 1024 * 1024
        {
            cache.insert(url.into(), bytes);
        }
        Ok((value, length))
    }

    fn metadata(
        &self,
        owner: &str,
        name: &str,
        expected: Option<u64>,
    ) -> Result<RepositoryResponse, Error> {
        let full = format!("{owner}/{name}");
        let metadata: RepositoryResponse = self.json(&format!(
            "{}/repos/{}",
            self.api_base,
            full.to_ascii_lowercase()
        ))?;
        if metadata.private != Some(false) || metadata.visibility.as_deref() != Some("public") {
            return Err(Error::UnsupportedVisibility);
        }
        if !metadata.owner.login.eq_ignore_ascii_case(owner)
            || !metadata.name.eq_ignore_ascii_case(name)
            || !metadata
                .html_url
                .eq_ignore_ascii_case(&format!("https://github.com/{full}"))
            || metadata
                .full_name
                .as_ref()
                .is_some_and(|n| !n.eq_ignore_ascii_case(&full))
            || metadata.id == Some(0)
            || (expected.is_some() && metadata.id != expected)
        {
            return Err(Error::IdentityMismatch);
        }
        if let Some(id) = metadata.id {
            let mut previous = self.identity.borrow_mut();
            if previous.as_ref().is_some_and(|(url, old)| {
                url.eq_ignore_ascii_case(&metadata.html_url) && *old != id
            }) {
                return Err(Error::IdentityMismatch);
            }
            *previous = Some((metadata.html_url.clone(), id));
        }
        Ok(metadata)
    }

    pub fn repository(&self, input: &str) -> Result<GitHubRepository, Error> {
        self.repository_with_id(input, None)
    }

    pub(crate) fn repository_with_id(
        &self,
        input: &str,
        expected: Option<u64>,
    ) -> Result<GitHubRepository, Error> {
        let (owner, name) = Self::parse_target(input)?;
        let metadata = self.metadata(&owner, &name, expected)?;
        if metadata.default_branch.is_empty()
            || metadata
                .default_branch
                .split('/')
                .any(|s| matches!(s, "" | "." | ".."))
        {
            return Err(Error::InvalidResponse);
        }
        let mut endpoint =
            reqwest::Url::parse(&format!("{}/repos/{owner}/{name}/commits", self.api_base))
                .map_err(|_| Error::InvalidRepository)?;
        endpoint
            .path_segments_mut()
            .map_err(|_| Error::InvalidRepository)?
            .push(&metadata.default_branch);
        let commit: CommitResponse = self.json(endpoint.as_str())?;
        if commit.sha.len() != 40 || !commit.sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::InvalidResponse);
        }
        Ok(GitHubRepository {
            id: metadata.id,
            owner: metadata.owner.login,
            name: metadata.name,
            default_branch: metadata.default_branch,
            commit: commit.sha,
            url: metadata.html_url,
        })
    }

    pub(crate) fn check_public(&self, repository: &GitHubRepository) -> Result<(), Error> {
        let (owner, name) = Self::parse_target(&repository.url)?;
        if !owner.eq_ignore_ascii_case(&repository.owner)
            || !name.eq_ignore_ascii_case(&repository.name)
        {
            return Err(Error::IdentityMismatch);
        }
        self.metadata(&repository.owner, &repository.name, repository.id)?;
        Ok(())
    }

    pub fn source_checkout(&self, repository: &GitHubRepository) -> Result<PathBuf, String> {
        self.check_public(repository)?;

        let cache = self
            .cache_dir
            .join("repositories")
            .join(format!(
                "{}-{}",
                safe_cache_part(&repository.owner),
                safe_cache_part(&repository.name)
            ))
            .join(&repository.commit);
        let commit = &repository.commit;
        if commit.is_empty() || !commit.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err("Invalid repository cache revision".into());
        }
        // Older versions extracted in place. Never merge into or remove an unfinished checkout.
        let cache = if cache.try_exists().map_err(|e| e.to_string())? && !complete(&cache, commit) {
            cache.with_extension("ready")
        } else {
            cache
        };
        if complete(&cache, commit) {
            report_skipped_links(&cache);
            return repository_root(&cache);
        }
        let archive_url = format!(
            "{}/repos/{}/{}/tarball/{}",
            self.api_base.trim_end_matches('/'),
            repository.owner,
            repository.name,
            repository.commit
        );
        let response = self.send(&archive_url, true)?;
        publish_checkout(&cache, commit, |stage| {
            unpack_github_archive(response, stage)
        })
    }

    pub fn open_issues(&self, repository: &GitHubRepository) -> Result<Vec<GitHubIssue>, String> {
        let mut issues = Vec::new();
        let mut response_bytes = 0u64;
        let base = self.api_base.trim_end_matches('/');
        for page in 1..=1000 {
            let url = format!(
                "{base}/repos/{}/{}/issues?state=open&per_page=100&page={page}",
                repository.owner, repository.name
            );
            let (records, page_bytes): (Vec<IssueResponse>, u64) =
                self.json_with_limit(&url, MAX_GITHUB_JSON_RESPONSE_BYTES)?;
            let count = records.len();
            let new_issue_count = records
                .iter()
                .filter(|issue| issue.pull_request.is_none())
                .count();
            response_bytes =
                checked_issue_budgets(response_bytes, page_bytes, issues.len(), new_issue_count)?;
            issues.extend(
                records
                    .into_iter()
                    .filter(|issue| issue.pull_request.is_none())
                    .map(GitHubIssue::from),
            );
            if count < 100 {
                return Ok(issues);
            }
        }
        Err("GitHub issue pagination exceeded 1000 pages".to_string())
    }
}

fn cache_dir_from_config(configured: Option<OsString>) -> PathBuf {
    nonblank_configured_path(configured)
        .unwrap_or_else(|| std::env::temp_dir().join("hecate-cache"))
}

fn nonblank_configured_path(value: Option<OsString>) -> Option<PathBuf> {
    value
        .filter(|value| !value.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
}

fn select_github_token(
    get: impl Fn(&str) -> Option<OsString>,
) -> Result<Option<(TokenSource, String)>, Error> {
    for source in [TokenSource::GitHubToken, TokenSource::GhToken] {
        if let Some(value) = get(source.variable()) {
            let token = value.into_string().map_err(|_| Error::InvalidCredential)?;
            if !token.trim().is_empty() {
                return Ok(Some((source, token)));
            }
        }
    }
    Ok(None)
}

fn body_error(error: std::io::Error) -> Error {
    if error.kind() == std::io::ErrorKind::TimedOut
        || error
            .get_ref()
            .and_then(|e| e.downcast_ref::<reqwest::Error>())
            .is_some_and(reqwest::Error::is_timeout)
    {
        Error::Timeout
    } else {
        Error::Incomplete
    }
}

fn read_response_limited(response: Response, limit: u64) -> Result<Vec<u8>, Error> {
    let limit_plus_one = limit.saturating_add(1);
    if response
        .content_length()
        .is_some_and(|length| length > limit)
    {
        return Err(Error::TooLarge(limit));
    }
    let mut bytes = Vec::with_capacity(
        response
            .content_length()
            .unwrap_or(0)
            .min(limit)
            .min(64 * 1024) as usize,
    );
    response
        .take(limit_plus_one)
        .read_to_end(&mut bytes)
        .map_err(body_error)?;
    if bytes.len() as u64 > limit {
        return Err(Error::TooLarge(limit));
    }
    Ok(bytes)
}

fn checked_issue_budgets(
    response_bytes: u64,
    page_bytes: u64,
    issue_count: usize,
    new_issue_count: usize,
) -> Result<u64, String> {
    let total_bytes = response_bytes.saturating_add(page_bytes);
    if total_bytes > MAX_GITHUB_ISSUES_RESPONSE_BYTES {
        return Err("GitHub issue data exceeds the 64 MiB aggregate response limit".into());
    }
    if issue_count.saturating_add(new_issue_count) > MAX_GITHUB_ISSUES {
        return Err("GitHub issue listing exceeds the 10,000 issue limit".into());
    }
    Ok(total_bytes)
}

fn valid_segment(value: &str) -> bool {
    !value.trim_matches('.').is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn safe_cache_part(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn complete(cache: &Path, commit: &str) -> bool {
    if !fs::symlink_metadata(cache)
        .is_ok_and(|m| m.is_dir() && !crate::workspace::is_reparse_file(&m))
    {
        return false;
    }
    let marker = cache.join(".hecate-checkout");
    fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file() && m.len() == commit.len() as u64)
        && fs::read_to_string(marker).is_ok_and(|s| s == commit)
}

fn publish_checkout(
    cache: &Path,
    commit: &str,
    extract: impl FnOnce(&Path) -> Result<usize, String>,
) -> Result<PathBuf, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(cache.parent().unwrap())
        .map_err(|e| format!("Could not create repository cache: {e}"))?;
    let stage = loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = cache.with_file_name(format!(".partial-{}-{id}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => break path,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Could not stage repository cache: {e}")),
        }
    };
    let result = (|| {
        let skipped = extract(&stage)?;
        repository_root(&stage)?;
        if skipped > 0 {
            fs::write(stage.join(".hecate-skipped-links"), skipped.to_string())
                .map_err(|e| format!("Could not record skipped archive links: {e}"))?;
        }
        fs::write(stage.join(".hecate-checkout"), commit)
            .map_err(|e| format!("Could not mark repository cache complete: {e}"))?;
        // A published directory is nonempty, so a competing rename cannot replace it.
        fs::rename(&stage, cache).map_err(|e| format!("Could not publish repository cache: {e}"))
    })();
    if let Err(error) = result {
        if let Err(e) = fs::remove_dir_all(&stage) {
            return Err(format!(
                "{error}. Could not clean up {}: {e}",
                stage.display()
            ));
        }
        if !complete(cache, commit) {
            return Err(error);
        }
    }
    report_skipped_links(cache);
    repository_root(cache)
}

fn unpack_github_archive(response: Response, destination: &Path) -> Result<usize, String> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_SOURCE_ARCHIVE_BYTES)
    {
        return Err("GitHub source archive exceeds the 200 MiB download limit".to_string());
    }
    let compressed = std::io::BufReader::new(response.take(MAX_SOURCE_ARCHIVE_BYTES + 1));
    // Bound tar headers, link records and padding as well as extracted file contents.
    let decoder = GzDecoder::new(compressed).take(MAX_EXTRACTED_SOURCE_BYTES + 64 * 1024 * 1024);
    let mut archive = tar::Archive::new(decoder);
    archive.set_overwrite(false);
    let entries = archive
        .entries()
        .map_err(|_| "Could not read GitHub source archive. Retry the download later.")?;
    let mut extracted_bytes = 0u64;
    let mut skipped_links = 0usize;
    for entry in entries {
        let mut entry = entry.map_err(|_| "Invalid GitHub source archive. Retry later. If this persists, report the archive error without sharing download links.")?;
        let entry_type = entry.header().entry_type();
        // Git archives can include a global PAX record containing the commit ID.
        if entry_type.is_pax_global_extensions() {
            continue;
        }
        // Repository links are optional for static analysis and may require elevated
        // privileges on Windows. Never create archive-controlled links on disk.
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            skipped_links += 1;
            continue;
        }
        let path = entry
            .path()
            .map_err(|_| "Invalid archive path. Stop and check the public repository on GitHub.")?;
        if !(entry_type.is_file() || entry_type.is_dir())
            || !path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            || (entry_type.is_file() && path.components().count() < 2)
        {
            return Err("Unsafe archive entry or file outside repository root".into());
        }
        extracted_bytes = extracted_bytes.saturating_add(entry.size());
        if extracted_bytes > MAX_EXTRACTED_SOURCE_BYTES {
            return Err("GitHub source archive exceeds the 1 GiB extracted size limit".to_string());
        }
        if !entry.unpack_in(destination).map_err(|error| match error.kind() {
            std::io::ErrorKind::StorageFull => "The cache disk is full. Free some space before retrying.",
            std::io::ErrorKind::ReadOnlyFilesystem => "The cache filesystem is read-only. Choose a writable cache directory.",
            _ => "Could not finish extracting the GitHub archive. Retry the download. If this continues, check disk space and cache permissions.",
        })? {
            return Err("GitHub archive contains an unsafe path".into());
        }
    }
    // tar consumes the first zero block. Require its partner, only zero padding,
    // a valid gzip trailer, and EOF on the underlying HTTP body.
    let mut decoder = archive.into_inner();
    let mut block = [0; 512];
    let mut padding = 0;
    loop {
        let n = decoder
            .read(&mut block)
            .map_err(|_| "Incomplete GitHub source archive. Retry the download later.")?;
        if n == 0 {
            break;
        }
        if block[..n].iter().any(|&b| b != 0) {
            return Err("Unexpected data after tar archive".into());
        }
        padding += n;
    }
    if decoder.limit() == 0 || padding < 512 || padding % 512 != 0 {
        return Err("Missing tar end blocks or oversized archive".into());
    }
    let mut compressed = decoder.into_inner().into_inner();
    if compressed
        .read(&mut [0])
        .map_err(|_| "Incomplete archive download. Retry later.")?
        != 0
        || compressed.get_ref().limit() == 0
    {
        return Err("Unexpected trailing data or oversized GitHub archive".into());
    }
    Ok(skipped_links)
}

fn report_skipped_links(cache: &Path) {
    if let Ok(value) = fs::read_to_string(cache.join(".hecate-skipped-links")) {
        if let Ok(count) = value.parse::<usize>() {
            if count > 0 {
                eprintln!(
                    "Warning: skipped {count} archive symlink(s)/hard link(s); linked files may be absent from static analysis."
                );
            }
        }
    }
}

fn repository_root(cache: &Path) -> Result<PathBuf, String> {
    let inspect = |e: std::io::Error| format!("Could not inspect repository cache: {e}");
    let mut root = None;
    for entry in fs::read_dir(cache).map_err(inspect)? {
        let entry = entry.map_err(inspect)?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(inspect)?;
        if crate::workspace::is_reparse_file(&metadata) {
            return Err("Unexpected link in repository cache".into());
        }
        if metadata.is_dir() && root.replace(entry.path()).is_some() {
            return Err("Cached source contains multiple repository roots".into());
        }
    }
    root.ok_or_else(|| "Cached source does not contain one repository root".to_string())
}

#[cfg(test)]
mod efficiency_tests;
#[cfg(test)]
mod transport_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use serde_json::json;
    use std::io::Write;
    use std::net::TcpListener;
    use std::thread;

    pub(super) fn mock_server(responses: Vec<(u16, String)>) -> String {
        mock_byte_server(
            responses
                .into_iter()
                .map(|(status, body)| (status, body.into_bytes()))
                .collect(),
        )
    }

    #[test]
    fn github_token_selection_handles_missing_and_blank_values() {
        let select = |primary: Option<String>, fallback: Option<String>| {
            select_github_token(|name| match name {
                "GITHUB_TOKEN" => primary.as_ref().map(OsString::from),
                "GH_TOKEN" => fallback.as_ref().map(OsString::from),
                _ => panic!("unexpected configuration lookup"),
            })
            .unwrap()
        };
        assert_eq!(select(None, None), None);
        assert_eq!(
            select(Some("primary-token".into()), None),
            Some((TokenSource::GitHubToken, "primary-token".into()))
        );
        assert_eq!(
            select(Some("primary-token".into()), Some("fallback-token".into())),
            Some((TokenSource::GitHubToken, "primary-token".into()))
        );
        assert_eq!(
            select(None, Some("fallback-token".into())),
            Some((TokenSource::GhToken, "fallback-token".into()))
        );
        assert_eq!(
            select(Some(String::new()), Some("fallback-token".into())),
            Some((TokenSource::GhToken, "fallback-token".into()))
        );
        assert_eq!(
            select(Some(" \t ".into()), Some("fallback-token".into())),
            Some((TokenSource::GhToken, "fallback-token".into()))
        );
        assert_eq!(select(Some(" ".into()), Some("\t".into())), None);
    }

    #[test]
    fn blank_cache_directory_configuration_uses_temp_default() {
        let expected = std::env::temp_dir().join("hecate-cache");
        for blank in [OsString::new(), OsString::from(" \t ")] {
            assert_eq!(cache_dir_from_config(Some(blank)), expected);
        }
        assert_eq!(cache_dir_from_config(None), expected);
    }

    #[test]
    fn nonblank_cache_directory_preserves_spaces_and_unicode() {
        let configured = PathBuf::from(r"C:\Users\Public\Hecate Cache-λ");
        assert_eq!(
            cache_dir_from_config(Some(configured.clone().into_os_string())),
            configured
        );
    }

    fn mock_byte_server(responses: Vec<(u16, Vec<u8>)>) -> String {
        inspect_requests(responses, |_| {})
    }

    pub(super) fn inspect_requests(
        responses: Vec<(u16, Vec<u8>)>,
        inspect: impl Fn(&str) + Send + 'static,
    ) -> String {
        serve(
            responses
                .into_iter()
                .map(|(status, body)| (status, String::new(), body))
                .collect(),
            inspect,
        )
    }

    pub(super) fn capture_headers(
        mut read: impl FnMut(&mut [u8], Duration) -> std::io::Result<usize>,
    ) -> std::io::Result<String> {
        use std::io::{Error, ErrorKind};
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut request = [0; 16384];
        let mut len = 0;
        while len < request.len() {
            let left = deadline
                .checked_duration_since(std::time::Instant::now())
                .ok_or(ErrorKind::TimedOut)?;
            let n = read(&mut request[len..], left)?;
            if n == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            let start = len.saturating_sub(3);
            len += n;
            if let Some(end) = request[start..len]
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
            {
                return String::from_utf8(request[..start + end + 4].to_vec())
                    .map_err(|_| Error::from(ErrorKind::InvalidData));
            }
        }
        Err(ErrorKind::InvalidData.into())
    }

    pub(super) fn accept_mock(listener: &TcpListener) -> std::net::TcpStream {
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_write_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    return stream;
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(2))
                }
                Err(_) => panic!("mock connection unavailable"),
            }
        }
    }

    pub(super) fn request_headers(stream: &mut std::net::TcpStream) -> String {
        capture_headers(|buffer, left| {
            stream.set_read_timeout(Some(left))?;
            stream.read(buffer)
        })
        .expect("incomplete mock HTTP headers")
    }

    pub(super) fn serve(
        responses: Vec<(u16, String, Vec<u8>)>,
        inspect: impl Fn(&str) + Send + 'static,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            for (status, headers, body) in responses {
                let mut stream = accept_mock(&listener);
                inspect(&request_headers(&mut stream));
                let reason = if status == 200 { "OK" } else { "Not Found" };
                write!(stream, "HTTP/1.1 {status} {reason}\r\n{headers}Content-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        format!("http://{address}")
    }

    fn mock_close_delimited_server(status: u16, body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let mut stream = accept_mock(&listener);
            request_headers(&mut stream);
            let reason = if status == 200 {
                "OK"
            } else {
                "Internal Server Error"
            };
            write!(
                stream,
                "HTTP/1.1 {status} {reason}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            stream.write_all(&body).unwrap();
        });
        format!("http://{address}")
    }

    #[test]
    fn accepts_repository_identifiers_and_github_urls() {
        assert_eq!(
            GitHubClient::parse_repository("owner/repo").unwrap(),
            ("owner".into(), "repo".into())
        );
        assert_eq!(
            GitHubClient::parse_repository("https://github.com/owner/repo.git").unwrap(),
            ("owner".into(), "repo".into())
        );
        assert!(GitHubClient::parse_repository("https://example.com/owner/repo").is_err());
        assert!(GitHubClient::parse_repository("owner/repo/issues").is_err());
    }

    pub(super) fn public_repo(owner: &str, name: &str) -> serde_json::Value {
        json!({"id":42,"owner":{"login":owner},"name":name,"html_url":format!("https://github.com/{owner}/{name}"),"default_branch":"main","private":false,"visibility":"public"})
    }

    fn archive_server(mut rows: Vec<(u16, Vec<u8>)>) -> String {
        rows.insert(
            0,
            (200, public_repo("owner", "repo").to_string().into_bytes()),
        );
        mock_byte_server(rows)
    }

    #[test]
    fn retrieves_repository_metadata_and_commit_from_mock_api() {
        let base = mock_server(vec![
            (200, public_repo("owner", "repo").to_string()),
            (200, json!({"sha":"a".repeat(40)}).to_string()),
        ]);
        let client = GitHubClient::with_config(base, std::env::temp_dir()).unwrap();
        let repository = client.repository("owner/repo").unwrap();
        assert_eq!(repository.commit, "a".repeat(40));
        assert_eq!(repository.default_branch, "main");
        assert_eq!(repository.url, "https://github.com/owner/repo");
    }

    #[test]
    fn paginates_open_issues_and_excludes_pull_requests() {
        let page_one: Vec<_> = (1..=100).map(|number| {
            let mut record = json!({"number":number,"title":format!("Issue {number}"),"body":"","html_url":format!("https://github.com/o/r/issues/{number}"),"comments":0,"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z","labels":[{"name":"bug"}]});
            if number == 100 { record["pull_request"] = json!({"url":"https://api.github.com/pulls/100"}); }
            record
        }).collect();
        let page_two = vec![
            json!({"number":101,"title":"Last issue","body":"body text","html_url":"https://github.com/o/r/issues/101","comments":2,"created_at":"2026-01-02T00:00:00Z","updated_at":"2026-01-03T00:00:00Z","labels":[{"name":"good first issue"}]}),
        ];
        let base = mock_server(vec![
            (200, serde_json::to_string(&page_one).unwrap()),
            (200, serde_json::to_string(&page_two).unwrap()),
        ]);
        let client = GitHubClient::with_config(base, std::env::temp_dir()).unwrap();
        let repository = GitHubRepository {
            id: None,
            owner: "o".into(),
            name: "r".into(),
            default_branch: "main".into(),
            commit: "sha".into(),
            url: String::new(),
        };
        let issues = client.open_issues(&repository).unwrap();
        assert_eq!(issues.len(), 100);
        assert_eq!(issues.last().unwrap().number, 101);
        assert_eq!(issues[0].labels, vec!["bug"]);
        assert_eq!(issues.last().unwrap().body, "body text");
    }

    #[test]
    fn rejects_oversized_github_json_responses_before_deserialization() {
        let base = mock_close_delimited_server(
            200,
            vec![b' '; (MAX_GITHUB_JSON_RESPONSE_BYTES + 1) as usize],
        );
        let client = GitHubClient::with_config(base.clone(), std::env::temp_dir()).unwrap();
        assert!(
            client
                .json::<serde_json::Value>(&base)
                .unwrap_err()
                .to_string()
                .contains("exceeds")
        );
    }

    #[test]
    fn issue_pagination_budgets_bound_aggregate_bytes_and_issue_count() {
        assert!(
            checked_issue_budgets(MAX_GITHUB_ISSUES_RESPONSE_BYTES - 10, 11, 0, 0)
                .unwrap_err()
                .to_string()
                .contains("aggregate response limit")
        );
        assert!(
            checked_issue_budgets(0, 0, MAX_GITHUB_ISSUES, 1)
                .unwrap_err()
                .to_string()
                .contains("10,000 issue limit")
        );
        assert_eq!(checked_issue_budgets(100, 200, 9_999, 1).unwrap(), 300);
    }

    #[test]
    fn caps_buffered_github_error_details() {
        let base = mock_close_delimited_server(
            500,
            vec![b'x'; (MAX_GITHUB_ERROR_RESPONSE_BYTES + 1) as usize],
        );
        let client = GitHubClient::with_config(base.clone(), std::env::temp_dir()).unwrap();
        let error = client.request(&base).unwrap_err().to_string();
        assert!(error.len() < 500);
        assert!(!error.contains("exceeds"));
    }

    #[test]
    fn reports_not_found_api_responses() {
        let base = mock_server(vec![(404, "{}".to_string())]);
        let client = GitHubClient::with_config(base, std::env::temp_dir()).unwrap();
        assert!(
            client
                .request(&format!("{}/missing", client.api_base))
                .unwrap_err()
                .to_string()
                .contains("not found")
        );
    }

    #[test]
    fn reports_github_rate_limit_responses() {
        let base = mock_server(vec![(
            403,
            "{\"message\":\"API rate limit exceeded\"}".to_string(),
        )]);
        let client = GitHubClient::with_config(base.clone(), std::env::temp_dir()).unwrap();
        assert!(
            client
                .request(&format!("{base}/limited"))
                .unwrap_err()
                .to_string()
                .contains("rate limit")
        );
    }

    pub(super) fn fixture_archive() -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut archive = tar::Builder::new(&mut encoder);
            let contents = b"pub fn main_entry() {}";
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            archive
                .append_data(&mut header, "repo-sha/src/main.rs", &contents[..])
                .unwrap();
            let mut link = tar::Header::new_gnu();
            link.set_entry_type(tar::EntryType::Symlink);
            link.set_link_name("../LICENSE-APACHE").unwrap();
            link.set_size(0);
            link.set_mode(0o777);
            link.set_cksum();
            archive
                .append_data(&mut link, "repo-sha/src/LICENSE", std::io::empty())
                .unwrap();
            archive.finish().unwrap();
        }
        encoder.finish().unwrap()
    }

    #[test]
    fn interrupted_entry_extraction_never_publishes_a_checkout() {
        let root = std::env::temp_dir().join(format!("hecate-entry-{}", std::process::id()));
        let cache = root.join("sha");
        // Flush a complete header and only part of the file, then cut the gzip stream.
        let mut header = tar::Header::new_gnu();
        header.set_path("repo/src/main.rs").unwrap();
        header.set_size(4096);
        header.set_mode(0o644);
        header.set_cksum();
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(header.as_bytes()).unwrap();
        gzip.write_all(b"partial").unwrap();
        gzip.flush().unwrap();
        let base = mock_byte_server(vec![(200, gzip.get_ref().clone())]);
        let client = GitHubClient::with_config(base.clone(), root.clone()).unwrap();
        let response = client.send(&base, true).unwrap();
        let error = publish_checkout(&cache, "sha", |stage| {
            let result = unpack_github_archive(response, stage);
            assert!(stage.join("repo/src/main.rs").exists());
            assert!(!stage.join(".hecate-checkout").exists());
            result
        })
        .unwrap_err();
        assert!(
            error.contains("Could not finish extracting") && error.contains("Retry the download")
        );
        assert!(!cache.exists() && !complete(&cache, "sha"));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn interrupted_and_truncated_checkouts_never_publish_partial_files() {
        let root = std::env::temp_dir().join(format!("hecate-retry-{}", std::process::id()));
        let cache = root.join("repositories/owner-repo/sha");
        let mut broken = fixture_archive();
        broken.pop();
        let client = GitHubClient::with_config(
            archive_server(vec![(200, broken), (200, fixture_archive())]),
            root.clone(),
        )
        .unwrap();
        let repo = GitHubRepository {
            id: None,
            owner: "owner".into(),
            name: "repo".into(),
            commit: "sha".into(),
            default_branch: "main".into(),
            url: "https://github.com/owner/repo".into(),
        };
        let error = client.source_checkout(&repo).unwrap_err();
        assert!(error.contains("Incomplete GitHub source archive") && error.contains("Retry"));
        assert!(!cache.exists());
        assert_eq!(fs::read_dir(cache.parent().unwrap()).unwrap().count(), 0);
        let interrupted = cache.join("repo-sha");
        fs::create_dir_all(&interrupted).unwrap();
        fs::write(interrupted.join("partial"), "unfinished").unwrap();
        let path = client.source_checkout(&repo).unwrap();
        assert!(!path.join("partial").exists());
        assert!(interrupted.join("partial").exists());
        assert_eq!(client.source_checkout(&repo).unwrap(), path);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_ambiguous_archives_before_cache_publication() {
        let root = std::env::temp_dir().join(format!("hecate-invalid-{}", std::process::id()));
        let mut joined = fixture_archive();
        joined.extend(fixture_archive());
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(&fixture_archive()[..])
            .read_to_end(&mut raw)
            .unwrap();
        let gzip = |data: &[u8]| {
            let mut gz = GzEncoder::new(Vec::new(), Compression::default());
            gz.write_all(data).unwrap();
            gz.finish().unwrap()
        };
        let mut traversal = raw.clone();
        let mut unsafe_header = tar::Header::from_byte_slice(&raw[..512]).clone();
        unsafe_header.as_mut_bytes()[..100].fill(0);
        unsafe_header.as_mut_bytes()[..10].copy_from_slice(b"../outside");
        unsafe_header.set_cksum();
        traversal[..512].copy_from_slice(unsafe_header.as_bytes());
        let mut hidden = raw.clone();
        hidden.extend_from_slice(&raw);
        let mut duplicate = raw[..1024].to_vec();
        duplicate.extend_from_slice(&raw);
        let mut loose = tar::Builder::new(Vec::new());
        for path in ["repo/src/main.rs", ".hecate-checkout"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(1);
            header.set_mode(0o644);
            header.set_cksum();
            loose.append_data(&mut header, path, &b"x"[..]).unwrap();
        }
        let mut accepted = Vec::new();
        for (name, bytes) in [
            ("traversal", gzip(&traversal)),
            ("concatenated", joined),
            ("hidden", gzip(&hidden)),
            ("unterminated", gzip(&raw[..1024])),
            ("duplicate", gzip(&duplicate)),
            ("loose", gzip(&loose.into_inner().unwrap())),
        ] {
            let client =
                GitHubClient::with_config(archive_server(vec![(200, bytes)]), root.clone())
                    .unwrap();
            let repo = GitHubRepository {
                id: None,
                owner: "owner".into(),
                name: "repo".into(),
                commit: name.into(),
                default_branch: "main".into(),
                url: "https://github.com/owner/repo".into(),
            };
            if client.source_checkout(&repo).is_ok()
                || root.join("repositories/owner-repo/outside").exists()
                || root.join("repositories/owner-repo").join(name).exists()
            {
                accepted.push(name);
            }
        }
        fs::remove_dir_all(root).unwrap();
        assert!(accepted.is_empty(), "{accepted:?}");
    }

    #[test]
    fn invalid_archive_layout_preserves_unrelated_staging_directories() {
        let root = std::env::temp_dir().join(format!("hecate-layout-{}", std::process::id()));
        let active = root.join(".partial-other");
        fs::create_dir_all(&active).unwrap();
        let cache = root.join("sha");
        let result = publish_checkout(&cache, "sha", |stage| {
            fs::create_dir(stage.join("repo")).unwrap();
            fs::create_dir(stage.join("other")).unwrap();
            Ok(0)
        });
        assert!(result.unwrap_err().contains("multiple repository roots"));
        assert!(!cache.exists());
        assert!(active.is_dir());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_cache_writers_share_one_complete_checkout() {
        let root = std::env::temp_dir().join(format!("hecate-concurrent-{}", std::process::id()));
        let cache = root.join("sha");
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            let write = |name: &str| {
                publish_checkout(&cache, "sha", |stage| {
                    fs::create_dir(stage.join("repo")).unwrap();
                    fs::write(stage.join("repo").join(name), name).unwrap();
                    barrier.wait();
                    Ok(0)
                })
                .unwrap()
            };
            let first = s.spawn(move || write("a"));
            let second = write("b");
            assert_eq!(first.join().unwrap(), second);
            assert_eq!(fs::read_dir(second).unwrap().count(), 1);
        });
        assert!(complete(&cache, "sha"));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn caches_commit_pinned_source_archive() {
        let archive_bytes = fixture_archive();
        let base = archive_server(vec![(200, archive_bytes)]);
        let cache =
            std::env::temp_dir().join(format!("hecate_github_cache_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&cache);
        let client = GitHubClient::with_config(base, cache.clone()).unwrap();
        let repository = GitHubRepository {
            id: None,
            owner: "owner".into(),
            name: "repo".into(),
            default_branch: "main".into(),
            commit: "sha".into(),
            url: "https://github.com/owner/repo".into(),
        };
        let first = client.source_checkout(&repository).unwrap();
        let second = client.source_checkout(&repository).unwrap();
        assert_eq!(first, second);
        assert_eq!(
            fs::read_to_string(first.join("src/main.rs")).unwrap(),
            "pub fn main_entry() {}"
        );
        assert_eq!(
            fs::read_to_string(cache.join("repositories/owner-repo/sha/.hecate-skipped-links"))
                .unwrap(),
            "1"
        );
        fs::remove_dir_all(cache).unwrap();
    }
}
