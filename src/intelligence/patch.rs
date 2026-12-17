//! In-memory evidence from validated operations. No proposal or stored-plan entry point.
use super::*;
use crate::agent::{patch::ValidatedPatch, patch_validation::MAX_PATCH_FILES};
use plan::{OriginalPlanBinding, PlanInput};
pub(crate) mod correspondence;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Origin {
    plan: OriginalPlanBinding,
    patch_sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Operation {
    origin: Arc<Origin>,
    path: String,
    kind: OperationKind,
}

impl Operation {
    pub(super) fn subject(&self) -> &ContributionSubject {
        &self.origin.plan.subject
    }

    pub(crate) fn path(&self) -> &str {
        &self.path
    }
}

fn digest(hex: &str) -> Result<[u8; 32], &'static str> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid SHA-256 identity");
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        let start = 2 * index;
        *byte = u8::from_str_radix(&hex[start..start + 2], 16).map_err(|_| "invalid digest")?;
    }
    Ok(bytes)
}

pub(crate) fn capture(
    input: &PlanInput,
    patch: &ValidatedPatch,
) -> Result<Vec<EvidenceId>, &'static str> {
    let binding = patch.origin().ok_or("original patch context unavailable")?;
    let plan = input.generated_plan().ok_or("generated plan required")?;
    let subject = &binding.subject;
    let workspace = patch.workspace();
    if binding != input.original_binding()
        || subject.repository != workspace.repository_url
        || subject.revision != workspace.checkout_commit
        || subject.issue_number != plan.issue_number
        || binding.digest != digest(&workspace.plan_sha256)?
    {
        return Err("validated patch and original plan differ");
    }
    if !(1..=MAX_PATCH_FILES).contains(&patch.changes().len()) {
        return Err("invalid operation count");
    }
    let origin = Arc::new(Origin {
        plan: binding.clone(),
        patch_sha256: digest(patch.patch_sha256())?,
    });
    let mut evidence = Vec::with_capacity(patch.changes().len());
    for change in patch.changes() {
        let op = Operation {
            origin: origin.clone(),
            path: change.path().to_owned(),
            kind: if change.is_new_file() {
                OperationKind::Create
            } else {
                OperationKind::Replace
            },
        };
        evidence.push(EvidenceRecord::identify(
            subject,
            Observation::PatchOperation(Arc::new(op)),
        )?);
    }
    canonicalize(&mut evidence, MAX_EVIDENCE)?;
    Ok(evidence)
}

// Subject checks alone cannot distinguish two plans or patches for the same issue.
pub(super) fn check_origins(
    layer: Layer,
    evidence: &[EvidenceId],
    findings: &[ContributionFinding],
    recommendations: &[Recommendation],
    limitations: &[Uncertainty],
) -> Result<(), &'static str> {
    // Only capture seals operations. A copied plan digest cannot authenticate a lookup.
    let mut origin = None;
    let mut comparisons = Vec::new();
    for id in evidence {
        match (layer, id.record().observation()) {
            (Layer::Patch, Observation::PatchOperation(op)) => {
                if origin.is_some_and(|first| first != &op.origin) {
                    return Err("inconsistent patch evidence");
                }
                origin = Some(&op.origin);
            }
            (Layer::Patch, Observation::PatchComparison(row)) => {
                comparisons.push((id, row.as_ref()))
            }
            (Layer::Patch, _) => return Err("patch reports reject generic evidence"),
            (_, Observation::PatchOperation(_) | Observation::PatchComparison(_)) => {
                return Err("patch operation outside patch report");
            }
            _ => {}
        }
    }
    if layer == Layer::Patch && origin.is_none() {
        return Err("patch report requires validated operations");
    }
    if comparisons.is_empty() {
        if layer == Layer::Patch && (!findings.is_empty() || !recommendations.is_empty()) {
            return Err("patch findings and recommendations require sealed comparisons");
        }
        if findings
            .iter()
            .any(|f| matches!(f.id.claim, Claim::Patch(_)))
            || recommendations
                .iter()
                .any(|r| matches!(r.action, ReviewAction::Patch(_)))
        {
            return Err("correspondence requires sealed comparisons");
        }
        return Ok(());
    }
    correspondence::validate(
        &comparisons,
        evidence,
        findings,
        recommendations,
        limitations,
    )
}

#[cfg(test)]
pub(super) fn test_operation(
    subject: &ContributionSubject,
    patch_sha256: [u8; 32],
    path: &str,
    kind: OperationKind,
) -> Observation {
    Observation::PatchOperation(Arc::new(Operation {
        origin: Arc::new(Origin {
            plan: OriginalPlanBinding::from_original_record([0; 32], subject.clone()),
            patch_sha256,
        }),
        path: path.into(),
        kind,
    }))
}
