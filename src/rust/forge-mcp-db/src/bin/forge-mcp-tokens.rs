//! Privileged command-line adapter for the static credential store.

use std::path::PathBuf;

use forge_core::bridge::DispatchError;
use forge_core::ingress::{Envelope, Header};
use forge_mcp_db::credential_command::{
    bridge, Context, Delivery, Handoff, Kind, Request, Response, Update,
};
use forge_mcp_db::credential_store::{CredentialStore, DEFAULT_FILE, DEFAULT_GROUP};
use forge_mcp_db::util::token_hex;
use serde_json::Value;

fn fail(message: impl std::fmt::Display) -> ! {
    eprintln!("{message}");
    std::process::exit(1);
}

fn take(args: &mut impl Iterator<Item = String>, field: &str) -> String {
    args.next()
        .unwrap_or_else(|| fail(format!("{field} requires a value")))
}

fn number(args: &mut impl Iterator<Item = String>, field: &str) -> i64 {
    take(args, field)
        .parse()
        .unwrap_or_else(|_| fail(format!("{field} must be an integer")))
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut file = PathBuf::from(DEFAULT_FILE);
    let mut group = DEFAULT_GROUP.to_owned();
    let command = loop {
        match args.next().as_deref() {
            Some("--file") => file = PathBuf::from(take(&mut args, "--file")),
            Some("--group") => group = take(&mut args, "--group"),
            Some(command) => break command.to_owned(),
            None => fail("usage: forge-mcp-tokens [--file PATH] [--group GROUP] <create|list|rotate|finish-rotation|revoke> ..."),
        }
    };
    let context = Context::local_cli(CredentialStore::new(file, group));
    let bridge = bridge();
    let call = |kind: Kind, request| {
        let header = Header::new(kind.route(), token_hex(12)).expect("valid request id");
        match bridge.dispatch(Envelope::new(header, request), &context) {
            Ok(response) => response.payload,
            Err(DispatchError::Admission(_)) => fail("forge-mcp-tokens must run as root"),
            Err(error) => fail(error),
        }
    };
    match command.as_str() {
        "create" => {
            let mut name = None;
            let mut ttl = 90;
            let mut scopes = Vec::new();
            let mut output = None;
            while let Some(flag) = args.next() {
                match flag.as_str() {
                    "--name" => name = Some(take(&mut args, "--name")),
                    "--ttl-days" => ttl = number(&mut args, "--ttl-days"),
                    "--scope" => scopes.push(take(&mut args, "--scope")),
                    "--output" => output = Some(PathBuf::from(take(&mut args, "--output"))),
                    _ => fail("unrecognized create option"),
                }
            }
            let Response::Issued {
                metadata: record,
                delivery,
            } = call(
                Kind::Create,
                Request::Create {
                    name: name.unwrap_or_else(|| fail("--name is required")),
                    ttl_days: ttl,
                    scopes,
                    handoff: output.map(Handoff::File).unwrap_or(Handoff::Stdout),
                },
            )
            else {
                fail("unexpected create response")
            };
            eprintln!(
                "Created token {} ({}), scopes {}, expires {}.",
                field(&record, "id"),
                field(&record, "name"),
                scopes_string(&record),
                field(&record, "expires_at")
            );
            if let Delivery::Stdout(token) = delivery {
                eprintln!("Copy the credential now. The verifier store cannot recover it.");
                println!("{token}");
            } else {
                eprintln!("Credential written to the private handoff file.");
            }
        }
        "list" => {
            let Response::Listed(rows) = call(Kind::List, Request::List) else {
                fail("unexpected list response")
            };
            if args.any(|arg| arg == "--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&rows).expect("metadata serializes")
                );
            } else if rows.is_empty() {
                println!("No tokens.");
            } else {
                println!(
                    "{:<12}  {:<8}  {:<20}  {:<8}  NAME",
                    "ID", "STATUS", "EXPIRES", "SCOPES"
                );
                for row in rows {
                    println!(
                        "{:<12}  {:<8}  {:<20}  {:<8}  {}",
                        field(&row, "id"),
                        field(&row, "status"),
                        field(&row, "expires_at"),
                        scopes_string(&row),
                        field(&row, "name")
                    );
                }
            }
        }
        "rotate" => {
            let id = take(&mut args, "rotate");
            let mut ttl = 30;
            let mut overlap = 1;
            let mut output = None;
            while let Some(flag) = args.next() {
                match flag.as_str() {
                    "--output" => output = Some(PathBuf::from(take(&mut args, "--output"))),
                    "--ttl-days" => ttl = number(&mut args, "--ttl-days"),
                    "--overlap-hours" => overlap = number(&mut args, "--overlap-hours"),
                    _ => fail("unknown rotation option"),
                }
            }
            let output = output.unwrap_or_else(|| fail("rotate requires --output PATH"));
            let Response::Issued { metadata: row, .. } = call(
                Kind::Update,
                Request::Update {
                    id: id.clone(),
                    action: Update::Rotate {
                        ttl_days: ttl,
                        overlap_hours: overlap,
                        handoff: Handoff::File(output),
                    },
                },
            ) else {
                fail("unexpected rotation response")
            };
            println!(
                "Rotated token {id}. Rotation id {}. New expiry {}.",
                field(&row, "rotation_id"),
                field(&row, "expires_at")
            );
        }
        "finish-rotation" => {
            let id = take(&mut args, "finish-rotation");
            let rotation = take(&mut args, "rotation id");
            let Response::Finished { retired_previous } = call(
                Kind::Update,
                Request::Update {
                    id: id.clone(),
                    action: Update::FinishRotation {
                        rotation_id: rotation,
                    },
                },
            ) else {
                fail("unexpected rotation retirement response")
            };
            if retired_previous {
                println!("Retired the previous credential for {id}.");
            } else {
                println!("No previous credential for {id}.");
            }
        }
        "revoke" => {
            let id = take(&mut args, "revoke");
            let Response::Revoked {
                metadata: row,
                changed,
            } = call(Kind::Revoke, Request::Revoke { id: id.clone() })
            else {
                fail("unexpected revocation response")
            };
            if changed {
                println!("Revoked token {id} ({}).", field(&row, "name"));
            } else {
                println!(
                    "Token {id} was already revoked at {}.",
                    field(&row, "revoked_at")
                );
            }
        }
        _ => fail("unknown token command"),
    }
}

fn field<'a>(record: &'a Value, key: &str) -> &'a str {
    record[key].as_str().unwrap_or_default()
}

fn scopes_string(record: &Value) -> String {
    record["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(",")
}
