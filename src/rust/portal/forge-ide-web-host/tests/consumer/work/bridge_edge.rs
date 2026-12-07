//! Public browser-to-work dispatch refusals through the registered portal host.
use super::*;
use forge_scene::bdd::{ensure, verify_scenarios, Steps};

struct Fixture {
    _files: Files,
    host: Host,
    upstream: TcpListener,
    auth: String,
}

#[derive(Default)]
struct World {
    fixture: Option<Fixture>,
    response: String,
}

fn setup(w: &mut World, _: &[String]) -> Result<(), String> {
    let files = Files::new();
    let upstream = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let host = configured(&files, &upstream);
    let auth = authenticate(&host);
    w.fixture = Some(Fixture {
        _files: files,
        host,
        upstream,
        auth,
    });
    Ok(())
}

fn malformed_action(w: &mut World, _: &[String]) -> Result<(), String> {
    let f = w.fixture.as_ref().unwrap();
    let mut body = submit();
    body["mode"] = json!("unrecognized");
    w.response = exchange(&f.host, post(&f.host, "ide.work.submit", body, &f.auth));
    Ok(())
}

fn refused(w: &mut World, _: &[String]) -> Result<(), String> {
    let (head, body) = w
        .response
        .split_once("\r\n\r\n")
        .ok_or("invalid HTTP response")?;
    ensure(
        head.starts_with("HTTP/1.1 400 "),
        "caller did not receive a validation error",
    )?;
    let envelope: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    ensure(
        envelope == failure("invalid_request"),
        "missing correlated typed work failure",
    )?;
    no_calls(&w.fixture.as_ref().unwrap().upstream);
    Ok(())
}

#[test]
fn malformed_portal_work_returns_a_correlated_error_before_opening_the_runner_connection() {
    let steps = Steps::<World>::new()
        .given(
            "Forge Portal can validate the inputs for a typed command",
            setup,
        )
        .when(
            "an authenticated user submits a malformed action payload",
            malformed_action,
        )
        .then(
            "the browser receives a validation error before dispatch begins",
            refused,
        );
    assert_eq!(
        verify_scenarios(
            include_str!(
                "../../../../../authoring/forge-scene/features/forge_edge_portal_bridge.feature"
            ),
            &steps,
            &["A portal request with an invalid payload is rejected"]
        )
        .unwrap()
        .scenarios,
        1
    );
}
