//! The protocol runs on the calling thread. A surviving pipe owner cannot
//! force a blocking read, write, join or final EOF wait.
use super::*;
use std::process::{Child, ChildStdin, ChildStdout, ExitStatus, Output};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::{Group, nonblocking, read_available};

#[cfg(all(test, windows))]
thread_local! {
    pub(super) static FAIL_ACCOUNTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static CONFIRMED_HANDLES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(unix)]
fn nonblocking(pipe: &impl std::os::fd::AsFd) -> Result<()> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    let flags = fcntl_getfl(pipe).map_err(io::Error::from)?;
    fcntl_setfl(pipe, flags | OFlags::NONBLOCK).map_err(io::Error::from)?;
    Ok(())
}

#[cfg(unix)]
struct Group {
    verify_after_reap: Option<rustix::process::Pid>,
}
#[cfg(unix)]
impl Group {
    fn prepare(cmd: &mut Command) -> Result<Self> {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
        Ok(Self {
            verify_after_reap: None,
        })
    }
    fn start(&mut self, _: &Child, _: &Control) -> Result<()> {
        Ok(())
    }
    fn empty(&self) -> Result<bool> {
        let Some(pid) = self.verify_after_reap else {
            return Ok(true); // Only direct, non-daemonizing Git is supported here.
        };
        // Never send another destructive signal after reaping (PID reuse).
        match rustix::process::test_kill_process_group(pid) {
            Err(rustix::io::Errno::SRCH) => Ok(true),
            Ok(()) => Ok(false),
            Err(_) => Err(Error::AccountingFailed),
        }
    }
    fn terminate(&mut self, child: &mut Child) -> Result<()> {
        use rustix::process::{Pid, Signal, kill_process_group};
        let pid = Pid::from_raw(child.id() as i32).ok_or(Error::TerminationFailed)?;
        self.signal_result(pid, kill_process_group(pid, Signal::KILL))
    }
    fn signal_result(
        &mut self,
        pid: rustix::process::Pid,
        result: rustix::io::Result<()>,
    ) -> Result<()> {
        use rustix::io::Errno;
        match result {
            Ok(()) => Ok(()),
            // Darwin skips zombies when signaling a group and can return EPERM
            // for an exiting leader. Require both a reap and a missing group.
            Err(e) if e == Errno::SRCH || (cfg!(target_os = "macos") && e == Errno::PERM) => {
                self.verify_after_reap = Some(pid);
                Ok(())
            }
            Err(_) => Err(Error::TerminationFailed),
        }
    }
}

struct Pipe<'a, T>(T, &'a Control<'a>);
impl Control<'_> {
    fn poll_io(&self, mut op: impl FnMut() -> io::Result<usize>) -> io::Result<usize> {
        loop {
            self.check().map_err(|_| io::ErrorKind::TimedOut)?;
            match op() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                #[cfg(windows)]
                Err(e)
                    if e.raw_os_error()
                        == Some(windows_sys::Win32::Foundation::ERROR_NO_DATA as i32) =>
                {
                    ()
                }
                other => return other,
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
}
impl Read for Pipe<'_, ChildStdout> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.1.poll_io(|| read_available(&mut self.0, b))
    }
}
impl Write for Pipe<'_, ChildStdin> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.1.poll_io(|| match self.0.write(b) {
            Ok(0) if !b.is_empty() => Err(io::ErrorKind::WouldBlock.into()),
            other => other,
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    } // ChildStdin is unbuffered.
}

fn same_executable(file: &std::fs::File, cmd: &Command) -> Result<()> {
    use crate::workspace::file_object_identity;
    let current = std::fs::File::open(cmd.get_program()).map_err(|_| Error::Untrusted)?;
    if file_object_identity(file).map_err(|_| Error::Untrusted)?
        != file_object_identity(&current).map_err(|_| Error::Untrusted)?
    {
        return Err(Error::Untrusted);
    }
    Ok(())
}

