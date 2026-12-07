use super::{
    config::{AstGraphConfig, IdeConfig, ProjectAlias},
    error::AssemblyError,
    factory::{
        configured_ast_graph_factory, configured_factory, AstGraphFactory, InspectFactory,
        ProjectFactories,
    },
};
use crate::task::InspectError;
use forge_core::bootstrap::PreparedGroup;
use std::collections::BTreeSet;

#[cfg(all(unix, feature = "managed-writes"))]
use super::{
    config::{validate_root, ManagedWriterConfig},
    factory::ManagedWriterFactory,
};
#[cfg(all(unix, feature = "managed-writes"))]
use std::collections::BTreeMap;

/// The application names this group/binding, chooses singleton or transient,
/// and may construct an InspectTask with its own typed client instead.
pub fn register_ide(
    id: impl Into<String>,
    config: IdeConfig,
) -> Result<PreparedGroup<InspectFactory>, AssemblyError> {
    let factory = configured_factory(config)?;
    let id = id.into();
    PreparedGroup::new(id.clone(), &[&id], &[], factory).map_err(AssemblyError::Registration)
}

/// Stage the AST graph task without opening the root directory.
/// The host freezes registration before calling `AstGraphFactory::create`.
pub fn register_ast_graph(
    id: impl Into<String>,
    config: AstGraphConfig,
) -> Result<PreparedGroup<AstGraphFactory>, AssemblyError> {
    let factory = configured_ast_graph_factory(config)?;
    let id = id.into();
    PreparedGroup::new(id.clone(), &[&id], &[], factory).map_err(AssemblyError::Registration)
}

/// Validate a whole project catalog before returning its factory group. Empty
/// catalogs are supported (node-only host); at most 128 distinct aliases. The
/// group provides its catalog binding id, not dynamically looked-up DI services.
/// Neither configuration validation nor registration opens a root. If a later
/// create fails, the host must drop created instances and publish no partial host.
pub fn register_projects(
    id: impl Into<String>,
    configs: Vec<(ProjectAlias, IdeConfig)>,
) -> Result<PreparedGroup<ProjectFactories>, AssemblyError> {
    if configs.len() > 128 {
        return Err(AssemblyError::Configuration(InspectError::Configuration(
            "project catalog supports at most 128 aliases",
        )));
    }
    let mut factories = Vec::with_capacity(configs.len());
    let mut aliases = BTreeSet::new();
    for (alias, config) in configs {
        if !aliases.insert(alias.clone()) {
            return Err(AssemblyError::Configuration(InspectError::Configuration(
                "duplicate project alias",
            )));
        }
        factories.push((alias, configured_factory(config)?));
    }
    let id = id.into();
    PreparedGroup::new(id.clone(), &[&id], &[], ProjectFactories::new(factories))
        .map_err(AssemblyError::Registration)
}

/// Stage the selected writable projects without opening roots or journals.
/// The host creates and retains one writer per configured project after freeze.
#[cfg(all(unix, feature = "managed-writes"))]
pub fn register_managed_writers(
    id: impl Into<String>,
    configs: BTreeMap<ProjectAlias, ManagedWriterConfig>,
) -> Result<PreparedGroup<BTreeMap<ProjectAlias, ManagedWriterFactory>>, AssemblyError> {
    if configs.len() > 128 {
        return Err(AssemblyError::Configuration(InspectError::Configuration(
            "managed writer catalog supports at most 128 aliases",
        )));
    }
    for config in configs.values() {
        validate_root(&config.root)?;
    }
    let id = id.into();
    let factories = configs
        .into_iter()
        .map(|(alias, config)| (alias, ManagedWriterFactory::new(config)))
        .collect();
    PreparedGroup::new(id.clone(), &[&id], &[], factories).map_err(AssemblyError::Registration)
}
