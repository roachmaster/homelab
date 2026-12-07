use super::{
    config::{validate_root, AstGraphConfig, IdeConfig, ProjectAlias},
    error::AssemblyError,
};
use crate::{
    ast_graph::{AstGraphLimits, AstGraphTask},
    io_client::NativeFiles,
    source::SourceTask,
    task::{InspectTask, Limits},
};
use forge_core::provider::Factory;
use std::{ffi::OsString, path::PathBuf};

#[cfg(all(unix, feature = "managed-writes"))]
use super::config::ManagedWriterConfig;
#[cfg(all(unix, feature = "managed-writes"))]
use crate::io_client::managed_write::{ManagedWriter, WriteError};

#[derive(Clone, Debug)]
pub struct InspectFactory {
    root: PathBuf,
    limits: Limits,
    excluded_names: Vec<OsString>,
}

impl InspectFactory {
    /// Create the bounded source task with the same root/exclusion authority.
    /// Called explicitly after registration is frozen, just like inspection.
    pub fn create_source(&self) -> Result<SourceTask<NativeFiles>, AssemblyError> {
        let files = NativeFiles::open(&self.root).map_err(AssemblyError::Filesystem)?;
        Ok(SourceTask::new(files, self.excluded_names.clone()))
    }
}

impl Factory<InspectTask<NativeFiles>> for InspectFactory {
    type Error = AssemblyError;

    fn create(&self) -> Result<InspectTask<NativeFiles>, AssemblyError> {
        let files = NativeFiles::open(&self.root).map_err(AssemblyError::Filesystem)?;
        InspectTask::new(files, self.limits.clone(), self.excluded_names.clone())
            .map_err(AssemblyError::Configuration)
    }
}

#[derive(Clone, Debug)]
pub struct AstGraphFactory {
    root: PathBuf,
    limits: AstGraphLimits,
    excluded_names: Vec<OsString>,
}

impl Factory<AstGraphTask<NativeFiles>> for AstGraphFactory {
    type Error = AssemblyError;

    fn create(&self) -> Result<AstGraphTask<NativeFiles>, AssemblyError> {
        let files = NativeFiles::open(&self.root).map_err(AssemblyError::Filesystem)?;
        AstGraphTask::new(files, self.limits.clone(), self.excluded_names.clone())
            .map_err(AssemblyError::Configuration)
    }
}

/// A runtime-length homogeneous collection staged as one cohesive catalog group.
/// The host constructs each factory only after outer registration is frozen.
#[derive(Clone, Debug)]
pub struct ProjectFactories {
    factories: Vec<(ProjectAlias, InspectFactory)>,
}

impl ProjectFactories {
    pub(super) fn new(factories: Vec<(ProjectAlias, InspectFactory)>) -> Self {
        Self { factories }
    }

    pub fn factories(&self) -> &[(ProjectAlias, InspectFactory)] {
        &self.factories
    }

    pub fn into_factories(self) -> Vec<(ProjectAlias, InspectFactory)> {
        self.factories
    }
}

pub(super) fn configured_factory(config: IdeConfig) -> Result<InspectFactory, AssemblyError> {
    let IdeConfig::Native {
        root,
        limits,
        excluded_names,
    } = config;
    validate_root(&root)?;
    // Validate the same task policy without constructing a filesystem client.
    InspectTask::new((), limits.clone(), excluded_names.clone())
        .map_err(AssemblyError::Configuration)?;
    Ok(InspectFactory {
        root,
        limits,
        excluded_names,
    })
}

pub(super) fn configured_ast_graph_factory(
    config: AstGraphConfig,
) -> Result<AstGraphFactory, AssemblyError> {
    let AstGraphConfig::Native {
        root,
        limits,
        excluded_names,
    } = config;
    validate_root(&root)?;
    AstGraphTask::new((), limits.clone(), excluded_names.clone())
        .map_err(AssemblyError::Configuration)?;
    Ok(AstGraphFactory {
        root,
        limits,
        excluded_names,
    })
}

#[cfg(all(unix, feature = "managed-writes"))]
#[derive(Clone, Debug)]
pub struct ManagedWriterFactory(ManagedWriterConfig);

#[cfg(all(unix, feature = "managed-writes"))]
impl ManagedWriterFactory {
    pub(super) fn new(config: ManagedWriterConfig) -> Self {
        Self(config)
    }
}

#[cfg(all(unix, feature = "managed-writes"))]
impl Factory<ManagedWriter> for ManagedWriterFactory {
    type Error = WriteError;

    fn create(&self) -> Result<ManagedWriter, Self::Error> {
        ManagedWriter::open(&self.0.root)
    }
}
