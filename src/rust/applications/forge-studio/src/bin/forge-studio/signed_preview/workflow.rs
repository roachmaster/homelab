//! Exercise the same Studio worker frame, service dispatch, build poll and signed-file path as the host.
use super::{
    memory::{Artifacts, Store},
    preview_response, worker,
};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory};
use forge_studio::{
    artifact,
    boot::{self, Config, StudioArtifactRequest, StudioArtifactResponse},
    service::{Catalog, Project, Service},
    ui::{worker_cell, StudioWorkerCell},
};
use forge_ui_web::{component, generate::emit_html};
use serde_json::{json, Value};

pub(super) const ORIGIN: &str = "https://preview.example.invalid";
const KEY: &[u8] = b"studio-scenario-isolated-key";
pub(super) const PROJECT: &str = "lantern";
const REVISION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
type Reply = (u16, String, Vec<u8>);

pub(super) struct World {
    ui: StudioWorkerCell,
    service: Service<Store>,
    artifacts: Artifacts,
    process: MemoryProcessClient,
    pub(super) frame: Value,
    pub(super) build: Value,
    pub(super) link: String,
    pub(super) digest: String,
    pub(super) opened: Option<Reply>,
    pub(super) refused: Vec<Reply>,
    pub(super) refused_reads: Vec<usize>,
    pub(super) network_attempts: usize,
    effects: Vec<String>,
}

impl Default for World {
    fn default() -> Self {
        let factories = Registry::new()
            .register(
                boot::register_with(Config::default(), Store::default(), Artifacts::default())
                    .unwrap(),
            )
            .unwrap()
            .freeze()
            .unwrap()
            .into_factories()
            .1;
        let project = Project {
            node: "lab".into(),
            project: PROJECT.into(),
            revision: REVISION.into(),
            repository: "/memory/source".into(),
            directory: "preview".into(),
        };
        let catalog = Catalog {
            projects: [((project.node.clone(), project.project.clone()), project)].into(),
            max_builds: 1,
        };
        let process = MemoryProcessClient::new();
        process.push_exit(0, declared_archive(), []);
        Self {
            ui: worker_cell(),
            service: Service {
                store: factories.store.create().unwrap(),
                catalog,
                preview_origin: ORIGIN.into(),
                signing_key: KEY.to_vec(),
            },
            artifacts: factories.artifact.create().unwrap(),
            process,
            frame: Value::Null,
            build: Value::Null,
            link: String::new(),
            digest: String::new(),
            opened: None,
            refused: vec![],
            refused_reads: vec![],
            network_attempts: 0,
            effects: vec![],
        }
    }
}

