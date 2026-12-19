use super::*;
use crate::intelligence::plan::tests::{discovery, stored};
use git::Snapshot;
use intent::IntentOperation;

const ROOT: &str = "Cargo.toml";
const APP: &str = "[package]\nname='app'\nversion='1.0.0'\n";
const LOCK: &str = "version=4\n[[package]]\nname='app'\nversion='1.0.0'\ndependencies=['real']\n[[package]]\nname='real'\nversion='2.1.0'\nsource='registry+https://example.org'\n[[package]]\nname='other'\nversion='1.0.0'\n";

fn report_for(s: &Snapshot) -> DiscoveryReport {
    let mut report = discovery();
    report.github_repository = s.repository().clone();
    report.opportunities[0].issue.url = format!("{}/issues/1", s.repository().url);
    report
}
fn check(name: &str) -> CargoCheck {
    CargoCheck {
        edit: StatedEdit {
            path: "src/lib.rs".into(),
            operation: IntentOperation::Modify,
            description: Some("change format".into()),
        },
        dependency: name.into(),
    }
}
fn review(s: Snapshot, manifest: &str, checks: &[CargoCheck]) -> IntelligenceReport {
    let input = PlanInput::generate(&report_for(&s), 1).unwrap();
    let edits: BTreeSet<_> = checks.iter().map(|c| c.edit.clone()).collect();
    let intent = input
        .bind_intent(&edits.into_iter().collect::<Vec<_>>())
        .unwrap();
    let bound = input
        .capture_cargo(&intent, Ok(s), manifest, checks)
        .unwrap();
    let report = evaluate_cargo(&input, &intent, &bound).unwrap();
    assert_eq!(report, evaluate_cargo(&input, &intent, &bound).unwrap());
    assert_eq!(report.findings().len(), 2 * checks.len());
    assert!(report.recommendations().is_empty());
    for f in report.findings() {
        assert_eq!(f.impact, Impact::Unassessed);
        assert_eq!(f.evidence.len(), 2);
        assert!(f.evidence.iter().all(
            |e| report.evidence().contains(e) && e.record().subject() == &input.binding.subject
        ));
        let cargo = observation(f);
        assert_eq!(cargo.question().scope.binding, input.binding);
        assert_eq!(cargo.question().id, f.id.subject);
        assert!(f.evidence.iter().any(|e|matches!(e.record().observation(),Observation::CargoStatedEdit(s)
            if s.binding==input.binding && s.edit.identity(&input.binding)==cargo.question().edit_id)));
    }
    report
}

fn observation(f: &ContributionFinding) -> &CargoObservation {
    f.evidence
        .iter()
        .find_map(|id| match id.record().observation() {
            Observation::CargoReview(o) => Some(o.as_ref()),
            _ => None,
        })
        .unwrap()
}
fn fact<'a>(r: &'a IntelligenceReport, claim: Claim, name: &str) -> &'a Fact {
    observation(
        r.findings()
            .iter()
            .find(|f| f.id.claim == claim && observation(f).question().dependency == name)
            .unwrap(),
    )
    .fact()
}

