use super::*;
use crate::intelligence::plan::tests::discovery;
use AssemblyError::*;
use Role::*;

fn generated(report: &DiscoveryReport) -> PlanInput {
    PlanInput::generate_with_assessments(report, report.opportunities[0].issue.number, true)
        .unwrap()
}

fn pair(input: &PlanInput) -> &Assessments {
    assemble([(Opportunity, input), (BasePlan, input)]).unwrap()
}

fn available(source: &Assessment) -> &IntelligenceReport {
    let Assessment::Available(report) = source else {
        panic!("expected a producer report, got {source:?}");
    };
    report
}

#[test]
fn plan_display_borrows_one_generation_and_preserves_bytes_and_coverage() {
    let mut d = discovery();
    let mut other = d.opportunities[0].clone();
    other.issue.labels.push("resolved".into());
    d.opportunities.push(other);
    d.opportunities[0].issue.labels.push("duplicate".into());
    let original = plan_discovered_issue(&d, 1).unwrap();
    let expected = encode_plan(&original).unwrap();
    let coverage = build_evidence_coverage(&d.analysis.structural_index());
    let review = PlanReview::generate(&d, 1).unwrap();
    let independent = generated(&d);
    assert!(PlanReview::generate(&d, 404).is_err());
    drop(d);
    let input = review.input.as_ref().unwrap();
    assert!(std::ptr::eq(review.plan(), input.generated_plan().unwrap()));
    assert_eq!(encode_plan(review.plan()).unwrap(), expected);
    assert_eq!(review.coverage(), &coverage);
    assert_eq!(input.binding, independent.binding);
    let stored = PlanInput::from_stored(&expected, Some(&input.binding)).unwrap();
    for foreign in [&independent, &stored] {
        assert_eq!(
            assemble([(Opportunity, foreign), (BasePlan, input)]),
            Err(IncompatibleContributionContext)
        );
    }
    review
        .with_advisory(|view| {
            assert!(std::ptr::eq(
                available(view.source(BasePlan)),
                review.base().unwrap()
            ));
            let source = available(view.source(Opportunity));
            let (check, citations) = view.primary().unwrap();
            assert_eq!(check.action, ReviewAction::VerifyCanonicalIssue);
            assert!(
                source
                    .recommendations()
                    .iter()
                    .any(|r| std::ptr::eq(r, check))
            );
            assert_eq!(citations.len(), 1);
            let c = &citations[0];
            assert_eq!(c.role, advisory::Source::Pair(Opportunity));
            assert_eq!(c.finding.id.subject, "duplicate");
            assert!(std::ptr::eq(&source.findings()[c.ordinal - 1], c.finding));
        })
        .unwrap();
}

#[test]
fn prepare_borrows_the_original_assessments_then_releases_the_same_plan() {
    let d = discovery();
    let review = PlanReview::generate(&d, 1).unwrap();
    let bytes = encode_plan(review.plan()).unwrap();
    let original = pair(review.input.as_ref().unwrap());
    review
        .with_prepare_advisory(|view| {
            assert!(view.is_prepare());
            assert!(std::ptr::eq(
                view.source(Opportunity),
                &original.opportunity
            ));
            assert!(std::ptr::eq(view.source(BasePlan), &original.base_plan));
        })
        .unwrap();
    assert_eq!(encode_plan(&review.into_plan()).unwrap(), bytes);
}

#[test]
fn failed_join_leaves_original_plan_and_base_detail_available() {
    let mut d = discovery();
    let mut review = PlanReview::generate(&d, 1).unwrap();
    let bytes = encode_plan(review.plan()).unwrap();
    let base = std::ptr::from_ref(review.base().unwrap());
    d.opportunities[0].issue.body.push('!');
    let mut changed = generated(&d);
    // Inject an actual report from another snapshot at the internal test boundary.
    let input = review.input.as_mut().unwrap();
    std::mem::swap(
        &mut input.assessments.as_mut().unwrap().opportunity,
        &mut changed.assessments.as_mut().unwrap().opportunity,
    );
    assert!(review.with_advisory(|_| ()).is_none());
    assert_eq!(encode_plan(review.plan()).unwrap(), bytes);
    assert!(std::ptr::eq(base, review.base().unwrap()));
}

