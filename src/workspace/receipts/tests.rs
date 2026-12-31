use super::*;
use std::fs;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use windows::fixture_dir as make_private;

struct Fixture {
    temp: PathBuf,
    base: PathBuf,
    root: PathBuf,
    issue: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = super::super::tests::test_root();
        let root = temp.join("workspaces");
        let issue = root.join("repository/issue-42");
        fs::create_dir_all(&issue).unwrap();
        let base = temp.join("local");
        make_private(&base, "");
        Self {
            temp,
            base,
            root,
            issue,
        }
    }
    fn open(&self) -> Store {
        Store::at(&self.base, &self.root, &self.issue, true).unwrap()
    }
    fn path(&self, store: &Store) -> PathBuf {
        self.base.join("Hecate/state/receipts/v1").join(&store.name)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.temp).unwrap();
    }
}

#[test]
fn created_directories_and_exclusive_stage_have_user_owner_and_protected_acl() {
    let f = Fixture::new();
    let store = f.open();
    let (mut dir, _) = walk(&f.base).unwrap();
    for name in ["Hecate", "state", "receipts", "v1"] {
        dir = open_dir_child_nofollow(&dir, name.as_ref()).unwrap();
        let file = handle(&dir).unwrap();
        assert_eq!(windows::fixture_security(&file), (true, true));
        windows::private(&file).unwrap();
    }
    let sentinel = b"preserve these staging bytes";
    let mut stage = windows::create_stage(&store.dir, 42).unwrap();
    stage.write_all(sentinel).unwrap();
    assert_eq!(windows::fixture_security(&stage), (true, true));
    windows::private(&stage).unwrap();
    windows::single_link(&stage).unwrap();
    let identity = file_object_identity(&stage).unwrap();
    drop(stage);
    assert!(matches!(
        windows::create_stage(&store.dir, 42),
        Err(Error::Publication)
    ));
    let existing = store.dir.open(".000000000000002a.tmp").unwrap().into_std();
    assert_eq!(file_object_identity(&existing).unwrap(), identity);
    assert_eq!(windows::fixture_security(&existing), (true, true));
    windows::private(&existing).unwrap();
    windows::single_link(&existing).unwrap();
    let mut bytes = Vec::new();
    existing
        .take(sentinel.len() as u64 + 1)
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, sentinel);
}

#[test]
fn default_owned_record_is_never_repaired_or_replaced() {
    let f = Fixture::new();
    let store = f.open();
    let path = f.path(&store);
    let value = "a".repeat(64);
    // Deliberately exercise the runner's default owner, which may differ from TokenUser.
    fs::write(&path, &value).unwrap();
    let before = File::open(&path).unwrap();
    let security = windows::fixture_security(&before);
    // Direct stderr keeps this single boolean visible even when libtest captures passing tests.
    writeln!(
        std::io::stderr().lock(),
        "receipt default_owner_matches_token_user={}",
        security.0
    )
    .unwrap();
    let identity = file_object_identity(&before).unwrap();
    drop(before);
    if security.0 {
        assert_eq!(store.load(), Ok(value.clone()));
        assert_eq!(store.retain(&"b".repeat(64)), Err(Error::Conflict));
    } else {
        assert_eq!(store.load(), Err(Error::Unsafe));
        assert_eq!(store.retain(&"b".repeat(64)), Err(Error::Unsafe));
    }
    let after = File::open(&path).unwrap();
    assert_eq!(windows::fixture_security(&after), security);
    assert_eq!(file_object_identity(&after).unwrap(), identity);
    assert_eq!(fs::read_to_string(path).unwrap(), value);
}

