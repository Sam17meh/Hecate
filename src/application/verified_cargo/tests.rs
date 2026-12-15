use super::*;
use sha2::{Digest, Sha256};

#[test]
fn verified_aggregate_budget_keeps_lock_failure_separate() {
    let paths: Vec<_> = (0..11).map(|i| format!("m{i}/Cargo.toml")).collect();
    let members: Vec<_> = (0..11).map(|i| format!("m{i}")).collect();
    let mut manifests: Vec<_> = members
        .iter()
        .map(|name| format!("[package]\nname='{name}'\n"))
        .collect();
    for doc in &mut manifests {
        doc.push_str(&" ".repeat(MANIFEST - doc.len()));
    }
    let mut lock = String::from("version=4\n[[package]]\nname='app'\nversion='1.0.0'\n");
    lock.push_str(&" ".repeat(LOCK - lock.len()));
    let mut listed = members.clone();
    listed.push("x".into());
    let x = "[package]\nname='x'";
    for extra in [0, 1] {
        let mut root = format!("{APP}[workspace]\nmembers={listed:?}\n");
        root.push_str(&" ".repeat(MANIFEST - root.len() - x.len() + extra));
        let mut files = vec![
            (ROOT, Some(root.as_str())),
            ("Cargo.lock", Some(lock.as_str())),
            ("x/Cargo.toml", Some(x)),
        ];
        files.extend(
            paths
                .iter()
                .zip(&manifests)
                .map(|(p, d)| (p.as_str(), Some(d.as_str()))),
        );
        assert_eq!(
            files.iter().map(|(_, v)| v.unwrap().len()).sum::<usize>(),
            TOTAL + extra
        );
        let s = Snapshot::cargo_fixture(&files);
        let e = interpret(&s, ROOT).unwrap();
        assert!(matches!(
            e.lookup("missing"),
            Ok(Lookup::NoMatchingDeclaration)
        ));
        assert_eq!(
            e.lock().map(|_| ()),
            if extra == 0 { Ok(()) } else { Err(Limit) }
        );
    }
}

#[test]
fn verified_record_budget_combines_shared_and_member_declarations() {
    let root = "[workspace]\nmembers=['child']\n[workspace.dependencies]\nx='1'";
    let mut doc = format!("{APP}[dependencies]\nx.workspace=true\n");
    for i in 0..RECORDS - 2 {
        doc.push_str(&format!("dep{i}='1'\n"));
    }
    for expected in [Ok(()), Err(Limit)] {
        let s = Snapshot::cargo_fixture(&[(ROOT, Some(root)), ("child/Cargo.toml", Some(&doc))]);
        assert_eq!(interpret(&s, "child/Cargo.toml").map(|_| ()), expected);
        doc.push_str("extra='1'\n");
    }
}

#[test]
fn alias_and_package_matches_are_preserved_in_stable_order() {
    let a = "a={package='b',version='1'}";
    let b = "b={package='c',version='1'}";
    for pair in [format!("{a}\n{b}"), format!("{b}\n{a}")] {
        let doc = format!("{APP}[dependencies]\n{pair}");
        let s = Snapshot::cargo_fixture(&[(ROOT, Some(&doc))]);
        let e = interpret(&s, ROOT).unwrap();
        let Lookup::Declared(rows) = e.lookup("b").unwrap() else {
            panic!()
        };
        assert_eq!(
            rows.iter()
                .map(|r| (r.alias.as_str(), r.package.as_str()))
                .collect::<Vec<_>>(),
            [("a", "b"), ("b", "c")]
        );
    }
}

#[test]
fn cumulative_toml_depth_is_checked_after_preflight() {
    let header = vec!["t"; 8].join(".");
    for (n, expected) in [(DEPTH, Ok(())), (DEPTH + 1, Err(Limit))] {
        let dots = "k.".repeat(n - 8);
        for doc in [
            format!("[{header}]\n{dots}leaf=1"),
            format!("a={}1{}", "[".repeat(n), "]".repeat(n)),
            format!("[{header}]\n{}leaf=[{{ x=1 }}]", "k.".repeat(n - 10)),
            format!("[[{header}]]\n{}leaf=1", "k.".repeat(n - 9)),
        ] {
            assert_eq!(
                parse(doc.as_bytes(), MANIFEST, &mut TOTAL.clone()).map(|_| ()),
                expected,
                "{doc}"
            );
        }
    }
}

