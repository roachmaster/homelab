//! Portal session adapter over `forge_web_host::session::Session<B>`.

use super::workspace::Workspaces;
use crate::protocol::{Catalog, NodeChoice, ProjectChoice};
use crate::{HostConfig, HostError};
use forge_web_host::session::{Session as CoreSession, SessionConfig};

struct PortalSessionBody {
    catalog: Catalog,
    workspaces: Workspaces,
}

pub(crate) struct Session(CoreSession<PortalSessionBody>);

impl Session {
    pub fn new(config: &HostConfig) -> Result<Self, HostError> {
        let session_config = SessionConfig::new(
            config.session_auth,
            config.limits.pairing_ttl,
            config.limits.session_ttl,
            config.public_origin.is_some(),
        );
        let core = CoreSession::try_new(session_config, |epoch| {
            let catalog = Catalog {
                work_enabled: config.work.is_some(),
                usage_enabled: config.usage.is_some(),
                recent_write: None,
                protocol_version: 1,
                session_epoch: epoch.to_owned(),
                timeout_ms: config.limits.request_timeout.as_millis() as u64,
                // Legacy ChatConfig still selects the Workbench workspace store.
                // Its retained settings cannot reactivate retired browser routes.
                chat_history: false,
                async_chat: false,
                mail_enabled: false,
                mail_archive_enabled: false,
                nodes: config
                    .nodes
                    .iter()
                    .map(|n| NodeChoice {
                        key: n.key.clone(),
                        label: n.label.clone(),
                        node: n.target().node().into(),
                        incarnation: n.target().incarnation().into(),
                        write_projects: n.write_projects.clone(),
                        projects: n
                            .projects
                            .iter()
                            .map(|p| ProjectChoice {
                                alias: p.clone(),
                                label: p.clone(),
                            })
                            .collect(),
                    })
                    .collect(),
            };
            crate::validate_catalog(&catalog).map_err(|_| HostError::Configuration("catalog"))?;
            Ok::<PortalSessionBody, HostError>(PortalSessionBody {
                catalog,
                workspaces: Workspaces::default(),
            })
        })?;
        Ok(Self(core))
    }

    pub fn pairing_code(&self) -> Option<&str> {
        self.0.pairing_code()
    }

    pub fn pair(&mut self, code: &str) -> bool {
        self.0.pair(code)
    }

    pub fn authenticated(&self, cookie: Option<&str>) -> bool {
        self.0.authenticated(cookie)
    }

    /// Called only after configured proxy-mode admission. A second browser gets
    /// the same active single-operator session; it does not invalidate the first.
    /// An expired session rotates all credentials before publishing a new epoch.
    pub fn resume_proxy(&mut self) -> Result<(), HostError> {
        self.0
            .resume_proxy_with(|body, epoch| {
                body.catalog.session_epoch = epoch.to_owned();
                body.workspaces = Workspaces::default();
            })
            .map(|_| ())
            .map_err(HostError::from)
    }

    pub fn csrf_matches(&self, csrf: Option<&str>) -> bool {
        self.0.csrf_matches(csrf)
    }

    pub fn catalog(&self) -> Catalog {
        self.0.body().catalog.clone()
    }

    pub fn csrf(&self) -> String {
        self.0.csrf().to_owned()
    }

    pub fn cookie_header(&self) -> String {
        self.0.cookie_header()
    }

    pub fn epoch(&self) -> &str {
        self.0.epoch()
    }

    pub fn workspaces_mut(&mut self) -> &mut Workspaces {
        &mut self.0.body_mut().workspaces
    }
}
