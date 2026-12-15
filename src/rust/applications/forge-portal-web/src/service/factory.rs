//! Effect-free host factory and upstream port/relay construction.

use super::host::Host;
use super::inspection::{InspectionPort, Provided, RemotePorts};
use crate::assets::AssetFactory;
use crate::relays::chat::ChatRelayFactory;
#[cfg(feature = "studio-mount")]
use crate::relays::studio::StudioRelayFactory;
use crate::relays::usage::UsageRelayFactory;
use crate::relays::work::WorkRelayFactory;
use crate::{HostConfig, HostError};
use forge_core::bootstrap::Registry;
use forge_core::provider::{Factory, Singleton};
use forge_ide::remote::{RemoteInspectTask, ReportLimits};
use forge_ide::remote_source::RemoteSourceTask;
use forge_remote_https::ide::{register_ide_client, IdeClientConfig};
use forge_remote_https::managed_write::register_managed_write_client;
use forge_remote_https::source::register_source_client;
use std::collections::BTreeMap;

#[derive(Clone)]
pub struct HostFactory {
    config: HostConfig,
    assets: AssetFactory,
    chat: Option<ChatRelayFactory>,
    #[cfg(feature = "studio-mount")]
    studio: Option<StudioRelayFactory>,
    work: Option<WorkRelayFactory>,
    usage: Option<UsageRelayFactory>,
}

impl HostFactory {
    pub(crate) fn new(config: HostConfig) -> Self {
        Self {
            assets: AssetFactory {
                #[cfg(feature = "studio-mount")]
                studio_enabled: config.studio.is_some(),
                root: config.assets.clone(),
                alternate_cooked: config.alternate_cooked_assets.clone(),
                replay_archive: config.cooked_replay_archive.clone(),
            },
            chat: config.chat.clone().map(ChatRelayFactory),
            #[cfg(feature = "studio-mount")]
            studio: config.studio.clone().map(StudioRelayFactory::from_config),
            work: config.work.clone().map(WorkRelayFactory),
            usage: config.usage.clone().map(UsageRelayFactory),
            config,
        }
    }

    /// Substitute prepared inspection ports explicitly. Keys must exactly match
    /// configuration; no network discovery, runtime lookup or hidden defaults.
    pub fn create_with_ports(
        &self,
        ports: BTreeMap<String, Box<dyn InspectionPort>>,
    ) -> Result<Host, HostError> {
        self.config.validate()?;
        if ports.len() != self.config.nodes.len()
            || self
                .config
                .nodes
                .iter()
                .any(|n| !ports.contains_key(&n.key))
        {
            return Err(HostError::Configuration(
                "exact configured inspection ports required",
            ));
        }
        let assets = Singleton::new(self.assets.create()?);
        let chat = self
            .chat
            .as_ref()
            .map(Factory::create)
            .transpose()?
            .map(Singleton::new);
        #[cfg(feature = "studio-mount")]
        let studio = self
            .studio
            .as_ref()
            .map(Factory::create)
            .transpose()?
            .map(Singleton::new);
        let work = self
            .work
            .as_ref()
            .map(Factory::create)
            .transpose()?
            .map(Singleton::new);
        let usage = self
            .usage
            .as_ref()
            .map(Factory::create)
            .transpose()?
            .map(Singleton::new);
        Host::assemble(
            self.config.clone(),
            ports,
            assets,
            chat,
            #[cfg(feature = "studio-mount")]
            studio,
            work,
            usage,
        )
    }
}

impl Factory<Host> for HostFactory {
    type Error = HostError;
    fn create(&self) -> Result<Host, HostError> {
        self.config.validate()?;
        let mut ports: BTreeMap<String, Box<dyn InspectionPort>> = BTreeMap::new();
        for n in &self.config.nodes {
            let group = register_ide_client(
                n.key.clone(),
                IdeClientConfig {
                    transport: n.transport.clone(),
                    report_limits: ReportLimits::default(),
                    max_response_bytes: self.config.limits.response_bytes,
                },
            )
            .map_err(|_| HostError::Assembly)?;
            let ((), factory) = Registry::new()
                .register(group)
                .map_err(|_| HostError::Assembly)?
                .freeze()
                .map_err(|_| HostError::Assembly)?
                .into_factories();
            let client = factory.create().map_err(|_| HostError::Assembly)?;
            let task =
                RemoteInspectTask::new(Provided(Singleton::new(client)), ReportLimits::default())
                    .map_err(|_| HostError::Assembly)?;
            let group = register_source_client(
                format!("{}.source", n.key),
                n.transport.clone(),
                self.config.limits.response_bytes,
            )
            .map_err(|_| HostError::Assembly)?;
            let ((), factory) = Registry::new()
                .register(group)
                .map_err(|_| HostError::Assembly)?
                .freeze()
                .map_err(|_| HostError::Assembly)?
                .into_factories();
            let source = RemoteSourceTask::new(factory.create().map_err(|_| HostError::Assembly)?);
            let write = register_managed_write_client(n.key.clone(), n.transport.clone())
                .map_err(|_| HostError::Assembly)?;
            let ((), write) = Registry::new()
                .register(write)
                .map_err(|_| HostError::Assembly)?
                .freeze()
                .map_err(|_| HostError::Assembly)?
                .into_factories();
            ports.insert(
                n.key.clone(),
                Box::new(RemotePorts {
                    inspect: task,
                    source,
                    write: write.create().map_err(|_| HostError::Assembly)?,
                }),
            );
        }
        self.create_with_ports(ports)
    }
}
