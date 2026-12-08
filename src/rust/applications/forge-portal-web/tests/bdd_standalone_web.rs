//! Run the standalone status page's real reducer and generated declarations against
//! the header-routed HTTP bridge. Both ends use in-process ports without an IDE session.
#[path = "../../../ui/forge-ui-web/tests/support/status_page.rs"]
mod status_page;
use forge_core::ingress::Payload;
use forge_scene::bdd::{ensure, verify, Steps};
use forge_ui_web::WasmWorkerCell;
use forge_web_host::{
    dispatch::{Bridge, DispatchConfig, DispatchContext, DispatchReply, DISPATCH_PATH},
    http::{Rejection, Request},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use status_page::{assets::build_status_bundle, StatusPageModel};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const FEATURE: &str =
    include_str!("../../../authoring/forge-scene/features/saga_standalone_web_dispatch.feature");
const ORIGIN: &str = "https://status.example.invalid";
const DESTINATION: &str = "status.snapshot";

#[derive(Deserialize, Serialize, Debug)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    FetchStatus { request_id: String },
    ClearStatus { request_id: String },
}
#[derive(PartialEq, Eq, Debug)]
enum Kind {
    Fetch,
    Clear,
}
impl Payload for Command {
    type Kind = Kind;
    fn kind(&self) -> Kind {
        match self {
            Self::FetchStatus { .. } => Kind::Fetch,
            Self::ClearStatus { .. } => Kind::Clear,
        }
    }
}

struct World {
    worker: WasmWorkerCell<StatusPageModel>,
    bridge: Bridge<Command>,
    completed: Rc<RefCell<Vec<String>>>,
    requests: Vec<Request>,
    html: String,
    config: Value,
    view: Value,
    saved: Option<Value>,
    rejected: Option<(String, Rejection)>,
}
impl Default for World {
    fn default() -> Self {
        let completed = Rc::new(RefCell::new(Vec::new()));
        let handled = Rc::clone(&completed);
        let mut builder = Bridge::<Command>::builder();
        builder
            .register_route(DESTINATION, Kind::Fetch, move |payload, context| {
                let Command::FetchStatus { request_id } = payload else {
                    return Err(Rejection::Invalid);
                };
                if request_id != context.request_id {
                    return Err(Rejection::Invalid);
                }
                handled.borrow_mut().push(request_id.clone());
                Ok(DispatchReply::event(json!({
                    "kind":"snapshot_loaded","request_id":request_id,"summary_md":"Service report",
                    "services":[{"id":"gateway","name":"Gateway","healthy":true,"detail":"Ready"}]
                })))
            })
            .unwrap();
        Self {
            worker: WasmWorkerCell::new(),
            bridge: builder.build(|_, _| Ok(())),
            completed,
            requests: vec![],
            html: String::new(),
            config: Value::Null,
            view: Value::Null,
            saved: None,
            rejected: None,
        }
    }
}

