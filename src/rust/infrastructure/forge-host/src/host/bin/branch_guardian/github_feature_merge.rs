//! GitHub transport for the candidate-checked Stage 1 merge port.

use super::UreqGitHubRefApiClient;
use forge_work::branch_guardian::feature_merge::{
    CheckedFeatureMerge, FeatureMergeRemote, MergeResult, MergedMain, RemotePullRequest,
};
use forge_work::branch_guardian::{GuardianError, Revision};
use forge_work::event_delivery::WorkspacePrReady;
use serde_json::{json, Value};

pub(super) struct GitHubFeatureMerge<'a> {
    pub api: &'a UreqGitHubRefApiClient,
    pub repository: &'a str,
}

struct Pull {
    head: RemotePullRequest,
    same_repository: bool,
    merged_sha: Option<String>,
}

impl GitHubFeatureMerge<'_> {
    fn get(&self, path: &str) -> Result<Value, GuardianError> {
        let (status, body) = self.api.get_json(path).map_err(|_| GuardianError::Port)?;
        if status != 200 {
            return Err(GuardianError::Port);
        }
        Ok(body)
    }

    fn commit(&self, oid: &str) -> Result<Value, GuardianError> {
        let commit = self.get(&format!("repos/{}/git/commits/{oid}", self.repository))?;
        if field(&commit, "/sha")? != oid {
            return Err(GuardianError::Contract);
        }
        Ok(commit)
    }

    fn pull(&self, number: u64) -> Result<Pull, GuardianError> {
        let value = self.get(&format!("repos/{}/pulls/{number}", self.repository))?;
        let oid = oid_field(&value, "/head/sha")?;
        let commit = self.commit(&oid)?;
        let same_repository = ["/head/repo/full_name", "/base/repo/full_name"]
            .iter()
            .all(|path| {
                value
                    .pointer(path)
                    .and_then(Value::as_str)
                    .is_some_and(|repo| repo.eq_ignore_ascii_case(self.repository))
            });
        let merged_sha = match value["merged"].as_bool() {
            Some(true) => Some(oid_field(&value, "/merge_commit_sha")?),
            Some(false) => None,
            None => return Err(GuardianError::Contract),
        };
        Ok(Pull {
            head: RemotePullRequest {
                number: value["number"].as_u64().ok_or(GuardianError::Contract)?,
                head_branch: field(&value, "/head/ref")?.to_owned(),
                base_branch: field(&value, "/base/ref")?.to_owned(),
                head: Revision {
                    oid,
                    tree: oid_field(&commit, "/tree/sha")?,
                },
            },
            same_repository,
            merged_sha,
        })
    }
}

impl FeatureMergeRemote for GitHubFeatureMerge<'_> {
    fn read(&self, number: u64) -> Result<RemotePullRequest, GuardianError> {
        let mut pull = self.pull(number)?;
        if !pull.same_repository {
            // Only a branch owned by this repository can satisfy admission.
            pull.head.head_branch.clear();
        }
        Ok(pull.head)
    }

    fn merge(
        &self,
        checked: CheckedFeatureMerge,
        ready: &WorkspacePrReady,
    ) -> Result<MergeResult, GuardianError> {
        let number = checked.pr_number();
        if ready.pr_number != number || ready.workspace.head_sha != checked.expected_head() {
            return Err(GuardianError::Contract);
        }
        let pull = self.pull(number)?;
        if !pull.same_repository
            || pull.head.number != number
            || pull.head.head_branch != ready.workspace.branch
            || pull.head.base_branch != "main"
            || pull.head.head.oid != checked.expected_head()
            || pull.head.head.tree != ready.candidate_tree_sha
        {
            return Ok(MergeResult::HeadChanged);
        }
        let sha = match pull.merged_sha {
            Some(sha) => sha,
            None => {
                let path = format!("repos/{}/pulls/{number}/merge", self.repository);
                let payload = json!({"sha": checked.expected_head(), "merge_method": "merge"});
                let (status, body) = self
                    .api
                    .send_json("PUT", &path, &payload)
                    .map_err(|_| GuardianError::Port)?;
                if status == 409 {
                    return Ok(MergeResult::HeadChanged);
                }
                if status != 200 || body["merged"] != true {
                    return Err(GuardianError::Port);
                }
                oid_field(&body, "/sha")?
            }
        };
        let commit = self.commit(&sha)?;
        let parents = commit["parents"]
            .as_array()
            .ok_or(GuardianError::Contract)?;
        if parents.len() != 2 || field(&commit, "/parents/1/sha")? != checked.expected_head() {
            return Err(GuardianError::Contract);
        }
        Ok(MergeResult::Merged(MergedMain {
            previous_oid: oid_field(&commit, "/parents/0/sha")?,
            revision: Revision {
                oid: sha,
                tree: oid_field(&commit, "/tree/sha")?,
            },
        }))
    }
}