#[test]
fn target_predicates_are_bounded_and_preserved_verbatim() {
    for target in [
        "x86_64-pc-windows-msvc",
        "cfg(unix)",
        r#"cfg(target_env = "")"#,
        r#"cfg(all(unix, any(target_os = "linux", target_arch="x86_64"), not(windows)))"#,
    ] {
        let doc = format!("[target.'{target}'.dependencies]\nx='1'");
        assert_eq!(deps(&doc).unwrap()[0].target.as_deref(), Some(target));
    }
    for bad in [
        "cfg(-)",
        "cfg(2bad)",
        "cfg(bad-name)",
        "cfg(_)",
        "cfg(test)",
        "cfg(debug_assertions)",
        "cfg(proc_macro)",
        r#"cfg(feature = "unstable")"#,
        r#"cfg(any(unix,feature="bad"))"#,
        "cfg()",
        "cfg(not())",
        "cfg(all())",
        "cfg(any(,unix))",
        "cfg(not(unix, windows))",
        "cfg(all(unix windows))",
        "cfg(all(unix,))",
        "cfg(any(unix)extra)",
        "cfg(or(unix,windows))",
        "cfg(unix = \"true\")",
        "cfg(target_os)",
        "cfg(target_os == \"linux\")",
        "cfg(target_os = linux)",
        "cfg(target_os = \"\")",
        "cfg(target_os = \"x y\")",
        "cfg(target_os = \"linux\" junk)",
        "cfg(target_os = \"linux)",
        "cfg(all(unix)",
        "-",
        "a--b",
    ] {
        assert_eq!(target_name(bad), Err(Unsupported), "{bad}");
    }
    for (n, expected) in [(DEPTH, Ok(())), (DEPTH + 1, Err(Limit))] {
        assert_eq!(
            target_name(&format!("cfg({}unix{})", "not(".repeat(n), ")".repeat(n))),
            expected
        );
    }
}

#[test]
fn unsupported_target_or_feature_withholds_entire_verified_scope() {
    for bad in [
        "[target.'cfg(-)'.dependencies]\nx='1'",
        "[target.'cfg(feature = \"bad\")'.dependencies]\nx='1'",
        "[build-dependencies]\nx={version='1',features=['-bad']}",
    ] {
        let doc = format!("{APP}[dependencies]\ngood='1'\n{bad}");
        let s = Snapshot::cargo_fixture(&[(ROOT, Some(&doc))]);
        assert!(matches!(interpret(&s, ROOT), Err(Unsupported)));
    }
    for (root, member) in [
        (
            WS.to_owned(),
            format!("{APP}[dependencies]\nrenamed={{workspace=true,features=['+bad']}}"),
        ),
        (
            WS.replace("['a']", "['.bad']"),
            format!("{APP}[dependencies]\nrenamed.workspace=true"),
        ),
    ] {
        let s = workspace(&root, &member);
        assert!(matches!(interpret(&s, MEMBER), Err(Unsupported)));
    }
}

#[test]
fn feature_names_use_ascii_initial_and_continuation_rules() {
    for bad in [
        "-invalid", ".invalid", "+invalid", "", "a/b", "a:b", "a b", "é",
    ] {
        assert!(
            deps(&format!(
                "[dependencies]\nx={{version='1',features=['{bad}']}}"
            ))
            .is_err()
        );
    }
    let rows =
        deps("[dependencies]\nx={version='1',features=['_x','2fast','a.b+c-d','A']}").unwrap();
    assert_eq!(rows[0].features.len(), 4);
}