#[test]
fn selected_member_and_both_original_reports_survive_transfer_and_reordering() {
    let mut d = discovery();
    let mut other = d.opportunities[0].clone();
    other.issue.labels.push("resolved".into());
    d.opportunities.push(other);
    d.opportunities[0].issue.labels.push("duplicate".into());
    d.opportunities[0].structural_evidence_truncated = true;
    let expected = opportunity::evaluate(
        &d.github_repository,
        &d.opportunities[0],
        &d.analysis.repository.inventory,
        &build_evidence_coverage(&d.analysis.structural_index()),
    )
    .unwrap();
    let input = generated(&d);
    let base = evaluate(&input).unwrap();
    assert!(PlanInput::generate_with_assessments(&d, 404, true).is_err());
    drop(d);
    let moved = Box::new(input);
    let sources = pair(&moved);
    let reversed = assemble([(BasePlan, &moved), (Opportunity, &moved)]).unwrap();
    assert!(std::ptr::eq(sources, reversed));
    assert_eq!(available(&sources.opportunity), &expected);
    assert_eq!(available(&sources.base_plan), &base);
    assert!(expected.limitations().contains(&Uncertainty::Evidence(
        EvidenceUncertainty::EvidenceTruncated
    )));
    assert!(
        base.limitations()
            .contains(&Uncertainty::DiscoveryEvidenceTruncated)
    );
    assert!(
        expected
            .findings()
            .iter()
            .any(|f| f.id.subject == "duplicate")
    );
    assert!(
        !expected
            .findings()
            .iter()
            .any(|f| f.id.subject == "resolved")
    );
}

#[test]
fn independent_snapshots_and_equal_generations_never_join() {
    let original = generated(&discovery());
    let reject = |other: &PlanInput| {
        assert_eq!(
            assemble([(Opportunity, &original), (BasePlan, other)]),
            Err(IncompatibleContributionContext)
        );
        assert_eq!(
            assemble([(Opportunity, other), (BasePlan, &original)]),
            Err(IncompatibleContributionContext)
        );
    };
    let repeated = generated(&discovery());
    assert_eq!(original.binding, repeated.binding);
    assert_eq!(pair(&original), pair(&repeated));
    reject(&repeated);
    let mut d = discovery();
    d.opportunities[0].issue.labels.push("resolved".into());
    let relabeled = generated(&d);
    assert_eq!(original.binding.subject, relabeled.binding.subject);
    assert_ne!(pair(&original).opportunity, pair(&relabeled).opportunity);
    reject(&relabeled);

    let edits: [fn(&mut DiscoveryReport); 6] = [
        |d| d.github_repository.url.push_str("-other"),
        |d| d.github_repository.commit = "b".repeat(40),
        |d| d.opportunities[0].issue.number += 1,
        |d| d.opportunities[0].issue.title.push('!'),
        |d| d.opportunities[0].issue.body.push('!'),
        |d| d.opportunities[0].issue.updated_at = "2026-02-03T00:00:00Z".into(),
    ];
    for edit in edits {
        let mut d = discovery();
        edit(&mut d);
        let changed = generated(&d);
        assert_ne!(original.binding.subject, changed.binding.subject);
        available(&pair(&changed).opportunity);
        available(&pair(&changed).base_plan);
        reject(&changed);
    }
}