#[test]
fn report_constructor_checks_cargo_citations_and_question_identity() {
    let mut second = check("real");
    second.edit.path = "src/other.rs".into();
    let doc = format!("{APP}[dependencies]\nreal='2'");
    let r = review(
        Snapshot::cargo_fixture(&[(ROOT, Some(&doc)), ("Cargo.lock", Some(LOCK))]),
        ROOT,
        &[check("real"), check("other"), second.clone()],
    );
    let rebuild = |evidence, findings| {
        IntelligenceReport::new(
            Layer::Plan,
            r.subject.clone(),
            evidence,
            findings,
            vec![],
            r.limitations.clone(),
        )
    };
    let mut reversed = r.findings.clone();
    reversed.reverse();
    for f in &mut reversed {
        f.evidence.reverse();
    }
    assert_eq!(
        rebuild(r.evidence.iter().rev().cloned().collect(), reversed).unwrap(),
        r
    );

    let find = |claim, c: &CargoCheck| {
        r.findings
            .iter()
            .find(|f| {
                let q = observation(f).question();
                f.id.claim == claim
                    && q.dependency == c.dependency
                    && q.edit_id == c.edit.identity(&q.scope.binding)
            })
            .unwrap()
    };
    let original = find(Claim::CargoDeclaration, &check("real"));
    let lock = find(Claim::CargoLockfile, &check("real"));
    let other = find(Claim::CargoDeclaration, &check("other"));
    let stated = |f: &ContributionFinding| {
        f.evidence
            .iter()
            .find(|id| matches!(id.record().observation(), Observation::CargoStatedEdit(_)))
            .unwrap()
            .clone()
    };
    let cargo = |f: &ContributionFinding| {
        f.evidence
            .iter()
            .find(|id| matches!(id.record().observation(), Observation::CargoReview(_)))
            .unwrap()
            .clone()
    };
    let scope = &observation(original).question().scope;
    let mut binding = scope.binding.clone();
    binding.digest[0] ^= 1;
    let foreign = EvidenceRecord::identify(
        &r.subject,
        Observation::CargoStatedEdit(Arc::new(CargoStatedEdit {
            acceptance: scope.acceptance.clone(),
            binding,
            edit: check("real").edit,
        })),
    )
    .unwrap();
    // Retain every substituted citation so rejection cannot be due to a dangling reference.
    let mut retained = r.evidence.clone();
    retained.push(foreign.clone());
    for citations in [
        vec![cargo(original), foreign],
        vec![
            cargo(original),
            stated(find(Claim::CargoDeclaration, &second)),
        ],
        vec![cargo(lock), stated(original)],
        vec![cargo(other), stated(original)],
        vec![cargo(original)],
        vec![stated(original)],
        vec![cargo(original), cargo(lock)],
        vec![stated(original), stated(original)],
        vec![cargo(original), stated(original), cargo(lock)],
    ] {
        let mut f = original.clone();
        f.evidence = citations;
        assert!(rebuild(retained.clone(), vec![f]).is_err());
    }
    for id in [original.id.clone(), other.id.clone()] {
        let mut f = lock.clone();
        f.id = id;
        assert!(rebuild(r.evidence.clone(), vec![f]).is_err());
    }
    let mut f = original.clone();
    f.id.subject = other.id.subject.clone();
    assert!(rebuild(r.evidence.clone(), vec![f]).is_err());
    assert!(rebuild(vec![cargo(original)], vec![original.clone()]).is_err());
}

#[test]
fn report_constructor_rejects_promoted_support_and_other_intent() {
    let input = PlanInput::generate(&discovery(), 1).unwrap();
    let c = check("real");
    let mut extra = c.edit.clone();
    extra.path = "src/extra.rs".into();
    let evaluate = |edits: &[StatedEdit]| {
        let intent = input.bind_intent(edits).unwrap();
        let bound = input
            .capture_cargo(
                &intent,
                Err(git::Error::Unavailable),
                ROOT,
                std::slice::from_ref(&c),
            )
            .unwrap();
        evaluate_cargo(&input, &intent, &bound).unwrap()
    };
    let r = evaluate(std::slice::from_ref(&c.edit));
    let other = evaluate(&[c.edit.clone(), extra]);
    for (original, different) in r.findings.iter().zip(&other.findings) {
        let rejected = |f| {
            IntelligenceReport::new(
                Layer::Plan,
                r.subject.clone(),
                r.evidence.clone(),
                vec![f],
                vec![],
                vec![],
            )
            .is_err()
        };
        assert_eq!(original.support, ClaimSupport::Insufficient);
        let mut f = original.clone();
        f.support = ClaimSupport::DirectObservation;
        assert!(rejected(f));
        let mut f = original.clone();
        f.id = different.id.clone();
        assert!(rejected(f));
    }
}

