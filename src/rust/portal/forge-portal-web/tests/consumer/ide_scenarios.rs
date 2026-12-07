//! The IDE model and the registered loopback host prove different portions of
//! the contract. TLS, loopback sockets and the session handler are real.
use super::{browser_peer_exchange, concurrency, exchange, host, Files};
use forge_portal_web::{protocol::*, Output, UiModel};
use forge_scene::bdd::{ensure, verify, Steps};
use serde_json::json;

const FEATURE: &str =
    include_str!("../../../../authoring/forge-scene/features/forge_ide_ui_state_and_host.feature");

#[derive(Default)]
struct World {
    model: UiModel,
    first: Option<PreparedInspection>,
    second: Option<PreparedInspection>,
    waiting: String,
    after: String,
    effects: Vec<UiEffect>,
    surfaces: Vec<String>,
    wire: Vec<String>,
    peer: Option<(String, String, usize)>,
    css: String,
}
impl World {
    fn event(&mut self, now_ms: u64, event: UiEvent) -> Result<Output, String> {
        self.model
            .dispatch(Input { now_ms, event })
            .map_err(|e| format!("{e:?}"))
    }
    fn connect(&mut self) -> Result<(), String> {
        let mut effects = self.event(10, UiEvent::Resume {})?.effects;
        let Some(UiEffect::Resume { request_id }) = effects.pop() else {
            return Err("missing resume".into());
        };
        let catalog = serde_json::from_value(json!({"protocol_version":1,"session_epoch":"scene","timeout_ms":1000,
            "nodes":[{"key":"lab","label":"Lab","node":"node","incarnation":"first","projects":[{"alias":"workspace","label":"Workspace"},{"alias":"other","label":"Other"}]}]})).map_err(|e|e.to_string())?;
        self.event(
            11,
            UiEvent::Paired {
                request_id,
                catalog,
            },
        )?;
        Ok(())
    }
    fn inspecting(&mut self) -> Result<(), String> {
        self.connect()?;
        self.event(12, UiEvent::OpenWorkbench {})?;
        self.first = self
            .event(13, UiEvent::Inspect {})?
            .effects
            .into_iter()
            .find_map(|e| {
                if let UiEffect::Inspect { request } = e {
                    Some(request)
                } else {
                    None
                }
            });
        ensure(
            self.first.is_some(),
            "no inspection reached the worker boundary",
        )
    }
    fn status(&self) -> String {
        self.model
            .view()
            .texts
            .into_iter()
            .find(|t| t.id == "status")
            .unwrap()
            .text
    }
    fn visible(&self, id: &str) -> bool {
        self.model
            .view()
            .visibility
            .iter()
            .any(|v| v.id == id && v.visible)
    }
    fn late_report(&mut self, now: u64) -> Result<(), String> {
        let p = self.first.as_ref().unwrap();
        let reply = ResultEvent {
            protocol_version: 1,
            token: p.token.clone(),
            node_key: p.node_key.clone(),
            project: p.project.clone(),
            outcome: Outcome::Error {
                category: FailureKind::Denied,
                message: "older response".into(),
            },
        };
        self.effects = self.event(now, UiEvent::Result { result: reply })?.effects;
        self.after = self.status();
        Ok(())
    }
}
#[test]
fn ide_model_and_loopback_host_contract() {
    let steps=Steps::<World>::new()
        .given("the IDE worker state machine can issue a fresh monotonic token and deadline for each request",|w,_|w.inspecting())
        .when("a user triggers a second refresh before the first response returns and the older reply arrives late",|w,_|{
            let out=w.event(20,UiEvent::RefreshInspection{})?;
            let [UiEffect::Abort {token},UiEffect::Inspect {request}]=out.effects.as_slice() else{return Err("missing superseding effects".into())};
            ensure(token==&w.first.as_ref().unwrap().token,"wrong browser wait aborted")?;
            w.second=Some(request.clone());w.waiting=w.status();w.late_report(21)
        })
        .then("the state machine ignores the stale token and keeps the newer loading or settled view intact",|w,_|{
            let a=w.first.as_ref().unwrap();let b=w.second.as_ref().unwrap();
            ensure(b.token.revision>a.token.revision && a.token.request_id!=b.token.request_id && b.expires_unix_ms>a.expires_unix_ms && w.effects.is_empty() && w.after==w.waiting && w.visible("refresh-inspection"),"old reply changed the current request")
        })
        .given("the IDE state machine can track client-side request deadlines independently of server execution",|w,_|w.inspecting())
        .when("an admitted request exceeds its deadline without a valid report",|w,_|w.late_report(w.first.as_ref().unwrap().expires_unix_ms))
        .then("the view transitions to timed-out diagnostic state without falsely reporting that remote work was rolled back",|w,_|ensure(w.after.contains("Deadline expired") && w.after.contains("remote inspection may have occurred") && !w.visible("refresh-inspection") && w.effects.is_empty(),"incorrect remote-completion claim"))
        .given("the IDE shell can render the catalog of active application surfaces",|w,_|w.connect())
        .when("the shell initializes at the root route",|w,_|{
            let files=Files::new();let (h,_)=host(&files);
            for path in ["/","/home","/design"] {
                w.wire.push(exchange(&h,format!("GET {path} HTTP/1.1\r\nHost: {}\r\n\r\n",h.local_addr().unwrap())));
            }
            for (intent,id) in [(None,"agents"),(Some(UiEvent::OpenWorkbench{}),"workbench"),(Some(UiEvent::OpenChat{}),"agents"),(Some(UiEvent::OpenMail{}),"agents")] {
                if let Some(e)=intent {w.effects.extend(w.model.dispatch(Input{event:e,now_ms:22}).map_err(|e|format!("{e:?}"))?.effects);}
                if w.visible(id) {w.surfaces.push(id.into());}
            }
            Ok(())
        })
        .then("Agents opens by default alongside Workbench, Home, and Design while quarantined Chat and Mail surfaces stay inactive",|w,_|ensure(w.surfaces==["agents","workbench","agents","agents"] && w.effects.is_empty() && w.wire.len()==3 && w.wire.iter().all(|r|r.starts_with("HTTP/1.1 200")),"active navigation or loopback route differed"))
        .given("forge-ide-web-host can separate browser session admission from outbound mTLS client credentials",|_,_|Ok(()))
        .when("a browser request supplies forged TLS or internal header fields",|w,_|{w.peer=Some(browser_peer_exchange());Ok(())})
        .then("the host strips or rejects untrusted headers and enforces user authorization before relaying over mTLS",|w,_|{let (reject,report,calls)=w.peer.as_ref().unwrap();ensure(reject.starts_with("HTTP/1.1 401") && report.contains("\"kind\":\"report\"") && *calls==1,"forged browser credential changed relay admission")})
        .given("forge-ide-web-host can dispatch HTTP connections across a bounded worker thread pool",|_,_|Ok(()))
        .when("one client holds a slow upstream relay request and a second client requests WASM or CSS assets",|w,_|{w.css=concurrency::hold_and_fetch();Ok(())})
        .then("the asset request completes promptly without blocking behind the slow relay connection",|w,_|ensure(w.css.starts_with("HTTP/1.1 200 OK") && w.css.ends_with("test-only asset") && w.css.contains("Content-Type: text/css"),"CSS did not finish before the held relay was released"));
    assert_eq!(verify(FEATURE, &steps).unwrap().scenarios, 5);
}