fn field<'a>(body: &'a Value, path: &str) -> Result<&'a str, GuardianError> {
    body.pointer(path)
        .and_then(Value::as_str)
        .ok_or(GuardianError::Contract)
}

fn oid_field(body: &Value, path: &str) -> Result<String, GuardianError> {
    let oid = field(body, path)?;
    if oid.len() != 40
        || oid.bytes().all(|b| b == b'0')
        || !oid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(GuardianError::Contract);
    }
    Ok(oid.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Uuid;
    use forge_work::branch_guardian::feature_merge::{
        EvidenceResolver, EvidenceRule, FeatureMergeDelivery, FeatureMergeLedger,
        FeatureMergePolicy, MergeAdmission, ResolvedArtifact, TransitionBlockDecision,
    };
    use forge_work::event_delivery::{
        DeliveryEvent, DeliveryKind, StageOneArtifactRef, WorkspacePvcReady,
        DELIVERY_SCHEMA_VERSION,
    };
    use sha2::{Digest, Sha256};
    use std::cell::Cell;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::Duration;

    fn evidence(suite: &str) -> (EvidenceRule, ResolvedArtifact, StageOneArtifactRef) {
        let body = serde_json::to_vec(&json!({
            "schema_version": 1, "policy_version": "q13-test", "suite": suite,
            "execution_profile": "branch", "result": "passed", "candidate_tree_sha": "b".repeat(40),
        }))
        .unwrap();
        let reference = StageOneArtifactRef {
            locator: format!("artifact/{suite}"),
            sha256: format!("{:x}", Sha256::digest(&body)),
        };
        (
            EvidenceRule {
                suite: suite.into(),
                execution_profile: "branch".into(),
                verifier: "ci".into(),
            },
            ResolvedArtifact {
                authenticated_verifier: "ci".into(),
                body,
            },
            reference,
        )
    }

    struct Ledger {
        recorded: Cell<Option<&'static str>>,
    }

    impl FeatureMergeLedger for Ledger {
        fn admit(&self, _: Uuid, _: &WorkspacePrReady) -> Result<MergeAdmission, GuardianError> {
            Ok(MergeAdmission::Pending(FeatureMergePolicy {
                version: "q13-test".into(),
                unit_test_run: evidence("unit").0,
                component_test_report: evidence("component").0,
            }))
        }

        fn record_block(
            &self,
            _: Uuid,
            _: &WorkspacePrReady,
            decision: &TransitionBlockDecision,
        ) -> Result<(), GuardianError> {
            assert_eq!(decision.policy_version, "q13-test");
            assert_eq!(self.recorded.replace(Some(decision.rule_id)), None);
            Ok(())
        }

        fn record_merge(
            &self,
            _: Uuid,
            _: &WorkspacePrReady,
            _: &FeatureMergePolicy,
            main: &MergedMain,
        ) -> Result<(), GuardianError> {
            assert_eq!(main.previous_oid, "d".repeat(40));
            assert_eq!(main.revision.oid, "c".repeat(40));
            assert_eq!(main.revision.tree, "e".repeat(40));
            assert_eq!(self.recorded.replace(Some("merged")), None);
            Ok(())
        }
    }

    struct Resolver {
        tampered: bool,
    }

    impl EvidenceResolver for Resolver {
        fn resolve(
            &self,
            _: &WorkspacePrReady,
            reference: &StageOneArtifactRef,
        ) -> Result<Option<ResolvedArtifact>, GuardianError> {
            let mut artifact = match reference.locator.as_str() {
                "artifact/unit" => evidence("unit").1,
                "artifact/component" => evidence("component").1,
                _ => return Ok(None),
            };
            if self.tampered && reference.locator == "artifact/unit" {
                artifact.body.push(b' ');
            }
            Ok(Some(artifact))
        }
    }

    #[test]
    fn merge_rechecks_tree_uses_atomic_head_sha_and_recovers_merged_pr() {
        for (already_merged, conflict, drifted_tree, tampered, expected) in [
            (false, false, false, false, "merged"),
            (true, false, false, false, "merged"),
            (false, true, false, false, "stage1.pr-head"),
            (false, false, true, false, "stage1.pr-head"),
            (false, false, false, true, "stage1.unit-test-run"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let fake = thread::spawn(move || {
                let head = "a".repeat(40);
                let merge = "c".repeat(40);
                let pull = json!({
                    "number": 13, "merged": already_merged, "merge_commit_sha": merge,
                    "head": {"sha": head, "ref": "feature/codex", "repo": {"full_name": "forge/repo"}},
                    "base": {"ref": "main", "repo": {"full_name": "forge/repo"}},
                });
                let mut exchanges = Vec::new();
                for tree in ["b", if drifted_tree { "f" } else { "b" }]
                    .into_iter()
                    .take(if tampered { 1 } else { 2 })
                {
                    exchanges.push((
                        "GET /repos/forge/repo/pulls/13".to_owned(),
                        200,
                        pull.clone(),
                    ));
                    exchanges.push((
                        format!("GET /repos/forge/repo/git/commits/{head}"),
                        200,
                        json!({"sha": head, "tree": {"sha": tree.repeat(40)}}),
                    ));
                }
                if !already_merged && !drifted_tree && !tampered {
                    exchanges.push((
                        "PUT /repos/forge/repo/pulls/13/merge".to_owned(),
                        if conflict { 409 } else { 200 },
                        json!({"merged": !conflict, "sha": merge}),
                    ));
                }
                if !conflict && !drifted_tree && !tampered {
                    exchanges.push((
                        format!("GET /repos/forge/repo/git/commits/{merge}"),
                        200,
                        json!({"sha": merge, "tree": {"sha": "e".repeat(40)},
                               "parents": [{"sha": "d".repeat(40)}, {"sha": head}]}),
                    ));
                }
                for (expected, status, response) in exchanges {
                    let deadline = std::time::Instant::now() + Duration::from_secs(5);
                    let mut stream = loop {
                        match listener.accept() {
                            Ok((stream, _)) => break stream,
                            Err(err)
                                if err.kind() == std::io::ErrorKind::WouldBlock
                                    && std::time::Instant::now() < deadline =>
                            {
                                thread::sleep(Duration::from_millis(5))
                            }
                            Err(err) => panic!("waiting for {expected}: {err}"),
                        }
                    };
                    stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut reader = BufReader::new(&mut stream);
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    assert_eq!(line.trim_end(), format!("{expected} HTTP/1.1"));
                    let mut length = 0;
                    let mut auth = false;
                    loop {
                        line.clear();
                        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                        if line == "\r\n" {
                            break;
                        }
                        let line = line.trim_end().to_ascii_lowercase();
                        auth |= line == "authorization: bearer fixture-token";
                        if let Some(value) = line.strip_prefix("content-length: ") {
                            length = value.parse().unwrap();
                        }
                    }
                    assert!(auth);
                    if expected.starts_with("PUT ") {
                        let mut bytes = vec![0; length];
                        reader.read_exact(&mut bytes).unwrap();
                        assert_eq!(
                            serde_json::from_slice::<Value>(&bytes).unwrap(),
                            json!({"sha": head, "merge_method": "merge"})
                        );
                    }
                    let body = response.to_string();
                    write!(stream, "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                }
            });
            let api = UreqGitHubRefApiClient::new(url, "fixture-token".into());
            let remote = GitHubFeatureMerge {
                api: &api,
                repository: "forge/repo",
            };
            let ready = WorkspacePrReady {
                workspace: WorkspacePvcReady {
                    owner: "forge".into(),
                    project: "repo".into(),
                    agent: "codex".into(),
                    namespace: "cicd".into(),
                    claim: "forge-codex-proxy-smoke-workspace".into(),
                    lease: Uuid::new_v4(),
                    branch: "feature/codex".into(),
                    head_sha: "a".repeat(40),
                },
                work_item_id: Uuid::new_v4(),
                pr_number: 13,
                candidate_tree_sha: "b".repeat(40),
                unit_test_run: evidence("unit").2,
                component_test_report: evidence("component").2,
            };
            let subject = ready.guardian_subject();
            let payload = DeliveryEvent {
                schema_version: DELIVERY_SCHEMA_VERSION,
                event_id: Uuid::new_v4(),
                kind: DeliveryKind::WorkspacePrReady(ready),
            }
            .to_payload()
            .unwrap();
            let ledger = Ledger {
                recorded: Cell::new(None),
            };
            let handler = FeatureMergeDelivery {
                ledger: &ledger,
                evidence: &Resolver { tampered },
                remote: &remote,
            };
            assert_eq!(handler.handle(&subject, &payload), Ok(()));
            assert_eq!(ledger.recorded.get(), Some(expected));
            fake.join().unwrap();
        }
    }
}
