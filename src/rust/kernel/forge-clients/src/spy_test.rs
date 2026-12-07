use super::*;
use std::collections::VecDeque;

#[derive(Clone)]
struct StubIo {
    responses: Arc<Mutex<VecDeque<Result<&'static str, &'static str>>>>,
}

impl IoClient for StubIo {
    type Request = String;
    type Response = &'static str;
    type Error = &'static str;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted stub response")
    }
}

#[test]
fn records_sequence_request_outcome_and_elapsed_for_ok_and_err() {
    let stub = StubIo {
        responses: Arc::new(Mutex::new(VecDeque::from([Ok("ok-1"), Err("boom-2")]))),
    };
    let recorder = SpyRecorder::new();
    let spy = SpyIoClient::new(stub, recorder.clone());

    assert!(recorder.is_empty());
    assert_eq!(spy.execute("first".into()), Ok("ok-1"));
    assert_eq!(spy.execute("second".into()), Err("boom-2"));

    let entries = recorder.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].seq, 1);
    assert_eq!(entries[0].request, "first");
    assert_eq!(entries[0].outcome, Ok("ok-1"));
    assert_eq!(entries[1].seq, 2);
    assert_eq!(entries[1].request, "second");
    assert_eq!(entries[1].outcome, Err("boom-2"));
    assert!(entries[0].elapsed < Duration::from_secs(5));
    assert!(entries[1].elapsed < Duration::from_secs(5));

    recorder.clear();
    assert_eq!(recorder.len(), 0);
}
