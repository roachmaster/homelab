//! The supervisor role reads active intents and acquires one irreversible Pod binding per lease.
use crate::{boot::DatabaseSessionFactory, AdapterError};
use forge_core::{io_client::IoClient, provider::Factory};
use forge_work::worker::workspace_sync::{
    GrantStoreRequest, GrantStoreResult, PendingWriter, WriterIntent,
};
use uuid::Uuid;
pub struct PgWriterGrants(pub(crate) DatabaseSessionFactory);
impl PgWriterGrants {
    fn process(&self, request: GrantStoreRequest) -> Result<GrantStoreResult, AdapterError> {
        let mut db = self.0.create()?;
        match request {
            GrantStoreRequest::Probe {
                lease,
                job,
                pod,
                unknown,
            } => {
                let reply = db.call_text(
                    "SELECT forge_workspace_supervisor_api.probe($1,$2,$3,$4)",
                    &[&lease, &job, &pod, &unknown],
                )?;
                match reply.as_deref() {
                    Some("observed" | "tracking" | "already_alerted" | "fenced") => {
                        Ok(GrantStoreResult::Probed { new_alert: false })
                    }
                    Some("new_alert") => Ok(GrantStoreResult::Probed { new_alert: true }),
                    _ => Err(AdapterError::Protocol(
                        "invalid workspace probe acknowledgment".into(),
                    )),
                }
            }
            GrantStoreRequest::Pending => {
                let rows = db.query_rows(
                    "SELECT * FROM forge_workspace_supervisor_api.pending()",
                    &[],
                )?;
                let mut writers = Vec::with_capacity(rows.len());
                for row in rows {
                    let raw: serde_json::Value = row.try_get("intent")?;
                    let intent: WriterIntent = serde_json::from_value(raw)
                        .map_err(|_| AdapterError::Protocol("invalid workspace intent".into()))?;
                    if intent.lease != row.try_get::<_, Uuid>("lease")? {
                        return Err(AdapterError::Protocol(
                            "workspace lease differs from intent".into(),
                        ));
                    }
                    writers.push(PendingWriter {
                        generation: row.try_get("generation")?,
                        intent,
                        job_uid: row.try_get("job_uid")?,
                        pod_uid: row.try_get("pod_uid")?,
                    });
                }
                Ok(GrantStoreResult::Pending(writers))
            }
            GrantStoreRequest::Record {
                lease,
                job,
                pod,
                evidence,
            } => db
                .call_bool(
                    if evidence["outcome"]["status"] == "oom_killed" {
                        "SELECT forge_workspace_supervisor_api.record_oom($1,$2,$3,$4)"
                    } else if evidence["outcome"]["status"] == "prepared"
                        && evidence["outcome"]["checkout"].get("bundle").is_some()
                    {
                        "SELECT forge_workspace_supervisor_api.record_prepared($1,$2,$3,$4)"
                    } else {
                        "SELECT forge_workspace_supervisor_api.record_stop($1,$2,$3,$4)"
                    },
                    &[&lease, &job, &pod, &evidence],
                )
                .map(GrantStoreResult::Recorded),
            GrantStoreRequest::Bind { lease, job, pod } => db
                .call_json(
                    "SELECT forge_workspace_supervisor_api.writer_grant($1,$2,$3)",
                    &[&lease, &job, &pod],
                )
                .map(GrantStoreResult::Bound),
        }
    }
}
impl IoClient for PgWriterGrants {
    type Request = GrantStoreRequest;
    type Response = GrantStoreResult;
    type Error = String;
    fn execute(&self, request: Self::Request) -> Result<Self::Response, String> {
        self.process(request).map_err(|e| e.to_string())
    }
}
