//! Shared static credential lifecycle for the privileged CLI and HTTP adapters.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::db::auth::{
    empty_store, generate_token, generate_token_for_id, is_token_id, read_store, salted_token_hash,
    validate_store, KNOWN_SCOPES, MAX_STORE_BYTES,
};
use crate::db::util::{epoch_from_iso, epoch_now, iso_from_epoch, token_hex};

pub const DEFAULT_FILE: &str = "/etc/homelab-forge/mcp/tokens.json";
pub const DEFAULT_GROUP: &str = "homelab_mcp";

#[derive(Debug, PartialEq, Eq)]
pub enum StoreError {
    Invalid(&'static str),
    Missing,
    Conflict(&'static str),
    Storage,
    CommitUncertain,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) | Self::Conflict(message) => f.write_str(message),
            Self::Missing => f.write_str("no credential with that id"),
            Self::CommitUncertain => {
                f.write_str("credential store may have changed; inspect before retrying")
            }
            Self::Storage => f.write_str("credential storage or handoff failed"),
        }
    }
}

impl From<io::Error> for StoreError {
    fn from(_: io::Error) -> Self {
        Self::Storage
    }
}

pub(crate) struct PendingHandoff {
    path: Option<PathBuf>,
}

impl Drop for PendingHandoff {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub struct CredentialStore {
    path: PathBuf,
    group: String,
}

impl CredentialStore {
    pub fn new(path: PathBuf, group: String) -> Self {
        Self { path, group }
    }

    fn load(&self) -> Result<Value, StoreError> {
        match read_store(&self.path, true) {
            Ok((data, _)) => Ok(data),
            Err(_) if matches!(self.path.symlink_metadata(), Err(err) if err.kind() == io::ErrorKind::NotFound) => {
                Ok(empty_store())
            }
            Err(_) => Err(StoreError::Storage),
        }
    }

    fn lock(&self) -> Result<nix::fcntl::Flock<File>, StoreError> {
        let mut name = self.path.as_os_str().to_owned();
        name.push(".lock");
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_CLOEXEC)
            .open(PathBuf::from(name))?;
        if !file.metadata()?.is_file() {
            return Err(StoreError::Storage);
        }
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        nix::fcntl::Flock::lock(file, nix::fcntl::FlockArg::LockExclusive)
            .map_err(|_| StoreError::Storage)
    }

    fn lock_credential(&self, id: &str) -> Result<nix::fcntl::Flock<File>, StoreError> {
        if !is_token_id(id) {
            return Err(StoreError::Invalid("expected a 12-character token id"));
        }
        self.lock()
    }

