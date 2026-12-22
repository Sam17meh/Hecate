//! Explicit questions about one selected package, never about dependency necessity.
use super::intent::{Acceptance, BoundChangeIntent, StatedEdit};
use super::*;
use crate::application::{verified_cargo as cargo, verified_git as git};
use cargo::{Declaration, Issue, Package, Source};

const CHECKS: usize = 32;
const MATCHES: usize = 5;
const CONTEXT: usize = 2 * 1024 * 1024;
const _: () =
    assert!(CHECKS * 2 <= MAX_FINDINGS && CHECKS * 3 <= MAX_EVIDENCE && MAX_REFERENCES >= 2);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct CargoCheck {
    pub edit: StatedEdit,
    pub dependency: String,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FileProof {
    pub path: String,
    pub trees: Vec<[u8; 20]>,
    // None means verified absence. No FileProof means no verified lookup.
    pub blob: Option<([u8; 20], [u8; 32])>,
}

impl From<&git::VerifiedFile> for FileProof {
    fn from(file: &git::VerifiedFile) -> Self {
        Self {
            path: file.path().into(),
            trees: file.trees().to_vec(),
            blob: file.blob().map(|(id, sha, _)| (*id, *sha)),
        }
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct CargoScope {
    acceptance: Acceptance,
    pub binding: OriginalPlanBinding,
    pub snapshot_verified: bool,
    pub intent_sha256: [u8; 32],
    pub manifest: String,
    pub package: Option<(String, Option<String>)>,
    pub files: Vec<FileProof>,
    pub lock_version: Option<i64>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Question {
    pub scope: Arc<CargoScope>,
    pub dependency: String,
    pub edit_id: String,
    id: String,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ManifestFact {
    Declarations(Vec<Declaration>),
    NoMatchingDeclaration,
}

// These are lockfile relationships by package name only. No alias, requirement,
// source, freshness or feature equivalence with a declaration is asserted.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LockFact {
    DirectReference(Package),
    PackageOnly(Package),
    NoRecord(String),
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Fact {
    Manifest(Result<ManifestFact, Issue>),
    LockfileNotChecked(Issue),
    Lockfile(Result<LockFact, Issue>),
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CargoStatedEdit {
    acceptance: Acceptance,
    binding: OriginalPlanBinding,
    edit: StatedEdit,
}

impl CargoStatedEdit {
    pub(in crate::intelligence) fn same_acceptance(&self, other: &Self) -> bool {
        self.acceptance.same_instance(&other.acceptance)
    }

    pub(in crate::intelligence) fn subject(&self) -> &ContributionSubject {
        &self.binding.subject
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CargoObservation {
    question: Arc<Question>,
    fact: Fact,
}

impl CargoObservation {
    pub(in crate::intelligence) fn same_acceptance(&self, other: &Self) -> bool {
        self.question
            .scope
            .acceptance
            .same_instance(&other.question.scope.acceptance)
    }

    pub(crate) fn subject(&self) -> &ContributionSubject {
        &self.question.scope.binding.subject
    }
    pub(crate) fn question(&self) -> &Question {
        &self.question
    }
    pub(crate) fn fact(&self) -> &Fact {
        &self.fact
    }

    fn assessment(&self) -> (Claim, ClaimSupport, Option<Issue>) {
        let (claim, issue) = match &self.fact {
            Fact::Manifest(r) => (Claim::CargoDeclaration, r.as_ref().err()),
            Fact::LockfileNotChecked(issue) => (Claim::CargoLockfile, Some(issue)),
            Fact::Lockfile(r) => (Claim::CargoLockfile, r.as_ref().err()),
        };
        let support = if issue.is_some() {
            ClaimSupport::Insufficient
        } else {
            ClaimSupport::DirectObservation
        };
        (claim, support, issue.copied())
    }
}

pub(in crate::intelligence) fn validate_finding(
    layer: Layer,
    finding: &ContributionFinding,
) -> Result<(), &'static str> {
    let [a, b] = finding.evidence.as_slice() else {
        return Err("expected two Cargo citations");
    };
    let (review, stated) = match (a.record().observation(), b.record().observation()) {
        (Observation::CargoReview(r), Observation::CargoStatedEdit(s))
        | (Observation::CargoStatedEdit(s), Observation::CargoReview(r)) => (r, s),
        _ => return Err("expected a Cargo observation and a stated edit"),
    };
    let question = review.question();
    let binding = &question.scope.binding;
    let (claim, support, _) = review.assessment();
    if layer != Layer::Plan
        || finding.id.claim != claim
        || finding.id.subject != question.id
        || finding.support != support
        || finding.impact != Impact::Unassessed
        || stated.binding != *binding
        || !stated.acceptance.same_instance(&question.scope.acceptance)
        || stated.edit.identity(binding) != question.edit_id
    {
        return Err("Cargo finding does not match its cited question and edit");
    }
    Ok(())
}

pub(crate) struct BoundCargoChecks<'a, 'b> {
    origin: &'a PlanInput,
    intent: &'b BoundChangeIntent<'a>,
    rows: Vec<(&'b StatedEdit, [Arc<CargoObservation>; 2])>,
}

impl BoundCargoChecks<'_, '_> {
    pub(super) fn accepts(&self, intent: &BoundChangeIntent<'_>) -> bool {
        std::ptr::eq(self.intent, intent)
    }
}

fn declaration_bytes(d: &Declaration) -> usize {
    let source = match &d.source {
        Source::Registry(r) => r.as_ref().map_or(0, String::len),
        Source::Git { url, selector } => {
            url.len() + selector.as_ref().map_or(0, |(k, v)| k.len() + v.len())
        }
        Source::Path(p) => p.len(),
    };
    size_of::<Declaration>()
        + d.alias.len()
        + d.package.len()
        + source
        + d.version.as_ref().map_or(0, String::len)
        + d.target.as_ref().map_or(0, String::len)
        + d.features
            .iter()
            .map(|s| size_of::<String>() + s.len())
            .sum::<usize>()
}

fn project(rows: &[&Declaration], left: &mut usize) -> Result<ManifestFact, Issue> {
    if rows.len() > MATCHES {
        return Err(Issue::Limit);
    }
    let bytes = rows.iter().map(|d| declaration_bytes(d)).sum::<usize>();
    *left = left.checked_sub(bytes).ok_or(Issue::Limit)?;
    let mut records: Vec<_> = rows.iter().copied().cloned().collect();
    records.sort_unstable();
    Ok(ManifestFact::Declarations(records))
}

fn lock_fact(e: &cargo::Evidence<'_>, name: &str, left: &mut usize) -> Result<LockFact, Issue> {
    let lock = e.lock()?;
    let mut edges = lock.direct()?.filter(|p| p.name == name);
    let (record, direct) = if let Some(p) = edges.next() {
        if edges.next().is_some() {
            return Err(Issue::Ambiguous);
        }
        (p, true)
    } else {
        let mut packages = lock.packages.iter().filter(|p| p.name == name);
        let Some(p) = packages.next() else {
            *left = left.checked_sub(name.len()).ok_or(Issue::Limit)?;
            return Ok(LockFact::NoRecord(name.into()));
        };
        if packages.next().is_some() {
            return Err(Issue::Ambiguous);
        }
        (p, false)
    };
    *left = left
        .checked_sub(
            record.name.len()
                + record.version.len()
                + record.source.as_ref().map_or(0, String::len),
        )
        .ok_or(Issue::Limit)?;
    Ok(if direct {
        LockFact::DirectReference(record.clone())
    } else {
        LockFact::PackageOnly(record.clone())
    })
}

fn manifest_fact(
    e: &cargo::Evidence<'_>,
    name: &str,
    left: &mut usize,
) -> Result<ManifestFact, Issue> {
    match e.lookup(name)? {
        cargo::Lookup::NoMatchingDeclaration => Ok(ManifestFact::NoMatchingDeclaration),
        cargo::Lookup::Declared(rows) => project(&rows, left),
    }
}

fn lock_name<'a>(manifest: &'a ManifestFact, query: &'a str) -> Result<&'a str, Issue> {
    let ManifestFact::Declarations(rows) = manifest else {
        return Ok(query);
    };
    let package = &rows[0].package;
    if rows.iter().any(|d| d.package != *package) {
        return Err(Issue::Ambiguous);
    }
    Ok(package)
}

fn projection_budget(
    subject: &ContributionSubject,
    manifest: &str,
    ordered: &[(&StatedEdit, &str)],
) -> Result<usize, &'static str> {
    // Reserve three proofs (package, workspace, lock) even when a file is missing.
    // Lock availability must never change the declaration allowance.
    let subject_bytes =
        subject.repository.len() + subject.updated_at.len() + subject.revision.len();
    let fixed = size_of::<CargoScope>()
        + subject_bytes
        + manifest.len()
        + 3 * (size_of::<FileProof>() + MAX_FIELD_BYTES + 32 * 20)
        + 2 * MAX_FIELD_BYTES;
    let mut left = CONTEXT.checked_sub(fixed).ok_or("Cargo provenance limit")?;
    for (edit, name) in ordered {
        let bytes = size_of::<Question>()
            + 128
            + name.len()
            + 2 * size_of::<CargoObservation>()
            + size_of::<CargoStatedEdit>()
            + subject_bytes
            + 3 * (size_of::<EvidenceRecord>() + subject_bytes)
            + edit.path.len()
            + edit.description.as_ref().map_or(0, String::len);
        left = left
            .checked_sub(bytes)
            .ok_or("Cargo question context limit")?;
    }
    Ok(left)
}

impl PlanInput {
    // Consume the single-revision capture. Only sealed observations cross into evaluation.
    pub(crate) fn capture_cargo<'a, 'b>(
        &'a self,
        intent: &'b BoundChangeIntent<'a>,
        snapshot: Result<git::Snapshot, git::Error>,
        manifest: &str,
        checks: &[CargoCheck],
    ) -> Result<BoundCargoChecks<'a, 'b>, &'static str> {
        if !std::ptr::eq(self, intent.origin()) || self.review.is_none() {
            return Err("Cargo review requires the originating generated input and intent");
        }
        input_limitations(self)?;
        let binding = &self.binding;
        if <[u8; 32]>::from(Sha256::digest(
            encode_plan(&self.plan).map_err(|_| "invalid plan artifact")?,
        )) != binding.digest
        {
            return Err("Cargo review artifact mismatch");
        }
        check_field(manifest)?;
        if !matches!(manifest.rsplit('/').next(), Some("Cargo.toml"))
            || manifest.contains('\\')
            || crate::agent::repository_tools::safe_relative_path(manifest).is_err()
        {
            return Err("invalid Cargo manifest path");
        }
        if checks.is_empty() || checks.len() > CHECKS {
            return Err("expected 1 to 32 Cargo checks");
        }
        let mut ordered = Vec::new();
        for check in checks {
            check_field(&check.dependency)?;
            let index = intent
                .edits()
                .binary_search(&check.edit)
                .map_err(|_| "Cargo check must cite an accepted edit")?;
            ordered.push((&intent.edits()[index], check.dependency.as_str()));
        }
        canonicalize(&mut ordered, CHECKS)?;
        let subject = &binding.subject;
        let parsed = match &snapshot {
            Ok(s) => {
                if s.repository().url != subject.repository
                    || s.repository().commit != subject.revision
                {
                    return Err("Cargo snapshot repository or revision mismatch");
                }
                cargo::interpret(s, manifest)
            }
            Err(git::Error::Limit) => Err(Issue::Limit),
            Err(git::Error::Unsupported) => Err(Issue::Unsupported),
            Err(
                git::Error::Untrusted
                | git::Error::Integrity
                | git::Error::InvalidPath
                | git::Error::Protocol,
            ) => return Err("untrusted Cargo capture"),
            Err(git::Error::Unavailable | git::Error::Timeout) => Err(Issue::NotCaptured),
            Err(git::Error::Cancelled) => return Err("Cargo capture cancelled"),
            Err(_) => return Err("Cargo capture process cleanup failed"),
        };
        let parsed = parsed.as_ref().map_err(|e| *e);
        let mut left = projection_budget(subject, manifest, &ordered)?;
        let mut files = Vec::new();
        if let Ok(s) = &snapshot {
            let workspace = parsed
                .ok()
                .and_then(|e| e.provenance().2)
                .map(git::VerifiedFile::path);
            let root = workspace.unwrap_or(manifest);
            let lock_path = format!(
                "{}Cargo.lock",
                root.strip_suffix("Cargo.toml").ok_or("invalid manifest")?
            );
            for f in s.files() {
                if f.path() == manifest
                    || Some(f.path()) == workspace
                    || (parsed.is_ok() && f.path() == lock_path)
                {
                    files.push(FileProof::from(f));
                }
            }
        }
        let mut hash = Sha256::new();
        hash.update(b"hecate:cargo-intent:v1");
        for edit in intent.edits() {
            hash.update(edit.identity(binding));
        }
        let scope = Arc::new(CargoScope {
            acceptance: intent.acceptance(),
            binding: binding.clone(),
            snapshot_verified: snapshot.is_ok(),
            intent_sha256: hash.finalize().into(),
            manifest: manifest.into(),
            package: parsed.ok().map(|e| {
                let (n, v) = e.package();
                (n.into(), v.map(str::to_owned))
            }),
            files,
            lock_version: parsed.ok().and_then(|e| e.lock().ok()).map(|l| l.version),
        });
        // Complete all declaration projections before optional lock records spend any bytes.
        let mut declarations = Vec::new();
        for (edit, name) in ordered {
            let edit_id = edit.identity(binding);
            let mut hash = Sha256::new();
            hash.update(b"hecate:cargo-check:v1");
            hash.update(scope.intent_sha256);
            hash.update(&edit_id);
            for field in [manifest, name] {
                hash.update((field.len() as u64).to_be_bytes());
                hash.update(field.as_bytes());
            }
            let question = Arc::new(Question {
                scope: scope.clone(),
                dependency: name.into(),
                edit_id,
                id: format!("{:x}", hash.finalize()),
            });
            declarations.push((
                edit,
                question,
                parsed.and_then(|e| manifest_fact(e, name, &mut left)),
            ));
        }
        let rows = declarations
            .into_iter()
            .map(|(edit, question, manifest)| {
                let lock = match (parsed, &manifest) {
                    (Ok(e), Ok(m)) => Fact::Lockfile(
                        lock_name(m, &question.dependency)
                            .and_then(|name| lock_fact(e, name, &mut left)),
                    ),
                    (Err(issue), _) => Fact::LockfileNotChecked(issue),
                    (_, Err(issue)) => Fact::LockfileNotChecked(*issue),
                };
                (
                    edit,
                    [Fact::Manifest(manifest), lock].map(|fact| {
                        Arc::new(CargoObservation {
                            question: question.clone(),
                            fact,
                        })
                    }),
                )
            })
            .collect();
        Ok(BoundCargoChecks {
            origin: self,
            intent,
            rows,
        })
    }
}

pub(crate) fn evaluate_cargo(
    input: &PlanInput,
    intent: &BoundChangeIntent<'_>,
    bound: &BoundCargoChecks<'_, '_>,
) -> Result<IntelligenceReport, &'static str> {
    if !std::ptr::eq(input, bound.origin)
        || !bound.accepts(intent)
        || !std::ptr::eq(input, intent.origin())
    {
        return Err("Cargo evidence belongs to another input or intent");
    }
    let mut limitations = input_limitations(input)?;
    let binding = &input.binding;
    let mut evidence = BTreeSet::new();
    let mut findings = Vec::new();
    for (edit, observations) in &bound.rows {
        let stated = EvidenceRecord::identify(
            &binding.subject,
            Observation::CargoStatedEdit(Arc::new(CargoStatedEdit {
                acceptance: intent.acceptance(),
                binding: binding.clone(),
                edit: (*edit).clone(),
            })),
        )?;
        evidence.insert(stated.clone());
        for observation in observations {
            if observation.question.scope.binding != *binding {
                return Err("Cargo evidence binding mismatch");
            }
            let (claim, support, issue) = observation.assessment();
            let mut uncertainties = vec![Uncertainty::Evidence(
                EvidenceUncertainty::CausalityUnverified,
            )];
            if let Some(issue) = issue {
                uncertainties.push(match issue {
                    Issue::Limit => {
                        limitations.insert(Uncertainty::ReportOutputTruncated);
                        Uncertainty::ReportOutputTruncated
                    }
                    Issue::Ambiguous => {
                        Uncertainty::Evidence(EvidenceUncertainty::AmbiguousCandidates)
                    }
                    Issue::Malformed => Uncertainty::Evidence(EvidenceUncertainty::ParseFailed),
                    Issue::Unsupported => {
                        Uncertainty::Evidence(EvidenceUncertainty::StructuralCapabilityPartial)
                    }
                    Issue::Missing | Issue::NotCaptured => Uncertainty::PathScopeUnavailable,
                });
            }
            let citation = EvidenceRecord::identify(
                &binding.subject,
                Observation::CargoReview(observation.clone()),
            )?;
            evidence.insert(citation.clone());
            findings.push(ContributionFinding {
                id: FindingId {
                    claim,
                    subject: observation.question.id.clone(),
                },
                support,
                impact: Impact::Unassessed,
                uncertainties,
                evidence: vec![stated.clone(), citation],
            });
        }
    }
    IntelligenceReport::new(
        Layer::Plan,
        binding.subject.clone(),
        evidence.into_iter().collect(),
        findings,
        vec![],
        limitations.into_iter().collect(),
    )
}

#[cfg(test)]
mod tests;
