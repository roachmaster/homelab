//! Drive the installed command and its registered mTLS gateway. Observe file
//! opens in the fixture to distinguish ingress refusals from downstream reads.
use super::support::{Fixture, Server};
use forge_scene::bdd::{ensure, verify, Steps};
use nix::sys::inotify::{AddWatchFlags, InitFlags, Inotify};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    path::Path,
};

const DISPATCH: &str = "/forge/v1/dispatch";
const INSPECT: &str = r#"{"payload":{"kind":"project","alias":"workspace"}}"#;

fn watch(path: &Path) -> Inotify {
    let fd = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC).unwrap();
    fd.add_watch(path, AddWatchFlags::IN_OPEN).unwrap();
    fd
}
fn opens(fd: &Inotify) -> usize {
    match fd.read_events() {
        Ok(events) => events
            .iter()
            .filter(|e| e.mask.contains(AddWatchFlags::IN_OPEN))
            .count(),
        Err(nix::errno::Errno::EAGAIN) => 0,
        Err(e) => panic!("file observation failed: {e}"),
    }
}
fn fields(destination: &str, expires: u64) -> String {
    format!("Forge-Envelope-Version: 1\r\nForge-Destination: {destination}\r\nForge-Contract-Version: 1\r\nForge-Target-Node: test-node\r\nForge-Target-Incarnation: test-host\r\nForge-Request-Id: request-17\r\nForge-Correlation-Id: campaign-9\r\nForge-Expires-Unix-Ms: {expires}\r\n")
}
fn current(destination: &str) -> String {
    fields(destination, forge_remote::now_unix_ms().unwrap() + 5000)
}

struct Host {
    fixture: Fixture,
    server: Server,
    reads: Inotify,
}

impl Host {
    fn start(grant: bool) -> Self {
        let fixture = Fixture::new();
        let mut config = fixture.server_config();
        config["peers"][0]["node_info"] = json!(grant);
        let server = fixture.start(&config, None);
        let reads = watch(&fixture.project.join("src/lib.rs"));
        let mut host = Self {
            fixture,
            server,
            reads,
        };
        let positive = host.request("POST", DISPATCH, &current("ide.inspect"), INSPECT, false);
        assert!(positive.contains("\"outcome\":\"success\""), "{positive}");
        assert!(
            opens(&host.reads) > 0,
            "authorized control failed to open the source"
        );
        host
    }
    fn request(
        &mut self,
        method: &str,
        path: &str,
        headers: &str,
        body: &str,
        shutdown: bool,
    ) -> String {
        let mut stream = self.fixture.tls(self.server.address);
        write!(stream,"{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{headers}Connection: close\r\n\r\n",body.len()).unwrap();
        let bytes = body.as_bytes();
        if shutdown {
            let (first, last) = bytes.split_at(bytes.len() - 1);
            stream.write_all(first).unwrap();
            stream.flush().unwrap();
            self.server.signal(nix::sys::signal::Signal::SIGTERM);
            self.server.wait_stop_requested();
            stream.write_all(last).unwrap();
        } else {
            stream.write_all(bytes).unwrap();
        }
        stream.flush().unwrap();
        let mut response = String::new();
        let _ = stream.take(8 * 1024 * 1024).read_to_string(&mut response);
        response
    }
}

#[derive(Default)]
struct World {
    host: Option<Host>,
    replies: Vec<String>,
    outside_reads: Option<Inotify>,
}
impl World {
    fn boot(&mut self) -> Result<(), String> {
        self.host = Some(Host::start(true));
        Ok(())
    }
    fn send(&mut self, method: &str, path: &str, headers: String, body: &str) {
        self.replies.push(
            self.host
                .as_mut()
                .unwrap()
                .request(method, path, &headers, body, false),
        );
    }
    fn unread(&self) -> bool {
        opens(&self.host.as_ref().unwrap().reads) == 0
    }

    fn alias_requests(&mut self) -> Result<(), String> {
        let h = self.host.as_ref().unwrap();
        let outside = h
            .fixture
            .write("private.rs", b"fn fixture_private_marker() {}");
        std::os::unix::fs::symlink(&outside, h.fixture.project.join("outside.rs")).unwrap();
        self.outside_reads = Some(watch(&outside));
        for alias in ["unknown", outside.to_str().unwrap()] {
            self.send(
                "POST",
                DISPATCH,
                current("ide.inspect"),
                &json!({"payload":{"kind":"project","alias":alias}}).to_string(),
            );
        }
        let body = json!({"alias":"workspace","path":[{"encoding":"utf8","value":"outside.rs"}],"sha256":forge_ide::source::digest(b"fn fixture_private_marker() {}")});
        self.send("POST", DISPATCH, current("ide.source"), &body.to_string());
        Ok(())
    }
}
fn value(response: &str) -> Value {
    let (_, body) = response.split_once("\r\n\r\n").unwrap();
    serde_json::from_str(body).unwrap_or_else(|e| panic!("invalid HTTP body: {e}: {body}"))
}

