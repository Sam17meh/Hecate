use super::*;
use std::os::windows::{
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::CommandExt,
};
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::{
        ERROR_INVALID_PARAMETER, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::{
        Diagnostics::ToolHelp::*,
        JobObjects::*,
        Pipes::{PIPE_NOWAIT, SetNamedPipeHandleState},
        Threading::*,
    },
};

pub(super) fn nonblocking(pipe: &impl AsRawHandle) -> Result<()> {
    // SAFETY: the parent pipe handle and mode live through the call.
    if unsafe {
        SetNamedPipeHandleState(pipe.as_raw_handle() as HANDLE, &PIPE_NOWAIT, null(), null())
    } == 0
    {
        return Err(Error::Unsupported);
    }
    Ok(())
}

// ChildStdout and ChildStderr lack FILE_WRITE_ATTRIBUTES. Only this reader owns the read end,
// so bytes observed by PeekNamedPipe cannot be consumed by another reader.
pub(super) fn read_available(
    pipe: &mut (impl Read + AsRawHandle),
    buf: &mut [u8],
) -> io::Result<usize> {
    use std::ptr::null_mut;
    use windows_sys::Win32::{Foundation::ERROR_BROKEN_PIPE, System::Pipes::PeekNamedPipe};
    let mut available = 0;
    // SAFETY: the handle is borrowed and the only non-null output is a DWORD.
    if unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle() as HANDLE,
            null_mut(),
            0,
            null_mut(),
            &mut available,
            null_mut(),
        )
    } == 0
    {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
            return Ok(0);
        }
        return Err(e);
    }
    if available == 0 {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let len = buf.len().min(available as usize);
    pipe.read(&mut buf[..len])
}

pub(super) struct Group {
    job: OwnedHandle,
    assigned: bool,
    stopping: Vec<OwnedHandle>,
}

const MAX_PROCESSES: usize = 8;

