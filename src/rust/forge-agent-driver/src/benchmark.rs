//! Compare independent Forge chat responses on fixed command
//! fixtures (benchmark.py, library part; the CLI lives in the
//! forge-agent-driver bin).

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::ops::Deref;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Transient};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::command_policy::{execute, parse_command, CommandError, ExecuteError};

pub const DRIVER: &str = "forge-agent-driver";
pub const MODELS: [&str; 2] = ["gpt-oss-20b", "qwen2.5-coder-7b"];
pub const TOKEN_PATH: &str = "/etc/homelab-forge/web/llama.token";
pub const RESULTS_PATH: &str = "/mnt/data/forge-homelab/agent-driver/runs";
pub const LOCK_PATH: &str = "/run/forge-agent-benchmark.lock";
pub const SYSTEM: &str = "Output exactly one plain-text shell command on one line, with no explanation or Markdown. Use only wc -l, sort (optionally -u), head -n, grep (optionally -n or -F), or cut -d, -f2. You may pipe to uniq. Use only the supplied fixture filename and no path prefix.";

#[derive(Debug, Clone, Deserialize)]
pub struct Case {
    pub id: String,
    pub task: String,
    pub files: BTreeMap<String, String>,
    pub reference: String,
    pub stdout: String,
}

pub fn load_cases(path: &Path) -> Result<Vec<Case>, String> {
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    serde_yaml_ng::from_str(&text).map_err(|error| error.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeError(pub String);

impl std::fmt::Display for ForgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ForgeError {}

impl From<Infallible> for ForgeError {
    fn from(never: Infallible) -> Self {
        match never {}
    }
}

fn forge_error(message: String) -> ForgeError {
    ForgeError(message)
}

/// Typed runtime HTTP request executed across the `IoClient` boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeRequest {
    pub method: String,
    pub path: String,
    pub payload: Option<Value>,
}

impl RuntimeRequest {
    pub fn new(method: impl Into<String>, path: impl Into<String>, payload: Option<Value>) -> Self {
        Self {
            method: method.into(),
            path: path.into(),
            payload,
        }
    }
}

const LOCAL_FORGE_ENDPOINT: &str = "127.0.0.1:18082";
const LOCAL_FORGE_TIMEOUT: Duration = Duration::from_secs(185);

/// Default local Forge HTTP client (127.0.0.1:18082) over a plain `TcpStream`.
pub struct LocalForgeClient {
    token: String,
}

impl LocalForgeClient {
    pub fn new() -> Result<Self, ForgeError> {
        let token = std::fs::read_to_string(TOKEN_PATH)
            .map_err(|error| forge_error(error.to_string()))?
            .trim()
            .to_string();
        if token.is_empty() {
            return Err(forge_error("The local Forge token is empty".to_string()));
        }
        Ok(Self { token })
    }
}

impl IoClient for LocalForgeClient {
    type Request = RuntimeRequest;
    type Response = Value;
    type Error = ForgeError;

    fn execute(&self, request: RuntimeRequest) -> Result<Value, ForgeError> {
        let method = request.method.as_str();
        let path = request.path.as_str();
        let failed = |kind: &str| forge_error(format!("{method} {path} failed ({kind})"));
        let mut stream = TcpStream::connect(LOCAL_FORGE_ENDPOINT).map_err(|_| failed("OSError"))?;
        stream
            .set_read_timeout(Some(LOCAL_FORGE_TIMEOUT))
            .map_err(|_| failed("OSError"))?;
        stream
            .set_write_timeout(Some(LOCAL_FORGE_TIMEOUT))
            .map_err(|_| failed("OSError"))?;
        let body = request.payload.as_ref().map(Value::to_string);
        let mut wire = format!(
            "{method} {path} HTTP/1.1\r\nHost: {LOCAL_FORGE_ENDPOINT}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nConnection: close\r\n",
            self.token
        );
        if let Some(body) = &body {
            wire.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        wire.push_str("\r\n");
        stream
            .write_all(wire.as_bytes())
            .and_then(|_| {
                if let Some(body) = &body {
                    stream.write_all(body.as_bytes())?;
                }
                stream.flush()
            })
            .map_err(|_| failed("OSError"))?;
        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .map_err(|_| failed("OSError"))?;
        let split = raw
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .ok_or_else(|| failed("HTTPException"))?;
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let status: u32 = head
            .split_whitespace()
            .nth(1)
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| failed("HTTPException"))?;
        if !(200..300).contains(&status) {
            return Err(forge_error(format!(
                "{method} {path} returned HTTP {status}"
            )));
        }
        let data = &raw[split + 4..];
        if data.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(data).map_err(|_| failed("ValueError"))
    }
}

/// Repeatable factory that constructs the loopback `LocalForgeClient`.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalForgeClientFactory;

impl Factory<LocalForgeClient> for LocalForgeClientFactory {
    type Error = ForgeError;

    fn create(&self) -> Result<LocalForgeClient, ForgeError> {
        LocalForgeClient::new()
    }
}

struct BorrowedClient<'a, C: ?Sized>(&'a C);

