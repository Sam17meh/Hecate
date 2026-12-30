use super::*;
use cap_std::fs::Dir;
use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[test]
fn commit_identity_grammar_is_checked_for_both_roles() {
    let id = "1".repeat(40);
    let valid = "Zoë Example <git@example.org> 1741000000 -0330";
    let check = |a: &str, b: &str| {
        root_tree(format!("tree {id}\nauthor {a}\ncommitter {b}\n\n").as_bytes())
    };
    assert!(check(valid, "GitHub <noreply@github.com> 0 +0545").is_ok());
    for bad in [
        "a",
        " <a@b> 1 +0000",
        "A <> 1 +0000",
        "A <x y> 1 +0000",
        "A <x> <y> 1 +0000",
        "A <x> 01 +0000",
        "A <x> -2 +0000",
        "A <x> 9223372036854775808 +0000",
        "A <x> 1",
        "A <x> 1 0000",
        "A <x> 1 +12xx",
        "A <x> 1 -1260",
        "A <x> 1 +1401",
        "A <x> 1 +0000 extra",
        "A <x> 1 +0000\nauthor B <y> 2 +0000",
    ] {
        assert!(
            check(bad, valid).is_err() && check(valid, bad).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn commit_extensions_require_order_unique_keys_and_complete_armor() {
    let header = format!(
        "tree {}\nauthor A <a@b> 1 +0000\ncommitter B <b@c> 2 +0000\n",
        "1".repeat(40)
    );
    let check = |extra: &str| root_tree(format!("{header}{extra}\n\n").as_bytes());
    let ssh = "gpgsig -----BEGIN SSH SIGNATURE-----\n YWJj\n -----END SSH SIGNATURE-----";
    assert!(check(&format!("encoding UTF-8\n{ssh}")).is_ok());
    assert!(check("gpgsig-sha256 -----BEGIN PGP SIGNATURE-----\n \n Zg==\n =1234\n -----END PGP SIGNATURE-----").is_ok());
    for bad in [
        "encoding ",
        "encoding bad label",
        "encoding UTF-8\nencoding UTF-8",
        "encoding UTF-8\n continuation",
        "gpgsig garbage",
        "gpgsig -----BEGIN SSH SIGNATURE-----\n -----END SSH SIGNATURE-----",
        "mergetag garbage",
        "unknown x",
        &ssh.replace("YWJj", "Y===1"),
        &ssh.replace("END SSH", "END PGP"),
        &ssh.replace(" YWJj", "YWJj"),
        &format!("{ssh}\n{ssh}"),
        &format!("{ssh}\nencoding UTF-8"),
    ] {
        assert!(check(bad).is_err(), "{bad}");
    }
}

#[test]
fn executable_replacement_is_blocked_or_detected_before_launch() {
    let mut f = Fixture::new();
    f.git = f.root.join(f.git.file_name().unwrap());
    fs::write(&f.git, b"first").unwrap();
    let directory = f.directory();
    let store = f.store(&directory);
    let cancel = CancellationToken::default();
    let admitted = Admitted::admit(&store, &cancel).unwrap();
    let moved = fs::rename(&f.git, f.root.join("old"));
    #[cfg(windows)]
    {
        assert!(moved.is_err());
        assert!(fs::write(&f.git, b"replacement").is_err());
        assert!(matches!(
            run(
                &mut Command::new(std::env::current_exe().unwrap()),
                &admitted.control,
                &admitted.executable,
                |_, _| Ok(())
            ),
            Err(Error::Untrusted)
        ));
    }
    #[cfg(unix)]
    {
        moved.unwrap();
        fs::write(&f.git, b"replacement").unwrap();
        assert!(matches!(
            admitted.capture(&["dir/data"]),
            Err(Error::Untrusted)
        ));
    }
}

#[cfg(windows)]
#[test]
fn junction_in_object_storage_is_rejected() {
    let f = Fixture::new();
    let link = f.bare.join("objects/ab");
    let target = f.root.join("external");
    fs::create_dir(&target).unwrap();
    let status=Command::new("powershell.exe")
        .args(["-NoProfile","-NonInteractive","-Command",
            "New-Item -ItemType Junction -Path $env:HECATE_TEST_LINK -Target $env:HECATE_TEST_TARGET -ErrorAction Stop | Out-Null"])
        .env("HECATE_TEST_LINK",&link).env("HECATE_TEST_TARGET",&target).status().unwrap();
    assert!(status.success());
    assert!(crate::workspace::is_reparse_file(
        &fs::symlink_metadata(&link).unwrap()
    ));
    let rejected = f.capture().is_err();
    fs::remove_dir(&link).unwrap();
    assert!(rejected && target.is_dir());
}

#[cfg(windows)]
#[test]
fn windows_git_launcher_is_contained() {
    let mut f = Fixture::new();
    let launcher = f.git.ancestors().nth(4).unwrap().join("cmd/git.exe");
    if launcher.is_file() {
        f.git = launcher;
        assert_eq!(f.capture().unwrap().files[0].blob().unwrap().2, DATA);
    }
}

#[cfg(windows)]
#[test]
fn windows_descendant_pipes_timeout_and_cancel_after_launcher_exit() {
    launcher_cases(&["final EOF", "cancel", "full stdin"]);
}

#[cfg(windows)]
#[test]
fn windows_accounting_failure_terminates_and_confirms_surviving_descendant() {
    assert!(std::env::var_os("HECATE_TEST_PIPE_ROLE").is_none());
    launcher_cases(&["accounting"]);
}

#[cfg(windows)]
struct LauncherDir(PathBuf);

#[cfg(windows)]
impl Drop for LauncherDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(windows)]
fn build_launcher() -> LauncherDir {
    // Build just the std-only test program outside the measured protocol.
    let dir = std::env::temp_dir().join(format!(
        "hecate-launcher-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let dir = LauncherDir(dir);
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/verified_git_launcher.rs");
    let status = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .current_dir(&dir.0)
        .arg("--edition=2024")
        .arg(source)
        .arg("-o")
        .arg(dir.0.join("launcher.exe"))
        .status()
        .unwrap();
    assert!(status.success(), "Windows fixture compilation failed");
    dir
}

#[cfg(windows)]
fn launcher_cases(cases: &[&str]) {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::{
            JobObjects::IsProcessInJob,
            Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_SYNCHRONIZE, WaitForSingleObject,
            },
        },
    };
    let dir = build_launcher();
    let exe = dir.0.join("launcher.exe");
    let file = fs::File::open(&exe).unwrap();
    for &case in cases {
        let cancel = CancellationToken::default();
        let start = Instant::now();
        let limit = Duration::from_secs(2);
        let control = Control {
            cancel: &cancel,
            deadline: start + limit,
        };
        let mut handles = Vec::new();
        let mut armed_at = None;
        let accounting = case == "accounting";
        let role = if accounting { "quiet" } else { "launcher" };
        let mut ready = None;
        let mut command = Command::new(&exe);
        command.arg(role);
        let result = run(&mut command, &control, &file, |input, out| {
            let mut line = String::new();
            loop {
                line.clear();
                if (&mut *out).take(1024).read_line(&mut line)? == 0 {
                    return Err(Error::Protocol);
                }
                if let Some(pids) = line.strip_prefix("PIDS ") {
                    for pid in pids.split_whitespace() {
                        // SAFETY: the fixture PIDs request query and wait access only.
                        let h = unsafe {
                            OpenProcess(
                                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                                0,
                                pid.parse().unwrap(),
                            )
                        };
                        assert_ne!(h, 0);
                        handles.push(unsafe { OwnedHandle::from_raw_handle(h as _) });
                        let mut in_job = 0;
                        // SAFETY: the owned process handle and output remain live.
                        assert_ne!(unsafe { IsProcessInJob(h, 0, &mut in_job) }, 0);
                        assert_ne!(in_job, 0);
                    }
                    eprintln!("{case}: {} in job", line.trim());
                    break;
                }
            }
            assert_eq!(handles.len(), 2);
            input.write_all(b"x")?;
            // SAFETY: fixture process handles remain open for both waits.
            unsafe {
                assert_eq!(
                    WaitForSingleObject(handles[0].as_raw_handle() as HANDLE, 500),
                    WAIT_OBJECT_0
                );
                assert_eq!(
                    WaitForSingleObject(handles[1].as_raw_handle() as HANDLE, 0),
                    WAIT_TIMEOUT
                );
            }
            ready = Some(start.elapsed());
            if case == "cancel" {
                cancel.cancel();
            }
            if case == "full stdin" {
                let error = input.write_all(&vec![0; MIB]).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::TimedOut);
                return Err(Error::Protocol);
            }
            if accounting {
                process::CONFIRMED_HANDLES.set(0);
                process::FAIL_ACCOUNTING.set(true);
                armed_at = Some(start.elapsed());
            }
            Ok(DATA)
        });
        let elapsed = start.elapsed();
        if accounting {
            assert!(
                armed_at.is_some(),
                "handshake failed before accounting injection: {result:?} after {elapsed:?}"
            );
        }
        let ready = ready.unwrap_or_else(|| {
            panic!("{case} handshake failed before survival check: {result:?} after {elapsed:?}")
        });
        eprintln!("{case}: acknowledged and surviving at {ready:?}, {result:?} after {elapsed:?}");
        assert_eq!(
            result,
            Err(if accounting {
                assert!(!process::FAIL_ACCOUNTING.get());
                assert!(process::CONFIRMED_HANDLES.get() > 0);
                Error::AccountingFailed
            } else if case == "cancel" {
                Error::Cancelled
            } else {
                Error::Timeout
            })
        );
        assert!(elapsed < limit);
        assert_eq!(handles.len(), 2);
        for (handle, expected) in handles.iter().zip([0, 1]) {
            // SAFETY: poll each retained process handle after cleanup.
            assert_eq!(
                unsafe { WaitForSingleObject(handle.as_raw_handle() as HANDLE, 0) },
                WAIT_OBJECT_0
            );
            let mut code = 0;
            // SAFETY: the signaled process handle has query rights.
            assert_ne!(
                unsafe { GetExitCodeProcess(handle.as_raw_handle() as HANDLE, &mut code) },
                0
            );
            assert_eq!(code, expected);
        }
        eprintln!("{case}: both handles signaled, launcher exit 0, holder exit 1");
        if let Some(time) = armed_at {
            eprintln!(
                "accounting armed at {time:?} with live descendant, injection consumed, both handles signaled"
            );
        }
    }
}
struct Fixture {
    root: PathBuf,
    bare: PathBuf,
    git: PathBuf,
    repo: GitHubRepository,
    ids: Vec<String>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

const DATA: &[u8] = b"\0verified\r\n\xff\n";

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "hecate-objects-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        // Resolve symlinked Unix temp ancestors. Git for Windows rejects verbatim index paths.
        #[cfg(unix)]
        let root = fs::canonicalize(&root).unwrap();
        let bare = root.join("bare");
        for dir in ["refs/heads", "objects/info", "objects/pack"] {
            fs::create_dir_all(bare.join(dir)).unwrap();
        }
        fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(
            bare.join("config"),
            "[core]\n\trepositoryformatversion = 0\n\tbare = true\n",
        )
        .unwrap();
        let exec = Command::new("git").arg("--exec-path").output().unwrap();
        let git = Path::new(std::str::from_utf8(&exec.stdout).unwrap().trim())
            .join(format!("git{}", std::env::consts::EXE_SUFFIX));
        // The exec-path entry can link to the installed Git binary.
        #[cfg(unix)]
        let git = fs::canonicalize(git).unwrap();
        let mut f = Self {
            root,
            bare,
            git,
            repo: GitHubRepository {
                id: None,
                owner: "owner".into(),
                name: "repo".into(),
                url: "https://github.com/owner/repo".into(),
                default_branch: "main".into(),
                commit: String::new(),
            },
            ids: Vec::new(),
        };
        let blob = f.write("blob", DATA);
        let tree = f.write("tree", &[b"100644 data\0".as_slice(), &blob].concat());
        f.write("tree", &[b"40000 dir\0".as_slice(), &tree].concat());
        let commit = format!(
            "tree {}\nauthor A <a@b> 1 +0000\ncommitter A <a@b> 1 +0000\n\nmessage\n",
            f.ids[2]
        );
        f.write("commit", commit.as_bytes());
        f.repo.commit = f.ids[3].clone();
        f
    }

    fn git(&self, args: &[&str], bytes: &[u8]) -> String {
        let mut child = Command::new(&self.git)
            .env_clear()
            .env("GIT_INDEX_FILE", self.root.join("fixture-index"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", git_null_device())
            .current_dir(&self.bare)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().into()
    }

    fn write(&mut self, kind: &str, bytes: &[u8]) -> Oid {
        let id = self.git(&["hash-object", "-w", "-t", kind, "--stdin"], bytes);
        let oid = parse_oid(id.as_bytes()).unwrap();
        self.ids.push(id);
        oid
    }

    fn loose(&self, i: usize) -> PathBuf {
        let (dir, file) = self.ids[i].split_at(2);
        self.bare.join("objects").join(dir).join(file)
    }

    fn directory(&self) -> Dir {
        Dir::open_ambient_dir(&self.bare, cap_std::ambient_authority()).unwrap()
    }
    fn store<'a>(&'a self, directory: &'a Dir) -> TrustedBareStore<'a> {
        TrustedBareStore {
            repository: &self.repo,
            directory,
            path: &self.bare,
            git: &self.git,
        }
    }

    fn capture(&self) -> Result<Snapshot> {
        Admitted::admit(
            &self.store(&self.directory()),
            &CancellationToken::default(),
        )?
        .capture(&["dir/missing", "dir/data"])
    }
}

impl Snapshot {
    pub(crate) fn cargo_fixture(files: &[(&str, Option<&str>)]) -> Self {
        let mut f = Fixture::new();
        let mut paths = Vec::new();
        for &(path, content) in files {
            paths.push(path);
            if let Some(content) = content {
                let id = f.git(&["hash-object", "-w", "--stdin"], content.as_bytes());
                f.git(
                    &["update-index", "--add", "--cacheinfo", "100644", &id, path],
                    b"",
                );
            }
        }
        let tree = f.git(&["write-tree"], b"");
        let commit =
            format!("tree {tree}\nauthor A <a@b> 1 +0000\ncommitter A <a@b> 1 +0000\n\nfixture\n");
        f.repo.commit = f.git(
            &["hash-object", "-w", "-t", "commit", "--stdin"],
            commit.as_bytes(),
        );
        Admitted::admit(&f.store(&f.directory()), &CancellationToken::default())
            .unwrap()
            .capture(&paths)
            .unwrap()
    }
}

#[test]
fn verified_binary_and_absence_survive_dirty_checkout_stale_archive_and_deletion() {
    let f = Fixture::new();
    let checkout = f.root.join("checkout");
    fs::create_dir(&checkout).unwrap();
    f.git(
        &[
            "--work-tree",
            checkout.to_str().unwrap(),
            "read-tree",
            &f.repo.commit,
        ],
        b"",
    );
    f.git(
        &[
            "--work-tree",
            checkout.to_str().unwrap(),
            "checkout-index",
            "--all",
        ],
        b"",
    );
    assert_eq!(fs::read(checkout.join("dir/data")).unwrap(), DATA);
    fs::write(checkout.join("dir/data"), "tampered").unwrap();
    let cache = f.root.join("cache").join(&f.repo.commit);
    fs::create_dir_all(cache.join("dir")).unwrap();
    fs::write(cache.join(".hecate-checkout"), &f.repo.commit).unwrap();
    fs::write(cache.join("dir/data"), "tampered").unwrap();
    fs::write(cache.join("dir/missing"), "stale").unwrap();
    let snapshot = f.capture().unwrap();
    assert_eq!(snapshot.repository(), &f.repo);
    let ids: Vec<_> = f
        .ids
        .iter()
        .map(|s| parse_oid(s.as_bytes()).unwrap())
        .collect();
    drop(f);
    let file = &snapshot.files()[0];
    assert_eq!(file.path(), "dir/data");
    assert_eq!(file.trees(), [ids[2], ids[1]]);
    let (id, digest, bytes) = file.blob().unwrap();
    assert_eq!(*id, ids[0]);
    assert_eq!(digest.as_slice(), &Sha256::digest(DATA)[..]);
    assert_eq!(bytes, DATA);
    assert_eq!(snapshot.files()[1].path(), "dir/missing");
    assert!(snapshot.files()[1].blob().is_none());
}

#[test]
fn self_contained_pack_and_index_are_supported() {
    let f = Fixture::new();
    f.git(
        &[
            "-c",
            "pack.writeReverseIndex=false",
            "pack-objects",
            "objects/pack/pack",
        ],
        format!("{}\n", f.ids.join("\n")).as_bytes(),
    );
    assert_eq!(
        fs::read_dir(f.bare.join("objects/pack")).unwrap().count(),
        2
    );
    for i in 0..4 {
        fs::remove_file(f.loose(i)).unwrap();
    }
    assert_eq!(f.capture().unwrap().files[0].blob().unwrap().2, DATA);
}

#[test]
fn rejects_redirects_alternates_replacements_and_linked_worktrees() {
    let f = Fixture::new();
    for (name, contents) in [
        ("objects/info/alternates", "../../external"),
        ("objects/info/http-alternates", "https://example.invalid"),
        ("refs/replace", "bad"),
        ("commondir", "../other"),
        ("gitdir", "../worktree"),
        ("packed-refs", "refs/replace/bad"),
        ("config.worktree", "[include]"),
        (
            "objects/pack/pack-0000000000000000000000000000000000000000.promisor",
            "",
        ),
    ] {
        let path = f.bare.join(name);
        fs::write(&path, contents).unwrap();
        assert!(matches!(f.capture(), Err(Error::Untrusted)), "{name}");
        fs::remove_file(path).unwrap();
    }
    fs::create_dir(f.bare.join("refs/replace")).unwrap();
    fs::write(f.bare.join("refs/replace").join(&f.repo.commit), &f.ids[0]).unwrap();
    assert!(matches!(f.capture(), Err(Error::Untrusted)));
}

#[test]
fn config_injection_and_missing_promisor_fail_before_process_launch() {
    let mut f = Fixture::new();
    fs::remove_file(f.loose(0)).unwrap();
    assert!(matches!(f.capture(), Err(Error::Unavailable)));
    f.git = f.root.join(f.git.file_name().unwrap());
    fs::write(&f.git, b"").unwrap();
    for config in [
        "[include]\npath = elsewhere",
        "[remote \"origin\"]\npromisor = true\nurl = https://example.invalid",
        "[core]\nhooksPath = somewhere",
        "[filter \"x\"]\nprocess = external",
    ] {
        fs::write(f.bare.join("config"), config).unwrap();
        assert!(matches!(f.capture(), Err(Error::Untrusted)));
    }
}

#[test]
fn symlinks_and_gitlinks_cannot_be_read_as_regular_blobs() {
    let mut f = Fixture::new();
    for mode in ["120000", "160000"] {
        let target = parse_oid(f.ids[if mode == "120000" { 0 } else { 3 }].as_bytes()).unwrap();
        f.write(
            "tree",
            &[format!("{mode} dir\0").as_bytes(), &target].concat(),
        );
        let commit = format!(
            "tree {}\nauthor A <a@b> 1 +0000\ncommitter A <a@b> 1 +0000\n\nmessage\n",
            f.ids.last().unwrap()
        );
        f.write("commit", commit.as_bytes());
        f.repo.commit = f.ids.last().unwrap().clone();
        assert!(matches!(f.capture(), Err(Error::Unsupported)));
    }
}

#[test]
fn rejects_unrelated_handles_hard_links_and_unbound_revisions() {
    let mut f = Fixture::new();
    let other = Dir::open_ambient_dir(&f.root, cap_std::ambient_authority()).unwrap();
    assert!(matches!(
        Admitted::admit(&f.store(&other), &CancellationToken::default()),
        Err(Error::Untrusted)
    ));
    drop(other);
    fs::hard_link(f.loose(1), f.root.join("external")).unwrap();
    assert!(matches!(f.capture(), Err(Error::Untrusted)));
    fs::remove_file(f.root.join("external")).unwrap();
    f.repo.commit = f.ids[0].clone();
    assert!(matches!(f.capture(), Err(Error::Integrity)));
    f.repo.commit = "HEAD".into();
    assert!(matches!(f.capture(), Err(Error::Untrusted)));
    f.repo.commit = f.ids[3].clone();
    f.repo.owner = "other".into();
    assert!(matches!(f.capture(), Err(Error::Untrusted)));
}

#[test]
fn changed_storage_after_admission_fails_closed() {
    let f = Fixture::new();
    let directory = f.directory();
    let store = f.store(&directory);
    let cancel = CancellationToken::default();
    let admitted = Admitted::admit(&store, &cancel).unwrap();
    fs::write(f.bare.join("objects/info/alternates"), "external").unwrap();
    assert!(matches!(
        admitted.capture(&["dir/data"]),
        Err(Error::Untrusted)
    ));
}

#[test]
fn independently_rejects_commit_tree_and_blob_payload_mismatches() {
    let f = Fixture::new();
    for (kind, index) in [("commit", 3), ("tree", 2), ("blob", 0)] {
        let id = &f.ids[index];
        let mut out = io::Cursor::new(format!("{id} {kind} 3\n{id} {kind} 3\nbad\n"));
        let mut sink = io::sink();
        let mut reader = Reader {
            input: &mut sink,
            output: &mut out,
            budget: Budget::default(),
        };
        assert_eq!(
            reader.object(parse_oid(id.as_bytes()).unwrap(), kind),
            Err(Error::Integrity)
        );
    }
}

#[test]
fn malformed_binary_frames_and_unsupported_types_never_yield_objects() {
    let id = "1".repeat(40);
    for frame in [
        format!("{id} tag 2\n"),
        format!("{id} blob -1\n"),
        format!("{id} blob 1\n{id} blob 2\n"),
        format!("{id} blob 1\n{id} blob 1\nx!"),
        format!("{id} blob 1\n{id} blob 1\n"),
        format!("{id} blob 1048577\n"),
        "x".repeat(129),
        format!("{id} blob 1 extra\n"),
        format!("{id} blob 1\n{} blob 1\nx\n", "2".repeat(40)),
    ] {
        let mut out = io::Cursor::new(frame);
        let mut sink = Vec::new();
        let mut reader = Reader {
            input: &mut sink,
            output: &mut out,
            budget: Budget::default(),
        };
        assert!(reader.object([0x11; 20], "blob").is_err());
        assert!(sink.starts_with(format!("info {id}\n").as_bytes()));
    }
}

#[test]
fn malformed_commits_trees_and_unsupported_paths_fail_closed() {
    let id = "1".repeat(40);
    for text in [
        format!("tree {id}\ntree {id}\n\n"),
        format!("tree {id}\n"),
        format!("tree {id}\nauthor a\ncommitter b\ntree {id}\n\n"),
    ] {
        assert!(root_tree(text.as_bytes()).is_err());
    }
    let entry = [b"100644 file\0".as_slice(), &[1; 20]].concat();
    for tail in [&entry[..], b"truncated", b"100644 bad\0"] {
        assert!(
            find_entry(
                &[entry.as_slice(), tail].concat(),
                "file",
                &mut Budget::default()
            )
            .is_err()
        );
    }
    let f = Fixture::new();
    for path in [
        "/abs",
        "dir/../other",
        "x\\y",
        ".git/config",
        "x//y",
        ".env",
    ] {
        assert!(matches!(
            Admitted::admit(&f.store(&f.directory()), &CancellationToken::default())
                .unwrap()
                .capture(&[path]),
            Err(Error::InvalidPath)
        ));
    }
}

#[test]
fn exact_object_and_aggregate_limits() {
    for (kind, cap) in [("commit", MIB / 4), ("tree", MIB), ("blob", MIB)] {
        let mut budget = Budget::default();
        budget.charge(kind, cap).unwrap();
        assert_eq!(budget.charge(kind, cap + 1), Err(Error::Limit));
    }
    let mut budget = Budget::default();
    for _ in 0..16 {
        budget.charge("blob", MIB).unwrap();
    }
    assert_eq!(budget.charge("blob", 1), Err(Error::Limit));
    let mut budget = Budget::default();
    for _ in 0..256 {
        budget.charge("tree", 0).unwrap();
    }
    assert_eq!(budget.charge("tree", 0), Err(Error::Limit));
    let entry = [b"100644 file\0".as_slice(), &[1; 20]].concat();
    budget.entries = MAX_ENTRIES - 1;
    find_entry(&entry, "file", &mut budget).unwrap();
    assert_eq!(find_entry(&entry, "file", &mut budget), Err(Error::Limit));
}

#[test]
fn fixed_reader_rejects_excess_output_and_kills_blocked_process() {
    let f = Fixture::new();
    let directory = f.directory();
    let store = f.store(&directory);
    let cancel = CancellationToken::default();
    let admitted = Admitted::admit(&store, &cancel).unwrap();
    let mut cmd = admitted.command();
    assert_eq!(
        run(
            &mut cmd,
            &admitted.control,
            &admitted.executable,
            |input, output| {
                writeln!(input, "contents {}", f.repo.commit)?;
                // Buffer the extra output while Git is still waiting for another command.
                output.fill_buf()?;
                Ok(())
            }
        ),
        Err(Error::Protocol)
    );
    let start = Instant::now();
    let short = Control {
        cancel: &cancel,
        deadline: start + Duration::from_secs(1),
    };
    assert_eq!(
        run(&mut cmd, &short, &admitted.executable, |_, out| {
            out.read_exact(&mut [0])?;
            Ok(())
        }),
        Err(Error::Timeout)
    );
    eprintln!("blocked direct reader reaped after {:?}", start.elapsed());
    assert!(Instant::now() < short.deadline);
    assert_eq!(
        run(
            &mut cmd,
            &admitted.control,
            &admitted.executable,
            |_, out| {
                cancel.cancel();
                out.read_exact(&mut [0])?;
                Ok(())
            }
        ),
        Err(Error::Cancelled)
    );
    assert!(matches!(
        Admitted::admit(&store, &cancel),
        Err(Error::Cancelled)
    ));
}
