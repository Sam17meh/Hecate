//! Raw object evidence for one trusted discovery snapshot. No checkout reads.
use super::{GitHubRepository, TrustedBareStore};
use crate::agent::{CancellationToken, repository_tools::git_null_device};
use sha1collisiondetection::Sha1CD;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

mod process;
mod storage;
pub(crate) use process::capture_workspace;
use process::run;
#[cfg(test)]
mod tests;

const MIB: usize = 1024 * 1024;
const MAX_OBJECTS: usize = 256;
const MAX_BYTES: usize = 16 * MIB;
const MAX_ENTRIES: usize = 16_384;
type Oid = [u8; 20];
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Untrusted,
    Unavailable,
    InvalidPath,
    Unsupported,
    Integrity,
    Protocol,
    Limit,
    Timeout,
    Cancelled,
    TerminationFailed,
    ReapFailed,
    AccountingFailed,
    CleanupFailed {
        accounting: bool,
        termination: bool,
        reap: bool,
        timeout: bool,
    },
}

impl From<io::Error> for Error {
    fn from(_: io::Error) -> Self {
        Self::Unavailable
    }
}

struct Control<'a> {
    cancel: &'a CancellationToken,
    deadline: Instant,
}
impl Control<'_> {
    fn check(&self) -> Result<()> {
        if self.cancel.is_cancelled() {
            Err(Error::Cancelled)
        } else if Instant::now() >= self.deadline {
            Err(Error::Timeout)
        } else {
            Ok(())
        }
    }
}

/// Only the application holding the trusted store can issue this single-use handle.
pub(crate) struct Admitted<'a> {
    store: &'a TrustedBareStore<'a>,
    commit: Oid,
    executable: std::fs::File,
    control: Control<'a>,
}

pub(crate) struct VerifiedFile {
    path: String,
    trees: Vec<Oid>,
    blob: Option<(Oid, [u8; 32], Vec<u8>)>,
}
pub(crate) struct Snapshot {
    repository: GitHubRepository,
    files: Vec<VerifiedFile>,
}

impl Snapshot {
    pub(crate) fn repository(&self) -> &GitHubRepository {
        &self.repository
    }
    pub(crate) fn files(&self) -> &[VerifiedFile] {
        &self.files
    }
}
impl VerifiedFile {
    pub(crate) fn path(&self) -> &str {
        &self.path
    }
    pub(crate) fn trees(&self) -> &[Oid] {
        &self.trees
    }
    /// None only after a complete, verified tree lookup.
    pub(crate) fn blob(&self) -> Option<(&Oid, &[u8; 32], &[u8])> {
        self.blob
            .as_ref()
            .map(|(id, hash, bytes)| (id, hash, bytes.as_slice()))
    }
}

impl<'a> Admitted<'a> {
    pub(super) fn admit(
        store: &'a TrustedBareStore<'a>,
        cancel: &'a CancellationToken,
    ) -> Result<Self> {
        let control = Control {
            cancel,
            deadline: Instant::now() + Duration::from_secs(15),
        };
        control.check()?;
        let repo = store.repository;
        if repo.url.len() > 4096 || repo.default_branch.len() > 4096 {
            return Err(Error::Untrusted);
        }
        crate::workspace::validate_repository(repo).map_err(|_| Error::Untrusted)?;
        if !repo
            .url
            .eq_ignore_ascii_case(&format!("https://github.com/{}/{}", repo.owner, repo.name))
        {
            return Err(Error::Untrusted);
        }
        let commit = parse_oid(repo.commit.as_bytes())?;
        storage::inspect(store, &control)?;
        let executable = storage::executable(store)?;
        Ok(Self {
            executable,
            store,
            commit,
            control,
        })
    }

