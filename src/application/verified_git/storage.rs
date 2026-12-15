use super::*;
use crate::agent::repository_tools::has_multiple_links;
use crate::workspace::{
    directory_object_identity, open_dir_child_nofollow, open_file_child_nofollow,
};
use cap_std::fs::Dir;
use std::path::Component;

// Custody of the installation and its ancestors belongs to the application.
// On Windows also deny writes and deletion for the lifetime of this handle.
pub(super) fn executable(store: &TrustedBareStore) -> Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    let file = options.open(store.git).map_err(|_| Error::Untrusted)?;
    crate::workspace::file_object_identity(&file).map_err(|_| Error::Untrusted)?;
    Ok(file)
}

// Admission is deliberately narrower than a normal clone. No config parser,
// gitfiles, common dirs, replacement refs, alternates, promisor or hook files.
pub(super) fn inspect(store: &TrustedBareStore, control: &Control) -> Result<()> {
    if !store.path.is_absolute()
        || !store.git.is_absolute()
        || !store.git.is_file()
        || store.git.as_os_str().len() > 4096
        || store.git.starts_with(store.path)
        || store.git.file_name().and_then(|n| n.to_str())
            != Some(if cfg!(windows) { "git.exe" } else { "git" })
        || store.path.as_os_str().len() > 4096
    {
        return Err(Error::Untrusted);
    }
    #[cfg(windows)]
    if !matches!(store.path.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(Error::Untrusted);
    }
    if store.path.components().any(|c| c == Component::ParentDir) {
        return Err(Error::Untrusted);
    }
    // Ancestors are in the producer's custody. Inspect them without requiring
    // directory enumeration rights above that boundary.
    for ancestor in store.path.ancestors() {
        control.check()?;
        let metadata = std::fs::symlink_metadata(ancestor)?;
        if !metadata.is_dir() || crate::workspace::is_reparse_file(&metadata) {
            return Err(Error::Untrusted);
        }
    }
    let parent = Dir::open_ambient_dir(
        store.path.parent().ok_or(Error::Untrusted)?,
        cap_std::ambient_authority(),
    )?;
    let current =
        open_dir_child_nofollow(&parent, store.path.file_name().ok_or(Error::Untrusted)?)?;
    if directory_object_identity(&current).map_err(|_| Error::Untrusted)?
        != directory_object_identity(store.directory).map_err(|_| Error::Untrusted)?
    {
        return Err(Error::Untrusted);
    }
    let mut remaining = MAX_ADMISSION_ENTRIES;
    visit(&current, "", &mut remaining, control)
}

const MAX_ADMISSION_ENTRIES: usize = 16_384;

fn visit(dir: &Dir, parent: &str, remaining: &mut usize, control: &Control) -> Result<()> {
    let mut seen = BTreeSet::new();
    for entry in dir.entries()? {
        control.check()?;
        *remaining = remaining.checked_sub(1).ok_or(Error::Limit)?;
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| Error::Untrusted)?;
        if name.len() > 128 || !name.is_ascii() {
            return Err(Error::Untrusted);
        }
        let ty = entry.file_type()?;
        if ty.is_dir() {
            let child = match (parent, name.as_str()) {
                ("", "objects" | "refs") => name.as_str(),
                ("refs", "heads" | "tags") => "ref",
                ("objects", "info" | "pack") => name.as_str(),
                ("objects", s) if hex(s, 2) => "loose",
                _ => return Err(Error::Untrusted),
            };
            visit(
                &open_dir_child_nofollow(dir, name.as_ref())?,
                child,
                remaining,
                control,
            )?;
        } else if ty.is_file() {
            let file = open_file_child_nofollow(dir, name.as_ref())?;
            let metadata = file.metadata()?;
            if has_multiple_links(&file, &metadata) {
                return Err(Error::Untrusted);
            }
            match (parent, name.as_str()) {
                ("", "config" | "HEAD") | ("ref", _) => {
                    let mut bytes = Vec::new();
                    file.take(257).read_to_end(&mut bytes)?;
                    let valid = match parent {
                        "ref" => name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'),
                        _ => true,
                    };
                    if !valid
                        || !match name.as_str() {
                            "config" if parent.is_empty() => {
                                bytes == b"[core]\n\trepositoryformatversion = 0\n\tbare = true\n"
                            }
                            "HEAD" if parent.is_empty() => matches!(
                                bytes.as_slice(),
                                b"ref: refs/heads/main\n" | b"ref: refs/heads/master\n"
                            ),
                            _ => {
                                bytes.len() == 41
                                    && bytes[40] == b'\n'
                                    && bytes[..40].iter().all(u8::is_ascii_hexdigit)
                            }
                        }
                    {
                        return Err(Error::Untrusted);
                    }
                }
                ("loose", s) if hex(s, 38) => (),
                ("pack", s)
                    if s.strip_prefix("pack-")
                        .and_then(|s| s.rsplit_once('.'))
                        .is_some_and(|(id, ext)| hex(id, 40) && matches!(ext, "pack" | "idx")) =>
                {
                    ()
                }
                _ => return Err(Error::Untrusted),
            }
        } else {
            return Err(Error::Untrusted);
        }
        if matches!(parent, "" | "pack") {
            seen.insert(name);
        }
    }
    if parent.is_empty()
        && !["HEAD", "config", "refs", "objects"]
            .iter()
            .all(|k| seen.contains(*k))
    {
        return Err(Error::Untrusted);
    }
    if parent == "pack" {
        for name in &seen {
            let (base, ext) = name.rsplit_once('.').ok_or(Error::Untrusted)?;
            let other = if ext == "idx" { "pack" } else { "idx" };
            if !seen.contains(&format!("{base}.{other}")) {
                return Err(Error::Untrusted);
            }
        }
    }
    Ok(())
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
