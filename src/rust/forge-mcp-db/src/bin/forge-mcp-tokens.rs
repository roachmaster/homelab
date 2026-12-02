//! Issue, rotate, list and revoke Homelab MCP bearer tokens.
//! The verifier store contains hashes and salts. Newly issued credentials can be
//! handed off through an exclusive owner-only file.

use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use forge_mcp_db::auth::{
    empty_store, generate_token, generate_token_for_id, is_token_id, read_store, salted_token_hash,
    validate_store, KNOWN_SCOPES, MAX_STORE_BYTES,
};
use forge_mcp_db::util::{epoch_from_iso, epoch_now, iso_from_epoch, token_hex};

const DEFAULT_FILE: &str = "/etc/homelab-forge/mcp/tokens.json";
const DEFAULT_GROUP: &str = "homelab_mcp";
const MAX_TTL_DAYS: i64 = 365;
const MAX_OVERLAP_HOURS: i64 = 24;

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1);
}

fn require_root() {
    if nix::unistd::geteuid().as_raw() != 0
        && std::env::var("HOMELAB_MCP_TOKENS_ALLOW_NONROOT").as_deref() != Ok("1")
    {
        fail("forge-mcp-tokens must run as root (sudo).");
    }
}

fn load(path: &Path) -> Value {
    match read_store(path, true) {
        Ok((data, _)) => data,
        Err(error) => {
            if !path.exists() {
                empty_store()
            } else {
                fail(&format!("Cannot read {}: {error}", path.display()))
            }
        }
    }
}

fn save(path: &Path, data: &Value, group: &str) {
    validate_store(data)
        .unwrap_or_else(|error| fail(&format!("cannot publish token store: {error}")));
    let mut text = serde_json::to_string_pretty(data).expect("store serializes");
    text.push('\n');
    if text.len() > MAX_STORE_BYTES {
        fail("cannot publish token store larger than the server limit");
    }
    let parent = parent_dir(path);
    let temporary = parent.join(format!(".tokens-{}", forge_mcp_db::util::token_hex(6)));
    let write = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        if nix::unistd::geteuid().as_raw() == 0 {
            let gid = nix::unistd::Group::from_name(group)?
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "token store group does not exist",
                    )
                })?
                .gid;
            use std::os::unix::io::AsFd;
            nix::unistd::fchown(file.as_fd(), Some(nix::unistd::Uid::from_raw(0)), Some(gid))?;
        }
        file.set_permissions(std::fs::Permissions::from_mode(0o640))?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)?;
        let directory = std::fs::File::open(parent)?;
        directory.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write {
        let _ = std::fs::remove_file(&temporary);
        fail(&format!("cannot save {}: {error}", path.display()));
    }
}

struct Locked {
    _file: nix::fcntl::Flock<std::fs::File>,
}

fn lock(path: &Path) -> Locked {
    let lock_path = PathBuf::from(format!("{}.lock", path.display()));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&lock_path)
        .unwrap_or_else(|error| fail(&format!("cannot open lock: {error}")));
    let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    match nix::fcntl::Flock::lock(file, nix::fcntl::FlockArg::LockExclusive) {
        Ok(flock) => Locked { _file: flock },
        Err((_, error)) => fail(&format!("cannot lock: {error}")),
    }
}

fn status(record: &Value, now: i64) -> &'static str {
    if record
        .get("revoked_at")
        .is_some_and(|value| !value.is_null())
    {
        return "revoked";
    }
    let expires = record
        .get("expires_at")
        .and_then(Value::as_str)
        .and_then(epoch_from_iso)
        .unwrap_or(i64::MAX);
    if expires <= now {
        "expired"
    } else {
        "active"
    }
}

