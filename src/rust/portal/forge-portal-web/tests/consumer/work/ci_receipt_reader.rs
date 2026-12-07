//! Drive the same public reducer and native host requests that the browser uses.
use super::*;
use forge_portal_web::{
    model::{Output, UiModel},
    protocol::{Input, UiEffect, UiEvent},
    view::ViewModel,
};

fn apply(model: &mut UiModel, event: UiEvent) -> Result<Output, String> {
    model
        .dispatch(Input { now_ms: 100, event })
        .map_err(|e| format!("{e:?}"))
}

pub(super) fn send(host: &Host, dest: &str, data: Value, auth: &str) -> (u16, Value, String) {
    let id = data["request_id"].as_str().unwrap();
    let wire = post(host, dest, data.clone(), auth).replacen(
        "Forge-Request-Id: request-1\r\n",
        &format!("Forge-Request-Id: {id}\r\n"),
        1,
    );
    let raw = exchange(host, wire);
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    (
        head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_str(body).unwrap(),
        raw,
    )
}

fn fulfill(
    model: &mut UiModel,
    out: Output,
    host: &Host,
    peer: &TcpListener,
    auth: &str,
    dest: &str,
    mut reply: Value,
) -> Result<Output, String> {
    let req = out
        .effects
        .iter()
        .find_map(|e| {
            if let UiEffect::Work(r) = e {
                Some(r)
            } else {
                None
            }
        })
        .ok_or_else(|| format!("missing {dest} effect: {:?}", out.effects))?;
    let id = req.request_id();
    reply["event"]["request_id"] = json!(id);
    let worker = backend(
        peer.try_clone().map_err(|e| e.to_string())?,
        vec![(200, reply)],
    );
    let (status, res, _) = send(host, dest, serde_json::to_value(req).unwrap(), auth);
    ensure(
        status == 200,
        &format!("portal rejected {dest}: {status} {res}"),
    )?;
    let calls = worker.join().map_err(|_| "runner fixture failed")?;
    ensure(
        calls.len() == 1 && calls[0]["request_id"] == id,
        "unexpected runner requests",
    )?;
    let response = serde_json::from_value(res["event"].clone()).map_err(|e| e.to_string())?;
    apply(model, UiEvent::Work(response))
}

pub(super) fn inspect(host: &Host, peer: &TcpListener) -> Result<(String, ViewModel), String> {
    let mut model = UiModel::default();
    let start = apply(
        &mut model,
        UiEvent::Pair {
            value: host.pairing_code().ok_or("no pairing code")?,
        },
    )?;
    let [UiEffect::Pair { request_id, code }] = start.effects.as_slice() else {
        return Err("missing pair effect".into());
    };
    let (status, res, raw) = send(
        host,
        "ui.session.open",
        json!({"kind":"pair","request_id":request_id,"code":code}),
        "",
    );
    ensure(status == 200, "pairing failed")?;
    let (cookie, csrf, _) = session_values(host, &raw);
    let auth = format!("Cookie: {cookie}\r\nForge-CSRF: {csrf}\r\n");
    let paired = serde_json::from_value(res["event"].clone()).map_err(|e| e.to_string())?;
    let out = apply(&mut model, paired)?;
    let catalog = reply(
        "work_catalog",
        json!({
            "projects":[{"alias":PROJECT,"label":"Coding","base_revision":"a".repeat(40)}],
            "profiles":[{"alias":"agy-plan-v1","label":"AGY","backend":"antigravity","model":"gemini","modes":["plan"]}],
            "worker_status":"ready","observed_at":STAMP
        }),
    );
    let out = fulfill(
        &mut model,
        out,
        host,
        peer,
        &auth,
        "ide.work.catalog",
        catalog,
    )?;
    let mut root = summary();
    root["updated_at"] = json!(STAMP);
    let listed = reply(
        "work_listed",
        json!({"project_alias":PROJECT,"tasks":[root],"next_cursor":null,"scope_counts":{"active":1,"attention":0,"history":0,"all":1}}),
    );
    fulfill(&mut model, out, host, peer, &auth, "ide.work.list", listed)?;
    let get = apply(
        &mut model,
        UiEvent::OpenAgentTask {
            task_id: TASK.into(),
        },
    )?;
    let opened = fulfill(
        &mut model,
        get,
        host,
        peer,
        &auth,
        "ide.work.get",
        payload(),
    )?;
    Ok((auth, opened.view))
}