pub(super) fn run<T>(
    cmd: &mut Command,
    control: &Control,
    executable: &std::fs::File,
    read: impl FnOnce(&mut dyn Write, &mut dyn BufRead) -> Result<T>,
) -> Result<T> {
    let active = control.active()?;
    let mut group = Group::prepare(cmd)?;
    same_executable(executable, cmd)?;
    active.check()?;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| {
        same_executable(executable, cmd)?;
        let mut input = Pipe(child.stdin.take().unwrap(), &active);
        let output = Pipe(child.stdout.take().unwrap(), &active);
        nonblocking(&input.0)?;
        #[cfg(unix)]
        nonblocking(&output.0)?;
        group.start(&child, &active)?;
        let mut output = BufReader::new(output);
        let value = read(&mut input, &mut output)?;
        drop(input);
        if !output.fill_buf()?.is_empty() {
            return Err(Error::Protocol);
        }
        Ok(value)
    })();
    let (value, status) = finish(group, child, control, &active, result)?;
    if status.success() {
        Ok(value)
    } else {
        Err(Error::Unavailable)
    }
}

impl Control<'_> {
    fn active(&self) -> Result<Control<'_>> {
        self.check()?;
        let reserve = (self.deadline.saturating_duration_since(Instant::now()) / 4)
            .min(Duration::from_secs(1));
        Ok(Control {
            cancel: self.cancel,
            deadline: self.deadline - reserve,
        })
    }
}

// Workspace commands need separate diagnostics and must retain nonzero exit statuses.
pub(crate) fn capture_workspace(
    cmd: &mut Command,
    timeout: Duration,
    cancel: &CancellationToken,
) -> Result<Output> {
    let control = Control {
        cancel,
        deadline: Instant::now() + timeout,
    };
    let active = control.active()?;
    let mut group = Group::prepare(cmd)?;
    active.check()?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let result = (|| {
        let mut out = child.stdout.take().unwrap();
        let mut err = child.stderr.take().unwrap();
        #[cfg(unix)]
        {
            nonblocking(&out)?;
            nonblocking(&err)?;
        }
        group.start(&child, &active)?;
        loop {
            active.check()?;
            let before = stdout.len() + stderr.len();
            // One chunk per stream per turn so a busy pipe cannot starve the other.
            let out_done = drain_one(|buf| read_available(&mut out, buf), &mut stdout)?;
            let err_done = drain_one(|buf| read_available(&mut err, buf), &mut stderr)?;
            if out_done && err_done {
                return Ok(());
            }
            if before == stdout.len() + stderr.len() {
                thread::sleep(Duration::from_millis(2));
            }
        }
    })();
    let ((), status) = finish(group, child, &control, &active, result)?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(unix)]
fn read_available(pipe: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    pipe.read(buf)
}

fn drain_one(
    read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
    bytes: &mut Vec<u8>,
) -> Result<bool> {
    let mut buf = [0; 8192];
    match read(&mut buf) {
        Ok(0) => return Ok(true),
        Ok(n) if bytes.len() + n > 64 * 1024 => return Err(Error::Limit),
        Ok(n) => bytes.extend_from_slice(&buf[..n]),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            ()
        }
        Err(e) => return Err(e.into()),
    }
    Ok(false)
}