fn name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    name.chars().count() <= 64 && chars.all(|c| c.is_ascii_alphanumeric() || " ._@:-".contains(c))
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn store_handoff(store: &Path, path: &Path, token: &str) {
    let parent = parent_dir(path);
    let directory = std::fs::File::open(parent)
        .unwrap_or_else(|error| fail(&format!("cannot open handoff directory: {error}")));
    let info = directory
        .metadata()
        .unwrap_or_else(|error| fail(&format!("cannot inspect handoff directory: {error}")));
    if !info.is_dir() || info.uid() != nix::unistd::geteuid().as_raw() || info.mode() & 0o022 != 0 {
        fail("handoff directory must be owned by the operator and protected from other writers");
    }
    if path.file_name() == store.file_name()
        && parent.canonicalize().ok() == parent_dir(store).canonicalize().ok()
    {
        fail("handoff file must be separate from the verifier store");
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap_or_else(|error| fail(&format!("cannot create private handoff file: {error}")));
    let saved = writeln!(file, "{token}")
        .and_then(|()| file.sync_all())
        .and_then(|()| directory.sync_all());
    if let Err(error) = saved {
        let _ = std::fs::remove_file(path);
        fail(&format!("cannot write private handoff file: {error}"));
    }
}

fn check_ttl(days: i64) {
    if !(1..=MAX_TTL_DAYS).contains(&days) {
        fail(&format!("--ttl-days must be between 1 and {MAX_TTL_DAYS}"));
    }
}

fn command_create(file: &Path, group: &str, args: &[String]) {
    let mut name: Option<String> = None;
    let mut ttl_days: i64 = 90;
    let mut scopes: Vec<String> = Vec::new();
    let mut output = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--name" => {
                name = args.get(index + 1).cloned();
                index += 2;
            }
            "--ttl-days" => {
                ttl_days = args
                    .get(index + 1)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or_else(|| fail("--ttl-days must be an integer"));
                index += 2;
            }
            "--output" => {
                output = Some(PathBuf::from(
                    args.get(index + 1)
                        .unwrap_or_else(|| fail("--output requires a path")),
                ));
                index += 2;
            }
            "--scope" => {
                if let Some(value) = args.get(index + 1) {
                    scopes.push(value.clone());
                }
                index += 2;
            }
            _ => fail("unrecognized create option"),
        }
    }
    let name = name.unwrap_or_else(|| fail("--name is required"));
    if !name_ok(&name) {
        fail("--name must be 1-64 characters: letters, digits, space, . _ @ : -");
    }
    check_ttl(ttl_days);
    if scopes.is_empty() {
        scopes.push("read".to_string());
    }
    scopes.sort();
    scopes.dedup();
    if !scopes
        .iter()
        .all(|scope| KNOWN_SCOPES.contains(&scope.as_str()))
    {
        fail(&format!(
            "unknown scope; allowed: {}",
            KNOWN_SCOPES.join(", ")
        ));
    }
    if let Some(parent) = file.parent() {
        use std::os::unix::fs::DirBuilderExt;
        let _ = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o750)
            .create(parent);
    }
    let (token_id, expires, token) = {
        let _locked = lock(file);
        let mut data = load(file);
        let existing: Vec<String> = data["tokens"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|record| record.get("id").and_then(Value::as_str).map(str::to_string))
            .collect();
        let (mut token_id, mut token) = generate_token();
        while existing.contains(&token_id) {
            (token_id, token) = generate_token();
        }
        let created = epoch_now() as i64;
        let expires = iso_from_epoch(created + ttl_days * 86_400);
        let salt = token_hex(16);
        let record = json!({
            "id": token_id,
            "name": name,
            "sha256": salted_token_hash(&salt, &token),
            "salt": salt,
            "scopes": scopes,
            "created_at": iso_from_epoch(created),
            "expires_at": expires,
            "revoked_at": Value::Null,
        });
        if let Some(path) = &output {
            store_handoff(file, path, &token);
        }
        data["tokens"].as_array_mut().unwrap().push(record);
        save(file, &data, group);
        (token_id, expires, token)
    };
    eprintln!(
        "Created token {token_id} ({name}), scopes {}, expires {expires}.",
        scopes.join(",")
    );
    if output.is_some() {
        eprintln!("Credential written to the private handoff file.");
    } else {
        eprintln!("Copy the credential now. The verifier store cannot recover it.");
        println!("{token}");
    }
}

fn command_list(file: &Path, as_json: bool) {
    let data = load(file);
    let now = epoch_now() as i64;
    let rows: Vec<Value> = data["tokens"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|record| {
            json!({
                "id": record.get("id"),
                "name": record.get("name"),
                "scopes": record.get("scopes"),
                "created_at": record.get("created_at"),
                "expires_at": record.get("expires_at"),
                "revoked_at": record.get("revoked_at"),
                "rotated_at": record.get("rotated_at"),
                "rotation_finished_at": record.get("rotation_finished_at"),
                "rotation_id": record.get("rotation_id"),
                "overlap_until": record.pointer("/previous/expires_at"),
                "status": status(record, now),
            })
        })
        .collect();
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&Value::Array(rows)).unwrap()
        );
        return;
    }
    if rows.is_empty() {
        println!("No tokens.");
        return;
    }
    println!(
        "{:<12}  {:<8}  {:<20}  {:<8}  NAME",
        "ID", "STATUS", "EXPIRES", "SCOPES"
    );
    for row in &rows {
        let scopes = row["scopes"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        println!(
            "{:<12}  {:<8}  {:<20}  {:<8}  {}",
            row["id"].as_str().unwrap_or_default(),
            row["status"].as_str().unwrap_or_default(),
            row["expires_at"].as_str().unwrap_or_default(),
            scopes,
            row["name"].as_str().unwrap_or_default()
        );
    }
}

fn command_revoke(file: &Path, group: &str, id: &str) {
    if !is_token_id(id) {
        fail("token id must be the 12-character id shown by list");
    }
    let _locked = lock(file);
    let mut data = load(file);
    let tokens = data["tokens"].as_array_mut().unwrap();
    for record in tokens.iter_mut() {
        if record.get("id").and_then(Value::as_str) == Some(id) {
            if let Some(revoked) = record.get("revoked_at").and_then(Value::as_str) {
                println!("Token {id} was already revoked at {revoked}.");
                return;
            }
            let name = record
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            record["revoked_at"] = Value::String(iso_from_epoch(epoch_now() as i64));
            record.as_object_mut().unwrap().remove("previous");
            save(file, &data, group);
            println!("Revoked token {id} ({name}).");
            return;
        }
    }
    fail(&format!("No token with id {id}."));
}

