use crate::worker::error::WorkerError;

/// forge-coding- + the attempt UUID's hex (work_executor.unit_name).
pub fn unit_name(attempt_id: &str) -> Result<String, WorkerError> {
    let parsed = uuid::Uuid::parse_str(attempt_id)
        .map_err(|_| WorkerError::Protocol("Noncanonical coding attempt identity".to_string()))?;
    if parsed.to_string() != attempt_id {
        return Err(WorkerError::Protocol(
            "Noncanonical coding attempt identity".to_string(),
        ));
    }
    Ok(format!("forge-coding-{}", attempt_id.replace('-', "")))
}

/// ^forge-coding-[0-9a-f]{32}$
pub fn valid_unit(unit: &str) -> bool {
    unit.strip_prefix("forge-coding-")
        .map(|rest| {
            rest.len() == 32
                && rest
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        })
        .unwrap_or(false)
}