    pub(crate) fn capture(self, paths: &[&str]) -> Result<Snapshot> {
        if paths.is_empty() || paths.len() > MAX_OBJECTS {
            return Err(Error::Limit);
        }
        let mut selected = BTreeSet::new();
        for path in paths {
            if crate::agent::repository_tools::safe_relative_path(path).is_err()
                || path.split('/').count() > 32
                || !path.split('/').all(valid_name)
                || !selected.insert(*path)
            {
                return Err(Error::InvalidPath);
            }
        }
        // The same trusted custody must still be in effect at launch and completion.
        storage::inspect(self.store, &self.control)?;
        let mut command = self.command();
        let files = run(
            &mut command,
            &self.control,
            &self.executable,
            |input, output| {
                let mut reader = Reader {
                    input,
                    output,
                    budget: Budget::default(),
                };
                let root = root_tree(&reader.object(self.commit, "commit")?)?;
                selected
                    .into_iter()
                    .map(|path| reader.lookup(root, path))
                    .collect::<Result<Vec<_>>>()
            },
        )?;
        storage::inspect(self.store, &self.control)?;
        self.control.check()?;
        Ok(Snapshot {
            repository: self.store.repository.clone(),
            files,
        })
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(self.store.git);
        cmd.current_dir(self.store.git.parent().expect("absolute executable"))
            .env_clear()
            .env("HOME", git_null_device())
            .env("XDG_CONFIG_HOME", git_null_device())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", git_null_device())
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_ALLOW_PROTOCOL", "")
            .args([
                "--no-pager",
                "--no-replace-objects",
                "--no-lazy-fetch",
                "--git-dir",
            ])
            .arg(self.store.path)
            .args(["-c", "core.fsmonitor=false", "-c"])
            .arg(format!("core.hooksPath={}", git_null_device()))
            .arg("-c")
            .arg(format!("core.attributesFile={}", git_null_device()))
            .args(["cat-file", "--batch-command"]);
        cmd
    }
}

#[derive(Default)]
struct Budget {
    bytes: usize,
    objects: usize,
    entries: usize,
}
impl Budget {
    fn charge(&mut self, kind: &str, size: usize) -> Result<()> {
        let max = match kind {
            "commit" => MIB / 4,
            "tree" | "blob" => MIB,
            _ => return Err(Error::Unsupported),
        };
        // Charge repeated reads too, so fan-out cannot multiply work.
        if size > max || size > MAX_BYTES - self.bytes || self.objects >= MAX_OBJECTS {
            return Err(Error::Limit);
        }
        self.bytes += size;
        self.objects += 1;
        Ok(())
    }
}

struct Reader<'a> {
    input: &'a mut dyn Write,
    output: &'a mut dyn BufRead,
    budget: Budget,
}

