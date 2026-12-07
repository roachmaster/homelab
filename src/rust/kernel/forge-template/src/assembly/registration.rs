//! Effect-free bootstrap registration for configured template renderers.

use super::{
    config::{RenderConfig, Source},
    error::AssemblyError,
    factory::RenderFactory,
};
use crate::{model, MethodRegistry, TemplateError};
use forge_core::bootstrap::PreparedGroup;
use std::sync::Arc;

/// Stage a reusable renderer factory under an application-selected binding ID.
/// The same ID names the cohesive group and its provided binding, not an ingress
/// route. Core identifier/conflict rules apply; distinct IDs permit multiple
/// configured templates in one host. No parsing, callback or I/O occurs here.
///
/// `methods` is moved into immutable shared ownership. Pass
/// `MethodRegistry::new()` for builtins, or configure an explicit registry first.
/// Provider choice remains outside this capability: singleton creates once;
/// transient retains the factory until each acquisition.
pub fn register_renderer(
    id: impl Into<String>,
    config: RenderConfig,
    methods: MethodRegistry,
) -> Result<PreparedGroup<RenderFactory>, AssemblyError> {
    let (source, schema, limits) = match config {
        RenderConfig::Embedded {
            source,
            schema,
            limits,
        } => (Source::Embedded(source), schema, limits),
        RenderConfig::Inline {
            source,
            schema,
            limits,
        } => (Source::Inline(source), schema, limits),
    };
    let limits = limits.validate().map_err(AssemblyError::Configuration)?;
    if source.text().len() > limits.max_source_bytes {
        return Err(AssemblyError::Configuration(TemplateError::Limit(
            "source bytes",
        )));
    }
    model::validate_schema(&schema, limits).map_err(AssemblyError::Configuration)?;
    let id = id.into();
    let factory = RenderFactory {
        source,
        schema: Arc::new(schema),
        limits,
        methods: Arc::new(methods),
    };
    PreparedGroup::new(id.clone(), &[&id], &[], factory).map_err(AssemblyError::Registration)
}