#[test]
fn inherited_expansion_is_charged_before_retention() {
    let shared: Table = toml::from_str(&format!(
        "x={{version='1',features=['{}']}}",
        "f".repeat(FIELD)
    ))
    .unwrap();
    let doc: Table = toml::from_str("[dependencies]\nx.workspace=true").unwrap();
    let mut budget = Budget::new();
    let cost = size_of::<Declaration>() + 3 + size_of::<String>() + FIELD;
    for (bytes, expected) in [(cost, Ok(())), (cost - 1, Err(Limit))] {
        budget.bytes = bytes;
        assert_eq!(
            declarations(&doc, "", "", Some(&shared), &BTreeMap::new(), &mut budget).map(|_| ()),
            expected
        );
    }
    let root = format!(
        "[workspace]\nmembers=['child']\n[workspace.dependencies]\nx={{version='1',features=['{}']}}",
        "f".repeat(FIELD)
    );
    let mut member = APP.to_owned();
    for i in 0..512 {
        member.push_str(&format!("[target.t{i}.dependencies]\nx.workspace=true\n"));
    }
    let s = Snapshot::cargo_fixture(&[(ROOT, Some(&root)), ("child/Cargo.toml", Some(&member))]);
    assert!(matches!(interpret(&s, "child/Cargo.toml"), Err(Limit)));
}

#[test]
fn root_and_absent_intermediate_manifests_reduce_member_capacity() {
    let members: Vec<_> = (0..FILES - 2).map(|i| format!("dir/m{i}")).collect();
    let names: Vec<_> = members.iter().map(|d| format!("{d}/Cargo.toml")).collect();
    let docs: Vec<_> = (0..members.len())
        .map(|i| format!("[package]\nname='m{i}'"))
        .collect();
    for over in [false, true] {
        let mut paths = members.clone();
        if over {
            paths.push("dir/extra".into());
        }
        let root = format!("{APP}[workspace]\nmembers={paths:?}");
        let mut files = vec![(ROOT, Some(root.as_str())), ("dir/Cargo.toml", None)];
        files.extend(
            names
                .iter()
                .zip(&docs)
                .map(|(n, d)| (n.as_str(), Some(d.as_str()))),
        );
        if over {
            files.push(("dir/extra/Cargo.toml", Some("[package]\nname='extra'")));
        }
        let s = Snapshot::cargo_fixture(&files);
        assert_eq!(
            interpret(&s, ROOT).map(|_| ()),
            if over { Err(Limit) } else { Ok(()) }
        );
    }
}

#[test]
fn ancestor_lookups_are_charged_once_including_verified_absences() {
    let paths: Vec<_> = (0..=FILES).map(|i| format!("d{i}/Cargo.toml")).collect();
    let mut files: Vec<_> = paths.iter().map(|s| (s.as_str(), None)).collect();
    files[0].1 = Some(APP);
    let s = Snapshot::cargo_fixture(&files);
    let mut scope = Scope {
        snapshot: &s,
        docs: BTreeMap::new(),
        remaining: TOTAL,
    };
    for p in &paths[..FILES] {
        scope.load(parent(p)).unwrap();
    }
    scope.load("d0").unwrap();
    assert_eq!(scope.remaining, TOTAL - APP.len());
    assert_eq!(scope.load(parent(&paths[FILES])), Err(Limit));
}

#[test]
fn competing_packages_and_implicit_paths_in_siblings_block_lookup() {
    for child in [
        "[package]\nname='app'",
        "[package]\nname='child'\n[dependencies]\nother={path='../other'}",
    ] {
        let root = format!("{APP}[workspace]\nmembers=['child']");
        let s = Snapshot::cargo_fixture(&[(ROOT, Some(&root)), ("child/Cargo.toml", Some(child))]);
        assert!(matches!(interpret(&s, ROOT), Err(Ambiguous)));
    }
    assert_eq!(
        deps(
            "[dependencies]\na='1'\n[target.'cfg(unix)'.dependencies]\na={package='other',version='1'}"
        ),
        Err(Ambiguous)
    );
}

