use super::super::run::{run_command, session};
use crate::terminal::console::StreamConsole;
use crate::{
    Application, LocalConfig, NodeConfigError, NodeError, NodeFactories, NodeRequest, NodeResponse,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use std::{cell::Cell, ffi::OsString, io::Cursor, rc::Rc};

struct CountingNode(Rc<Cell<usize>>);
impl IoClient for CountingNode {
    type Request = NodeRequest;
    type Response = NodeResponse;
    type Error = NodeError;
    fn execute(&self, _: NodeRequest) -> Result<NodeResponse, NodeError> {
        self.0.set(self.0.get() + 1);
        Err(NodeError::Unavailable(
            "help must not invoke this collector".into(),
        ))
    }
}
#[test]
fn help_reads_admitted_descriptors_without_running_capability_clients() {
    let creates = Rc::new(Cell::new(0));
    let calls = Rc::new(Cell::new(0));
    let (factory_creates, client_calls) = (creates.clone(), calls.clone());
    let app = Application::bootstrap_with_node_registrar(LocalConfig::default(), move |_| {
        PreparedGroup::new(
            "test.node",
            &["system.node.client"],
            &[],
            NodeFactories {
                client: move || {
                    factory_creates.set(factory_creates.get() + 1);
                    Ok::<_, NodeError>(CountingNode(client_calls.clone()))
                },
            },
        )
        .map_err(NodeConfigError::Registration)
    })
    .unwrap();
    assert_eq!(
        creates.get(),
        1,
        "startup factory still constructs the host"
    );
    let console = StreamConsole::new(Cursor::new(Vec::<u8>::new()), Vec::new(), Vec::new());
    for args in [
        vec!["help"],
        vec!["help", "node.info"],
        vec!["node.status", "--help"],
        vec!["node.info", "-h"],
    ] {
        assert!(run_command(
            &app,
            args.into_iter().map(OsString::from).collect(),
            false,
            &console
        )
        .is_ok());
    }
    let console = StreamConsole::new(
        Cursor::new(b"node.info --help\nhelp node.status\nexit\n"),
        Vec::new(),
        Vec::new(),
    );
    assert_eq!(session(&app, &console).ok(), Some(0));
    assert_eq!(calls.get(), 0);
    assert_eq!(creates.get(), 1);
}