#[test]
fn new_preparation_round_trips_only_under_the_selected_root_before_git() {
    use crate::workspace::{
        WorkspaceResult, load_plan, prepare_with,
        tests::{GIT_CALLS, RETENTION_CALLS, resume_fixture},
    };
    let f = Fixture::new();
    let (source, ws, original) = resume_fixture();
    let root = source.join("workspaces");
    GIT_CALLS.with(|calls| calls.set(0));
    let plan = load_plan(&ws.plan_path).unwrap();
    let prepared =
        prepare_with(&plan, None, |_| Ok(ws), |new| save_at(&f.base, &root, new)).unwrap();
    prepared.retention.unwrap();
    let path = &prepared.workspace.path;
    assert_eq!(prepared.receipt, original);
    RETENTION_CALLS.with(|calls| calls.set(0));
    let store = Store::at(&f.base, &root, path, false).unwrap();
    let before = store.existing().unwrap();
    for wrong in [&f.root, path] {
        assert_eq!(lookup_at(&f.base, wrong, path), Err(Error::NotBelowRoot));
    }
    assert_eq!(
        lookup_at(&f.base, &f.temp.join("missing"), path),
        Err(Error::Unsafe)
    );
    let candidate = lookup_at(&f.base, &root, path).unwrap();
    assert_eq!(candidate, original);
    GIT_CALLS.with(|calls| assert_eq!(calls.get(), 0));
    WorkspaceResult::resume(path, &candidate).unwrap();
    GIT_CALLS.with(|calls| assert!(calls.get() > 0));
    RETENTION_CALLS.with(|calls| assert_eq!(calls.get(), 0));
    assert_eq!(store.existing().unwrap(), before);
    let mut partial = fs::read(&prepared.workspace.plan_path).unwrap();
    partial.truncate(partial.len() / 2);
    fs::write(&prepared.workspace.plan_path, &partial).unwrap();
    GIT_CALLS.with(|calls| calls.set(0));
    let candidate = lookup_at(&f.base, &root, path).unwrap();
    assert!(matches!(
        WorkspaceResult::resume(path, &candidate),
        Err(crate::workspace::ResumeBlock::ReceiptMismatch)
    ));
    GIT_CALLS.with(|calls| assert_eq!(calls.get(), 0));
    RETENTION_CALLS.with(|calls| assert_eq!(calls.get(), 0));
    assert_eq!(store.existing().unwrap(), before);
    assert_eq!(store.dir.entries().unwrap().count(), 1);
    drop(prepared.workspace);
    fs::remove_dir_all(source).unwrap();
}

#[test]
fn preparation_preserves_conflicting_and_damaged_records_even_after_manual_resume() {
    use crate::workspace::{WorkspaceResult, load_plan, prepare_with, tests::resume_fixture};
    for (bytes, error) in [
        (vec![b'a'; 64], Error::Conflict),
        (vec![b'a'; 5], Error::Corrupt),
    ] {
        let f = Fixture::new();
        let (source, ws, receipt) = resume_fixture();
        let root = source.join("workspaces");
        let store = Store::at(&f.base, &root, &ws.path, true).unwrap();
        store.retain(&"a".repeat(64)).unwrap();
        fs::write(f.path(&store), &bytes).unwrap();
        let plan = load_plan(&ws.plan_path).unwrap();
        let prepared =
            prepare_with(&plan, None, |_| Ok(ws), |new| save_at(&f.base, &root, new)).unwrap();
        assert_eq!(prepared.retention, Err(error));
        assert_eq!(prepared.receipt, receipt);
        WorkspaceResult::resume(&prepared.workspace.path, &receipt).unwrap();
        assert_eq!(fs::read(f.path(&store)).unwrap(), bytes);
        drop(prepared);
        fs::remove_dir_all(source).unwrap();
    }
}

#[test]
fn only_fixed_canonical_records_are_accepted() {
    let f = Fixture::new();
    assert!(matches!(
        Store::at(&f.base, &f.root, &f.issue, false),
        Err(Error::Missing)
    ));
    assert!(!f.base.join("Hecate").exists());
    let store = f.open();
    let path = f.path(&store);
    assert_eq!(store.load(), Err(Error::Missing));
    store.retain(&"a".repeat(64)).unwrap();
    for bad in [
        vec![],
        vec![b'a'; 63],
        vec![b'a'; 65],
        vec![b'F'; 64],
        vec![b'g'; 64],
        vec![0xff; 64],
        vec![0; 64],
        vec![b'a'; 100_000],
    ] {
        fs::write(&path, &bad).unwrap();
        assert_eq!(store.load(), Err(Error::Corrupt));
        assert_eq!(store.retain(&"0".repeat(64)), Err(Error::Corrupt));
        assert_eq!(fs::read(&path).unwrap(), bad);
    }
}