impl Reader<'_> {
    fn header(&mut self, op: &str, id: &str, kind: &str) -> Result<usize> {
        writeln!(self.input, "{op} {id}")?;
        self.input.flush()?;
        let mut line = Vec::new();
        (&mut *self.output).take(128).read_until(b'\n', &mut line)?;
        let line = std::str::from_utf8(&line)
            .ok()
            .and_then(|s| s.strip_suffix('\n'))
            .ok_or(Error::Protocol)?;
        if line == format!("{id} missing") {
            return Err(Error::Unavailable);
        }
        let mut parts = line.split(' ');
        if parts.next() != Some(id) || parts.next() != Some(kind) {
            return Err(Error::Integrity);
        }
        let digits = parts.next().ok_or(Error::Protocol)?;
        let size = digits.parse::<usize>().map_err(|_| Error::Protocol)?;
        if parts.next().is_some() || digits != size.to_string() {
            return Err(Error::Protocol);
        }
        Ok(size)
    }

    fn object(&mut self, expected: Oid, kind: &str) -> Result<Vec<u8>> {
        use std::fmt::Write;
        let mut id = String::with_capacity(40);
        for b in expected {
            write!(id, "{b:02x}").unwrap();
        }
        let size = self.header("info", &id, kind)?;
        self.budget.charge(kind, size)?;
        if self.header("contents", &id, kind)? != size {
            return Err(Error::Protocol);
        }
        let mut bytes = vec![0; size];
        self.output.read_exact(&mut bytes)?;
        let mut end = [0];
        self.output.read_exact(&mut end)?;
        if end != [b'\n'] {
            return Err(Error::Protocol);
        }
        let mut hash = Sha1CD::default();
        hash.update(format!("{kind} {size}\0"));
        hash.update(&bytes);
        if hash.finalize_cd().map_err(|_| Error::Integrity)?[..] != expected {
            return Err(Error::Integrity);
        }
        Ok(bytes)
    }

    fn lookup(&mut self, mut tree: Oid, path: &str) -> Result<VerifiedFile> {
        let mut file = VerifiedFile {
            path: path.to_owned(),
            trees: Vec::new(),
            blob: None,
        };
        let mut components = path.split('/').peekable();
        while let Some(name) = components.next() {
            let bytes = self.object(tree, "tree")?;
            file.trees.push(tree);
            let Some((mode, id)) = find_entry(&bytes, name, &mut self.budget)? else {
                return Ok(file);
            };
            match (mode, components.peek()) {
                ("40000", Some(_)) => tree = id,
                ("100644" | "100755", None) => {
                    let bytes = self.object(id, "blob")?;
                    file.blob = Some((id, Sha256::digest(&bytes).into(), bytes));
                }
                _ => return Err(Error::Unsupported),
            }
        }
        Ok(file)
    }
}

fn parse_oid(bytes: &[u8]) -> Result<Oid> {
    if bytes.len() != 40 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return Err(Error::Integrity);
    }
    let mut id = [0; 20];
    for (out, chunk) in id.iter_mut().zip(bytes.chunks_exact(2)) {
        *out = u8::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap();
    }
    if id == [0; 20] {
        return Err(Error::Integrity);
    }
    Ok(id)
}

fn root_tree(commit: &[u8]) -> Result<Oid> {
    let end = commit
        .windows(2)
        .position(|p| p == b"\n\n")
        .ok_or(Error::Integrity)?;
    let headers = &commit[..end];
    if headers.contains(&0) || headers.contains(&b'\r') {
        return Err(Error::Integrity);
    }
    let mut lines = headers.split(|b| *b == b'\n').peekable();
    let tree = parse_oid(
        lines
            .next()
            .and_then(|l| l.strip_prefix(b"tree "))
            .ok_or(Error::Integrity)?,
    )?;
    while let Some(parent) = lines.peek().and_then(|l| l.strip_prefix(b"parent ")) {
        parse_oid(parent)?;
        lines.next();
    }
    for key in [b"author ".as_slice(), b"committer "] {
        let value = lines
            .next()
            .and_then(|l| l.strip_prefix(key))
            .ok_or(Error::Integrity)?;
        identity(value)?;
    }
    // Supported extensions are a single encoding label followed by at most
    // one armored signature. Embedded tags and other extensions fail closed.
    if let Some(label) = lines.peek().and_then(|l| l.strip_prefix(b"encoding ")) {
        if label.len() > 64
            || !label.first().is_some_and(u8::is_ascii_alphanumeric)
            || !label
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(b))
        {
            return Err(Error::Integrity);
        }
        lines.next();
    }
    if let Some(header) = lines.next() {
        let begin = header
            .strip_prefix(b"gpgsig ")
            .or_else(|| header.strip_prefix(b"gpgsig-sha256 "))
            .ok_or(Error::Unsupported)?;
        let end = match begin {
            b"-----BEGIN PGP SIGNATURE-----" => b" -----END PGP SIGNATURE-----".as_slice(),
            b"-----BEGIN SSH SIGNATURE-----" => b" -----END SSH SIGNATURE-----".as_slice(),
            _ => return Err(Error::Integrity),
        };
        if lines.next_back() != Some(end) {
            return Err(Error::Integrity);
        }
        let pgp = begin.starts_with(b"-----BEGIN PGP");
        if pgp && lines.next() != Some(b" ".as_slice()) {
            return Err(Error::Integrity);
        }
        let mut length = 0;
        let mut padding = 0;
        let base64 = |b: &u8| b.is_ascii_alphanumeric() || b"+/".contains(b);
        while let Some(line) = lines.next() {
            let data = line.strip_prefix(b" ").ok_or(Error::Integrity)?;
            if pgp
                && data.starts_with(b"=")
                && data.len() == 5
                && data[1..].iter().all(base64)
                && lines.peek().is_none()
            {
                break;
            }
            if data.is_empty() || data.len() > 76 || padding != 0 {
                return Err(Error::Integrity);
            }
            for byte in data {
                if *byte == b'=' {
                    padding += 1;
                } else if padding != 0 || !base64(byte) {
                    return Err(Error::Integrity);
                }
            }
            length += data.len();
        }
        if length == 0 || length % 4 != 0 || padding > 2 {
            return Err(Error::Integrity);
        }
    }
    Ok(tree)
}

