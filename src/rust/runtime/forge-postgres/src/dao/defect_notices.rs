//! Owner-scoped reads of committed defect wakeups. The ledger is the claim fence.

use super::{bind_internal_rls, map_adapter_err, PgDefectDlqStore};
use crate::io_client::{execute_transaction, TransactionMode};
use forge_work::branch_guardian::{dlq::DlqError, Notification};

impl PgDefectDlqStore {
    /// Find the latest notice for a defect currently eligible for this worker.
    /// The outbox remains owned by the relay, and claim eligibility is
    /// rechecked by the DLQ route under its row lock.
    pub fn next_notice(
        &self,
        project: &str,
        agent: &str,
        subjects: &[String],
    ) -> Result<Option<Notification>, DlqError> {
        let mut result = Ok(None);
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            result = (|| {
                bind_internal_rls(tx, &self.owner_id)?;
                let rows = tx
                    .query_rows(
                        "SELECT notice.subject, notice.payload
                      FROM forge_kernel.branch_defects defect
                      JOIN LATERAL (
                          SELECT subject, payload FROM forge_kernel.outbox
                          WHERE owner_id = defect.owner_id
                            AND correlation_id = defect.guardian_turn_id
                            AND stream_name = 'FORGE_DEFECTS'
                            AND payload->>'defect_id' = defect.defect_id::text
                          ORDER BY outbox_seq DESC LIMIT 1
                      ) notice ON true
                      WHERE defect.owner_id = $1 AND defect.project_alias = $2
                        AND notice.subject = ANY($4)
                        AND ((defect.status = 'open'
                              AND coalesce(defect.assigned_agent, defect.author_agent) = $3)
                             OR defect.status = 'unclaimed_pool')
                      ORDER BY defect.created_at, defect.defect_id LIMIT 1",
                        &[&self.owner_id, &project, &agent, &subjects],
                    )
                    .map_err(map_adapter_err)?;
                rows.first()
                    .map(|row| {
                        let payload: serde_json::Value = row.get(1);
                        Ok(Notification {
                            stream: "FORGE_DEFECTS",
                            subject: row.get(0),
                            payload: serde_json::to_vec(&payload)
                                .map_err(|error| DlqError::Contract(error.to_string()))?,
                        })
                    })
                    .transpose()
            })();
            Ok(())
        })
        .map_err(map_adapter_err)?;
        result
    }
}