impl<C> IoClient for BorrowedClient<'_, C>
where
    C: IoClient + ?Sized,
{
    type Request = C::Request;
    type Response = C::Response;
    type Error = C::Error;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.0.execute(request)
    }
}

/// The local Forge HTTP client (127.0.0.1:18082) over a plain
/// TcpStream, mirroring the http.client calls upstream.
pub struct Forge<C = LocalForgeClient> {
    client: C,
}

impl Forge<LocalForgeClient> {
    pub fn new() -> Result<Forge, ForgeError> {
        let provider = Transient::new(LocalForgeClientFactory);
        let client = InstanceProvider::<LocalForgeClient>::acquire(&provider)?.into_inner();
        Ok(Forge { client })
    }
}

impl<C> Forge<C>
where
    C: IoClient<Request = RuntimeRequest, Response = Value, Error = ForgeError>,
{
    pub fn with_client(client: C) -> Self {
        Self { client }
    }

    pub fn client(&self) -> &C {
        &self.client
    }

    pub fn request(
        &self,
        method: &str,
        path: &str,
        payload: Option<&Value>,
    ) -> Result<Value, ForgeError> {
        self.client
            .execute(RuntimeRequest::new(method, path, payload.cloned()))
    }

    pub fn select(&self, model: &str) -> Result<(), ForgeError> {
        let runtime = self.request("GET", "/v1/runtime", None)?;
        if runtime.get("state").and_then(Value::as_str) == Some("ready")
            && runtime.get("model").and_then(Value::as_str) == Some(model)
        {
            return Ok(());
        }
        self.request("PUT", "/v1/runtime", Some(&json!({"model": model})))?;
        let runtime = self.request("GET", "/v1/runtime", None)?;
        if runtime.get("state").and_then(Value::as_str) != Some("ready")
            || runtime.get("model").and_then(Value::as_str) != Some(model)
        {
            return Err(forge_error(format!(
                "Forge did not become ready with {model}"
            )));
        }
        Ok(())
    }

    pub fn restore(&self, original: &Value) -> Result<Value, ForgeError> {
        if original.get("state").and_then(Value::as_str) == Some("ready") {
            if let Some(model) = original.get("model").and_then(Value::as_str) {
                self.select(model)?;
            }
        } else if self
            .request("GET", "/v1/runtime", None)?
            .get("state")
            .and_then(Value::as_str)
            != Some("stopped")
        {
            self.request("DELETE", "/v1/runtime", None)?;
        }
        let restored = self.request("GET", "/v1/runtime", None)?;
        if restored.get("state") != original.get("state") {
            return Err(forge_error(
                "Forge did not return to the initial state".to_string(),
            ));
        }
        Ok(restored)
    }

    pub fn generate(
        &self,
        model: &str,
        case: &Case,
    ) -> Result<(Option<String>, Option<String>, Value), ForgeError> {
        let filenames = case.files.keys().cloned().collect::<Vec<_>>().join(", ");
        let response = self.request(
            "POST",
            "/v1/chat/completions",
            Some(&json!({
                "model": model,
                "messages": [
                    {"role": "system", "content": SYSTEM},
                    {"role": "user", "content": format!("{} Available files: {filenames}.", case.task)},
                ],
                "temperature": 0.0,
                "max_tokens": 512,
                "stream": false,
            })),
        )?;
        let choice = response
            .get("choices")
            .and_then(|choices| choices.get(0))
            .ok_or_else(|| forge_error("Forge returned an invalid chat response".to_string()))?;
        let content = choice
            .get("message")
            .and_then(|message| message.get("content"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let finish = choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .map(str::to_string);
        Ok((
            content,
            finish,
            response.get("usage").cloned().unwrap_or(Value::Null),
        ))
    }
}

fn valid_name(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    !chars.is_empty()
        && chars.len() <= 64
        && chars[0].is_ascii_alphanumeric()
        && chars
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

pub fn check_fixtures(
    cases: &[Case],
    directory: &Path,
    identity: (u32, u32),
) -> Result<(), String> {
    let mut names = Vec::new();
    for case in cases {
        if names.contains(&case.id) || !valid_name(&case.id) {
            return Err(format!("Invalid or duplicate case ID {:?}", case.id));
        }
        names.push(case.id.clone());
        let fixture = directory.join(&case.id);
        std::fs::create_dir(&fixture).map_err(|error| error.to_string())?;
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755))
            .map_err(|error| error.to_string())?;
        for (filename, content) in &case.files {
            if !valid_name(filename) {
                return Err(format!("Invalid fixture name {filename:?}"));
            }
            let path = fixture.join(filename);
            std::fs::write(&path, content).map_err(|error| error.to_string())?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444))
                .map_err(|error| error.to_string())?;
        }
        let file_names: Vec<String> = case.files.keys().cloned().collect();
        let reference =
            parse_command(&case.reference, &file_names).map_err(|error: CommandError| error.0)?;
        let (status, stdout, stderr) = execute(&reference, &fixture, identity.0, identity.1)
            .map_err(|error| match error {
                ExecuteError::Timeout => "Reference command timed out".to_string(),
                ExecuteError::Io(error) => error.to_string(),
            })?;
        if status != 0 || stdout != case.stdout {
            return Err(format!(
                "Reference failed for {:?}: {status}, {stdout:?}, {stderr:?}",
                case.id
            ));
        }
    }
    Ok(())
}