#[test]
fn workspace_lock_location_and_combined_feature_limit() {
    let root = format!(
        "[workspace]\nmembers=['child']\n[workspace.dependencies]\nx={{version='1',features=[{}]}}",
        (0..FEATURES - 1)
            .map(|i| format!("'f{i}',"))
            .collect::<String>()
    );
    for (requested, ok) in [("'more'", true), ("'more','extra'", false)] {
        let member = format!("{APP}[dependencies]\nx={{workspace=true,features=[{requested}]}}");
        let s = Snapshot::cargo_fixture(&[
            (ROOT, Some(&root)),
            ("child/Cargo.toml", Some(&member)),
            (
                "Cargo.lock",
                Some("version=3\n[[package]]\nname='app'\nversion='1.0.0'"),
            ),
            ("child/Cargo.lock", Some("invalid")),
        ]);
        let result = interpret(&s, "child/Cargo.toml");
        if ok {
            let e = result.unwrap();
            assert_eq!(e.lock().unwrap().file.path(), "Cargo.lock");
            assert_eq!(e.declarations[0].features.len(), FEATURES);
        } else {
            assert!(matches!(result, Err(Limit)));
        }
    }
}
const APP: &str = "[package]\nname='app'\nversion='1.0.0'\n";
const ROOT: &str = "Cargo.toml";
const MEMBER: &str = "crates/app/Cargo.toml";
const WS: &str = "[workspace]\nmembers=['crates/app']\nexclude=['examples']\n[workspace.package]\nversion='1.0.0'\n[workspace.dependencies]\nrenamed={package='actual',version='^2',features=['a'],default-features=false}\n";
fn workspace(root: &str, member: &str) -> Snapshot {
    Snapshot::cargo_fixture(&[
        (ROOT, Some(root)),
        ("crates/Cargo.toml", None),
        (MEMBER, Some(member)),
    ])
}
#[test]
fn virtual_workspace_inheritance_and_provenance_after_deletion() {
    let member = "[package]\nname='app'\nworkspace='../..'\nversion.workspace=true\n[target.'cfg(unix)'.dependencies]\nrenamed={workspace=true,features=['b'],optional=true}\n";
    let s = workspace(WS, member);
    let e = interpret(&s, MEMBER).unwrap();
    assert_eq!(e.package(), ("app", Some("1.0.0")));
    let (snapshot, p, w) = e.provenance();
    assert!(std::ptr::eq(snapshot, &s));
    assert_eq!(snapshot.repository().commit.len(), 40);
    assert_eq!(p.trees().len(), 3);
    for (file, content) in [(p, member), (w.unwrap(), WS)] {
        let (id, hash, b) = file.blob().unwrap();
        assert_ne!(id, &[0; 20]);
        assert_eq!(b, content.as_bytes());
        assert_eq!(*hash, <[u8; 32]>::from(Sha256::digest(b)));
    }
    for name in ["actual", "renamed"] {
        let Lookup::Declared(rows) = e.lookup(name).unwrap() else {
            panic!()
        };
        assert_eq!(rows.len(), 1);
        let d = rows[0];
        assert_eq!(d.alias, "renamed");
        assert_eq!(d.package, "actual");
        assert_eq!(d.version.as_deref(), Some("^2"));
        assert_eq!(d.target.as_deref(), Some("cfg(unix)"));
        assert!(d.inherited && d.optional && !d.default_features);
        assert_eq!(d.features, BTreeSet::from(["a".into(), "b".into()]));
    }
    assert!(matches!(e.lock(), Err(NotCaptured)));
    assert!(matches!(
        e.lookup("absent"),
        Ok(Lookup::NoMatchingDeclaration)
    ));
    assert!(matches!(interpret(&s, ROOT), Err(Ambiguous)));
}

#[test]
fn package_root_and_path_dependencies_require_literal_members() {
    let root =
        format!("{APP}[workspace]\nmembers=['child']\n[dependencies]\nchild={{path='child'}}\n");
    let s = Snapshot::cargo_fixture(&[
        (ROOT, Some(&root)),
        ("child/Cargo.toml", Some("[package]\nname='child'")),
    ]);
    let e = interpret(&s, ROOT).unwrap();
    assert_eq!(e.declarations[0].source, Source::Path("child".into()));
    assert_eq!(
        interpret(&s, "child/Cargo.toml").unwrap().package().0,
        "child"
    );
    let s = workspace("[workspace]\nmembers=[]", APP);
    assert!(matches!(interpret(&s, MEMBER), Err(Ambiguous)));
}

