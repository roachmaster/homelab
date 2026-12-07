//! Run a model comparison and write the receipt directory.

use std::collections::BTreeMap;
use std::io::Write;
use std::ops::Deref;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use forge_core::io_client::IoClient;
use forge_core::provider::{InstanceProvider, Transient};
use serde_json::{json, Map, Value};

use super::cases::Case;
use super::error::{forge_error, ForgeError};
use super::forge::Forge;
use super::runtime::{LocalForgeClient, LocalForgeClientFactory, RuntimeRequest};
use super::score::score;
use super::stamp::utc_stamp;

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
    let run = run.ok_or_else(|| {
        forge_error("Could not create a run directory".to_string())
    })?;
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
        let mut ledger = std::fs::File::create(&ledger_path)
            .map_err(|error| forge_error(error.to_string()))?;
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