fn command_rotate(file: &Path, group: &str, args: &[String]) {
    let (id, flags) = args
        .split_first()
        .unwrap_or_else(|| fail("rotate requires a token id"));
    if !is_token_id(id) {
        fail("rotate requires the 12-character token id shown by list");
    }
    let mut output = None;
    let mut ttl_days = 30;
    let mut overlap_hours = 1;
    for pair in flags.chunks(2) {
        let [flag, value] = pair else {
            fail("rotation options require a value");
        };
        match flag.as_str() {
            "--output" => output = Some(PathBuf::from(value)),
            "--ttl-days" => {
                ttl_days = value
                    .parse()
                    .unwrap_or_else(|_| fail("--ttl-days must be an integer"))
            }
            "--overlap-hours" => {
                overlap_hours = value
                    .parse()
                    .unwrap_or_else(|_| fail("--overlap-hours must be an integer"))
            }
            _ => fail("unknown rotation option"),
        }
    }
    let output = output.unwrap_or_else(|| fail("rotate requires --output PATH"));
    check_ttl(ttl_days);
    if !(0..=MAX_OVERLAP_HOURS).contains(&overlap_hours) {
        fail(&format!(
            "--overlap-hours must be between 0 and {MAX_OVERLAP_HOURS}"
        ));
    }

    let _locked = lock(file);
    let mut data = load(file);
    let record = data["tokens"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|record| record["id"].as_str() == Some(id))
        .unwrap_or_else(|| fail("no token with that id"));
    if !record["revoked_at"].is_null() {
        fail("revoked token cannot be rotated");
    }
    let now = epoch_now() as i64;
    if record
        .pointer("/previous/expires_at")
        .and_then(Value::as_str)
        .and_then(epoch_from_iso)
        .is_some_and(|expires| expires > now)
    {
        fail("a rotation is still active; finish it after confirming client delivery");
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
    let expires = iso_from_epoch(now + ttl_days * 86_400);
    let rotation_id = token_hex(16);
    store_handoff(file, &output, &token);
    let record = record.as_object_mut().unwrap();
    if overlap_until > now {
        record.insert("previous".into(), previous);
    } else {
        record.remove("previous");
    }
    record.insert("sha256".into(), json!(salted_token_hash(&salt, &token)));
    record.insert("salt".into(), json!(salt));
    record.insert("rotated_at".into(), json!(iso_from_epoch(now)));
    record.insert("rotation_id".into(), json!(rotation_id));
    record.remove("rotation_finished_at");
    record.insert("expires_at".into(), json!(expires));
    save(file, &data, group);
    println!("Rotated token {id}. Rotation id {rotation_id}. New expiry {expires}.");
}

fn command_finish_rotation(file: &Path, group: &str, id: &str, rotation_id: &str) {
    if !is_token_id(id) {
        fail("finish-rotation requires the 12-character token id shown by list");
    }
    let _locked = lock(file);
    let mut data = load(file);
    let record = data["tokens"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|record| record["id"].as_str() == Some(id))
        .unwrap_or_else(|| fail("no token with that id"));
    if record["rotation_id"].as_str() != Some(rotation_id) {
        fail("rotation id does not match the most recent rotation");
    }
    if record.as_object_mut().unwrap().remove("previous").is_some() {
        record["rotation_finished_at"] = json!(iso_from_epoch(epoch_now() as i64));
        save(file, &data, group);
        println!("Retired the previous credential for {id}.");
    } else {
        println!("No previous credential for {id}.");
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut file = PathBuf::from(DEFAULT_FILE);
    let mut group = DEFAULT_GROUP.to_string();
    let mut index = 0;
    while index < argv.len() {
        match argv[index].as_str() {
            "--file" => {
                file = PathBuf::from(argv.get(index + 1).cloned().unwrap_or_default());
                index += 2;
            }
            "--group" => {
                group = argv.get(index + 1).cloned().unwrap_or_default();
                index += 2;
            }
            _ => break,
        }
    }
    let rest = &argv[index..];
    require_root();
    match rest.first().map(String::as_str) {
        Some("create") => command_create(&file, &group, &rest[1..]),
        Some("rotate") => command_rotate(&file, &group, &rest[1..]),
        Some("finish-rotation") => {
            let id = rest.get(1).unwrap_or_else(|| fail("finish-rotation requires a token id"));
            let rotation_id = rest.get(2).unwrap_or_else(|| fail("finish-rotation requires the rotation id shown by rotate"));
            command_finish_rotation(&file, &group, id, rotation_id);
        }
        Some("list") => command_list(&file, rest.iter().any(|arg| arg == "--json")),
        Some("revoke") => {
            let id = rest
                .get(1)
                .cloned()
                .unwrap_or_else(|| fail("revoke needs a token id"));
            command_revoke(&file, &group, &id);
        }
        _ => fail("usage: forge-mcp-tokens [--file PATH] [--group GROUP] <create|list|rotate|finish-rotation|revoke> ..."),
    }
}