#[test]
fn standalone_declarations_and_lock_are_independent() {
    let manifest = format!(
        "{APP}[dependencies]\na='1'\n[dev-dependencies]\nb={{git='https://example.org/b',rev='abc'}}\n[target.'cfg(target_os = \"linux\")'.build-dependencies]\nc={{registry='corp',version='2'}}"
    );
    let lock = "version=4\n[[package]]\nname='app'\nversion='1.0.0'\ndependencies=['a']\n[[package]]\nname='a'\nversion='1.2.0'\n[[package]]\nname='c'\nversion='2.1.0'";
    let s = Snapshot::cargo_fixture(&[(ROOT, Some(&manifest)), ("Cargo.lock", Some(lock))]);
    let e = interpret(&s, ROOT).unwrap();
    assert_eq!(
        e.declarations.iter().map(|d| d.kind).collect::<Vec<_>>(),
        [Kind::Normal, Kind::Development, Kind::Build]
    );
    assert!(
        matches!(&e.declarations[1].source,Source::Git{selector:Some((k,v)),..} if k=="rev" && v=="abc")
    );
    assert_eq!(
        e.declarations[2].source,
        Source::Registry(Some("corp".into()))
    );
    let l = e.lock().unwrap();
    assert_eq!(l.file.path(), "Cargo.lock");
    assert_eq!(l.version, 4);
    assert_eq!(l.packages.len(), 3);
    assert_eq!(
        l.direct()
            .unwrap()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["a"]
    );
    for content in [None, Some("malformed"), Some("version=5")] {
        let s = Snapshot::cargo_fixture(&[(ROOT, Some(&manifest)), ("Cargo.lock", content)]);
        let e = interpret(&s, ROOT).unwrap();
        assert!(e.lock().is_err());
        assert!(matches!(e.lookup("a"), Ok(Lookup::Declared(_))));
        assert!(matches!(
            e.lookup("missing"),
            Ok(Lookup::NoMatchingDeclaration)
        ));
    }
}

#[test]
fn missing_unverified_conflicting_and_nested_manifests_withhold_negatives() {
    let s = Snapshot::cargo_fixture(&[(ROOT, None), (MEMBER, Some(APP))]);
    assert!(matches!(interpret(&s, ROOT), Err(Missing)));
    assert!(matches!(interpret(&s, MEMBER), Err(NotCaptured)));
    let s = Snapshot::cargo_fixture(&[
        (ROOT, None),
        ("crates/Cargo.toml", None),
        (MEMBER, Some(APP)),
    ]);
    assert!(matches!(
        interpret(&s, MEMBER).unwrap().lookup("unknown"),
        Ok(Lookup::NoMatchingDeclaration)
    ));
    for (root, member) in [
        (WS, format!("{APP}[workspace]")),
        (WS, format!("{APP}workspace='..'")),
        (
            WS,
            format!("{APP}[dependencies]\na='1'\n[target.'cfg(unix)']\ndev-dependencies=false"),
        ),
        (WS, format!("{APP}[dependencies]\na={{workspace=true}}")),
        ("[workspace]\nmembers=['crates/*']", APP.into()),
        ("[workspace]\nmembers=['crates/app','missing']", APP.into()),
        (
            "[workspace]\nmembers=['crates/app']\nexclude=['crates/app']",
            APP.into(),
        ),
    ] {
        assert!(
            interpret(&workspace(root, &member), MEMBER).is_err(),
            "{member}"
        );
    }
}

fn deps(s: &str) -> Result<Vec<Declaration>> {
    let doc = parse(s.as_bytes(), MANIFEST, &mut TOTAL.clone())?;
    declarations(&doc, "", "", None, &BTreeMap::new(), &mut Budget::new())
}