fn finish<T>(
    group: Group,
    mut child: Child,
    control: &Control,
    active: &Control,
    result: Result<T>,
) -> Result<(T, ExitStatus)> {
    let value = match active.check().and(result) {
        Ok(value) => value,
        Err(e) => return Err(cleanup(group, &mut child, control.deadline, e)),
    };
    loop {
        if let Err(e) = active.check() {
            return Err(cleanup(group, &mut child, control.deadline, e));
        }
        match child.try_wait() {
            Ok(Some(status)) => match group.empty() {
                Ok(true) => return Ok((value, status)),
                Ok(false) => (),
                Err(e) => return Err(cleanup(group, &mut child, control.deadline, e)),
            },
            Ok(None) => (),
            Err(_) => {
                return Err(cleanup(
                    group,
                    &mut child,
                    control.deadline,
                    Error::ReapFailed,
                ));
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
}

fn cleanup(mut group: Group, child: &mut Child, deadline: Instant, reason: Error) -> Error {
    let until = deadline.min(Instant::now() + Duration::from_secs(1));
    let termination = group.terminate(child);
    confirm_stop(until, reason, termination, || {
        Ok(child.try_wait().map_err(|_| Error::ReapFailed)?.is_some() && group.empty()?)
    })
}

fn confirm_stop(
    until: Instant,
    reason: Error,
    termination: Result<()>,
    mut stopped: impl FnMut() -> Result<bool>,
) -> Error {
    let accounting = reason == Error::AccountingFailed;
    loop {
        let exit = stopped();
        if exit == Ok(true) && (!accounting || termination.is_ok()) {
            return termination.err().unwrap_or(reason);
        }
        if exit == Ok(false) && Instant::now() < until {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        return Error::CleanupFailed {
            accounting: accounting || exit == Err(Error::AccountingFailed),
            termination: termination == Err(Error::TerminationFailed),
            reap: exit.is_err() || termination == Err(Error::ReapFailed),
            timeout: exit == Ok(false),
        };
    }
}

#[cfg(all(test, unix))]
#[test]
fn exit_during_limit_cleanup_requires_a_missing_group() {
    use rustix::{io::Errno, process::Pid};
    // Simulate the signal result without ever signaling a recycled PID.
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.arg("--list").stdout(Stdio::null());
    let mut group = Group::prepare(&mut cmd).unwrap();
    let mut child = cmd.spawn().unwrap();
    let pid = Pid::from_raw(child.id() as i32).unwrap();
    child.wait().unwrap();
    for errno in [Errno::SRCH, Errno::PERM] {
        let result = group.signal_result(pid, Err(errno));
        if errno == Errno::PERM && !cfg!(target_os = "macos") {
            assert_eq!(result, Err(Error::TerminationFailed));
            continue;
        }
        assert_eq!(result, Ok(()));
        assert_eq!(
            confirm_stop(Instant::now(), Error::Limit, result, || group.empty()),
            Error::Limit
        );
        let live = group.signal_result(rustix::process::getpgrp(), Err(errno));
        assert_eq!(live, Ok(()));
        assert!(matches!(
            confirm_stop(Instant::now(), Error::Limit, live, || group.empty()),
            Error::CleanupFailed { timeout: true, .. }
        ));
    }
}

#[cfg(test)]
#[test]
fn termination_and_reap_failures_are_reported_even_on_timeout() {
    let now = Instant::now();
    assert_eq!(
        confirm_stop(now, Error::Timeout, Err(Error::TerminationFailed), || Ok(
            true
        )),
        Error::TerminationFailed
    );
    assert_eq!(
        confirm_stop(now, Error::Cancelled, Ok(()), || Err(Error::ReapFailed)),
        Error::CleanupFailed {
            accounting: false,
            termination: false,
            reap: true,
            timeout: false
        }
    );
    assert_eq!(
        confirm_stop(now, Error::Cancelled, Err(Error::TerminationFailed), || Ok(
            false
        )),
        Error::CleanupFailed {
            accounting: false,
            termination: true,
            reap: false,
            timeout: true
        }
    );
    assert_eq!(
        confirm_stop(
            now,
            Error::AccountingFailed,
            Err(Error::TerminationFailed),
            || Ok(true)
        ),
        Error::CleanupFailed {
            accounting: true,
            termination: true,
            reap: false,
            timeout: false,
        }
    );
    assert_eq!(
        confirm_stop(now, Error::AccountingFailed, Ok(()), || Err(
            Error::ReapFailed
        )),
        Error::CleanupFailed {
            accounting: true,
            termination: false,
            reap: true,
            timeout: false,
        }
    );
    assert!(now.elapsed() < Duration::from_millis(100));
}
