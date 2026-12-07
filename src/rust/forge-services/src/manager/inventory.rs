//! Inventory loading, service definitions, and listing.

use super::{error, ServiceError};
use serde_yaml_ng::Value as Yaml;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(super) fn valid_service_name(name: &str) -> bool {
    // [A-Za-z0-9][A-Za-z0-9_.@-]*\.service
    name.len() > ".service".len()
        && name.ends_with(".service")
        && name
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '@' | '-'))
}

pub(super) fn valid_drop_in(name: &str) -> bool {
    // [A-Za-z0-9][A-Za-z0-9_.-]*\.conf
    name.len() > ".conf".len()
        && name.ends_with(".conf")
        && name
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

pub fn listeners(component: &Yaml) -> Vec<String> {
    ["listener", "ipv6_listener"]
        .iter()
        .filter_map(|key| {
            component
                .get(*key)
                .and_then(Yaml::as_str)
                .map(str::to_string)
        })
        .collect()
}

fn yaml_str<'a>(value: &'a Yaml, key: &str) -> Result<&'a str, ServiceError> {
    value
        .get(key)
        .and_then(Yaml::as_str)
        .ok_or_else(|| error(format!("Missing or invalid key {key}")))
}

/// Load and validate the inventory (load_inventory in services.py).
pub fn load_inventory(path: &Path) -> Result<BTreeMap<String, Yaml>, ServiceError> {
    let text = std::fs::read_to_string(path).map_err(|io| error(io.to_string()))?;
    let inventory: Yaml = serde_yaml_ng::from_str(&text).map_err(|yaml| error(yaml.to_string()))?;
    let items = inventory
        .get("components")
        .and_then(Yaml::as_sequence)
        .ok_or_else(|| error("Missing components"))?;
    let mut components = BTreeMap::new();
    let mut ports: Vec<(String, String, u32)> = Vec::new();
    for item in items {
        let component = yaml_str(item, "id")?.to_string();
        if components.contains_key(&component) {
            return Err(error(format!("Duplicate inventory component {component}.")));
        }
        let placement = yaml_str(item, "placement")?.to_string();
        for endpoint in listeners(item) {
            let (address, port) = endpoint
                .rsplit_once(':')
                .ok_or_else(|| error(format!("Invalid listener for {component}: {endpoint}")))?;
            let port_number: u32 = port
                .parse()
                .ok()
                .filter(|value| {
                    (1..=65535).contains(value) && port.chars().all(|c| c.is_ascii_digit())
                })
                .ok_or_else(|| error(format!("Invalid listener for {component}: {endpoint}")))?;
            if address.is_empty() {
                return Err(error(format!(
                    "Invalid listener for {component}: {endpoint}"
                )));
            }
            let key = (placement.clone(), address.to_string(), port_number);
            if ports.contains(&key) {
                return Err(error(format!(
                    "Duplicate listener on {placement}: {endpoint}"
                )));
            }
            ports.push(key);
        }
        components.insert(component, item.clone());
    }
    Ok(components)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub unit: String,
    pub drop_ins: Vec<String>,
    pub tcp_listeners: Vec<String>,
}

impl Service {
    pub fn from_component(item: &Yaml) -> Result<Service, ServiceError> {
        let id = yaml_str(item, "id")?;
        if item.get("placement").and_then(Yaml::as_str) != Some("mission-control")
            || item.get("lifecycle").is_none()
        {
            return Err(error(format!("{id} has no managed Mission Control unit.")));
        }
        let unit = yaml_str(item, "service")?.to_string();
        let drop_ins: Vec<String> = item
            .get("lifecycle")
            .and_then(|lifecycle| lifecycle.get("drop_ins"))
            .and_then(Yaml::as_sequence)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(Yaml::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if !valid_service_name(&unit)
            || drop_ins
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != drop_ins.len()
        {
            return Err(error(format!("Invalid service definition for {id}.")));
        }
        if drop_ins.iter().any(|name| !valid_drop_in(name)) {
            return Err(error(format!("Invalid drop-in name for {id}.")));
        }
        Ok(Service {
            tcp_listeners: listeners(item),
            unit,
            drop_ins,
        })
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        let mut paths = vec![PathBuf::from(&self.unit)];
        for name in &self.drop_ins {
            paths.push(PathBuf::from(format!("{}.d", self.unit)).join(name));
        }
        paths
    }
}

pub fn show_inventory(components: &BTreeMap<String, Yaml>) -> String {
    let mut out = String::new();
    for item in components.values() {
        for endpoint in listeners(item) {
            out.push_str(&format!(
                "{:<16} {:<29} {:<27} {}\n",
                item.get("placement").and_then(Yaml::as_str).unwrap_or(""),
                endpoint,
                item.get("id").and_then(Yaml::as_str).unwrap_or(""),
                item.get("service").and_then(Yaml::as_str).unwrap_or("")
            ));
        }
    }
    out
}
