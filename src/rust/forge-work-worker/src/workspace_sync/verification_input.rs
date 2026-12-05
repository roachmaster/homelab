//! Transfer a bounded, self-contained source bundle through the existing agent
//! PVC. Readers verify a single opened file against the stopped writer's receipt.
//! The file is an input to verification and carries no publication authority.
use forge_clients::{
    fs::{FsOps, FsRequest, FsResponse},
    git::MAX_WORKSPACE_BUNDLE_BYTES,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

const INPUT: &str = ".git/forge-verification.bundle";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationBundle {
    pub bytes: u64,
    pub sha256: String,
}

impl VerificationBundle {
    pub fn validate(&self) -> bool {
        (1..=MAX_WORKSPACE_BUNDLE_BYTES as u64).contains(&self.bytes)
            && self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
    }

    /// Capture exactly the bytes from one descriptor. Subsequent pathname
    /// replacement cannot change the source returned to the verifier.
    pub fn read(&self, fs: &dyn FsOps, checkout: &Path) -> Result<Vec<u8>, String> {
        if !self.validate() {
            return Err("invalid workspace bundle identity".into());
        }
        let FsResponse::Bytes(bytes) = fs
            .execute(FsRequest::ReadPrivateTransfer {
                path: checkout.join(INPUT),
                expected_bytes: self.bytes as usize,
            })
            .map_err(|e| e.to_string())?
        else {
            return Err("workspace bundle contents unavailable".into());
        };
        if bytes.len() as u64 != self.bytes
            || format!("{:x}", Sha256::digest(&bytes)) != self.sha256
        {
            return Err("workspace bundle differs from the stopped writer evidence".into());
        }
        Ok(bytes)
    }
}

/// Capture one complete bundle under the live writer's fence. The descriptor
/// is emitted only after an atomic replace and confirmed directory durability.
pub(super) fn publish(
    fs: &dyn FsOps,
    checkout: &Path,
    bytes: Vec<u8>,
) -> Result<VerificationBundle, String> {
    if bytes.is_empty() || bytes.len() > MAX_WORKSPACE_BUNDLE_BYTES {
        return Err("invalid workspace bundle length".into());
    }
    let receipt = VerificationBundle {
        bytes: bytes.len() as u64,
        sha256: format!("{:x}", Sha256::digest(&bytes)),
    };
    match fs
        .execute(FsRequest::ReplacePrivateTransfer {
            path: checkout.join(INPUT),
            bytes,
        })
        .map_err(|e| e.to_string())?
    {
        FsResponse::Unit => Ok(receipt),
        _ => Err("workspace bundle publication unconfirmed".into()),
    }
}
