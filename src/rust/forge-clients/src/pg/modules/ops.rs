//! Composed dyn-compatible [`PgOps`] trait.

use super::client::{
    InitDbOptions, PgClient, PgCtlStartOptions, PgCtlStatusOptions, PgCtlStopOptions, PgPolicy,
    PsqlOptions,
};
use crate::process::{
    ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo, TimeoutPolicy,
};
use crate::tool::BoundedText;
use forge_core::io_client::IoClient;

pub type BoxedPgClient = PgClient<SharedProcessIo>;

pub trait PgOps: Send + Sync {
    fn policy(&self) -> &PgPolicy;

    fn psql(
        &self,
        options: &PsqlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError>;

    fn initdb(
        &self,
        options: &InitDbOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn pg_ctl_start(
        &self,
        options: &PgCtlStartOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn pg_ctl_stop(
        &self,
        options: &PgCtlStopOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;

    fn pg_ctl_status(
        &self,
        options: &PgCtlStatusOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError>;
}

impl<P> PgOps for PgClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &PgPolicy {
        self.policy()
    }

    fn psql(
        &self,
        options: &PsqlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        self.psql(options, timeout)
    }

    fn initdb(
        &self,
        options: &InitDbOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.initdb(options, timeout)
    }

    fn pg_ctl_start(
        &self,
        options: &PgCtlStartOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.pg_ctl_start(options, timeout)
    }

    fn pg_ctl_stop(
        &self,
        options: &PgCtlStopOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.pg_ctl_stop(options, timeout)
    }

    fn pg_ctl_status(
        &self,
        options: &PgCtlStatusOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        self.pg_ctl_status(options, timeout)
    }
}