impl World {
    fn render(&mut self) {
        let assets = build_status_bundle("open");
        self.html = String::from_utf8(assets.files["index.html"].clone()).unwrap();
        let generated = std::str::from_utf8(&assets.files["worker.js"]).unwrap();
        let config = generated
            .lines()
            .next()
            .unwrap()
            .strip_prefix("const CONFIG=")
            .unwrap()
            .strip_suffix(';')
            .unwrap();
        self.config = serde_json::from_str(config).unwrap();
        let initial_event = self.config["initial_event"].clone();
        assert!(self.event(json!({"kind":initial_event})).is_empty());
    }
    fn event(&mut self, event: Value) -> Vec<Value> {
        let bytes = serde_json::to_vec(&json!({"now_ms":1000,"event":event})).unwrap();
        let output: Value =
            serde_json::from_slice(&self.worker.dispatch_bytes(&bytes).unwrap()).unwrap();
        assert!(output["error"].is_null(), "{output}");
        self.view = output["view"].clone();
        output["effects"]
            .as_array()
            .expect("typed effect list")
            .clone()
    }
    fn click(&mut self, mismatch: bool) {
        // Use the rendered action and the destination emitted by the declared transport.
        let button = self.view["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["id"] == "refresh-status")
            .unwrap();
        assert_eq!(button["disabled"], false);
        let action = button["action"].clone();
        assert!(self.html.contains(&format!(
            "data-action=\"{}\"",
            action["kind"].as_str().unwrap()
        )));
        let [mut effect]: [Value; 1] = self
            .event(action)
            .try_into()
            .expect("one action must issue exactly one effect");
        let binding = self.config["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["kind"] == effect["kind"])
            .unwrap();
        let destination = binding["headers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["name"] == "Forge-Destination")
            .unwrap()["literal"]
            .as_str()
            .unwrap();
        let id = effect["request_id"].as_str().unwrap().to_owned();
        if mismatch {
            effect["kind"] = json!("clear_status")
        }
        let request = Request {
            method: "POST".into(),
            path: DISPATCH_PATH.into(),
            headers: [
                ("origin", ORIGIN),
                ("content-type", "application/json"),
                ("forge-envelope-version", "1"),
                ("forge-contract-version", "1"),
                ("forge-destination", destination),
                ("forge-request-id", &id),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect(),
            body: serde_json::to_vec(&effect).unwrap(),
        };
        self.requests.push(request);
        let request = self.requests.last().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let response = self.bridge.handle_http_with(
            request,
            &DispatchConfig::new(ORIGIN, 4096),
            &AtomicBool::new(false),
            deadline,
            |head| {
                let context = DispatchContext {
                    authenticated: false,
                    trusted_proxy: false,
                    csrf_valid: false,
                    request_id: head.request_id().into(),
                    target: None,
                    expiry: None,
                    deadline,
                };
                (head.header, context)
            },
        );
        match response {
            Ok(response) => {
                assert_eq!(response.status, 200);
                let body: Value = serde_json::from_slice(&response.body).unwrap();
                assert!(
                    self.event(body["event"].clone()).is_empty(),
                    "settled response attempted another effect"
                );
            }
            Err(error) => {
                assert_eq!(error, Rejection::Invalid);
                self.rejected = Some((id.clone(), error));
                let failed =
                    json!({"kind":"network_failed","request_id":id,"category":"invalid_response"});
                assert!(
                    self.event(failed).is_empty(),
                    "refused command attempted another effect"
                );
            }
        }
    }
    fn text(&self, id: &str) -> Option<&str> {
        self.view["texts"]
            .as_array()?
            .iter()
            .find(|v| v["id"] == id)?["text"]
            .as_str()
    }
    fn reply_visible(&self) -> bool {
        self.text("status-banner") == Some("1 of 1 services healthy")
            && self.view["lists"][0]["rows"][0]["label"] == "Gateway"
    }
    fn content(&self) -> Value {
        json!([
            self.view["lists"],
            self.view["tables"],
            self.view["sources"]
        ])
    }
    fn memory_only(&self) -> bool {
        // The bridge is the entire transport. The trace includes every requested endpoint
        // and every completed command; exactly one exchange reaches the memory handler.
        self.requests.len() == 1
            && self.requests.iter().all(|r| {
                r.method == "POST"
                    && r.path == DISPATCH_PATH
                    && r.headers["origin"] == ORIGIN
                    && r.headers["forge-destination"] == DESTINATION
            })
            && self.completed.borrow().as_slice()
                == [self.requests[0].headers["forge-request-id"].clone()]
            && self.reply_visible()
    }
}

#[test]
fn standalone_web_dispatch() {
    let steps = Steps::new()
        .given(
            "the standalone web page can render its content from in-memory ui doubles",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the page may open without an IDE session or editor surface",
            |_, _| Ok(()),
        )
        .when("a visitor opens the standalone page address", |w, _| {
            w.render();
            Ok(())
        })
        .then(
            "the seeded heading and primary action are visible on the page",
            |w, _| {
                ensure(
                    w.html.contains("<h1>Service Status</h1>")
                        && w.html.contains("data-action=\"refresh\"")
                        && w.view["buttons"][0]["disabled"] == false,
                    "missing heading or enabled primary action",
                )
            },
        )
        .then(
            "no Agents, Workbench, Home, or Design IDE surface is visible",
            |w, _| {
                ensure(
                    ["Agents", "Workbench", "Home", "Design"]
                        .iter()
                        .all(|name| !w.html.contains(&format!(">{name}<"))),
                    "IDE navigation in standalone document",
                )
            },
        );
    let steps = steps.given(
            "the standalone page can send one typed command to POST /forge/v1/dispatch",
            |w, _| {
                w.render();
                Ok(())
            },
        )
        .given(
            "the in-memory dispatch double can record the header destination with its typed payload",
            |_, _| Ok(()),
        )
        .when(
            "a visitor activates the primary action once",
            |w, _| {
                w.click(false);
                Ok(())
            },
        )
        .then(
            "the dispatch double holds exactly one recorded request for the declared destination",
            |w, _| {
                ensure(
                    w.requests.len()==1
                        && w.requests[0].method=="POST"
                        && w.requests[0].path=="/forge/v1/dispatch"
                        && w.requests[0].headers["forge-destination"]==DESTINATION,
                    "incorrect endpoint or request count",
                )
            },
        )
        .then(
            "the recorded destination and payload variant agree",
            |w, _| {
                ensure(
                    serde_json::from_slice::<Command>(&w.requests[0].body).unwrap().kind()==Kind::Fetch
                        && w.requests[0].headers["forge-destination"]==DESTINATION,
                    "incorrect payload variant",
                )
            },
        )
        .then(
            "the page shows the correlated reply outcome for that request",
            |w, _| {
                ensure(
                    w.reply_visible(),
                    "reply outcome missing",
                )
            },
        )
        .then(
            "the recorded request id matches the displayed reply correlation",
            |w, _| {
                ensure(
                    w.text("status-correlation")==Some(w.requests[0].headers["forge-request-id"].as_str()),
                    "request id mismatch",
                )
            },
        );
    let steps = steps.given(
            "the dispatch double can check header and payload agreement before recording an effect",
            |w, _| {
                w.render();
                w.click(false);
                Ok(())
            },
        )
        .given(
            "the standalone page can display a refusal without changing its settled content",
            |w, _| {
                w.saved=Some(w.content());
                Ok(())
            },
        )
        .when(
            "a visitor submits a command whose payload variant disagrees with its header destination",
            |w, _| {
                w.click(true);
                Ok(())
            },
        )
        .then(
            "the page shows the refusal for the submitted request",
            |w, _| {
                ensure(
                    w.rejected.as_ref().is_some_and(|(id,e)|*e==Rejection::Invalid
                        && w.text("status-correlation")==Some(id))
                        && w.text("status-banner").unwrap().contains("failed"),
                    "missing correlated refusal",
                )
            },
        )
        .then(
            "the dispatch double holds no completed effect for the refused request",
            |w, _| {
                ensure(
                    w.completed.borrow().len()==1
                        && !w.completed.borrow().contains(&w.requests[1].headers["forge-request-id"]),
                    "refused request reached the effect",
                )
            },
        )
        .then(
            "the previously displayed content remains unchanged on the page",
            |w, _| {
                ensure(
                    w.saved==Some(w.content())
                        && w.view["lists"][0]["rows"][0]["label"]=="Gateway",
                    "settled content changed",
                )
            },
        );
    let steps = steps
        .given(
            "the standalone page needs only in-memory ui and dispatch doubles to complete a visit",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the doubles may count every external call attempted during the visit",
            |_, _| Ok(()),
        )
        .when(
            "a visitor renders the page and completes one dispatch round-trip",
            |w, _| {
                w.render();
                w.click(false);
                Ok(())
            },
        )
        .then(
            "the visit completes with the reply visible on the page",
            |w, _| ensure(w.reply_visible(), "reply not visible"),
        )
        .then(
            "the external call count stays at zero for network, database, and filesystem effects",
            |w, _| ensure(w.memory_only(), "unaccounted dispatch effect"),
        );
    assert_eq!(
        verify(FEATURE, &steps)
            .unwrap_or_else(|e| panic!("{e}"))
            .scenarios,
        4
    );
}
