//! Windows custody checks. Reject unfamiliar ACL forms rather than guessing effective access.
use super::{Error, Result};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::mem::{size_of, zeroed};
use std::os::windows::{
    ffi::{OsStrExt, OsStringExt},
    io::{AsRawHandle, FromRawHandle},
};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Wdk::{
    Foundation::OBJECT_ATTRIBUTES,
    Storage::FileSystem::{
        FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN_REPARSE_POINT,
        FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
    },
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, LocalFree, STATUS_SUCCESS,
        UNICODE_STRING,
    },
    Globalization::lstrlenW,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::{
        Com::CoTaskMemFree,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};

pub(super) fn local_data() -> Result<PathBuf> {
    let mut path = null_mut();
    // SAFETY: the shell returns a task-allocated NUL-terminated string for the current user.
    unsafe {
        let hr = SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, 0, &mut path);
        let result = if hr < 0 || path.is_null() {
            Err(Error::Unavailable)
        } else {
            Ok(PathBuf::from(OsString::from_wide(
                std::slice::from_raw_parts(path, lstrlenW(path) as usize),
            )))
        };
        CoTaskMemFree(path.cast());
        result
    }
}

pub(super) fn fixed_drive(root: &OsStr, dir: &File) -> Result<()> {
    let wide: Vec<_> = root.encode_wide().chain([0]).collect();
    let mut fs = [0u16; 32];
    // SAFETY: root is the terminated drive root parsed by the caller. DRIVE_FIXED = 3.
    // A substituted drive pointing below the real root would hide part of the ancestry.
    if unsafe { GetDriveTypeW(wide.as_ptr()) } != 3
        || final_path(dir)?.parent().is_some()
        || unsafe {
            GetVolumeInformationByHandleW(
                dir.as_raw_handle() as _,
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        } == 0
        || !fs[..5].iter().copied().eq("NTFS\0".encode_utf16())
    {
        return Err(Error::Unsafe);
    }
    Ok(())
}

// TOKEN_USER and its inline SID have to stay at the same address while in use.
fn with_user<T>(f: impl FnOnce(*mut std::ffi::c_void) -> Result<T>) -> Result<T> {
    let mut token = 0;
    let mut storage = [0usize; 64];
    let mut length = 0;
    // SAFETY: aligned buffer with explicit byte capacity, only read after a successful query.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(Error::Unavailable);
        }
        let ok = GetTokenInformation(
            token,
            TokenUser,
            storage.as_mut_ptr().cast(),
            std::mem::size_of_val(&storage) as u32,
            &mut length,
        );
        CloseHandle(token);
        if ok == 0 {
            return Err(Error::Unavailable);
        }
        f((*storage.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

pub(super) fn private(file: &File) -> Result<()> {
    check_acl(file, false)
}

// The OS profile may grant read/traverse to other principals. No such entries
// may propagate to Hecate: create it with a protected, owner-only DACL.
pub(super) fn check_anchor(file: &File) -> Result<()> {
    check_acl(file, true)
}

fn check_acl(file: &File, anchor: bool) -> Result<()> {
    with_user(|user| {
        let (mut owner, mut acl, mut descriptor) = (null_mut(), null_mut(), null_mut());
        // SAFETY: all SID/ACE pointers refer to the returned descriptor until LocalFree.
        unsafe {
            if GetSecurityInfo(
                file.as_raw_handle() as _,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            ) != 0
            {
                return Err(Error::Unavailable);
            }
            let safe = !owner.is_null()
                && EqualSid(owner, user) != 0
                && !acl.is_null()
                && IsValidAcl(acl) != 0
                && (*acl).AceCount > 0
                && (0..(*acl).AceCount).all(|i| {
                    let mut ace = null_mut();
                    if GetAce(acl, i.into(), &mut ace) == 0
                        || (*ace.cast::<ACE_HEADER>()).AceType != 0
                    {
                        // ACCESS_ALLOWED_ACE_TYPE
                        return false;
                    }
                    let sid =
                        std::ptr::addr_of_mut!((*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart).cast();
                    EqualSid(sid, user) != 0
                        || IsWellKnownSid(sid, WinLocalSystemSid) != 0
                        || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
                        || (anchor
                            && (*ace.cast::<ACCESS_ALLOWED_ACE>()).Mask
                                & !(FILE_GENERIC_READ | FILE_GENERIC_EXECUTE)
                                == 0)
                });
            LocalFree(descriptor);
            if safe { Ok(()) } else { Err(Error::Unsafe) }
        }
    })
}

pub(super) fn create_private(parent: &File, name: &str) -> Result<()> {
    create_directory(&final_path(parent)?.join(name), "FA", "")
}

// Inheriting a DACL does not ensure the default owner is TokenUser.
fn with_security<T>(
    rights: &str,
    extra: &str,
    create: impl FnOnce(&SECURITY_ATTRIBUTES) -> Result<T>,
) -> Result<T> {
    // SAFETY: both allocated strings/descriptors are freed after their last use.
    with_user(|user| unsafe {
        let mut sid = null_mut();
        if ConvertSidToStringSidW(user, &mut sid) == 0 {
            return Err(Error::Unavailable);
        }
        let id = String::from_utf16(std::slice::from_raw_parts(sid, lstrlenW(sid) as usize));
        LocalFree(sid.cast());
        let id = id.map_err(|_| Error::Unsafe)?;
        let sddl: Vec<_> = format!("O:{id}D:P(A;OICI;{rights};;;{id}){extra}")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(Error::Unavailable);
        }
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let result = create(&attrs);
        LocalFree(descriptor);
        result
    })
}

fn create_directory(path: &std::path::Path, rights: &str, extra: &str) -> Result<()> {
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    with_security(rights, extra, |attrs| {
        // SAFETY: name is terminated and the descriptor lives through this call.
        if unsafe { CreateDirectoryW(name.as_ptr(), attrs) } == 0
            && std::io::Error::last_os_error().kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(Error::Unavailable);
        }
        Ok(())
    })
}

pub(super) fn create_stage(parent: &cap_std::fs::Dir, nonce: u64) -> Result<File> {
    // Keep cap-std's handle-relative create semantics while supplying an explicit owner.
    let mut wide: Vec<_> = format!(".{nonce:016x}.tmp").encode_utf16().collect();
    let len = (wide.len() * 2) as u16;
    let name = UNICODE_STRING {
        Length: len,
        MaximumLength: len,
        Buffer: wide.as_mut_ptr(),
    };
    with_security("FA", "", |attrs| {
        let object = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: parent.as_raw_handle() as _,
            ObjectName: &name,
            Attributes: 0x40, // OBJ_CASE_INSENSITIVE
            SecurityDescriptor: attrs.lpSecurityDescriptor,
            SecurityQualityOfService: null(),
        };
        let mut file = 0;
        // SAFETY: the single fixed-format component, parent and descriptor live through
        // synchronous creation. Only a successful call transfers an owned handle.
        unsafe {
            let mut status = zeroed();
            if NtCreateFile(
                &mut file,
                FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE,
                &object,
                &mut status,
                null(),
                FILE_ATTRIBUTE_NORMAL,
                FILE_SHARE_READ,
                FILE_CREATE,
                FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
                null(),
                0,
            ) != STATUS_SUCCESS
            {
                return Err(Error::Publication);
            }
            Ok(File::from_raw_handle(file as _))
        }
    })
}

#[cfg(test)]
pub(super) fn fixture_security(file: &File) -> (bool, bool) {
    with_user(|user| {
        let (mut owner, mut descriptor) = (null_mut(), null_mut());
        let (mut control, mut revision) = (0, 0);
        // SAFETY: the returned descriptor owns the SID until LocalFree.
        unsafe {
            assert_eq!(
                GetSecurityInfo(
                    file.as_raw_handle() as _,
                    SE_FILE_OBJECT,
                    OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                    &mut owner,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    &mut descriptor,
                ),
                0
            );
            assert_ne!(
                GetSecurityDescriptorControl(descriptor, &mut control, &mut revision),
                0
            );
            let owned = !owner.is_null() && EqualSid(owner, user) != 0;
            LocalFree(descriptor);
            Ok((owned, control & SE_DACL_PROTECTED != 0))
        }
    })
    .unwrap()
}

#[cfg(test)]
pub(super) fn fixture_dir(path: &std::path::Path, extra: &str) {
    create_directory(path, "FA", extra).unwrap();
}

#[cfg(test)]
pub(super) fn read_only_fixture(path: &std::path::Path) {
    create_directory(path, "GRGX", "").unwrap();
}

pub(super) fn single_link(file: &File) -> Result<()> {
    // SAFETY: the file handle stays open and the output buffer is a complete structure.
    unsafe {
        let mut info = zeroed();
        if GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) == 0
            || info.nNumberOfLinks != 1
        {
            return Err(Error::Unsafe);
        }
    }
    Ok(())
}

