use crate::worker::error::WorkerError;
use crate::worker::ports_runtime::SupervisorPort;
use crate::worker::types::StopProof;

use super::super::super::identity::valid_unit;
use super::super::super::time::utc_now;
use super::super::supervisor::SystemdSupervisor;

impl SystemdSupervisor {
    pub(super) fn supervisor_proof(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
        if !valid_unit(unit) {
            return Err(WorkerError::Protocol("Invalid coding scope".to_string()));
        }
        let mut stopped = false;
        let command = self.root(&[
            "/usr/bin/systemctl",
            "show",
            &format!("{unit}.service"),
            "--property=LoadState,ActiveState,SubState,MainPID,ControlGroup",
        ]);
        if let Ok((returncode, stdout)) = self.command.run(&command, 10) {
            if returncode == 0 || returncode == 4 {
                let text = String::from_utf8_lossy(&stdout).into_owned();
                let mut fields: std::collections::BTreeMap<String, String> = Default::default();
                for line in text.lines() {
                    if let Some((key, value)) = line.split_once('=') {
                        fields.insert(key.to_string(), value.to_string());
                    }
                }
                let expected_group = format!("/system.slice/{unit}.service");
                let group = fields
                    .get("ControlGroup")
                    .cloned()
                    .unwrap_or_else(|| expected_group.clone());
                if group == expected_group {
                    let events = self
                        .cgroup_root
                        .join(group.trim_start_matches('/'))
                        .join("cgroup.events");
                    let mut empty = !events.parent().map(|p| p.exists()).unwrap_or(false);
                    if events.is_file() {
                        if let Ok(content) = std::fs::read_to_string(&events) {
                            let status: std::collections::BTreeMap<String, String> = content
                                .lines()
                                .filter_map(|line| {
                                    let mut parts = line.split_whitespace();
                                    Some((parts.next()?.to_string(), parts.next()?.to_string()))
                                })
                                .collect();
                            empty = status.get("populated").map(|v| v == "0").unwrap_or(false);
                        }
                    }
                    stopped = matches!(
                        fields.get("ActiveState").map(|s| s.as_str()),
                        Some("inactive" | "failed")
                    ) && fields.get("MainPID").map(|s| s.as_str()) == Some("0")
                        && empty;
                }
            }
        }
        Ok(StopProof {
            unit_name: unit.to_string(),
            scope_stopped: stopped,
            source: "systemd".to_string(),
            checked_at: utc_now(),
        })
    }

    pub(super) fn supervisor_stop(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
        if !valid_unit(unit) {
            return Err(WorkerError::Protocol("Invalid coding scope".to_string()));
        }
        let command = self.root(&["/usr/bin/systemctl", "stop", &format!("{unit}.service")]);
        let _ = self.command.run(&command, 15);
        self.proof(unit)
    }
}