fn seconds(started: Instant) -> f64 {
    (started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0
}

pub fn score<C>(
    forge: &Forge<C>,
    model: &str,
    case: &Case,
    directory: &Path,
    identity: (u32, u32),
) -> Map<String, Value>
where
    C: IoClient<Request = RuntimeRequest, Response = Value, Error = ForgeError>,
{
    let mut row = Map::new();
    row.insert("model".to_string(), json!(model));
    row.insert("case".to_string(), json!(case.id));
    row.insert("expected_stdout".to_string(), json!(case.stdout));
    let started = Instant::now();
    let (content, finish, usage) = match forge.generate(model, case) {
        Ok(result) => result,
        Err(error) => {
            row.insert("result".to_string(), json!("adapter_error"));
            row.insert("error".to_string(), json!(error.0));
            row.insert("seconds".to_string(), json!(seconds(started)));
            return row;
        }
    };
    row.insert("seconds".to_string(), json!(seconds(started)));
    row.insert(
        "finish_reason".to_string(),
        finish.clone().map(Value::String).unwrap_or(Value::Null),
    );
    row.insert("usage".to_string(), usage);
    let content = match content {
        Some(content) if !content.trim().is_empty() && finish.as_deref() == Some("stop") => content,
        _ => {
            row.insert("result".to_string(), json!("format_error"));
            return row;
        }
    };
    let command = content.trim().to_string();
    row.insert(
        "command".to_string(),
        json!(command.chars().take(512).collect::<String>()),
    );
    if command.lines().count() != 1 || command.starts_with("```") {
        row.insert("result".to_string(), json!("format_error"));
        return row;
    }
    let file_names: Vec<String> = case.files.keys().cloned().collect();
    let commands = match parse_command(&command, &file_names) {
        Ok(commands) => commands,
        Err(error) => {
            row.insert("result".to_string(), json!("policy_rejected"));
            row.insert("error".to_string(), json!(error.0));
            return row;
        }
    };
    match execute(&commands, &directory.join(&case.id), identity.0, identity.1) {
        Err(ExecuteError::Timeout) => {
            row.insert("result".to_string(), json!("command_timeout"));
            row
        }
        Err(ExecuteError::Io(error)) => {
            row.insert("result".to_string(), json!("command_failed"));
            row.insert("error".to_string(), json!(error.to_string()));
            row
        }
        Ok((status, stdout, stderr)) => {
            let result = if status != 0 {
                "command_failed"
            } else if stdout == case.stdout {
                "passed"
            } else {
                "wrong_output"
            };
            row.insert("result".to_string(), json!(result));
            row.insert("status".to_string(), json!(status));
            row.insert("stdout".to_string(), json!(stdout));
            row.insert("stderr".to_string(), json!(stderr));
            row
        }
    }
}

/// UTC stamp "%Y%m%dT%H%M%SZ" from the system clock.
pub fn utc_stamp() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        day_seconds / 3600,
        (day_seconds % 3600) / 60,
        day_seconds % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

pub fn run_benchmark(
    models: &[String],
    destination: &Path,
    cases: &[Case],
    fixtures: &Path,
    identity: (u32, u32),
) -> Result<i32, ForgeError> {
    let provider = Transient::new(LocalForgeClientFactory);
    run_benchmark_with_provider::<_, LocalForgeClient>(
        &provider,
        models,
        destination,
        cases,
        fixtures,
        identity,
    )
}

pub fn run_benchmark_with_provider<P, C>(
    provider: &P,
    models: &[String],
    destination: &Path,
    cases: &[Case],
    fixtures: &Path,
    identity: (u32, u32),
) -> Result<i32, ForgeError>
where
    C: IoClient<Request = RuntimeRequest, Response = Value, Error = ForgeError> + ?Sized,
    P: InstanceProvider<C>,
    P::Error: Into<ForgeError>,
{
    let lease = provider.acquire().map_err(Into::into)?;
    let client: &C = Deref::deref(&lease);
    let forge = Forge::with_client(BorrowedClient(client));
    run_benchmark_with(&forge, models, destination, cases, fixtures, identity)
}

pub fn run_benchmark_with<C>(
    forge: &Forge<C>,
    models: &[String],
    destination: &Path,
    cases: &[Case],
    fixtures: &Path,
    identity: (u32, u32),
) -> Result<i32, ForgeError>
where
    C: IoClient<Request = RuntimeRequest, Response = Value, Error = ForgeError>,
{
    let original = forge.request("GET", "/v1/runtime", None)?;
    if !matches!(
        original.get("state").and_then(Value::as_str),
        Some("ready") | Some("stopped")
    ) {
        return Err(forge_error(
            "Forge must be ready or stopped before starting a comparison".to_string(),
        ));
    }
    let available: Vec<String> = forge
        .request("GET", "/v1/models", None)?
        .get("data")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.get("id").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let missing: Vec<&String> = models
        .iter()
        .filter(|model| !available.contains(model))
        .collect();
    if !missing.is_empty() {
        let mut names: Vec<&str> = missing.iter().map(|model| model.as_str()).collect();
        names.sort();
        return Err(forge_error(format!(
            "Unavailable models: {}",
            names.join(", ")
        )));
    }
    std::fs::create_dir_all(destination).map_err(|error| forge_error(error.to_string()))?;
    std::fs::set_permissions(destination, std::fs::Permissions::from_mode(0o755))
        .map_err(|error| forge_error(error.to_string()))?;
    let stamp = utc_stamp();
    let mut run: Option<PathBuf> = None;
    for attempt in 0..100 {
        let candidate = destination.join(format!("{stamp}-driver-{attempt}"));
        if std::fs::create_dir(&candidate).is_ok() {
            run = Some(candidate);
            break;
        }
    }
    let run = run.ok_or_else(|| forge_error("Could not create a run directory".to_string()))?;
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755))
        .map_err(|error| forge_error(error.to_string()))?;
    println!("Receipts: {}", run.display());
    let mut summary = Map::new();
    summary.insert("initial_runtime".to_string(), original.clone());
    summary.insert("cases_per_model".to_string(), json!(cases.len()));
    summary.insert("models".to_string(), json!({}));
    let mut model_summaries = Map::new();
    let loop_result: Result<(), ForgeError> = (|| {
        let ledger_path = run.join("results.jsonl");
        let mut ledger =
            std::fs::File::create(&ledger_path).map_err(|error| forge_error(error.to_string()))?;
        for model in models {
            forge.select(model)?;
            let mut counts: BTreeMap<String, i64> = BTreeMap::new();
            for case in cases {
                let row = score(forge, model, case, fixtures, identity);
                let result = row
                    .get("result")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                writeln!(ledger, "{}", Value::Object(row))
                    .and_then(|_| ledger.flush())
                    .map_err(|error| forge_error(error.to_string()))?;
                *counts.entry(result.clone()).or_insert(0) += 1;
                println!("{model} {} {result}", case.id);
            }
            let passed = counts.get("passed").copied().unwrap_or(0);
            model_summaries.insert(
                model.clone(),
                json!({
                    "passed": passed,
                    "total": cases.len(),
                    "accuracy": passed as f64 / cases.len() as f64,
                    "outcomes": counts,
                }),
            );
        }
        Ok(())
    })();
    summary.insert("models".to_string(), Value::Object(model_summaries));
    let restore_result = forge.restore(&original);
    match &restore_result {
        Ok(restored) => {
            summary.insert("restored_runtime".to_string(), restored.clone());
        }
        Err(error) => {
            summary.insert("restore_error".to_string(), json!(error.0));
        }
    }
    let _ = std::fs::write(
        run.join("summary.json"),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&Value::Object(summary.clone())).unwrap_or_default()
        ),
    );
    restore_result.map(|_| ())?;
    loop_result?;
    let models_summary = summary
        .get("models")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let any_failed = models_summary
        .values()
        .any(|item| item.get("passed") != item.get("total"));
    Ok(i32::from(any_failed))
}

#[cfg(test)]
#[path = "benchmark_test.rs"]
mod tests;