#[test]
fn remote_https_front_door_through_the_installed_agent() {
    let steps = Steps::<World>::new()
        .given("the remote HTTPS gateway can enforce path and method admission before body inspection",|w,_| w.boot())
        .given("the wire projector can validate required Forge-* headers and request expiry timestamps",|w,_| w.boot())
        .given("the shared bridge can check agreement between the canonical header destination and decoded command variant",|w,_| w.boot())
        .given("the TLS adapter can map a verified peer certificate into a private VerifiedContext",|w,_| w.boot())
        .given("forge-agent can bind ide.inspect@1 to pre-opened rooted project aliases",|w,_| w.boot())
        .given("the HTTPS host can close bridge admission when a termination signal arrives",|w,_| w.boot())
        .when("a client sends GET, PUT, PATCH, or DELETE to /forge/v1/dispatch or any request to another path",|w,_|{
            for method in ["GET","PUT","PATCH","DELETE"] { w.send(method,DISPATCH,current("ide.inspect"),INSPECT); }
            w.send("POST","/wrong",current("ide.inspect"),INSPECT); Ok(())
        })
        .then("unsupported methods receive 405 with Allow POST and unknown paths receive 404 with zero bridge calls",|w,_|{
            ensure(w.replies.len()==5 && w.replies[..4].iter().all(|r| r.starts_with("HTTP/1.1 405") && r.lines().any(|h|h.eq_ignore_ascii_case("allow: POST"))) && w.replies[4].starts_with("HTTP/1.1 404") && w.unread(),"method or path reached project inspection")
        })
        .when("a request repeats Forge-Destination, combines comma-separated values, or arrives past Forge-Expires-Unix-Ms",|w,_|{
            for h in [current("ide.inspect")+"forge-destination: ide.inspect\r\n",current("ide.inspect,node.info"),fields("ide.inspect",1)] {
                w.send("POST",DISPATCH,h,INSPECT);
            } Ok(())
        })
        .then("projection rejects the request immediately without choosing a header winner or invoking a task",|w,_|{
            ensure(w.replies.len()==3 && w.replies[..2].iter().all(|r|r.contains("invalid_request")) && w.replies[2].contains("expired") && w.unread(),"invalid routing metadata reached a handler")
        })
        .when("a header naming node.info@1 carries an inspection payload or an ungranted destination",|w,_|{
            w.send("POST",DISPATCH,current("node.info"),INSPECT);
            w.send("POST",DISPATCH,current("ide.inspect"),r#"{"payload":{"kind":"project","alias":"private"}}"#); Ok(())
        })
        .then("the bridge denies the mismatch before acquiring any provider lease or executing a client",|w,_|{
            ensure(w.replies.len()==2 && w.replies[0].contains("invalid_request") && w.replies[1].contains("forbidden") && w.unread(),"mismatched or ungranted dispatch reached project I/O")
        })
        .when("an authenticated peer invokes node.info@1 while supplying a conflicting identity string inside JSON",|w,_|{
            w.send("POST",DISPATCH,current("node.info"),r#"{"payload":"info","subject":"unprivileged"}"#);
            w.host=Some(Host::start(false));
            w.send("POST",DISPATCH,current("node.info"),r#"{"payload":"info","subject":"operator"}"#); Ok(())
        })
        .then("authorization evaluates only the mTLS-derived subject and returns the node report",|w,_|{
            let result=value(&w.replies[0]); let r=&result["result"]["value"];
            ensure(result["result"]["outcome"]=="success" && r["node"]=="test-node" && r["request_id"]=="request-17" && r["correlation_id"]=="campaign-9" && w.replies[1].contains("forbidden"),"certificate grants or response correlation were lost")
        })
        .when("an authorized peer requests an unknown alias, a raw filesystem path, or a symlink escaping the root",|w,_|w.alias_requests())
        .then("inspection is denied with zero host filesystem traversal outside the configured alias root",|w,_|{
            ensure(w.replies.len()==3 && w.replies.iter().all(|r|value(r)["result"]["outcome"]=="error" && !r.contains("fixture_private_marker")) && w.unread() && opens(w.outside_reads.as_ref().unwrap())==0,"a refused alias or symlink opened source")
        })
        .when("a shutdown signal fires between socket accept and bridge dispatch",|w,_|{
            let host=w.host.as_mut().unwrap();
            w.replies.push(host.request("POST",DISPATCH,&current("ide.inspect"),INSPECT,true));
            host.server.wait_success(); Ok(())
        })
        .then("the in-flight request rechecks admission and refuses new task execution cleanly",|w,_|{
            ensure(w.replies.len()==1 && w.replies[0].contains("unavailable") && w.unread(),"inspection executed after signal acknowledgment")
        });
    assert_eq!(
        verify(
            include_str!("../../../forge-scene/features/forge_remote_https_front_door.feature"),
            &steps
        )
        .unwrap()
        .scenarios,
        6
    );
}
