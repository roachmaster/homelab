//! Authenticated asynchronous GPU submissions and owner-scoped event replay.
use crate::runner_http::{header_values, parse_body, Request, Services};
use forge_postgres::inference_runs;
use forge_work::WorkError;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

trait InferenceIo {
    fn submit(
        &self,
        body: &Value,
        key: Option<&str>,
        default: &str,
        sync: bool,
    ) -> Result<Value, WorkError>;

    fn lookup(&self, id: &str, after: Option<i64>) -> Result<Value, WorkError>;
    fn now(&self) -> Instant;
    fn sleep(&self, duration: Duration);
}

struct PostgresInferenceIo<'a>(&'a forge_postgres::PgConfig);

impl InferenceIo for PostgresInferenceIo<'_> {
    fn submit(
        &self,
        body: &Value,
        key: Option<&str>,
        default: &str,
        sync: bool,
    ) -> Result<Value, WorkError> {
        inference_runs::submit(self.0, body, key, default, sync)
    }

    fn lookup(&self, id: &str, after: Option<i64>) -> Result<Value, WorkError> {
        inference_runs::lookup(self.0, id, after)
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

fn cursor(query: &str) -> Result<(i64, u64), WorkError> {
    let invalid = || WorkError::rejected(400, "invalid_event_cursor");
    let (mut after, mut wait) = (None, None);
    for field in query.split('&').filter(|s| !s.is_empty()) {
        let (key, s) = field.split_once('=').ok_or_else(invalid)?;
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        match key {
            "after" if after.is_none() => after = Some(s.parse().map_err(|_| invalid())?),
            "wait" if wait.is_none() => {
                wait = Some(s.parse().ok().filter(|n| *n <= 20).ok_or_else(invalid)?)
            }
            _ => return Err(invalid()),
        }
    }
    Ok((after.unwrap_or(0), wait.unwrap_or(0)))
}

fn wait_for_completion(io: &impl InferenceIo, accepted: Value) -> Result<(u16, Value), WorkError> {
    let id = accepted["run_id"]
        .as_str()
        .ok_or_else(|| WorkError::store("Missing admitted run ID"))?;
    let deadline = io.now() + Duration::from_secs(13);
    loop {
        let run = io.lookup(id, None)?;
        match run["status"].as_str() {
            Some("completed") => {
                let reason = run["finish_reason"].as_str().unwrap_or("stop");
                let answer = run["answer"]
                    .as_str()
                    .ok_or_else(|| WorkError::store("Missing completed answer"))?;
                let content = if reason == "length" {
                    format!(
                        "{}\n\n[Answer cut off at the output limit.]",
                        answer.trim_end()
                    )
                } else {
                    answer.to_owned()
                };
                return Ok((
                    200,
                    json!({"run_id": id, "model": run["model"], "choices": [{
                        "message":{"role":"assistant","content":content}, "finish_reason":reason
                    }]}),
                ));
            }
            Some("failed" | "interrupted" | "cancelled") => {
                return Ok((502, json!({"run_id": id, "error":run["status"]})));
            }
            _ if io.now() >= deadline => {
                return Ok((504, json!({"run_id":id,"error":"reply_pending"})))
            }
            _ => io.sleep(
                deadline
                    .saturating_duration_since(io.now())
                    .min(Duration::from_millis(250)),
            ),
        }
    }
}

pub(crate) fn route(
    services: &Services,
    request: &Request,
) -> Option<Result<(u16, Value), WorkError>> {
    let default = services.inference_model.as_deref()?;
    route_with(&PostgresInferenceIo(&services.workspace), request, default)
}

fn route_with(
    io: &impl InferenceIo,
    request: &Request,
    default: &str,
) -> Option<Result<(u16, Value), WorkError>> {
    let sync = request.path == "/v1/chat/completions";
    if request.method == "POST" && (request.path == "/v1/runs" || sync) {
        return Some((|| {
            if let Some((status, code)) = request.body_error {
                return Err(WorkError::rejected(status, code));
            }
            if request.body.len() > 128 * 1024 {
                return Err(WorkError::rejected(413, "invalid_body_size"));
            }
            if !request.body_headers_ok {
                return Err(WorkError::rejected(400, "invalid_request"));
            }
            let body = parse_body(&request.body, 128 * 1024)
                .map_err(|()| WorkError::rejected(400, "invalid_request"))?;
            let keys = header_values(&request.headers, "Idempotency-Key");
            if keys.len() > 1 {
                return Err(WorkError::rejected(400, "invalid_request_id"));
            }
            let response = io.submit(&body, keys.first().copied(), default, sync)?;
            if sync {
                wait_for_completion(io, response)
            } else {
                Ok((202, response))
            }
        })());
    }
    if request.method != "GET" {
        return None;
    }
    let (path, query) = request.path.split_once('?').unwrap_or((&request.path, ""));
    let path = path.strip_prefix("/v1/runs/")?;
    let (id, events) = path
        .strip_suffix("/events")
        .map_or((path, false), |id| (id, true));
    if id.len() != 36
        || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        || (!events && !query.is_empty())
    {
        return None;
    }
    Some((|| {
        let (after, wait) = cursor(query)?;
        let until = io.now() + Duration::from_secs(wait);
        loop {
            let page = io.lookup(id, events.then_some(after))?;
            if !events
                || wait == 0
                || page["events"].as_array().is_some_and(|r| !r.is_empty())
                || matches!(
                    page["status"].as_str(),
                    Some("completed" | "failed" | "interrupted" | "cancelled")
                )
                || io.now() >= until
            {
                return Ok((200, page));
            }
            io.sleep(
                until
                    .saturating_duration_since(io.now())
                    .min(Duration::from_millis(250)),
            );
        }
    })())
}

#[cfg(test)]
#[path = "runner_inference_test.rs"]
mod tests;
