use super::super::{
    application, catalog, input,
    io::{ConsoleRequest, ReadSource, SourceError},
    runner::run_with,
};
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::io_client::IoClient;
use std::{cell::RefCell, ffi::OsString, rc::Rc};

#[derive(Clone)]
struct SourceProbe(Rc<RefCell<Vec<ReadSource>>>);
impl IoClient for SourceProbe {
    type Request = ReadSource;
    type Response = String;
    type Error = SourceError;
    fn execute(&self, request: ReadSource) -> Result<String, SourceError> {
        self.0.borrow_mut().push(request);
        Ok("{{ name.to_uppercase() }}".into())
    }
}
#[derive(Default)]
struct ConsoleProbe {
    output: RefCell<Vec<String>>,
    errors: RefCell<Vec<String>>,
    fail: Option<std::io::ErrorKind>,
}
impl IoClient for ConsoleProbe {
    type Request = ConsoleRequest;
    type Response = ();
    type Error = std::io::Error;
    fn execute(&self, request: ConsoleRequest) -> std::io::Result<()> {
        match request {
            ConsoleRequest::Output(text) => {
                if let Some(kind) = self.fail {
                    return Err(std::io::Error::from(kind));
                }
                self.output.borrow_mut().push(text);
            }
            ConsoleRequest::Diagnostic(text) => self.errors.borrow_mut().push(text),
        }
        Ok(())
    }
}
fn args(text: &[&str]) -> Vec<OsString> {
    text.iter().map(OsString::from).collect()
}
#[test]
fn admitted_file_task_prepares_request_and_preserves_exact_output() {
    let reads = Rc::new(RefCell::new(Vec::new()));
    let console = ConsoleProbe::default();
    let code = run_with(
        args(&[
            "render",
            "--template-file",
            "file.forge",
            "--text",
            "name=Forge",
        ]),
        SourceProbe(reads.clone()),
        &console,
    );
    assert_eq!(code, 0);
    assert_eq!(*console.output.borrow(), ["FORGE"]);
    let calls = reads.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].path, std::path::PathBuf::from("file.forge"));
    assert_eq!(
        calls[0].max_bytes,
        crate::Limits::default().max_source_bytes
    );
}
#[test]
fn rejected_headers_and_mismatched_payloads_never_read_files() {
    let reads = Rc::new(RefCell::new(Vec::new()));
    let app = application::Application::bootstrap(SourceProbe(reads.clone())).unwrap();
    for (route, version, allowed, mismatch) in [
        (catalog::RENDER_ROUTE, 1, false, false),
        ("missing", 1, true, false),
        (catalog::RENDER_ROUTE, 2, true, false),
        (catalog::RENDER_ROUTE, 1, true, true),
    ] {
        let command = if mismatch {
            input::Command::Methods
        } else {
            input::parse(args(&["render", "--template-file", "never-read"]))
                .unwrap()
                .command
        };
        let header = Header::new(RouteKey::new(route, version).unwrap(), "test").unwrap();
        assert!(app
            .bridge
            .dispatch(Envelope::new(header, command), &allowed)
            .is_err());
    }
    assert!(reads.borrow().is_empty());
}
#[test]
fn help_methods_and_bad_input_never_acquire_source_or_emit_partial_render() {
    for arguments in [
        vec!["render", "--template-file", "never-read", "--help"],
        vec!["methods"],
        vec!["--help"],
    ] {
        let reads = Rc::new(RefCell::new(Vec::new()));
        let console = ConsoleProbe::default();
        assert_eq!(
            run_with(args(&arguments), SourceProbe(reads.clone()), &console),
            0
        );
        assert!(reads.borrow().is_empty());
        assert_eq!(console.output.borrow().len(), 1);
    }
    let reads = Rc::new(RefCell::new(Vec::new()));
    let console = ConsoleProbe::default();
    assert_eq!(
        run_with(
            args(&["render", "--template-file", "never-read", "--int", "n=bad"]),
            SourceProbe(reads.clone()),
            &console
        ),
        2
    );
    assert!(reads.borrow().is_empty());
    assert!(console.output.borrow().is_empty());
    let console = ConsoleProbe::default();
    assert_eq!(
        run_with(
            args(&["render", "--template", "literal then {{missing}}"]),
            SourceProbe(reads),
            &console
        ),
        1
    );
    assert!(console.output.borrow().is_empty());
}
#[test]
fn output_broken_pipe_is_quiet_success_other_write_errors_fail() {
    for (kind, expected) in [
        (std::io::ErrorKind::BrokenPipe, 0),
        (std::io::ErrorKind::PermissionDenied, 1),
    ] {
        let console = ConsoleProbe {
            fail: Some(kind),
            ..ConsoleProbe::default()
        };
        assert_eq!(
            run_with(args(&["--help"]), SourceProbe(Rc::default()), &console),
            expected
        );
        assert_eq!(console.errors.borrow().is_empty(), expected == 0);
    }
}
#[test]
fn source_error_is_not_retried_and_has_no_stdout() {
    struct FailingSource(Rc<RefCell<usize>>);
    impl IoClient for FailingSource {
        type Request = ReadSource;
        type Response = String;
        type Error = SourceError;
        fn execute(&self, _: ReadSource) -> Result<String, SourceError> {
            *self.0.borrow_mut() += 1;
            Err(SourceError::Io(std::io::Error::from(
                std::io::ErrorKind::PermissionDenied,
            )))
        }
    }
    let calls = Rc::new(RefCell::new(0));
    let console = ConsoleProbe::default();
    assert_eq!(
        run_with(
            args(&["render", "--template-file", "denied"]),
            FailingSource(calls.clone()),
            &console
        ),
        1
    );
    assert_eq!(*calls.borrow(), 1);
    assert!(console.output.borrow().is_empty());
    assert!(console.errors.borrow()[0].contains("template file"));
}