#[test]
fn cargo_citations_require_the_same_acceptance_even_for_identical_edits() {
    let snapshot = || Snapshot::cargo_fixture(&[(ROOT, Some(APP)), ("Cargo.lock", Some(LOCK))]);
    let s = snapshot();
    let input = PlanInput::generate(&report_for(&s), 1).unwrap();
    let c = check("real");
    let accept = |edits: &[StatedEdit], s| {
        let intent = input.bind_intent(edits).unwrap();
        let bound = input
            .capture_cargo(&intent, Ok(s), ROOT, std::slice::from_ref(&c))
            .unwrap();
        evaluate_cargo(&input, &intent, &bound).unwrap()
    };
    let a = accept(std::slice::from_ref(&c.edit), s);
    let identical = accept(std::slice::from_ref(&c.edit), snapshot());
    assert_eq!(a, identical);
    let mut extra = c.edit.clone();
    extra.path = "src/extra.rs".into();
    let overlapping = accept(&[c.edit.clone(), extra], snapshot());
    let is_edit =
        |id: &EvidenceId| matches!(id.record().observation(), Observation::CargoStatedEdit(_));
    let rebuild = |evidence, findings| {
        IntelligenceReport::new(
            Layer::Plan,
            a.subject.clone(),
            evidence,
            findings,
            vec![],
            a.limitations.clone(),
        )
    };
    assert_eq!(rebuild(a.evidence.clone(), a.findings.clone()).unwrap(), a);
    for b in [&identical, &overlapping] {
        let foreign = b.evidence.iter().find(|id| is_edit(id)).unwrap();
        let mut retained = a.evidence.clone();
        *retained.iter_mut().find(|id| is_edit(id)).unwrap() = foreign.clone();
        assert_eq!(retained, a.evidence);
        for original in &a.findings {
            let mut swapped = original.clone();
            *swapped.evidence.iter_mut().find(|id| is_edit(id)).unwrap() = foreign.clone();
            // Structural membership, the question and every finding field still match.
            assert_eq!(&swapped, original);
            assert_eq!(original.support, ClaimSupport::DirectObservation);
            assert!(rebuild(retained.clone(), vec![original.clone()]).is_err());
            assert!(rebuild(a.evidence.clone(), vec![swapped.clone()]).is_err());
            assert!(rebuild(retained.clone(), vec![swapped]).is_err());
        }
    }
    // The retained observation must also belong to the cited acceptance.
    let mut retained = identical.evidence.clone();
    *retained.iter_mut().find(|id| is_edit(id)).unwrap() =
        a.evidence.iter().find(|id| is_edit(id)).unwrap().clone();
    assert!(rebuild(retained, a.findings.clone()).is_err());
}

#[test]
fn generic_stated_edits_remain_valid_but_cannot_replace_a_cargo_citation() {
    let input = PlanInput::generate(&discovery(), 1).unwrap();
    let c = check("real");
    let intent = input.bind_intent(std::slice::from_ref(&c.edit)).unwrap();
    let generic = intent::evaluate_intent(&input, &intent).unwrap();
    let edit = EvidenceRecord::identify(
        &input.binding.subject,
        Observation::StatedEdit {
            plan_sha256: input.binding.digest,
            edit: c.edit.clone(),
        },
    )
    .unwrap();
    assert!(generic.evidence.contains(&edit));
    let rebuild = |evidence, findings| {
        IntelligenceReport::new(
            Layer::Plan,
            input.binding.subject.clone(),
            evidence,
            findings,
            generic.recommendations.clone(),
            generic.limitations.clone(),
        )
    };
    assert_eq!(
        rebuild(generic.evidence.clone(), generic.findings.clone()).unwrap(),
        generic
    );
    let bound = input
        .capture_cargo(&intent, Err(git::Error::Unavailable), ROOT, &[c])
        .unwrap();
    let mut r = evaluate_cargo(&input, &intent, &bound).unwrap();
    for id in r
        .evidence
        .iter_mut()
        .chain(r.findings.iter_mut().flat_map(|f| &mut f.evidence))
    {
        if matches!(id.record().observation(), Observation::CargoStatedEdit(_)) {
            *id = edit.clone();
        }
    }
    assert_eq!(
        IntelligenceReport::new(
            Layer::Plan,
            r.subject,
            r.evidence,
            r.findings,
            vec![],
            r.limitations
        ),
        Err("expected a Cargo observation and a stated edit")
    );
}