#[test]
fn original_bytes_and_file_identity_survive_duplicate_and_conflict() {
    let f = Fixture::new();
    let store = f.open();
    let path = f.path(&store);
    let value = "abcd0123".repeat(8);
    assert_eq!(store.retain("bad"), Err(Error::Corrupt));
    assert!(!path.exists());
    store.retain(&value).unwrap();
    let original = store.existing().unwrap();
    let again = Store::at(&f.base, &f.root, &f.issue, false).unwrap();
    assert_eq!(store.name, again.name);
    again.retain(&value).unwrap();
    assert_eq!(again.retain(&"1".repeat(64)), Err(Error::Conflict));
    assert_eq!(again.existing().unwrap(), original);
    assert_eq!(fs::read(&path).unwrap(), value.as_bytes());
    let other = f.root.join("another");
    fs::create_dir(&other).unwrap();
    assert_ne!(
        Store::at(&f.base, &f.root, &other, false).unwrap().name,
        store.name
    );
}

#[test]
fn rename_cannot_replace_an_existing_destination() {
    let f = Fixture::new();
    let store = f.open();
    store.retain(&"0".repeat(64)).unwrap();
    let first = store.existing().unwrap();
    let mut stage = store.stage().unwrap();
    stage.write_all(&[b'1'; 64]).unwrap();
    stage.sync_all().unwrap();
    assert_eq!(
        windows::publish(&stage, &handle(&store.dir).unwrap(), &store.name),
        Err(Error::Conflict)
    );
    assert_eq!(store.existing().unwrap(), first);
}

#[test]
fn interrupted_stages_are_neither_read_nor_removed() {
    let f = Fixture::new();
    let store = f.open();
    for count in [1, 64] {
        let mut file = store.stage().unwrap();
        file.write_all(&vec![b'a'; count]).unwrap();
        file.sync_all().unwrap();
    }
    assert_eq!(store.load(), Err(Error::Missing));
    store.retain(&"b".repeat(64)).unwrap();
    assert_eq!(store.dir.entries().unwrap().count(), 3);
    assert_eq!(store.load().unwrap(), "b".repeat(64));
}

#[test]
fn simultaneous_publishers_agree_or_report_conflict() {
    for same in [true, false] {
        let f = Fixture::new();
        let barrier = Arc::new(Barrier::new(4));
        let threads: Vec<_> = (0..4)
            .map(|i| {
                let store = f.open();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let value = format!("{:064x}", if same { 0 } else { i });
                    barrier.wait();
                    let result = store.retain(&value);
                    (value, result)
                })
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let winner = f.open().load().unwrap();
        for (value, result) in results {
            assert_eq!(
                result,
                if value == winner {
                    Ok(())
                } else {
                    Err(Error::Conflict)
                }
            );
        }
        assert_eq!(f.open().dir.entries().unwrap().count(), 1);
    }
}

#[test]
fn unsafe_permissions_and_overlap_are_rejected() {
    let f = Fixture::new();
    let shared = f.temp.join("shared");
    make_private(&shared, "(A;OICI;GW;;;WD)");
    assert!(matches!(
        Store::at(&shared, &f.root, &f.issue, true),
        Err(Error::Unsafe)
    ));
    assert!(!shared.join("Hecate").exists());
    assert!(matches!(
        Store::at(&f.issue, &f.root, &f.issue, true),
        Err(Error::Unsafe)
    ));
    let nested = f.base.join("Hecate/other");
    fs::create_dir_all(nested.join("issue")).unwrap();
    assert!(matches!(
        Store::at(&f.base, &nested, &nested.join("issue"), true),
        Err(Error::Unsafe)
    ));
    assert!(!f.base.join("Hecate/state").exists());
}