    fn save(&self, data: &Value) -> Result<(), StoreError> {
        validate_store(data).map_err(|_| StoreError::Storage)?;
        let mut text = serde_json::to_string_pretty(data).map_err(|_| StoreError::Storage)?;
        text.push('\n');
        if text.len() > MAX_STORE_BYTES {
            return Err(StoreError::Storage);
        }
        let parent = parent_dir(&self.path);
        let directory = File::open(parent)?;
        let temporary = parent.join(format!(".tokens-{}", token_hex(12)));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        let result = (|| -> Result<(), StoreError> {
            if nix::unistd::geteuid().is_root() {
                use std::os::fd::AsFd;
                let group = nix::unistd::Group::from_name(&self.group)
                    .map_err(|_| StoreError::Storage)?
                    .ok_or(StoreError::Storage)?;
                nix::unistd::fchown(
                    file.as_fd(),
                    Some(nix::unistd::Uid::from_raw(0)),
                    Some(group.gid),
                )
                .map_err(|_| StoreError::Storage)?;
            }
            file.set_permissions(std::fs::Permissions::from_mode(0o640))?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&temporary, &self.path)?;
            directory
                .sync_all()
                .map_err(|_| StoreError::CommitUncertain)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }

    pub(crate) fn handoff(
        &self,
        path: &Path,
        token: &str,
    ) -> Result<Option<PendingHandoff>, StoreError> {
        let parent = parent_dir(path);
        let directory = File::open(parent)?;
        let info = directory.metadata()?;
        if !info.is_dir()
            || info.uid() != nix::unistd::geteuid().as_raw()
            || info.mode() & 0o022 != 0
        {
            return Err(StoreError::Invalid(
                "handoff directory must be owned by the operator and protected from other writers",
            ));
        }
        if path.file_name() == self.path.file_name()
            && parent.canonicalize()? == parent_dir(&self.path).canonicalize()?
        {
            return Err(StoreError::Invalid(
                "handoff file must differ from the verifier store",
            ));
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        if let Err(error) = writeln!(file, "{token}")
            .and_then(|()| file.sync_all())
            .and_then(|()| directory.sync_all())
        {
            let _ = std::fs::remove_file(path);
            return Err(error.into());
        }
        Ok(Some(PendingHandoff {
            path: Some(path.to_owned()),
        }))
    }

    fn save_issued(
        &self,
        data: &Value,
        mut handoff: Option<PendingHandoff>,
    ) -> Result<(), StoreError> {
        let result = self.save(data);
        if let Some(file) = handoff
            .as_mut()
            .filter(|_| result.is_ok() || result == Err(StoreError::CommitUncertain))
        {
            file.path = None;
        }
        result
    }

    pub(crate) fn list(&self) -> Result<Vec<Value>, StoreError> {
        let data = self.load()?;
        let now = epoch_now() as i64;
        Ok(data["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| metadata(record, now))
            .collect())
    }

    pub(crate) fn create<T>(
        &self,
        name: String,
        ttl_days: i64,
        mut scopes: Vec<String>,
        deliver: impl FnOnce(&str, &str) -> Result<(Option<PendingHandoff>, T), StoreError>,
    ) -> Result<(Value, T), StoreError> {
        if !name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
            || name.len() > 64
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b" ._@:-".contains(&byte))
        {
            return Err(StoreError::Invalid(
                "name must be 1–64 characters from letters, digits, space, . _ @ : -",
            ));
        }
        check_ttl(ttl_days)?;
        if scopes.is_empty() {
            scopes.push("read".into());
        }
        scopes.sort();
        scopes.dedup();
        if !scopes
            .iter()
            .all(|scope| KNOWN_SCOPES.contains(&scope.as_str()))
        {
            return Err(StoreError::Invalid("unknown credential scope"));
        }
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o750)
            .create(parent_dir(&self.path))?;
        let _locked = self.lock()?;
        let mut data = self.load()?;
        let tokens = data["tokens"].as_array_mut().unwrap();
        let (mut id, mut token) = generate_token();
        while tokens
            .iter()
            .any(|record| record["id"].as_str() == Some(&id))
        {
            (id, token) = generate_token();
        }
        let now = epoch_now() as i64;
        let salt = token_hex(16);
        let record = json!({
            "id": id, "name": name, "scopes": scopes,
            "sha256": salted_token_hash(&salt, &token), "salt": salt,
            "created_at": iso_from_epoch(now), "expires_at": iso_from_epoch(now + ttl_days * 86_400),
            "revoked_at": null
        });
        let result = metadata(&record, now);
        let (handoff, delivery) = deliver(&id, &token)?;
        tokens.push(record);
        self.save_issued(&data, handoff)?;
        Ok((result, delivery))
    }

    pub(crate) fn rotate<T>(
        &self,
        id: &str,
        ttl_days: i64,
        overlap_hours: i64,
        deliver: impl FnOnce(&str) -> Result<(Option<PendingHandoff>, T), StoreError>,
    ) -> Result<(Value, T), StoreError> {
        check_ttl(ttl_days)?;
        if !(0..=24).contains(&overlap_hours) {
            return Err(StoreError::Invalid(
                "overlap_hours must be between 0 and 24",
            ));
        }
        let _locked = self.lock_credential(id)?;
        let mut data = self.load()?;
        let record = find(&mut data, id)?;
        if !record["revoked_at"].is_null() {
            return Err(StoreError::Conflict("revoked credential cannot be rotated"));
        }
        let now = epoch_now() as i64;
        if record
            .pointer("/previous/expires_at")
            .and_then(Value::as_str)
            .and_then(epoch_from_iso)
            .is_some_and(|expires| expires > now)
        {
            return Err(StoreError::Conflict("a rotation is still active"));
        }
        let old_expires = record["expires_at"]
            .as_str()
            .and_then(epoch_from_iso)
            .unwrap();
        let overlap_until = old_expires.min(now + overlap_hours * 3600);
        let mut previous =
            json!({"sha256": record["sha256"], "expires_at": iso_from_epoch(overlap_until)});
        if let Some(salt) = record.get("salt") {
            previous["salt"] = salt.clone();
        }
        let token = generate_token_for_id(id);
        let salt = token_hex(16);
        let (handoff, delivery) = deliver(&token)?;
        let object = record.as_object_mut().unwrap();
        if overlap_until > now {
            object.insert("previous".into(), previous);
        } else {
            object.remove("previous");
        }
        object.insert("sha256".into(), json!(salted_token_hash(&salt, &token)));
        object.insert("salt".into(), json!(salt));
        object.insert("rotated_at".into(), json!(iso_from_epoch(now)));
        object.insert("rotation_id".into(), json!(token_hex(16)));
        object.remove("rotation_finished_at");
        object.insert(
            "expires_at".into(),
            json!(iso_from_epoch(now + ttl_days * 86_400)),
        );
        let result = metadata(record, now);
        self.save_issued(&data, handoff)?;
        Ok((result, delivery))
    }

    pub(crate) fn finish(&self, id: &str, rotation_id: &str) -> Result<bool, StoreError> {
        let _locked = self.lock_credential(id)?;
        let mut data = self.load()?;
        let record = find(&mut data, id)?;
        if record["rotation_id"].as_str() != Some(rotation_id) {
            return Err(StoreError::Conflict(
                "rotation id does not match the most recent rotation",
            ));
        }
        if record.as_object_mut().unwrap().remove("previous").is_none() {
            return Ok(false);
        }
        record["rotation_finished_at"] = json!(iso_from_epoch(epoch_now() as i64));
        self.save(&data)?;
        Ok(true)
    }

    pub(crate) fn revoke(&self, id: &str) -> Result<(Value, bool), StoreError> {
        let _locked = self.lock_credential(id)?;
        let mut data = self.load()?;
        let record = find(&mut data, id)?;
        let now = epoch_now() as i64;
        let changed = record["revoked_at"].is_null();
        if changed {
            record["revoked_at"] = json!(iso_from_epoch(now));
            record.as_object_mut().unwrap().remove("previous");
        }
        let result = metadata(record, now);
        if changed {
            self.save(&data)?;
        }
        Ok((result, changed))
    }
}

fn check_ttl(ttl_days: i64) -> Result<(), StoreError> {
    if !(1..=365).contains(&ttl_days) {
        return Err(StoreError::Invalid("ttl_days must be between 1 and 365"));
    }
    Ok(())
}

fn find<'a>(data: &'a mut Value, id: &str) -> Result<&'a mut Value, StoreError> {
    data["tokens"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|record| record["id"].as_str() == Some(id))
        .ok_or(StoreError::Missing)
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn metadata(record: &Value, now: i64) -> Value {
    let status = if !record["revoked_at"].is_null() {
        "revoked"
    } else if record["expires_at"]
        .as_str()
        .and_then(epoch_from_iso)
        .is_some_and(|expiry| expiry <= now)
    {
        "expired"
    } else {
        "active"
    };
    json!({
        "id": record["id"], "name": record["name"], "scopes": record["scopes"], "status": status,
        "created_at": record["created_at"], "expires_at": record["expires_at"], "revoked_at": record["revoked_at"],
        "rotated_at": record["rotated_at"], "rotation_id": record["rotation_id"],
        "rotation_finished_at": record["rotation_finished_at"],
        "overlap_until": record.pointer("/previous/expires_at")
    })
}

#[cfg(test)]
#[path = "credential_store_test.rs"]
mod tests;