#[test]
fn exact_input_intent_and_artifact_only() {
    let s = Snapshot::cargo_fixture(&[(ROOT, Some(APP))]);
    let mut d = report_for(&s);
    let original = PlanInput::generate(&d, 1).unwrap();
    let prior = evaluate(&original).unwrap();
    let bytes = encode_plan(&original.plan).unwrap();
    let c = check("other");
    let edits = [c.edit.clone()];
    let intent = original.bind_intent(&edits).unwrap();
    let unavailable = || Err(git::Error::Unavailable);
    let checks = std::slice::from_ref(&c);
    let bound = original
        .capture_cargo(&intent, Ok(s), ROOT, checks)
        .unwrap();
    let report = evaluate_cargo(&original, &intent, &bound).unwrap();
    let independent = original.bind_intent(&edits).unwrap();
    assert!(evaluate_cargo(&original, &independent, &bound).is_err());
    let mut changed = c.clone();
    changed.edit.description = Some("another change".into());
    let other = original.bind_intent(&[changed.edit.clone()]).unwrap();
    assert!(evaluate_cargo(&original, &other, &bound).is_err());
    assert!(
        original
            .capture_cargo(&intent, unavailable(), ROOT, &[changed])
            .is_err()
    );
    let reject = |input: &PlanInput| {
        let own = input.bind_intent(&edits).unwrap();
        assert!(evaluate_cargo(input, &own, &bound).is_err());
        assert!(evaluate_cargo(input, &intent, &bound).is_err());
        assert!(
            input
                .capture_cargo(&intent, unavailable(), ROOT, checks)
                .is_err()
        );
    };
    let equal = PlanInput::generate(&d, 1).unwrap();
    assert_eq!(equal.binding, original.binding);
    reject(&equal);
    let reconstructed = PlanInput::from_stored(&bytes, Some(original.original_binding())).unwrap();
    reject(&reconstructed);
    assert!(
        reconstructed
            .capture_cargo(
                &reconstructed.bind_intent(&edits).unwrap(),
                unavailable(),
                ROOT,
                checks
            )
            .is_err()
    );
    d.github_repository.commit = "f".repeat(40);
    let revised = PlanInput::generate(&d, 1).unwrap();
    reject(&revised);
    assert!(
        revised
            .capture_cargo(
                &revised.bind_intent(&edits).unwrap(),
                Ok(Snapshot::cargo_fixture(&[(ROOT, Some(APP))])),
                ROOT,
                checks
            )
            .is_err()
    );
    d.github_repository.commit = original.binding.subject.revision.clone();
    let mut foreign = discovery();
    foreign.github_repository = d.github_repository.clone();
    foreign.github_repository.url = "https://github.com/another/repo".into();
    foreign.github_repository.owner = "another".into();
    foreign.opportunities[0].issue.url = "https://github.com/another/repo/issues/1".into();
    let foreign = PlanInput::generate(&foreign, 1).unwrap();
    let snapshot = Snapshot::cargo_fixture(&[(ROOT, Some(APP))]);
    assert_eq!(
        snapshot.repository().commit,
        foreign.binding.subject.revision
    );
    assert!(
        foreign
            .capture_cargo(
                &foreign.bind_intent(&edits).unwrap(),
                Ok(snapshot),
                ROOT,
                checks
            )
            .is_err()
    );
    d.opportunities[0].issue.body.push_str("new issue body");
    let different = PlanInput::generate(&d, 1).unwrap();
    reject(&different);
    let id = report
        .evidence()
        .iter()
        .find(|id| matches!(id.record().observation(), Observation::CargoReview(_)))
        .unwrap();
    assert!(
        EvidenceRecord::identify(
            &different.binding.subject,
            id.record().observation().clone()
        )
        .is_err()
    );
    let mut altered = original.plan.clone();
    altered.steps.push("Extra step".into());
    let artifact = PlanInput::from_generated(
        &report_for(&Snapshot::cargo_fixture(&[(ROOT, Some(APP))])),
        altered,
    )
    .unwrap();
    assert_ne!(artifact.binding.digest, original.binding.digest);
    reject(&artifact);
    assert_eq!(evaluate(&original).unwrap(), prior);
    assert_eq!(encode_plan(&original.plan).unwrap(), bytes);
    let mut legacy = original.plan.clone();
    legacy.change_justification_format = None;
    legacy.change_justifications_truncation_reasons = None;
    let old = stored(&legacy, &original.binding.subject);
    assert!(
        evaluate(&old)
            .unwrap()
            .limitations()
            .contains(&Uncertainty::LegacyMetadataUnavailable)
    );
    assert!(
        old.capture_cargo(
            &old.bind_intent(&edits).unwrap(),
            unavailable(),
            ROOT,
            checks
        )
        .is_err()
    );
}

