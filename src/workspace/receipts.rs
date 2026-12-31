//! Private storage only. A loaded value is a candidate for resume verification, never authority.
macro_rules! trace {
    ($($arg:tt)*) => {{
        #[cfg(test)]
        eprintln!("R01B {}", format_args!($($arg)*));
    }};
}

macro_rules! probe {
    ($label:literal, $op:expr, $kind:ident) => {{
        let result = $op;
        #[cfg(test)]
        match &result {
            Ok(_) => trace!("{} ok", $label),
            Err(e) => probe!(@error $kind, $label, e),
        }
        result
    }};
    (@error io, $label:expr, $e:expr) => { trace!("{} failed {:?} os={:?}", $label, $e.kind(), $e.raw_os_error()) };
    (@error store, $label:expr, $e:expr) => { trace!("{} failed {:?}", $label, $e) };
}

#[cfg(test)]
mod tests;
mod windows;

use super::{
    directory_object_identity, file_object_identity, metadata_sha256, open_dir_child_nofollow,
    open_file_child_nofollow,
};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions, OpenOptionsExt},
};
use std::fs::File;
use std::hash::{BuildHasher, RandomState};
use std::io::{ErrorKind, Read, Seek, Write};
use std::path::{Component, Path, Prefix};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
};

use super::{OriginalPreparation, ReceiptError as Error};
type Result<T> = std::result::Result<T, Error>;

struct Store {
    dir: Dir,
    name: String,
}

fn id(dir: &Dir) -> Result<String> {
    probe!(
        "directory.identity",
        directory_object_identity(dir).map_err(|_| Error::Unsafe),
        store
    )
}

fn handle(dir: &Dir) -> Result<File> {
    probe!("directory.clone", dir.try_clone(), io)
        .map(Dir::into_std_file)
        .map_err(|_| Error::Unavailable)
}

// Only ordinary local drive paths. Reject aliases through links and parent traversal.
fn walk(path: &Path) -> Result<(Dir, Vec<String>)> {
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        || components.next() != Some(Component::RootDir)
    {
        return Err(Error::Unsafe);
    }
    let root: std::path::PathBuf = path.components().take(2).collect();
    let mut dir = probe!(
        "drive.open",
        Dir::open_ambient_dir(&root, ambient_authority()),
        io
    )
    .map_err(|_| Error::Unavailable)?;
    probe!(
        "drive.volume",
        windows::fixed_drive(root.as_os_str(), &handle(&dir)?),
        store
    )?;
    let mut ids = vec![id(&dir)?];
    for component in components {
        let Component::Normal(name) = component else {
            return Err(Error::Unsafe);
        };
        trace!("walk component={}", ids.len());
        dir = probe!("walk.open", open_dir_child_nofollow(&dir, name), io)
            .map_err(|_| Error::Unsafe)?;
        ids.push(id(&dir)?);
    }
    Ok((dir, ids))
}

