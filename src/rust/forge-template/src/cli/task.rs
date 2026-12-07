//! Command-owned orchestration. I/O clients receive prepared boundary requests;
//! a narrow typed construction port is injected instead of a service locator.
use super::{
    error::CliError,
    input::{RenderRequest, Scalar, Source},
    io::{ReadSource, SourceError},
};
use crate::{
    assembly::{RenderConfig, Renderer},
    Field, Limits, Schema, Value,
};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use std::{collections::BTreeMap, rc::Rc};

pub(super) trait RendererFactory {
    fn create(&self, config: RenderConfig) -> Result<Renderer, CliError>;
}
pub(super) struct RenderTask<C, F> {
    pub source: Rc<C>,
    pub factory: F,
}
impl<C, F> Task for RenderTask<C, F>
where
    C: IoClient<Request = ReadSource, Response = String, Error = SourceError>,
    F: RendererFactory,
{
    type Input = RenderRequest;
    type Output = String;
    type Error = CliError;
    fn run(&self, request: RenderRequest) -> Result<String, CliError> {
        let limits = Limits::default();
        if request.bindings.len() > 128 {
            return Err(CliError::Usage("too many bindings".into()));
        }
        let mut fields = BTreeMap::new();
        let mut values = BTreeMap::new();
        for binding in request.bindings {
            let (schema, value) = match binding.value {
                Scalar::Text(v) => (Schema::Text, Value::Text(v)),
                Scalar::Int(v) => (Schema::Int, Value::Int(v)),
                Scalar::Float(v) => (Schema::Float, Value::Float(v)),
                Scalar::Bool(v) => (Schema::Bool, Value::Bool(v)),
                Scalar::Null => (Schema::Null, Value::Null),
            };
            if fields
                .insert(
                    binding.name.clone(),
                    Field {
                        schema,
                        required: true,
                    },
                )
                .is_some()
            {
                return Err(CliError::Usage("duplicate binding name".into()));
            }
            values.insert(binding.name, value);
        }
        let schema = Schema::Object {
            fields,
            allow_unknown: false,
        };
        let context = Value::Object(values);
        crate::schema::validate(&schema, &context, limits).map_err(CliError::Template)?;
        let source = match request.source {
            Source::Inline(source) => source,
            Source::File(path) => self
                .source
                .execute(ReadSource {
                    path,
                    max_bytes: limits.max_source_bytes,
                })
                .map_err(CliError::Source)?,
        };
        let renderer = self.factory.create(RenderConfig::Inline {
            source,
            schema,
            limits,
        })?;
        renderer.render(&context).map_err(CliError::Template)
    }
}

#[cfg(test)]
#[path = "task_test.rs"]
mod tests;
