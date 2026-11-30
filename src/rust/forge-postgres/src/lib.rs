pub mod boot;
pub mod branch;
pub mod candidate_source;
pub mod client;
pub mod config;
pub mod context_providers;
pub mod delivery_repair_adapter;
pub mod delivery_workers_adapter;
pub mod error;
pub mod external_adapter;
pub mod external_context;
pub mod external_delivery_adapter;
pub mod factory;
pub mod gpu_adapter;
pub mod gpu_worker;
pub mod inference_runs;
pub mod jenkins_store_adapter;
pub mod model_route_proofs;
pub mod peer_validator;
/// This adapter provides a synchronous facade over tokio-postgres, dedicated to PostgreSQL operations.
/// It uses explicit leases, which are values that expire server-side and are not cleaned up by Drop.
/// The transport decision is handled by forge-postgres, and this crate does not route through forge-pg-proxy.
/// The work_* modules implement forge-work's three driven ports (PgWorkStore)
/// over the same session/transaction surface; their helpers stay crate-internal.
#[cfg(any(test, feature = "pg-fixture"))]
pub mod pg_fixture;
pub mod postfix_ledger;
pub mod proxy;
pub mod publication_composition;
pub mod publication_store_adapter;
pub mod reconciler;
pub mod registrar;
pub mod retry_evidence;
pub mod review_store;
pub mod runner_composition;
pub mod tx;
pub mod usage_store_adapter;
pub mod work_admission;
pub mod work_admission_ops;
pub mod work_admission_resume;
pub mod work_admission_submit;
pub mod work_common;
pub mod work_control;
pub mod work_control_policy;
pub mod work_decision;
pub mod work_decision_more;
pub mod work_decision_plan;
pub mod work_decision_review;
mod work_projection;
mod work_projection_cicd;
mod work_projection_queries;
mod work_projection_review;
pub mod work_read;
pub mod work_read_cicd;
pub mod work_read_events;
pub mod work_read_get;
pub mod work_read_list;
pub mod work_read_result;
pub mod work_read_scope;
pub mod work_rows;
pub mod work_store;
pub mod worker;
pub mod worker_adapter;
pub mod worker_adapter_reconciler;
pub mod worker_composition;
pub mod worker_context;
pub mod workflow_adapter;
pub mod workflow_decision;
mod workspace_snapshot;
pub mod workspace_store;

pub use branch::{AgentBranch, AgentBranchUpsert};
pub use client::PgSession;
pub use config::PgConfig;
pub use error::AdapterError;
pub use factory::PgSessionFactory;
pub use reconciler::{ReconcilerApi, RecoveryLease};
pub use tx::Tx;
pub use work_store::{PgWorkStore, ReviewPolicy};
pub use worker::{
    AdvertisedProfile, AdvertisedProject, Claim, PublishReceipt, PublishResult, RenewDeadline,
    RenewStatus, ResultManifest, StopProof, WorkerApi,
};
pub use worker_context::NativeDeliveryContext;

mod work_receipt_replay;

mod work_transition;

