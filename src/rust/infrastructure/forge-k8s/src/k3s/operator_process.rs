//! Bounded subprocess calls for host-side provisioning commands.

use forge_clients::process::{ProcessCall, ProcessResponse, StdioPolicy, TeardownPolicy};
use std::time::Duration;

pub(super) fn checked(call: ProcessCall<'_>) -> Result<ProcessResponse, String> {
    let program = call.build().argv[0].clone();
    let response = call
        .stdio(StdioPolicy::Capture {
            max_stdout: Some(1024 * 1024),
            max_stderr: Some(64 * 1024),
            discard_stderr: false,
        })
        .teardown(TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(2),
            kill_wait: Duration::from_secs(2),
        })
        .execute()
        .map_err(|err| format!("{program}: {err}"))?;
    if !response.status.success() || response.timed_out {
        return Err(format!(
            "{program}: {}: {}",
            response.status,
            String::from_utf8_lossy(&response.stderr).trim()
        ));
    }
    Ok(response)
}

pub(super) fn named_flags<'a>(
    args: &'a [String],
    allowed: &[&str],
) -> Result<std::collections::BTreeMap<&'a str, &'a str>, String> {
    let mut parsed = std::collections::BTreeMap::new();
    let mut iter = args.iter().map(String::as_str);
    while let Some(flag) = iter.next() {
        if !allowed.contains(&flag) || parsed.contains_key(flag) {
            return Err(format!("unknown or repeated option {flag}"));
        }
        let value = iter
            .next()
            .filter(|value| !value.starts_with("--") && !value.is_empty())
            .ok_or_else(|| format!("missing value for {flag}"))?;
        parsed.insert(flag, value);
    }
    Ok(parsed)
}
