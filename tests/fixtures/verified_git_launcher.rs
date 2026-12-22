//! Standalone Windows test fixture. No libtest startup or parent test dispatch.
use std::io::{self, Read, Write};
use std::os::windows::{io::AsRawHandle, process::CommandExt};
use std::process::{self, Command, Stdio};
use std::time::Duration;

fn announce(launcher: u32, holder: u32) {
    println!("PIDS {launcher} {holder}");
    io::stdout().flush().unwrap();
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut child = Command::new(std::env::current_exe().unwrap());
    let role = args.next().unwrap();
    match role.as_str() {
        "holder" => {
            announce(args.next().unwrap().parse().unwrap(), process::id());
            // Keep both inherited pipe ends open without draining stdin.
            std::thread::sleep(Duration::from_secs(10));
            return;
        }
        "launcher" => {
            child.arg("holder").arg(process::id().to_string());
        }
        "quiet" => {
            const CREATE_SUSPENDED: u32 = 4;
            const HANDLE_FLAG_INHERIT: u32 = 1;
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn SetHandleInformation(
                    handle: *mut std::ffi::c_void,
                    mask: u32,
                    flags: u32,
                ) -> i32;
            }
            // Redirecting stdout alone can leave the original writer inheritable.
            // SAFETY: stdout remains live while clearing its inheritance flag.
            let stdout = io::stdout();
            assert_ne!(
                unsafe { SetHandleInformation(stdout.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) },
                0
            );
            child
                .creation_flags(CREATE_SUSPENDED)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
        }
        _ => panic!("missing or invalid fixture role"),
    }
    let holder = child.spawn().unwrap();
    if role == "quiet" {
        announce(process::id(), holder.id());
    }
    let mut ack = [0];
    io::stdin().read_exact(&mut ack).unwrap();
    assert_eq!(&ack, b"x");
    // The test owns the job and verifies termination of the surviving holder.
    drop(holder);
}
