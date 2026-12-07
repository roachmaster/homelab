//! Boot registrar and factory for saved native CI pass proofs.

use std::convert::Infallible;

use crate::WorkError;
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, Singleton};

use super::BootError;
use crate::publication::native_ci_proofs::{
    NativePostfixPassConfig, NativePostfixPassProof, PassProofRead, ProtectedPassProofFiles,
};

pub const NATIVE_PASS_PROOF_GROUP_ID: &str = "forge.work_publication.native_pass_proof";
pub const NATIVE_PASS_PROOF_BINDING: &str = "forge.work_publication.native_pass_proof.verifier";

/// Binds the configured proof client to a host-owned provider.
pub struct NativePostfixPassFactory<C = ProtectedPassProofFiles> {
    config: NativePostfixPassConfig,
    files: C,
}

impl<C> Factory<NativePostfixPassProof<C>> for NativePostfixPassFactory<C>
where
    C: IoClient<Request = PassProofRead, Response = Vec<u8>, Error = WorkError> + Clone,
{
    type Error = Infallible;

    fn create(&self) -> Result<NativePostfixPassProof<C>, Self::Error> {
        Ok(NativePostfixPassProof::new(
            self.config.clone(),
            Singleton::new(self.files.clone()),
        ))
    }
}

/// Stages proof verification for an explicitly selected scope using protected file reads.
pub fn register_native_pass_proof(
    config: NativePostfixPassConfig,
) -> Result<PreparedGroup<NativePostfixPassFactory>, BootError> {
    register_native_pass_proof_with(config, ProtectedPassProofFiles)
}

/// Stages the same verifier with an injected proof client. Registration does no I/O.
pub fn register_native_pass_proof_with<C>(
    config: NativePostfixPassConfig,
    files: C,
) -> Result<PreparedGroup<NativePostfixPassFactory<C>>, BootError>
where
    C: IoClient<Request = PassProofRead, Response = Vec<u8>, Error = WorkError> + Clone,
{
    config.validate().map_err(BootError::Configuration)?;
    PreparedGroup::new(
        NATIVE_PASS_PROOF_GROUP_ID,
        &[NATIVE_PASS_PROOF_BINDING],
        &[],
        NativePostfixPassFactory { config, files },
    )
    .map_err(BootError::Registration)
}
