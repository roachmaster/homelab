//! Mirror-path `PgKernelStore` helpers for monotonic visibility repair and exact SQL lease authority.

use super::kernel_store::PgKernelStore;
use super::kernel_store_rows::map_adapter_err;
use crate::tx::Tx;
use forge_work::kernel::{KernelError, VisibilityBoundary};
use uuid::Uuid;

impl PgKernelStore {
    /// Monotonically reclassify an orchestration head (and any direct child orchestrations)
    /// from `internal` to `external` when authoritative evidence confirms external visibility.
    /// Never downgrades an `external` row to `internal`.
    pub(crate) fn promote_boundary_to_external_in_tx(
        tx: &mut Tx<'_, '_>,
        owner_id: &str,
        correlation_id: Uuid,
    ) -> Result<(), KernelError> {
        Self::bind_rls_scope_tx(tx, owner_id, VisibilityBoundary::Internal)?;
        tx.execute_count(
            "UPDATE forge_kernel.orchestrations \
                SET visibility_boundary = 'external' \
              WHERE owner_id = $1 \
                AND visibility_boundary = 'internal' \
                AND (correlation_id = $2 OR parent_correlation_id = $2)",
            &[&owner_id, &correlation_id],
        )
        .map_err(map_adapter_err)?;
        Ok(())
    }
}
