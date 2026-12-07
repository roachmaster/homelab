use super::HEAD;
use crate::publication::publication_clients::{CommandExecutor, PublicationResult};
use serde_json::Value;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};

struct CommandStep {
    command: Vec<String>,
    input: Option<Value>,
    response: PublicationResult<Vec<u8>>,
}

#[derive(Clone, Default)]
pub(super) struct Commands(Arc<Mutex<VecDeque<CommandStep>>>);

impl Commands {
    fn expect(&self, command: Vec<String>, response: PublicationResult<Vec<u8>>) {
        self.0.lock().unwrap().push_back(CommandStep {
            command,
            input: None,
            response,
        });
    }

    pub(super) fn git(&self, path: Option<&Path>, args: &[&str], response: impl Into<Vec<u8>>) {
        let mut command = vec!["/usr/bin/git".to_string()];
        if let Some(path) = path {
            command.extend(["-C".to_string(), path.to_string_lossy().into_owned()]);
        }
        command.extend(args.iter().map(|arg| (*arg).to_string()));
        self.expect(command, Ok(response.into()));
    }

    pub(super) fn gh(
        &self,
        method: &str,
        path: &str,
        input: Option<Value>,
        response: PublicationResult<Vec<u8>>,
    ) {
        self.0.lock().unwrap().push_back(CommandStep {
            command: vec![
                "/usr/bin/gh".to_string(),
                method.to_string(),
                path.to_string(),
            ],
            input,
            response,
        });
    }

    pub(super) fn complete(&self) {
        let steps = self.0.lock().unwrap();
        assert!(
            steps.is_empty(),
            "expected command was not reached: {:?}",
            steps.front().map(|step| &step.command)
        );
    }
}

impl CommandExecutor for Commands {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        assert!(cwd.is_none());
        let actual = match argv[0].as_str() {
            "/usr/bin/git" => {
                assert_eq!(
                    &argv[1..9],
                    [
                        "-c",
                        "core.hooksPath=/dev/null",
                        "-c",
                        "core.fsmonitor=false",
                        "-c",
                        "commit.gpgSign=false",
                        "-c",
                        "credential.helper=",
                    ]
                );
                let args = if argv.get(9).map(String::as_str) == Some("-c") {
                    assert_eq!(
                        argv[10],
                        "credential.helper=/usr/bin/gh auth git-credential"
                    );
                    &argv[11..]
                } else {
                    &argv[9..]
                };
                std::iter::once(argv[0].clone())
                    .chain(args.iter().cloned())
                    .collect()
            }
            "/usr/bin/gh" => {
                assert_eq!(&argv[1..5], ["api", "--hostname", "github.com", "--method"]);
                assert_eq!(
                    &argv[6..8],
                    ["--header", "Accept: application/vnd.github+json"]
                );
                if data.is_some() {
                    assert_eq!(&argv[9..], ["--input", "-"]);
                } else {
                    assert_eq!(argv.len(), 9);
                }
                vec![argv[0].clone(), argv[5].clone(), argv[8].clone()]
            }
            program => panic!("unexpected publication command {program}"),
        };
        let step = self.0.lock().unwrap().pop_front().unwrap_or_else(|| {
            panic!("unexpected publication command: {argv:?}");
        });
        assert_eq!(step.command, actual);
        match (step.input, data) {
            (None, None) => {}
            (Some(fields), Some(body)) => {
                let payload: Value = serde_json::from_slice(body).unwrap();
                for (key, value) in fields.as_object().unwrap() {
                    assert_eq!(&payload[key], value, "wrong PR input {key}");
                }
                assert!(payload["title"]
                    .as_str()
                    .unwrap()
                    .starts_with("Forge implementation "));
                assert!(payload["body"].as_str().unwrap().contains(HEAD));
            }
            _ => panic!("unexpected publication command input"),
        }
        step.response
    }
}