// An input tree assembled solely from a typed Forge component. Model the bytes returned
// by git archive so the production reader, entry validation and zip writer all run.
fn declared_index() -> Vec<u8> {
    let mut html = String::new();
    emit_html(&component!(heading "preview-title", PROJECT), &mut html);
    html.into_bytes()
}
fn declared_archive() -> Vec<u8> {
    let data = declared_index();
    let mut header = [0u8; 512];
    let name = b"preview/index.html";
    header[..name.len()].copy_from_slice(name);
    header[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
    header[156] = b'0';
    header[148..156].fill(b' ');
    let sum: usize = header.iter().map(|&b| usize::from(b)).sum();
    header[148..156].copy_from_slice(format!("{:06o}\0 ", sum).as_bytes());
    let mut tar = header.to_vec();
    tar.extend_from_slice(&data);
    tar.resize(tar.len().next_multiple_of(512) + 1024, 0);
    tar
}

impl World {
    fn event(&mut self, event: Value) -> Value {
        let input = json!({"event": event,"now_ms":1000});
        let bytes = self
            .ui
            .dispatch_bytes(&serde_json::to_vec(&input).unwrap())
            .unwrap();
        self.frame = serde_json::from_slice(&bytes).unwrap();
        assert!(self.frame["error"].is_null(), "{}", self.frame);
        let effects = self.frame["effects"].as_array().unwrap();
        self.effects.extend(
            effects
                .iter()
                .map(|e| e["kind"].as_str().unwrap().to_owned()),
        );
        self.frame["effects"][0].clone()
    }

    fn dispatch(&self, destination: &str, effect: &Value) -> Value {
        let id = effect["request_id"].as_str().unwrap();
        self.service
            .dispatch(destination, id, effect)
            .map_err(|e| e.code)
            .unwrap()
            .1
    }

    pub(super) fn submit(&mut self) {
        let resume = self.event(json!({"kind":"resume"}));
        let list =
            self.event(json!({"kind":"paired","request_id":resume["request_id"],"catalog":{}}));
        let reply = self.dispatch("game.project.list", &list);
        self.event(reply);
        let submit = self.event(json!({"kind":"submit_build","idempotency_key":"fixture-1"}));
        let reply = self.dispatch("game.build.submit", &submit);
        assert_eq!(reply["build"]["state"], "queued");
        let timer = self.event(reply);
        assert_eq!(timer["kind"], "schedule_poll");
        let process = &self.process;
        let artifacts = &self.artifacts;
        assert_eq!(
            worker::poll(
                &self.service.store,
                &self.service.catalog,
                |project, revision| {
                    let archive = artifact::read_archive_with(
                        process,
                        &project.repository,
                        revision,
                        &project.directory,
                    )?;
                    artifact::build_from_archive(&archive, &project.directory)
                },
                |bytes| artifacts.publish(bytes)
            ),
            None
        );
        let poll =
            self.event(json!({"kind":"poll_build","build_revision":timer["build_revision"]}));
        let reply = self.dispatch("game.build.get", &poll);
        self.build = reply["build"].clone();
        self.event(reply);
    }

    fn issue(&mut self) {
        let effect = self.event(json!({"kind":"open_preview"}));
        let reply = self.dispatch("game.artifact.get", &effect);
        self.digest = reply["artifact"]["sha256"].as_str().unwrap().to_string();
        let navigate = self.event(reply);
        assert_eq!(navigate["kind"], "navigate");
        self.link = navigate["url"].as_str().unwrap().to_string();
    }

    fn open(&mut self, url: &str, now: Option<i64>) -> Reply {
        let Some(path) = url.strip_prefix(&format!("{ORIGIN}/")) else {
            self.network_attempts += 1;
            panic!("unexpected external navigation")
        };
        preview_response(&format!("/{path}"), KEY, now, |digest| {
            match self
                .artifacts
                .execute(StudioArtifactRequest::ReadPreviewFile {
                    build_id: digest.into(),
                    rel_path: "preview.zip".into(),
                })
                .ok()?
            {
                StudioArtifactResponse::Bytes(bytes) => Some(bytes),
                _ => None,
            }
        })
    }

    pub(super) fn visit(&mut self) {
        self.issue();
        self.opened = Some(self.open(&self.link.clone(), None));
    }

    pub(super) fn exercise_refusals(&mut self) {
        self.issue();
        let (expiry, _) = self.token().split_once('.').unwrap();
        let issued_at = expiry.parse::<i64>().unwrap() - artifact::LINK_SECONDS;
        let expired_token = artifact::sign(
            KEY,
            &self.digest,
            Some(issued_at - artifact::LINK_SECONDS - 1),
        );
        let expired = self.link.replace(self.token(), &expired_token);
        let altered = self.link.replace(&self.digest, &"0".repeat(64));
        for url in [&altered, &expired] {
            let before = self.artifacts.reads.borrow().len();
            let reply = self.open(url, Some(issued_at));
            self.refused.push(reply);
            self.refused_reads
                .push(self.artifacts.reads.borrow().len() - before);
        }
        self.visit();
        assert_ne!(self.link, expired);
        assert_ne!(self.link, altered);
    }

    pub(super) fn token(&self) -> &str {
        self.link.rsplit('/').nth(1).unwrap()
    }
    pub(super) fn verified_link(&self) -> bool {
        self.link
            .starts_with(&format!("{ORIGIN}/preview/{}/", self.digest))
            && artifact::valid_signature(KEY, &self.digest, self.token(), None)
    }
    pub(super) fn generated(&self) -> bool {
        let bytes = self.artifacts.published.borrow();
        let end = &bytes[bytes.len() - 22..];
        // Exactly one member, with the generated name and bytes. No extra script can be present.
        end.starts_with(b"PK\x05\x06")
            && u16::from_le_bytes([end[10], end[11]]) == 1
            && artifact::asset(&bytes, "index.html")
                .is_some_and(|(_, body)| body == declared_index())
    }
    pub(super) fn matches_build(&self) -> bool {
        let bytes = self.artifacts.published.borrow();
        self.opened.as_ref().is_some_and(|(status, kind, body)| {
            *status == 200 && kind.starts_with("text/html") && *body == declared_index()
        }) && self.digest == self.build["artifact"]["sha256"]
            && self.digest == artifact::sha256_hex(&bytes)
            && self.artifacts.reads.borrow().last() == Some(&(self.digest.clone(), bytes.len()))
    }
    pub(super) fn expiry_visible(&self) -> bool {
        let sec = self
            .token()
            .split('.')
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap();
        let expected = format!(
            "Preview link expires at {:02}:{:02}:{:02} UTC.",
            sec / 3600 % 24,
            sec / 60 % 60,
            sec % 60
        );
        self.frame["view"]["texts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == "studio-preview-expiry" && v["text"] == expected)
            && self.frame["view"]["visibility"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["id"] == "studio-preview-expiry" && v["visible"] == true)
    }
    pub(super) fn memory_only(&self) -> bool {
        let p = self.service.catalog.projects.values().next().unwrap();
        self.network_attempts == 0
            && self.effects
                == [
                    "resume",
                    "game_project_list",
                    "game_build_submit",
                    "schedule_poll",
                    "game_build_get",
                    "game_artifact_get",
                    "navigate",
                ]
            && self.process.recorded_requests()
                == [artifact::archive_request(
                    &p.repository,
                    REVISION,
                    &p.directory,
                )]
            && self.process.remaining_responses() == 0
            && self.service.store.calls.borrow().len() == 6
            && self.artifacts.reads.borrow().len() == 1
            && self.matches_build()
    }
}