#[test]
fn declaration_and_lock_preserve_distinct_verified_facts() {
    let root = "[workspace]\nmembers=['child']\n[workspace.dependencies]\nrenamed={package='real',version='2',default-features=false,features=['a']}";
    let child = format!(
        "{APP}[target.'cfg(unix)'.build-dependencies]\nrenamed={{workspace=true,optional=true,features=['b']}}"
    );
    let files = [
        (ROOT, Some(root)),
        ("child/Cargo.toml", Some(child.as_str())),
        ("Cargo.lock", Some(LOCK)),
    ];
    let s = Snapshot::cargo_fixture(&files);
    let proof: Vec<_> = s.files().iter().map(FileProof::from).collect();
    let checks = [check("renamed"), check("other"), check("unknown")];
    let r = review(s, "child/Cargo.toml", &checks);
    assert!(r.recommendations().is_empty());
    let scope = &observation(&r.findings()[0]).question().scope;
    assert_eq!(scope.files, proof);
    assert!(scope.snapshot_verified);
    assert_eq!(scope.lock_version, Some(4));
    assert_eq!(scope.package, Some(("app".into(), Some("1.0.0".into()))));
    let Fact::Manifest(Ok(ManifestFact::Declarations(rows))) =
        fact(&r, Claim::CargoDeclaration, "renamed")
    else {
        panic!()
    };
    let d = &rows[0];
    assert_eq!(
        (d.alias.as_str(), d.package.as_str(), d.version.as_deref()),
        ("renamed", "real", Some("2"))
    );
    assert_eq!(d.source, Source::Registry(None));
    assert_eq!(
        d.kind,
        crate::analysis::import_resolution::CargoDependencyKind::Build
    );
    assert_eq!(d.target.as_deref(), Some("cfg(unix)"));
    assert_eq!(d.features, BTreeSet::from(["a".into(), "b".into()]));
    assert!(d.inherited && d.optional && !d.default_features);
    assert!(
        matches!(fact(&r,Claim::CargoLockfile,"renamed"),Fact::Lockfile(Ok(LockFact::DirectReference(p))) if p.name=="real" && p.version=="2.1.0" && p.source.as_deref()==Some("registry+https://example.org"))
    );
    assert!(matches!(
        fact(&r, Claim::CargoLockfile, "other"),
        Fact::Lockfile(Ok(LockFact::PackageOnly(_)))
    ));
    assert!(matches!(
        fact(&r, Claim::CargoLockfile, "unknown"),
        Fact::Lockfile(Ok(LockFact::NoRecord(_)))
    ));
    assert_eq!(
        fact(&r, Claim::CargoDeclaration, "unknown"),
        &Fact::Manifest(Ok(ManifestFact::NoMatchingDeclaration))
    );
    let mut files = files;
    files.reverse();
    let mut checks = checks;
    checks.reverse();
    assert_eq!(
        r,
        review(Snapshot::cargo_fixture(&files), "child/Cargo.toml", &checks)
    );
}

