use super::super::{
    error::CliError,
    input::{Binding, RenderRequest, Scalar, Source},
    io::{ReadSource, SourceError},
    task::{RenderTask, RendererFactory},
};
use crate::{
    assembly::{register_renderer, RenderConfig, Renderer},
    MethodRegistry, Value,
};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_core::task::Task;
use std::{cell::RefCell, rc::Rc};

struct SourceProbe {
    order: Rc<RefCell<Vec<&'static str>>>,
    fail: bool,
}
impl IoClient for SourceProbe {
    type Request = ReadSource;
    type Response = String;
    type Error = SourceError;
    fn execute(&self, _: ReadSource) -> Result<String, SourceError> {
        self.order.borrow_mut().push("read");
        if self.fail {
            Err(SourceError::InvalidUtf8)
        } else {
            Ok("{{ name.decorate() }}".into())
        }
    }
}
struct FactoryProbe {
    order: Rc<RefCell<Vec<&'static str>>>,
    fail: bool,
}
impl RendererFactory for FactoryProbe {
    fn create(&self, config: RenderConfig) -> Result<Renderer, CliError> {
        self.order.borrow_mut().push("create");
        if self.fail {
            return Err(CliError::Template(crate::TemplateError::Configuration(
                "factory test failure",
            )));
        }
        let mut methods = MethodRegistry::new();
        methods
            .register("decorate", |value| match value {
                Value::Text(text) => Ok(Value::Text(format!("[{text}]"))),
                _ => Err(crate::TemplateError::Method {
                    name: "decorate".into(),
                    reason: "text required".into(),
                }),
            })
            .unwrap();
        let group = register_renderer("test.renderer", config, methods).unwrap();
        let ((), factory) = Registry::new()
            .register(group)
            .unwrap()
            .freeze()
            .unwrap()
            .into_factories();
        factory.create().map_err(CliError::Template)
    }
}
fn request(name: &str) -> RenderRequest {
    RenderRequest {
        source: Source::File("fake.forge".into()),
        bindings: vec![Binding {
            name: name.into(),
            value: Scalar::Text("Forge".into()),
        }],
    }
}
#[test]
fn factory_is_injected_called_once_after_read_and_preserves_custom_methods() {
    let order = Rc::new(RefCell::new(Vec::new()));
    let task = RenderTask {
        source: Rc::new(SourceProbe {
            order: order.clone(),
            fail: false,
        }),
        factory: FactoryProbe {
            order: order.clone(),
            fail: false,
        },
    };
    assert_eq!(task.run(request("name")).unwrap(), "[Forge]");
    assert_eq!(*order.borrow(), ["read", "create"]);
}
#[test]
fn invalid_context_and_source_failure_do_not_construct_renderer() {
    for invalid in [true, false] {
        let order = Rc::new(RefCell::new(Vec::new()));
        let task = RenderTask {
            source: Rc::new(SourceProbe {
                order: order.clone(),
                fail: !invalid,
            }),
            factory: FactoryProbe {
                order: order.clone(),
                fail: false,
            },
        };
        assert!(task
            .run(request(if invalid { "bad.name" } else { "name" }))
            .is_err());
        assert_eq!(*order.borrow(), if invalid { vec![] } else { vec!["read"] });
    }
}
#[test]
fn construction_failure_is_typed_and_not_retried() {
    let order = Rc::new(RefCell::new(Vec::new()));
    let task = RenderTask {
        source: Rc::new(SourceProbe {
            order: order.clone(),
            fail: false,
        }),
        factory: FactoryProbe {
            order: order.clone(),
            fail: true,
        },
    };
    assert!(matches!(
        task.run(request("name")),
        Err(CliError::Template(crate::TemplateError::Configuration(
            "factory test failure"
        )))
    ));
    assert_eq!(*order.borrow(), ["read", "create"]);
}
