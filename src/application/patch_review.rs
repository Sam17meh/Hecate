//! Bind the review at validation time. A patch alone cannot recover the
//! originating PlanInput or distinguish two acceptances of identical edits.
use crate::agent::{
    patch::{PatchProposal, PatchValidationError, ValidatedPatch},
    patch_validation::PatchValidator,
    session::ContributionContext,
};
use crate::intelligence::plan::{PlanInput, intent::BoundChangeIntent};
use crate::workspace::WorkspaceResult;

pub(crate) struct ValidatedReview<'a> {
    patch: ValidatedPatch,
    input: Option<&'a PlanInput>,
    intent: Option<&'a BoundChangeIntent<'a>>,
}

impl<'a> ValidatedReview<'a> {
    /// Use in place of ordinary validation, never as a second validation pass.
    /// Missing or unrelated advisory inputs cannot veto a valid proposal.
    pub(crate) fn validate(
        prepared: &'a WorkspaceResult,
        context: &ContributionContext,
        proposal: &PatchProposal,
        intent: Option<&'a BoundChangeIntent<'a>>,
    ) -> Result<(PatchValidator, Self), PatchValidationError> {
        let validator = PatchValidator::new(prepared, context)?;
        let patch = validator.validate(proposal)?;
        let input = prepared
            .patch_input()
            .filter(|input| intent.is_none_or(|accepted| std::ptr::eq(*input, accepted.origin())));
        Ok((
            validator,
            Self {
                patch,
                input,
                intent,
            },
        ))
    }

    pub(crate) fn inputs(
        &self,
    ) -> Result<(&ValidatedPatch, &PlanInput, Option<&BoundChangeIntent<'_>>), &'static str> {
        let input = self
            .input
            .ok_or("original plan and accepted intent unavailable or mismatched")?;
        Ok((&self.patch, input, self.intent))
    }

    pub(crate) fn into_patch(self) -> ValidatedPatch {
        self.patch
    }
}
