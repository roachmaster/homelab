//! Selected provider ports.

use serde_json::Value;

use crate::muse_process::MuseUsageProcess;
use crate::rpc::ProviderResult;

use super::config::UsageProviderConfig;

/// One selected provider port.
pub trait UsageProvider: Send + Sync {
    fn config(&self) -> &UsageProviderConfig;
    fn manual_refresh_only(&self) -> bool {
        false
    }
    fn read_snapshot(&self) -> ProviderResult<Value>;
    fn close(&self) {}
}

/// The one explicit Muse metadata read, abstracted for tests.
pub trait MuseReader: Send + Sync {
    fn read(&self) -> ProviderResult<Value>;
}

impl MuseReader for MuseUsageProcess {
    fn read(&self) -> ProviderResult<Value> {
        MuseUsageProcess::read(self)
    }
}
