//! Repeatable renderer factory and configured renderer capability.

use super::config::Source;
use crate::{Limits, MethodRegistry, Schema, Template, TemplateError, Value};
use forge_core::provider::Factory;
use std::sync::Arc;

/// A configured rendering capability. It owns a parsed template and shares its
/// immutable schema and method membership with its factory's other creations.
/// Custom callbacks may themselves capture shared mutable state; a fresh renderer
/// or transient lease does not reset that state or make callbacks pure.
pub struct Renderer {
    template: Template,
    schema: Arc<Schema>,
    methods: Arc<MethodRegistry>,
}
impl Renderer {
    /// Validate this context and render using the configured schema and methods.
    /// A business Task prepares this capability-local Value; it need not put a
    /// value tree in its command input or couple itself to startup/ingress APIs.
    pub fn render(&self, context: &Value) -> Result<String, TemplateError> {
        self.template
            .render_with_methods(context, &self.schema, &self.methods)
    }
}

/// A repeatable construction recipe, obtained from a successfully frozen group.
/// Parsing happens on each `create`, not during registration. Schema and method
/// membership are shared immutably, with no implicit global registry.
pub struct RenderFactory {
    pub(super) source: Source,
    pub(super) schema: Arc<Schema>,
    pub(super) limits: Limits,
    pub(super) methods: Arc<MethodRegistry>,
}
impl Factory<Renderer> for RenderFactory {
    type Error = TemplateError;

    fn create(&self) -> Result<Renderer, TemplateError> {
        Ok(Renderer {
            template: Template::parse_with_limits(self.source.text(), self.limits)?,
            schema: Arc::clone(&self.schema),
            methods: Arc::clone(&self.methods),
        })
    }
}
