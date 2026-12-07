//! Route registration and descriptor lookup for the local command catalog.
use super::{
    Application, BootstrapError, Command, CommandInfo, CommandKind, Context, LocalAdmission,
    Output, RunError,
};
use forge_core::bridge::{Bridge, RegistryBuilder};
use forge_core::command::{validate_descriptors, CommandDescriptor, DescribeCommand};
use forge_core::ingress::RouteKey;
use std::cell::Cell;

forge_macros::render_template!(
    "control-plane/forge-local/resources/discover_commands.yaml",
    "kernel/forge-core/templates/command_catalog.tmpl",
    "kernel/forge-core/resources/command_catalog.schema.yaml",
);

pub(crate) fn descriptor_for(
    source: &impl DescribeCommand,
    name: &'static str,
) -> Result<&'static CommandDescriptor, BootstrapError> {
    let descriptors = source.descriptors();
    validate_descriptors(descriptors).map_err(BootstrapError::Descriptor)?;
    descriptors
        .iter()
        .find(|d| d.name == name)
        .ok_or(BootstrapError::MissingDescriptor(name))
}

type Routes = RegistryBuilder<'static, Command, Context, Output, RunError>;

pub(crate) struct Bindings {
    routes: Routes,
    pub(super) commands: Vec<CommandInfo>,
}
impl Bindings {
    pub(super) fn new() -> Self {
        Self {
            routes: Routes::new(),
            commands: Vec::new(),
        }
    }
    pub(crate) fn register<F>(
        &mut self,
        descriptor: &'static CommandDescriptor,
        kind: CommandKind,
        handler: F,
    ) -> Result<(), BootstrapError>
    where
        F: Fn(Command, &Context) -> Result<Output, RunError> + 'static,
    {
        descriptor.validate().map_err(BootstrapError::Descriptor)?;
        let route = RouteKey::new(descriptor.name, 1).map_err(BootstrapError::Header)?;
        self.routes
            .register(route.clone(), kind, handler)
            .map_err(BootstrapError::Routes)?;
        // There is no second independent menu-registration path; failed routes add no metadata.
        self.commands.push(CommandInfo {
            route,
            kind,
            descriptor,
        });
        Ok(())
    }
    pub(super) fn finish(mut self) -> Result<Application, BootstrapError> {
        self.register(
            descriptor_for(&DiscoverCommands, "system.commands")?,
            CommandKind::Commands,
            |command, context| match command {
                Command::Commands => Ok(Output::Commands(context.commands.clone())),
                _ => Err(RunError::UnexpectedCommand),
            },
        )?;
        self.commands.sort_by(|a, b| a.route.cmp(&b.route));
        Ok(Application {
            bridge: Bridge::new(self.routes.freeze(), LocalAdmission),
            context: Context {
                commands: self.commands,
                #[cfg(feature = "jobs")]
                principal: crate::jobs::LocalPrincipal::new("local-process")
                    .expect("valid local principal"),
            },
            request_number: Cell::new(0),
        })
    }
}