#[test]
fn malformed_or_unsupported_sections_never_become_empty() {
    for bad in [
        "[dependencies",
        "[dependencies]\na=2",
        "[dependencies]\na='invalid'",
        "[dependencies]\na={optional=true}",
        "[dependencies]\na={git='https://example.org/a',branch='a',tag='a'}",
        "[dependencies]\na={git='https://user@example.org/a'}",
        "[dependencies]\na={git='https://example.org:invalid/a'}",
        "[dependencies]\na={version='1',features=[1]}",
        "[dependencies]\na={version='1',default_features=false}",
        "[dependencies]\na={version='1',registry='alt',path='a'}",
        "[dependencies]\na={path='../escape'}",
        "[dependencies]\na={path='implicit'}",
        "[dependencies]\na={workspace=false}",
        "[dev_dependencies]\na='1'",
        "[target.'cfg(']\ndependencies={}",
        "[patch.crates-io]",
        "[target.x]\ndependencies=[]",
        "[dependencies]\na='1'\na='2'",
    ] {
        assert!(deps(bad).is_err(), "{bad}");
    }
}

#[test]
fn target_and_workspace_record_limits_are_inclusive() {
    for n in [TARGETS, TARGETS + 1] {
        let mut s = String::new();
        for i in 0..n {
            s.push_str(&format!("[target.t{i}.dependencies]\n"));
        }
        assert_eq!(deps(&s).is_ok(), n == TARGETS);
    }
    let doc: Table = toml::from_str("[dependencies]\nx='1'").unwrap();
    let mut remaining = Budget::new();
    remaining.records = 1;
    for ok in [true, false] {
        assert_eq!(
            declarations(&doc, "", "", None, &BTreeMap::new(), &mut remaining).is_ok(),
            ok
        );
    }
}

#[test]
fn byte_depth_syntax_path_and_count_limits() {
    let mut left = TOTAL;
    for max in std::iter::once(LOCK).chain(std::iter::repeat_n(MANIFEST, (TOTAL - LOCK) / MANIFEST))
    {
        assert_eq!(parse(&vec![b' '; max + 1], max, &mut left), Err(Limit));
        parse(&vec![b' '; max], max, &mut left).unwrap();
    }
    assert_eq!(left, 0);
    assert_eq!(parse(b" ", LOCK, &mut left), Err(Limit));
    assert_eq!(parse(&[255], LOCK, &mut TOTAL.clone()), Err(Malformed));
    for n in [COMPONENTS, COMPONENTS + 1] {
        assert_eq!(path(&vec!["x"; n].join("/")).is_ok(), n == COMPONENTS);
    }
    for n in [SYNTAX, SYNTAX + 1] {
        let s = format!("a=[{}1]", "1,".repeat(n - 3));
        assert_eq!(
            parse(s.as_bytes(), MANIFEST, &mut TOTAL.clone()).is_ok(),
            n == SYNTAX
        );
    }
    for n in [PATH, PATH + 1] {
        let p = format!(
            "{}{}",
            format!("{}/", "x".repeat(254)).repeat(16),
            "x".repeat(n - 4080)
        );
        assert_eq!(path(&p), if n == PATH { Ok(()) } else { Err(Limit) });
    }
    for n in [FIELD, FIELD + 1] {
        assert_eq!(identifier(&"x".repeat(n)).is_ok(), n == FIELD);
    }
    for n in [MEMBERS, MEMBERS + 1] {
        let mut t = Table::new();
        t.insert(
            "members".into(),
            Value::Array((0..n).map(|i| Value::String(format!("m{i}"))).collect()),
        );
        assert_eq!(literal_paths(&t, "members", "").is_ok(), n == MEMBERS);
        t.insert("exclude".into(), t["members"].clone());
        assert_eq!(literal_paths(&t, "exclude", "").is_ok(), n == MEMBERS);
    }
    for n in [FEATURES, FEATURES + 1] {
        let s = format!(
            "[dependencies]\nx={{version='1',features=[{}]}}",
            "'x',".repeat(n)
        );
        assert_eq!(deps(&s).is_ok(), n == FEATURES);
    }
    for n in [RECORDS, RECORDS + 1] {
        let mut s = "[dependencies]\n".to_string();
        for i in 0..n {
            s.push_str(&format!("d{i}='1'\n"));
        }
        assert_eq!(deps(&s).is_ok(), n == RECORDS);
    }
}
