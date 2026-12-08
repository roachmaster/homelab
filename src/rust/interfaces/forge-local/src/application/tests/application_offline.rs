use super::super::bindings::DiscoverCommands;
use super::super::*;
use forge_core::command::{
    ArgumentDescriptor, CommandDescriptor, DataType, DescribeCommand, Presence,
};
#[test]
fn failed_binding_does_not_add_or_replace_discovery_metadata() {
    let mut b = Bindings::new();
    static FIRST: CommandDescriptor = CommandDescriptor {
        name: "test",
        help: "first",
        arguments: &[],
    };
    static SECOND: CommandDescriptor = CommandDescriptor {
        name: "test",
        help: "second",
        arguments: &[],
    };
    b.register(&FIRST, CommandKind::Commands, |_, _| {
        Ok(Output::Commands(vec![]))
    })
    .unwrap();
    assert!(b
        .register(&SECOND, CommandKind::NodeInfo, |_, _| Err(
            RunError::UnexpectedCommand
        ))
        .is_err());
    assert_eq!(b.commands.len(), 1);
    assert_eq!(b.commands[0].descriptor.help, "first");
    let app = b.finish().unwrap();
    assert!(matches!(
        app.invoke(RouteKey::new("test", 1).unwrap(), Command::Commands),
        Ok(Output::Commands(_))
    ));
}
#[test]
fn invalid_descriptor_rejects_before_binding_or_catalog_change() {
    static BAD: CommandDescriptor = CommandDescriptor {
        name: "invalid",
        help: "Duplicate fields are not a valid command",
        arguments: &[
            ArgumentDescriptor {
                name: "path",
                help: "First",
                data_type: DataType::Path,
                presence: Presence::Required,
            },
            ArgumentDescriptor {
                name: "path",
                help: "Second",
                data_type: DataType::Text,
                presence: Presence::Required,
            },
        ],
    };
    let mut bindings = Bindings::new();
    assert!(matches!(
        bindings.register(&BAD, CommandKind::Commands, |_, _| panic!("must not run")),
        Err(BootstrapError::Descriptor(_))
    ));
    assert!(bindings.commands.is_empty());
    static BAD_ROUTE: CommandDescriptor = CommandDescriptor {
        name: "invalid route",
        help: "Metadata grammar is transport-neutral",
        arguments: &[],
    };
    assert!(matches!(
        bindings.register(&BAD_ROUTE, CommandKind::Commands, |_, _| panic!(
            "must not run"
        )),
        Err(BootstrapError::Header(_))
    ));
    assert!(bindings.commands.is_empty());
    let app = bindings.finish().unwrap();
    assert!(matches!(
        app.invoke(RouteKey::new("invalid", 1).unwrap(), Command::Commands),
        Err(AppError::Dispatch(DispatchError::UnknownRoute(_)))
    ));
}

#[test]
fn missing_or_ambiguous_operation_never_registers_a_fallback() {
    assert!(matches!(
        descriptor_for(&DiscoverCommands, "not.a.command"),
        Err(BootstrapError::MissingDescriptor(_))
    ));
    struct Ambiguous;
    impl DescribeCommand for Ambiguous {
        fn descriptors(&self) -> &'static [CommandDescriptor] {
            &[
                CommandDescriptor {
                    name: "same",
                    help: "First",
                    arguments: &[],
                },
                CommandDescriptor {
                    name: "same",
                    help: "Second",
                    arguments: &[],
                },
            ]
        }
    }
    assert!(matches!(
        descriptor_for(&Ambiguous, "same"),
        Err(BootstrapError::Descriptor(_))
    ));
    // Discovery is intentionally described without implementing Task.
    assert_eq!(
        descriptor_for(&DiscoverCommands, "system.commands")
            .unwrap()
            .arguments,
        &[]
    );
}