pub(super) fn final_path(file: &File) -> Result<PathBuf> {
    let mut path = vec![0u16; 32768];
    // SAFETY: the supplied length is in UTF-16 units, and the handle remains open.
    let n = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle() as _,
            path.as_mut_ptr(),
            path.len() as u32,
            VOLUME_NAME_DOS,
        )
    } as usize;
    if n == 0 || n >= path.len() {
        return Err(Error::Unsafe);
    }
    Ok(PathBuf::from(OsString::from_wide(&path[..n])))
}

pub(super) fn publish(stage: &File, parent: &File, name: &str) -> Result<()> {
    // Use the pinned directory's extended absolute path. Win32 doesn't reliably
    // accept a relative FILE_RENAME_INFO destination with a directory handle.
    let path = final_path(parent)?.join(name);
    let name = path.as_os_str().encode_wide();
    let length = name.clone().count() * 2;
    let size = size_of::<FILE_RENAME_INFO>() + length;
    let mut buf = vec![0usize; size.div_ceil(size_of::<usize>())];
    // SAFETY: aligned zeroed buffer includes room for the variable-length UTF-16 tail.
    // The zeroed union disables replacement. Both handles live through the call.
    unsafe {
        let info = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        (*info).FileNameLength = length as u32;
        let start = std::ptr::addr_of_mut!((*info).FileName).cast::<u16>();
        for (i, c) in name.enumerate() {
            start.add(i).write(c);
        }
        if SetFileInformationByHandle(
            stage.as_raw_handle() as _,
            FileRenameInfo,
            info.cast(),
            size as u32,
        ) != 0
        {
            return Ok(());
        }
        match std::io::Error::last_os_error()
            .raw_os_error()
            .map(|e| e as u32)
        {
            Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS) => Err(Error::Conflict),
            _ => Err(Error::Publication),
        }
    }
}

pub(super) fn discard_stage(stage: &File) {
    // Only the unpublished handle owned by this operation. Failure leaves an ignored stage.
    let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    unsafe {
        SetFileInformationByHandle(
            stage.as_raw_handle() as _,
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        );
    }
}