#[cfg(test)]
mod sql_redacted_guard_tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    const REDACTED_MARKER: &str = concat!("<", "redacted", ">");

    fn collect_rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
        let entries = fs::read_dir(dir).expect("read src/rust directory");
        for entry in entries {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            if path.is_dir() {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name == "target" {
                    continue;
                }
                collect_rust_sources(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    fn extract_string_literals(source: &str) -> Vec<(usize, String)> {
        let bytes = source.as_bytes();
        let mut out = Vec::new();
        let mut i = 0usize;
        let mut line = 1usize;

        while i < bytes.len() {
            let b = bytes[i];
            if b == b'\n' {
                line += 1;
                i += 1;
                continue;
            }
            // Skip line comments
            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            // Skip block comments (nested)
            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                i += 2;
                let mut depth = 1usize;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'\n' {
                        line += 1;
                        i += 1;
                    } else if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                continue;
            }
            // Skip byte/char literals like '"' or '\'' so embedded quotes don't open strings.
            let char_lit_start = if b == b'\'' {
                Some(i + 1)
            } else if b == b'b' && i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                Some(i + 2)
            } else {
                None
            };
            if let Some(j) = char_lit_start {
                if j + 1 < bytes.len() && bytes[j] == b'\\' {
                    // '\x' or '\'' (allow longer escapes like \x7f to close at ')
                    let mut k = j + 2;
                    while k < bytes.len() && k <= j + 6 && bytes[k] != b'\n' {
                        if bytes[k] == b'\'' {
                            i = k + 1;
                            break;
                        }
                        k += 1;
                    }
                    if i > j {
                        continue;
                    }
                } else if j + 1 < bytes.len() && bytes[j + 1] == b'\'' {
                    i = j + 2;
                    continue;
                }
            }
            // Raw string literal: r"..." or r#"..."# (and br"..." / br#"..."#)
            let raw_start = if b == b'r' {
                Some(i + 1)
            } else if b == b'b' && i + 1 < bytes.len() && bytes[i + 1] == b'r' {
                Some(i + 2)
            } else {
                None
            };
            if let Some(mut j) = raw_start {
                let prev_ident =
                    i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                if !prev_ident {
                    let mut hashes = 0usize;
                    while j < bytes.len() && bytes[j] == b'#' {
                        hashes += 1;
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'"' {
                        let start_line = line;
                        j += 1;
                        let content_start = j;
                        let mut end = None;
                        while j < bytes.len() {
                            if bytes[j] == b'\n' {
                                line += 1;
                            } else if bytes[j] == b'"'
                                && j + hashes < bytes.len()
                                && bytes[j + 1..=j + hashes].iter().all(|c| *c == b'#')
                            {
                                end = Some(j);
                                j += 1 + hashes;
                                break;
                            }
                            j += 1;
                        }
                        let content_end = end.unwrap_or(j);
                        out.push((
                            start_line,
                            String::from_utf8_lossy(&bytes[content_start..content_end])
                                .into_owned(),
                        ));
                        i = j;
                        continue;
                    }
                }
            }
            // Normal string literal: "..."
            if b == b'"' {
                let start_line = line;
                i += 1;
                let mut lit = String::new();
                while i < bytes.len() {
                    let ch = bytes[i];
                    if ch == b'\n' {
                        line += 1;
                        lit.push('\n');
                        i += 1;
                    } else if ch == b'\\' && i + 1 < bytes.len() {
                        if bytes[i + 1] == b'\n' {
                            line += 1;
                        }
                        lit.push(bytes[i + 1] as char);
                        i += 2;
                    } else if ch == b'"' {
                        i += 1;
                        break;
                    } else {
                        let rest = &source[i..];
                        if let Some(c) = rest.chars().next() {
                            lit.push(c);
                            i += c.len_utf8();
                        } else {
                            i += 1;
                        }
                    }
                }
                out.push((start_line, lit));
                continue;
            }
            i += 1;
        }
        out
    }

    fn is_redacted_sql_literal(literal: &str) -> bool {
        if !literal.contains(REDACTED_MARKER) {
            return false;
        }
        if literal.contains(&format!("={REDACTED_MARKER}"))
            || literal.contains(&format!("= {REDACTED_MARKER}"))
        {
            return true;
        }
        let upper = literal.to_ascii_uppercase();
        [
            "SELECT ",
            "INSERT ",
            "UPDATE ",
            "DELETE ",
            " SET ",
            "WHERE ",
            "VALUES",
            "RETURNING ",
            "WITH ",
        ]
        .iter()
        .any(|kw| upper.contains(kw))
    }

    fn find_redacted_sql_literals(source: &str) -> Vec<(usize, String)> {
        extract_string_literals(source)
            .into_iter()
            .filter(|(_, literal)| is_redacted_sql_literal(literal))
            .collect()
    }

    #[test]
    fn no_sql_string_contains_redacted_placeholder() {
        let rust_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("forge-postgres parent src/rust");
        let mut files = Vec::new();
        collect_rust_sources(rust_root, &mut files);
        files.sort();

        let mut violations = Vec::new();
        for path in files {
            let source = fs::read_to_string(&path).expect("read rust source");
            for (line, lit) in find_redacted_sql_literals(&source) {
                violations.push(format!("{}:{}: {}", path.display(), line, lit));
            }
        }
        assert!(
            violations.is_empty(),
            "SQL string literals must not contain redacted placeholder:\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn sql_redacted_guard_rejects_synthetic_sql_and_allows_debug_redactions() {
        let synthetic_sql = format!(
            "fn bad() {{ let _ = \"UPDATE forge_external_workflow.actions SET status='failed',lease_token={} WHERE workflow_id=$1\"; }}",
            REDACTED_MARKER
        );
        assert_eq!(find_redacted_sql_literals(&synthetic_sql).len(), 1);

        let intentional_debug = format!(
            "fn dbg() {{ let _ = \"Credentials({marker})\"; let _ = \"{marker}\"; }}",
            marker = REDACTED_MARKER
        );
        assert!(find_redacted_sql_literals(&intentional_debug).is_empty());
    }
}