#[test]
fn assembly_rechecks_layer_and_subject_even_with_one_owner() {
    let mut input = generated(&discovery());
    let mut d = discovery();
    d.opportunities[0].issue.body.push('!');
    let mut changed = generated(&d);
    let reject = |input: &PlanInput| {
        assert_eq!(
            assemble([(Opportunity, input), (BasePlan, input)]),
            Err(IncompatibleContributionContext)
        );
    };
    // Fault injection using complete producer outputs, never rebuilt reports.
    let pair = input.assessments.as_mut().unwrap();
    std::mem::swap(&mut pair.opportunity, &mut pair.base_plan);
    reject(&input);
    let pair = input.assessments.as_mut().unwrap();
    std::mem::swap(&mut pair.opportunity, &mut pair.base_plan);
    std::mem::swap(
        &mut pair.opportunity,
        &mut changed.assessments.as_mut().unwrap().opportunity,
    );
    reject(&input);
    reject(&changed);
}

#[test]
fn standalone_inputs_and_duplicate_roles_are_rejected() {
    let d = discovery();
    let original = generated(&d);
    let stored = PlanInput::from_stored(
        &encode_plan(&original.plan).unwrap(),
        Some(&original.binding),
    )
    .unwrap();
    assert!(
        evaluate(&stored)
            .unwrap()
            .limitations()
            .contains(&Uncertainty::OriginalReviewContextUnavailable)
    );
    for input in [stored, PlanInput::generate(&d, 1).unwrap()] {
        assert_eq!(input.binding, original.binding);
        for other in [&input, &original] {
            assert_eq!(
                assemble([(Opportunity, other), (BasePlan, &input)]),
                Err(IncompatibleContributionContext)
            );
        }
    }
    for role in [Opportunity, BasePlan] {
        assert_eq!(
            assemble([(role, &original), (role, &original)]),
            Err(DuplicateRole(role))
        );
    }
}

#[test]
fn skipped_failed_and_empty_opportunity_keep_base_plan_available() {
    let mut d = discovery();
    let skipped = PlanInput::generate_with_assessments(&d, 1, false).unwrap();
    assert_eq!(pair(&skipped).opportunity, Assessment::NotRequested);
    let file = d
        .analysis
        .repository
        .inventory
        .files
        .iter_mut()
        .find(|f| f.path == "src/lib.rs")
        .unwrap();
    file.language = LanguageDetection::Ambiguous(vec![LanguageId::Rust; LanguageId::ALL.len() + 1]);
    let failed = generated(&d);
    assert_eq!(
        pair(&failed).opportunity,
        Assessment::Unavailable("too many inventory language candidates")
    );
    let mut d = discovery();
    d.opportunities[0].structural_evidence.clear();
    let empty = generated(&d);
    let report = available(&pair(&empty).opportunity);
    assert!(report.findings().is_empty());
    assert!(report.limitations().contains(&Uncertainty::Evidence(
        EvidenceUncertainty::NoSupportingEvidence
    )));
    for input in [&skipped, &failed, &empty] {
        assert_eq!(available(&pair(input).base_plan), &evaluate(input).unwrap());
    }
}

#[test]
fn qualified_ids_and_citations_stay_local() {
    let input = generated(&discovery());
    let sources = pair(&input);
    for role in [Opportunity, BasePlan] {
        let report = available(match role {
            Opportunity => &sources.opportunity,
            BasePlan => &sources.base_plan,
        });
        assert!(!report.recommendations().is_empty());
        for id in report.recommendations().iter().flat_map(|r| &r.findings) {
            let key = FindingRef { role, id };
            let (_, finding) = sources.findings().find(|(k, _)| *k == key).unwrap();
            assert!(report.findings().iter().any(|f| std::ptr::eq(f, finding)));
            assert!(
                finding
                    .evidence
                    .iter()
                    .all(|e| report.evidence().contains(e))
            );
            // The two current producers have disjoint claims. Exercise the same local key in both namespaces.
            let other = FindingRef {
                role: if role == Opportunity {
                    BasePlan
                } else {
                    Opportunity
                },
                id,
            };
            assert_ne!(key, other);
            assert!(!sources.findings().any(|(k, _)| k == other));
        }
    }
}