#[test]
fn incomplete_or_unsupported_scope_never_claims_absence() {
    for (s, path, issue) in [
        (
            Snapshot::cargo_fixture(&[(ROOT, None), ("Cargo.lock", Some(LOCK))]),
            ROOT,
            Issue::Missing,
        ),
        (
            Snapshot::cargo_fixture(&[("child/Cargo.toml", Some(APP))]),
            "child/Cargo.toml",
            Issue::NotCaptured,
        ),
        (
            Snapshot::cargo_fixture(&[(ROOT, Some("[package"))]),
            ROOT,
            Issue::Malformed,
        ),
        (
            Snapshot::cargo_fixture(&[(ROOT, Some("[workspace]\nmembers=['*']"))]),
            ROOT,
            Issue::Unsupported,
        ),
        (
            Snapshot::cargo_fixture(&[(ROOT, Some("[workspace]"))]),
            ROOT,
            Issue::Ambiguous,
        ),
        (
            Snapshot::cargo_fixture(&[(ROOT, Some(&" ".repeat(256 * 1024 + 1)))]),
            ROOT,
            Issue::Limit,
        ),
    ] {
        let r = review(s, path, &[check("dep")]);
        assert_eq!(
            fact(&r, Claim::CargoDeclaration, "dep"),
            &Fact::Manifest(Err(issue))
        );
        assert!(
            r.findings()
                .iter()
                .all(|f| f.support == ClaimSupport::Insufficient)
        );
    }
}

#[test]
fn unavailable_lock_never_invalidates_manifest() {
    let doc = format!("{APP}[dependencies]\nreal='2'");
    for (content, issue) in [
        (None, Issue::Missing),
        (Some("invalid"), Issue::Malformed),
        (Some("version=2"), Issue::Unsupported),
    ] {
        let r = review(
            Snapshot::cargo_fixture(&[(ROOT, Some(&doc)), ("Cargo.lock", content)]),
            ROOT,
            &[check("real"), check("absent")],
        );
        assert!(matches!(
            fact(&r, Claim::CargoDeclaration, "real"),
            Fact::Manifest(Ok(ManifestFact::Declarations(_)))
        ));
        assert_eq!(
            fact(&r, Claim::CargoDeclaration, "absent"),
            &Fact::Manifest(Ok(ManifestFact::NoMatchingDeclaration))
        );
        assert_eq!(
            fact(&r, Claim::CargoLockfile, "real"),
            &Fact::Lockfile(Err(issue))
        );
    }
    let aliases = format!(
        "{APP}[dependencies]\nother={{package='real',version='2'}}\nsecond={{package='other',version='1'}}"
    );
    let r = review(
        Snapshot::cargo_fixture(&[(ROOT, Some(&aliases)), ("Cargo.lock", Some(LOCK))]),
        ROOT,
        &[check("other")],
    );
    assert_eq!(
        fact(&r, Claim::CargoLockfile, "other"),
        &Fact::Lockfile(Err(Issue::Ambiguous))
    );
}

#[test]
fn check_finding_and_citation_capacity_and_unavailable_capture() {
    let input = PlanInput::generate(&discovery(), 1).unwrap();
    let checks: Vec<_> = (0..=CHECKS)
        .map(|i| {
            let mut c = check("real");
            c.edit.path = format!("src/f{i}.rs");
            c
        })
        .collect();
    let edits: Vec<_> = checks.iter().map(|c| c.edit.clone()).collect();
    let intent = input.bind_intent(&edits).unwrap();
    let capture = |checks: &[CargoCheck]| {
        input.capture_cargo(&intent, Err(git::Error::Unavailable), ROOT, checks)
    };
    let bound = capture(&checks[..CHECKS]).unwrap();
    let r = evaluate_cargo(&input, &intent, &bound).unwrap();
    assert_eq!(r.findings().len(), MAX_FINDINGS);
    assert_eq!(r.evidence().len(), 3 * CHECKS);
    assert!(r.findings().iter().all(|f| f.evidence.len() == 2
        && f.support == ClaimSupport::Insufficient
        && !observation(f).question().scope.snapshot_verified));
    assert!(capture(&checks).is_err());
    assert!(capture(&[]).is_err());
    assert!(capture(&[check("x")]).is_err());
    assert!(capture(&[checks[0].clone(), checks[0].clone()]).is_err());
    for bad in [
        git::Error::Integrity,
        git::Error::Untrusted,
        git::Error::ReapFailed,
        git::Error::Cancelled,
    ] {
        assert!(
            input
                .capture_cargo(&intent, Err(bad), ROOT, &checks[..1])
                .is_err()
        );
    }
    assert!(
        input
            .capture_cargo(
                &intent,
                Err(git::Error::Unavailable),
                "../Cargo.toml",
                &checks[..1]
            )
            .is_err()
    );
    let mut c = checks[0].clone();
    c.dependency = "a".repeat(MAX_FIELD_BYTES);
    assert!(capture(&[c.clone()]).is_ok());
    c.dependency.push('a');
    assert!(capture(&[c]).is_err());
}