impl Group {
    pub(super) fn prepare(cmd: &mut Command) -> Result<Self> {
        cmd.creation_flags(CREATE_SUSPENDED);
        // SAFETY: null attributes create a private, non-inheritable unnamed job.
        unsafe {
            let handle = CreateJobObjectW(null(), null());
            if handle == 0 {
                return Err(Error::Unsupported);
            }
            let job = OwnedHandle::from_raw_handle(handle as _);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            limits.BasicLimitInformation.ActiveProcessLimit = MAX_PROCESSES as u32;
            if SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                std::ptr::addr_of!(limits).cast(),
                size_of_val(&limits) as u32,
            ) == 0
            {
                return Err(Error::Unsupported);
            }
            Ok(Self {
                job,
                assigned: false,
                stopping: Vec::new(),
            })
        }
    }
    fn handle(&self) -> HANDLE {
        self.job.as_raw_handle() as HANDLE
    }

    pub(super) fn start(&mut self, child: &Child, control: &Control) -> Result<()> {
        // Stable std does not expose the primary thread. Only resume a verified
        // thread of the still-suspended process after successful job assignment.
        // SAFETY: live child and job handles, owned snapshot and thread handles,
        // and an initialized THREADENTRY32 with the required size.
        unsafe {
            if AssignProcessToJobObject(self.handle(), child.as_raw_handle() as HANDLE) == 0 {
                return Err(Error::Unsupported);
            }
            self.assigned = true;
            let raw = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if raw == INVALID_HANDLE_VALUE {
                return Err(Error::Unavailable);
            }
            let _snapshot = OwnedHandle::from_raw_handle(raw as _);
            let mut entry: THREADENTRY32 = std::mem::zeroed();
            entry.dwSize = size_of_val(&entry) as u32;
            let mut ok = Thread32First(raw, &mut entry);
            while ok != 0 {
                control.check()?;
                if entry.th32OwnerProcessID == child.id() {
                    let thread = OpenThread(
                        THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
                        0,
                        entry.th32ThreadID,
                    );
                    if thread == 0 {
                        return Err(Error::Unavailable);
                    }
                    let _thread = OwnedHandle::from_raw_handle(thread as _);
                    if GetProcessIdOfThread(thread) != child.id() || ResumeThread(thread) != 1 {
                        return Err(Error::Unavailable);
                    }
                    return Ok(());
                }
                entry.dwSize = size_of_val(&entry) as u32;
                ok = Thread32Next(raw, &mut entry);
            }
        }
        Err(Error::Unavailable)
    }

    pub(super) fn empty(&self) -> Result<bool> {
        #[cfg(test)]
        if FAIL_ACCOUNTING.replace(false) {
            return Err(Error::AccountingFailed);
        }
        // SAFETY: the output buffer has the exact requested accounting layout.
        unsafe {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            if QueryInformationJobObject(
                self.handle(),
                JobObjectBasicAccountingInformation,
                std::ptr::addr_of_mut!(info).cast(),
                size_of_val(&info) as u32,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(Error::AccountingFailed);
            }
            if info.ActiveProcesses != 0 {
                return Ok(false);
            }
            for process in &self.stopping {
                match WaitForSingleObject(process.as_raw_handle() as HANDLE, 0) {
                    WAIT_OBJECT_0 => (),
                    WAIT_TIMEOUT => return Ok(false),
                    _ => return Err(Error::ReapFailed),
                }
            }
            #[cfg(test)]
            CONFIRMED_HANDLES.set(self.stopping.len());
            Ok(true)
        }
    }

    // Job accounting can reach zero before a terminating process is signaled.
    fn retain_members(&mut self) -> Result<()> {
        #[repr(C)]
        struct Members {
            assigned: u32,
            count: u32,
            ids: [usize; MAX_PROCESSES],
        }
        // SAFETY: variable-length JOBOBJECT_BASIC_PROCESS_ID_LIST with room for
        // the job's entire process limit. Only open non-inheritable wait handles.
        unsafe {
            let mut list: Members = std::mem::zeroed();
            if QueryInformationJobObject(
                self.handle(),
                JobObjectBasicProcessIdList,
                std::ptr::addr_of_mut!(list).cast(),
                size_of_val(&list) as u32,
                std::ptr::null_mut(),
            ) == 0
                || list.count != list.assigned
                || list.count as usize > MAX_PROCESSES
            {
                return Err(Error::ReapFailed);
            }
            for &pid in &list.ids[..list.count as usize] {
                let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid as u32);
                if h == 0 {
                    if io::Error::last_os_error().raw_os_error()
                        == Some(ERROR_INVALID_PARAMETER as i32)
                    {
                        continue;
                    }
                    return Err(Error::ReapFailed);
                }
                self.stopping.push(OwnedHandle::from_raw_handle(h as _));
            }
        }
        Ok(())
    }

    pub(super) fn terminate(&mut self, child: &mut Child) -> Result<()> {
        if !self.assigned {
            // Failed setup: the primary thread never ran.
            return terminate_suspended(child);
        }
        let members = self.retain_members();
        // SAFETY: we own this job and never enable breakaway.
        if unsafe { TerminateJobObject(self.handle(), 1) } == 0 {
            return Err(Error::TerminationFailed);
        }
        members
    }
}

fn terminate_suspended(child: &impl AsRawHandle) -> Result<()> {
    // SAFETY: the process handle is borrowed for this call only.
    if unsafe { TerminateProcess(child.as_raw_handle() as HANDLE, 1) } == 0 {
        return Err(Error::TerminationFailed);
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn denied_direct_termination_is_reported_and_suspended_child_reaped() {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.arg("--list").stdout(Stdio::null());
    let group = Group::prepare(&mut cmd).unwrap();
    let start = Instant::now();
    let mut child = cmd.spawn().unwrap();
    // SAFETY: open only our suspended child and intentionally omit PROCESS_TERMINATE.
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, child.id()) };
    if raw == 0 {
        panic!(
            "wait handle unavailable: {:?}",
            cleanup(
                group,
                &mut child,
                start + Duration::from_secs(1),
                Error::Unavailable
            )
        );
    }
    let wait_only = unsafe { OwnedHandle::from_raw_handle(raw as _) };
    let failure = terminate_suspended(&wait_only);
    let result = cleanup(
        group,
        &mut child,
        start + Duration::from_secs(1),
        failure.unwrap_err(),
    );
    assert_eq!(result, Error::TerminationFailed);
    assert!(child.try_wait().unwrap().is_some());
    // SAFETY: wait_only still owns raw.
    assert_eq!(unsafe { WaitForSingleObject(raw, 0) }, WAIT_OBJECT_0);
    eprintln!(
        "denied direct termination, fallback reaped child in {:?}",
        start.elapsed()
    );
    assert!(start.elapsed() < Duration::from_secs(1));
}