// Nonempty name and address, unsigned decimal Unix seconds and ±HHMM through ±1400.
fn identity(value: &[u8]) -> Result<()> {
    let text = std::str::from_utf8(value).map_err(|_| Error::Integrity)?;
    let (name, rest) = text.split_once(" <").ok_or(Error::Integrity)?;
    let (email, date) = rest.split_once("> ").ok_or(Error::Integrity)?;
    let (seconds, zone) = date.split_once(' ').ok_or(Error::Integrity)?;
    if name.is_empty()
        || name.trim() != name
        || email.is_empty()
        || email.contains(char::is_whitespace)
        || name.contains(['<', '>'])
        || email.contains(['<', '>'])
        || text.chars().any(char::is_control)
        || !seconds.bytes().all(|b| b.is_ascii_digit())
        || seconds.parse::<i64>().is_err()
        || (seconds.len() > 1 && seconds.starts_with('0'))
        || zone.len() != 5
        || !zone.starts_with(['+', '-'])
        || !zone.as_bytes()[1..].iter().all(u8::is_ascii_digit)
        || &zone[1..] > "1400"
        || &zone[3..] > "59"
    {
        return Err(Error::Integrity);
    }
    Ok(())
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !matches!(s, "." | "..")
        && !s.eq_ignore_ascii_case(".git")
        && !s.contains(['\\', ':', '/'])
        && !s.chars().any(char::is_control)
}

// Consume the entire tree, even after finding the requested entry.
fn find_entry<'a>(
    mut bytes: &'a [u8],
    wanted: &str,
    budget: &mut Budget,
) -> Result<Option<(&'a str, Oid)>> {
    let mut names = BTreeSet::new();
    let mut previous = Vec::new();
    let mut found = None;
    while !bytes.is_empty() {
        if budget.entries >= MAX_ENTRIES {
            return Err(Error::Limit);
        }
        budget.entries += 1;
        let end = bytes.iter().position(|b| *b == 0).ok_or(Error::Integrity)?;
        let (mode, name) = std::str::from_utf8(&bytes[..end])
            .map_err(|_| Error::Unsupported)?
            .split_once(' ')
            .ok_or(Error::Integrity)?;
        if !matches!(mode, "40000" | "100644" | "100755" | "120000" | "160000")
            || !valid_name(name)
            || !names.insert(name)
        {
            return Err(Error::Integrity);
        }
        let mut key = name.as_bytes().to_vec();
        if mode == "40000" {
            key.push(b'/');
        }
        if key <= previous {
            return Err(Error::Integrity);
        }
        previous = key;
        let id: Oid = bytes
            .get(end + 1..end + 21)
            .ok_or(Error::Integrity)?
            .try_into()
            .unwrap();
        if id == [0; 20] {
            return Err(Error::Integrity);
        }
        if name == wanted {
            found = Some((mode, id));
        }
        bytes = &bytes[end + 21..];
    }
    Ok(found)
}
