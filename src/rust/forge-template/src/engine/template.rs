use crate::{
    methods::MethodRegistry,
    model::{self, Limits, Schema, TemplateError, Value},
};

/// Immutable parsed syntax, reusable with different validated contexts/schemas.
#[derive(Clone, Debug, PartialEq)]
pub struct Template {
    nodes: Vec<super::parser::Node>,
    limits: Limits,
}
impl Template {
    pub fn parse(source: &str) -> Result<Self, TemplateError> {
        Self::parse_with_limits(source, Limits::default())
    }
    pub fn parse_with_limits(source: &str, limits: Limits) -> Result<Self, TemplateError> {
        let limits = limits.validate()?;
        if source.len() > limits.max_source_bytes {
            return Err(TemplateError::Limit("source bytes"));
        }
        Ok(Self {
            nodes: super::parser::parse(source, limits)?,
            limits,
        })
    }
    /// Checks schema/data and statically known expressions (even skipped branches),
    /// then renders into a private bounded String; dynamic method results are
    /// checked at execution time. HTML escaping is
    /// not a Rust/SQL/shell/URL encoder and raw tags are explicitly unescaped.
    pub fn render(&self, context: &Value, schema: &Schema) -> Result<String, TemplateError> {
        self.render_with_methods(context, schema, &MethodRegistry::new())
    }
    /// Explicit per-render method registry. Custom callbacks are trusted code:
    /// they may panic/block or have effects; limits cannot preempt them.
    pub fn render_with_methods(
        &self,
        context: &Value,
        schema: &Schema,
        methods: &MethodRegistry,
    ) -> Result<String, TemplateError> {
        let work = model::validate(schema, context, self.limits)?;
        super::render::render(&self.nodes, context, schema, self.limits, work, methods)
    }
    pub fn limits(&self) -> Limits {
        self.limits
    }
}

/// Convenience for one-shot parsing and rendering with default budgets.
pub fn render(source: &str, context: &Value, schema: &Schema) -> Result<String, TemplateError> {
    Template::parse(source)?.render(context, schema)
}

/// One-shot rendering with an explicitly supplied method registry.
pub fn render_with_methods(
    source: &str,
    context: &Value,
    schema: &Schema,
    methods: &MethodRegistry,
) -> Result<String, TemplateError> {
    Template::parse(source)?.render_with_methods(context, schema, methods)
}