#[test]
fn directories_hard_links_and_locked_records_fail_closed() {
    let f = Fixture::new();
    let store = f.open();
    let path = f.path(&store);
    fs::create_dir(&path).unwrap();
    assert_eq!(store.load(), Err(Error::Unsafe));
    fs::remove_dir(&path).unwrap();
    store.retain(&"2".repeat(64)).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    assert!(store.load().is_err());
    assert!(store.retain(&"3".repeat(64)).is_err());
    drop(lock);
    fs::hard_link(&path, f.temp.join("alias")).unwrap();
    assert_eq!(store.load(), Err(Error::Unsafe));
    assert_eq!(store.retain(&"3".repeat(64)), Err(Error::Unsafe));
    assert_eq!(fs::read(path).unwrap(), [b'2'; 64]);
}

#[test]
fn junctions_and_symbolic_links_cannot_redirect_the_store() {
    let f = Fixture::new();
    make_private(&f.base.join("target"), "");
    // Fixed fixture names only. Directory junctions need no symbolic-link privilege.
    assert!(
        std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J", "Hecate", "target"])
            .current_dir(&f.base)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(matches!(
        Store::at(&f.base, &f.root, &f.issue, true),
        Err(Error::Unsafe)
    ));
    assert!(!f.base.join("target/state").exists());
    fs::remove_dir(f.base.join("Hecate")).unwrap();
    let store = f.open();
    let outside = f.base.join("target/value");
    fs::write(&outside, [b'a'; 64]).unwrap();
    match std::os::windows::fs::symlink_file(&outside, f.path(&store)) {
        Ok(()) => {
            assert!(store.load().is_err());
            assert!(store.retain(&"b".repeat(64)).is_err());
            assert_eq!(fs::read(outside).unwrap(), [b'a'; 64]);
        }
        Err(e) if e.raw_os_error() == Some(1314) => {
            eprintln!("Symbolic link privilege unavailable")
        }
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn public_read_on_profile_does_not_propagate_and_existing_shared_app_is_rejected() {
    let f = Fixture::new();
    let profile = f.temp.join("profile");
    make_private(&profile, "(A;OICI;GRGX;;;WD)");
    let store = Store::at(&profile, &f.root, &f.issue, true).unwrap();
    store.retain(&"a".repeat(64)).unwrap();
    assert_eq!(store.load().unwrap(), "a".repeat(64));
    make_private(&f.base.join("Hecate"), "(A;OICI;GR;;;WD)");
    assert!(matches!(
        Store::at(&f.base, &f.root, &f.issue, true),
        Err(Error::Unsafe)
    ));
    assert!(!f.base.join("Hecate/state").exists());
}

#[test]
fn denied_creation_never_falls_back_to_a_different_directory() {
    let f = Fixture::new();
    let mut parent = f.base.clone();
    for name in ["Hecate", "state", "receipts"] {
        parent.push(name);
        make_private(&parent, "");
    }
    windows::read_only_fixture(&parent.join("v1"));
    let store = Store::at(&f.base, &f.root, &f.issue, false).unwrap();
    assert_eq!(store.retain(&"d".repeat(64)), Err(Error::Publication));
    assert_eq!(store.load(), Err(Error::Missing));
    assert_eq!(store.dir.entries().unwrap().count(), 0);
}

#[test]
fn long_unicode_paths_round_trip() {
    let f = Fixture::new();
    let parent = f.base.canonicalize().unwrap().join("日本語".repeat(49));
    fs::create_dir(&parent).unwrap();
    let base = parent.join("é".repeat(100));
    make_private(&base, "");
    let store = Store::at(&base, &f.root, &f.issue, true).unwrap();
    let value = "c".repeat(64);
    store.retain(&value).unwrap();
    assert_eq!(store.load().unwrap(), value);
}