fn canonical(bytes: &[u8]) -> bool {
    bytes.len() == 64
        && bytes
            .iter()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn read(file: &mut File) -> Result<(String, String)> {
    windows::private(file)?;
    windows::single_link(file)?;
    let identity = file_object_identity(file).map_err(|_| Error::Unsafe)?;
    let mut buf = Vec::with_capacity(65);
    file.take(65)
        .read_to_end(&mut buf)
        .map_err(|_| Error::Unavailable)?;
    if !canonical(&buf) {
        return Err(Error::Corrupt);
    }
    Ok((
        String::from_utf8(buf).map_err(|_| Error::Corrupt)?,
        identity,
    ))
}

fn local_data() -> Result<std::path::PathBuf> {
    // Unit tests use explicit temporary anchors, never the real profile.
    if cfg!(test) {
        Err(Error::Unavailable)
    } else {
        windows::local_data()
    }
}

pub(super) fn lookup(root: &Path, path: &Path) -> Result<String> {
    lookup_at(&local_data()?, root, path)
}

fn lookup_at(base: &Path, root: &Path, path: &Path) -> Result<String> {
    let store = Store::at(base, root, path, false)?;
    let receipt = store.load()?;
    store.recheck(base, root, path)?;
    Ok(receipt)
}

pub(super) fn save(root: &Path, original: &OriginalPreparation) -> Result<()> {
    save_at(&local_data()?, root, original)
}

fn save_at(base: &Path, root: &Path, original: &OriginalPreparation) -> Result<()> {
    let ws = &original.workspace;
    let store = Store::at(base, root, &ws.path, true)?;
    if store.name
        != record_name(
            &[
                id(&ws.workspace_parent_capability)?,
                id(&ws.workspace_capability)?,
            ],
            &ws.workspace_name,
        )?
    {
        return Err(Error::Unsafe);
    }
    store.recheck(base, root, &ws.path)?;
    store.retain(&original.receipt)?;
    store.recheck(base, root, &ws.path)
}

fn record_name(ids: &[String], leaf: &std::ffi::OsStr) -> Result<String> {
    let key =
        serde_json::to_vec(&("hecate-receipt-lookup-v1", ids, leaf)).map_err(|_| Error::Unsafe)?;
    Ok(format!("{}.receipt", metadata_sha256(&key)))
}

impl Store {
    fn recheck(&self, base: &Path, root: &Path, path: &Path) -> Result<()> {
        let current = Self::at(base, root, path, false)?;
        if current.name != self.name || id(&current.dir)? != id(&self.dir)? {
            return Err(Error::Unsafe);
        }
        Ok(())
    }

    // Only tests may inject an anchor. The caller supplies the effective workspace root,
    // including any CLI override. No path comes from a manifest.
    fn at(base: &Path, root: &Path, workspace: &Path, create: bool) -> Result<Self> {
        trace!("Store.at create={create}");
        let (root_dir, roots) = probe!("workspace.root", walk(root), store)?;
        let root_id = id(&root_dir)?;
        let (_workspace, chain) = probe!("workspace.issue", walk(workspace), store)?;
        trace!(
            "containment ok={}",
            chain.starts_with(&roots) && chain.len() > roots.len()
        );
        if !chain.starts_with(&roots) || chain.len() <= roots.len() {
            return Err(Error::NotBelowRoot);
        }
        let leaf = workspace.file_name().ok_or(Error::Unsafe)?;
        let name = probe!(
            "record.key",
            record_name(&chain[chain.len() - 2..], leaf),
            store
        )?;
        let (mut dir, ancestry) = probe!("storage.anchor", walk(base), store)?;
        trace!("anchor.separate ok={}", !ancestry.contains(&root_id));
        if ancestry.contains(&root_id) {
            return Err(Error::Unsafe);
        }
        probe!(
            "anchor.security",
            windows::check_anchor(&handle(&dir)?),
            store
        )?;
        for name in ["Hecate", "state", "receipts", "v1"] {
            trace!("component={name} create={create}");
            if create && name == "Hecate" {
                probe!(
                    "protected.create",
                    windows::create_private(&handle(&dir)?),
                    store
                )?;
            } else if create
                && let Err(e) = probe!("child.create", dir.create_dir(name), io)
                && e.kind() != ErrorKind::AlreadyExists
            {
                return Err(Error::Unavailable);
            }
            dir = probe!(
                "child.open",
                open_dir_child_nofollow(&dir, name.as_ref()),
                io
            )
            .map_err(|e| match e.kind() {
                ErrorKind::NotFound if !create => Error::Missing,
                _ => Error::Unsafe,
            })?;
            if roots.contains(&id(&dir)?) {
                trace!("child.separate failed Unsafe");
                return Err(Error::Unsafe);
            }
            probe!("child.security", windows::private(&handle(&dir)?), store)?;
        }
        Ok(Self { dir, name })
    }

    fn existing(&self) -> Result<(String, String)> {
        windows::private(&handle(&self.dir)?)?;
        let info = self
            .dir
            .symlink_metadata(&self.name)
            .map_err(|e| match e.kind() {
                ErrorKind::NotFound => Error::Missing,
                _ => Error::Unavailable,
            })?;
        if !info.is_file() || info.file_type().is_symlink() {
            return Err(Error::Unsafe);
        }
        let mut file = open_file_child_nofollow(&self.dir, self.name.as_ref())
            .map_err(|_| Error::Unavailable)?;
        read(&mut file)
    }

    fn load(&self) -> Result<String> {
        self.existing().map(|(value, _)| value)
    }

    fn stage(&self) -> Result<File> {
        let name = format!(".{:016x}.tmp", RandomState::new().hash_one(&self.name));
        let mut options = OpenOptions::new();
        options
            .read(true)
            .write(true)
            .create_new(true)
            .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ);
        probe!("stage.create", self.dir.open_with(name, &options), io)
            .map(|f| f.into_std())
            .map_err(|_| Error::Publication)
    }

    fn retain(&self, receipt: &str) -> Result<()> {
        if !canonical(receipt.as_bytes()) {
            return Err(Error::Corrupt);
        }
        match self.load() {
            Ok(value) if value == receipt => return Ok(()),
            Ok(_) => return Err(Error::Conflict),
            Err(Error::Missing) => (),
            Err(error) => return Err(error),
        }
        let mut stage = self.stage()?;
        let result = (|| {
            probe!("stage.security", windows::private(&stage), store)?;
            probe!("stage.links", windows::single_link(&stage), store)?;
            let identity = probe!(
                "stage.identity",
                file_object_identity(&stage).map_err(|_| Error::Unsafe),
                store
            )?;
            stage
                .write_all(receipt.as_bytes())
                .and_then(|_| stage.sync_all())
                .and_then(|_| stage.rewind())
                .map_err(|_| Error::Publication)?;
            let (bytes, after) = read(&mut stage)?;
            if bytes != receipt || after != identity {
                return Err(Error::Publication);
            }
            windows::publish(&stage, &handle(&self.dir)?, &self.name)?;
            Ok(identity)
        })();
        if result.is_err() {
            windows::discard_stage(&stage);
        }
        drop(stage);
        let expected = match result {
            Ok(identity) => Some(identity),
            Err(Error::Conflict) => None,
            Err(error) => return Err(error),
        };
        let (value, identity) = self.existing()?;
        if expected.is_some_and(|id| id != identity) {
            return Err(Error::Unsafe);
        }
        if value != receipt {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}
