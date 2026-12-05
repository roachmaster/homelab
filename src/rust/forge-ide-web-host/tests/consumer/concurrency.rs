//! Hold the external inspection port open while the production listener serves
//! a second connection. The channel order establishes concurrency without sleeps.
use super::*;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};

struct Held {
    entered: mpsc::SyncSender<()>,
    resume: mpsc::Receiver<()>,
    invocations: Rc<Cell<usize>>,
}

impl InspectionPort for Held {
    fn inspect(&self, input: RemoteInspectInput) -> Result<InspectReply, RemoteError> {
        self.entered.send(()).unwrap();
        self.resume.recv_timeout(Duration::from_secs(5)).unwrap();
        Fake(self.invocations.clone()).inspect(input)
    }
}

fn connect(address: SocketAddr, request: &str) -> TcpStream {
    let mut client = TcpStream::connect(address).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    client.write_all(request.as_bytes()).unwrap();
    client
}

fn receive(mut client: TcpStream) -> io::Result<String> {
    let mut reply = String::new();
    client.read_to_string(&mut reply)?;
    Ok(reply)
}

struct StopOnDrop(Arc<AtomicBool>);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[test]
fn static_asset_and_overload_reply_arrive_while_authenticated_remote_inspection_is_held() {
    assert!(hold_and_fetch().ends_with("test-only asset"));
}

pub(super) fn hold_and_fetch() -> String {
    let files = Files::new();
    let group = register_host("ui", config(&files)).unwrap();
    let ((), factory) = Registry::new()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let (entered, signal) = mpsc::sync_channel(1);
    let (resume, wait) = mpsc::sync_channel(1);
    let count = Rc::new(Cell::new(0));
    let held = Held {
        entered,
        resume: wait,
        invocations: count.clone(),
    };
    let h = factory
        .create_with_ports(BTreeMap::from([(
            "lab".into(),
            Box::new(held) as Box<dyn InspectionPort>,
        )]))
        .unwrap();
    let (cookie, csrf, epoch) = paired(&h);
    let inspect = inspect(&h, &cookie, &csrf, &epoch, "workspace");
    let dynamic = post(
        &h,
        "ui.session.resume",
        json!({"kind":"resume","request_id":"request-1"}),
        &format!("Cookie: {cookie}\r\n"),
    );
    let addr = h.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let closer = StopOnDrop(stop.clone());
    let visitor = thread::spawn(move || {
        let _stop = closer;
        let inspection = connect(addr, &inspect);
        signal.recv_timeout(Duration::from_secs(3)).unwrap();
        let css_request = format!("GET /style.css HTTP/1.1\r\nHost: {addr}\r\n\r\n");
        let css = receive(connect(addr, &css_request)).unwrap();
        assert!(css.starts_with("HTTP/1.1 200 OK") && css.ends_with("test-only asset"));
        assert!(
            css.contains("Content-Type: text/css")
                && css.contains("X-Content-Type-Options: nosniff")
        );
        let forged = css_request.replace(&addr.to_string(), "untrusted.example");
        assert!(receive(connect(addr, &forged))
            .unwrap()
            .starts_with("HTTP/1.1 400"));
        // Saturated dynamic requests cannot take up the asset readers.
        let wrong_method = format!("GET /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\n\r\n");
        let refused = receive(connect(addr, &wrong_method)).unwrap();
        assert!(refused.starts_with("HTTP/1.1 405") && refused.contains("Allow: POST"));
        let oversized = format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 9999999\r\n\r\n"
        );
        assert!(receive(connect(addr, &oversized))
            .unwrap()
            .starts_with("HTTP/1.1 413"));
        let waiting: Vec<_> = (0..16).map(|_| connect(addr, &dynamic)).collect();
        let (accepted, responses) = mpsc::channel();
        thread::scope(|scope| {
            for socket in waiting {
                let accepted = accepted.clone();
                scope.spawn(move || {
                    let _ = accepted.send(receive(socket));
                });
            }
            let overloaded = responses
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap();
            assert!(overloaded.starts_with("HTTP/1.1 503"), "{overloaded}");
            assert!(receive(connect(addr, &css_request))
                .unwrap()
                .starts_with("HTTP/1.1 200"));
            resume.send(()).unwrap();
            assert!(receive(inspection).unwrap().starts_with("HTTP/1.1 200"));
        });
        css
    });
    h.serve(stop.as_ref()).unwrap();
    let css = visitor.join().unwrap();
    assert_eq!(count.get(), 1);
    css
}