#[test]
fn exact_and_exhausted_fact_and_payload_limits() {
    for n in [MATCHES, MATCHES + 1] {
        let mut doc = APP.to_owned();
        for i in 0..n {
            doc.push_str(&format!("[target.t{i}.dependencies]\nx='1'\n"));
        }
        let s = Snapshot::cargo_fixture(&[(ROOT, Some(&doc))]);
        let r = review(s, ROOT, &[check("x")]);
        let f = fact(&r, Claim::CargoDeclaration, "x");
        if n == MATCHES {
            let Fact::Manifest(Ok(ManifestFact::Declarations(rows))) = f else {
                panic!()
            };
            assert_eq!(rows.len(), MATCHES);
            let refs: Vec<_> = rows.iter().collect();
            let cost = rows.iter().map(declaration_bytes).sum::<usize>();
            let mut left = cost;
            assert!(project(&refs, &mut left).is_ok());
            assert_eq!(left, 0);
            assert_eq!(project(&refs, &mut (cost - 1)), Err(Issue::Limit));
        } else {
            assert_eq!(f, &Fact::Manifest(Err(Issue::Limit)));
            assert!(
                r.limitations()
                    .contains(&Uncertainty::ReportOutputTruncated)
            );
        }
    }
}

#[test]
fn declarations_have_priority_at_the_exact_context_boundary() {
    let s = Snapshot::cargo_fixture(&[(ROOT, Some(APP))]);
    let input = PlanInput::generate(&report_for(&s), 1).unwrap();
    let mut checks: Vec<_> = (0..CHECKS)
        .map(|i| {
            let mut c = check("real");
            c.edit.path = format!("src/f{i:02}.rs");
            c
        })
        .collect();
    let ordered: Vec<_> = checks
        .iter()
        .map(|c| (&c.edit, c.dependency.as_str()))
        .collect();
    let available = projection_budget(&input.binding.subject, ROOT, &ordered).unwrap();
    // Align the remaining payload to 32 identical declaration projections.
    checks[0]
        .edit
        .path
        .push_str(&"x".repeat(available % CHECKS));
    let chars = available / CHECKS
        - size_of::<Declaration>()
        - ("realreal2".len() + 16 * size_of::<String>());
    let features: Vec<_> = (0..16)
        .map(|i| {
            let len = chars / 16 + usize::from(i < chars % 16);
            format!("{i:02}{}", "x".repeat(len - 2))
        })
        .collect();
    let doc = format!("{APP}[dependencies]\nreal={{version='2',features={features:?}}}");
    for extra in 0..=1 {
        let r = review(
            Snapshot::cargo_fixture(&[(ROOT, Some(&doc)), ("Cargo.lock", Some(LOCK))]),
            ROOT,
            &checks,
        );
        let count = |fact: &Fact| {
            r.findings()
                .iter()
                .filter(|f| observation(f).fact() == fact)
                .count()
        };
        assert_eq!(count(&Fact::Manifest(Err(Issue::Limit))), extra);
        assert_eq!(
            r.findings()
                .iter()
                .filter(|f| matches!(
                    observation(f).fact(),
                    Fact::Manifest(Ok(ManifestFact::Declarations(_)))
                ))
                .count(),
            CHECKS - extra
        );
        if extra == 0 {
            assert_eq!(count(&Fact::Lockfile(Err(Issue::Limit))), CHECKS);
        }
        checks[0].edit.path.push('x');
    }
}
