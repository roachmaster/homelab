//! Guard Main mutations at the upstream ref. A delayed request cannot replace
//! a different observed base. GitHub also enforces the normal fast-forward rule.

use super::PublicationError;
use serde_json::{json, Value};

const UPDATE: &str =
    "mutation ForgeUpdateMain($input:UpdateRefsInput!){updateRefs(input:$input){clientMutationId}}";
const OBJECT: &str = "query ForgeMergeObject($owner:String!,$repo:String!,$oid:GitObjectID!){repository(owner:$owner,name:$repo){nameWithOwner object(oid:$oid){__typename oid}}}";

/// Use a repository-bound node ID and require the mutation acknowledgment to
/// identify the exact candidate. Callers renew their lease before the mutation.
pub(crate) fn update<E: From<PublicationError>>(
    repository: &str,
    expected: &str,
    commit: &str,
    request: impl FnMut(&str, &str, Option<&Value>) -> Result<Value, E>,
) -> Result<(), E> {
    advance_existing(repository, "refs/heads/main", expected, commit, request)
}

/// The release writer has one fixed destination and uses the same non-forced CAS as main.
pub(crate) fn advance_release<E: From<PublicationError>>(
    repository: &str,
    expected: Option<&str>,
    commit: &str,
    mut request: impl FnMut(&str, &str, Option<&Value>) -> Result<Value, E>,
) -> Result<(), E> {
    if let Some(before) = expected {
        return advance_existing(repository, "refs/heads/release", before, commit, request);
    }
    checked_repository(repository, &mut request)?;
    let payload = json!({"ref":"refs/heads/release","sha":commit});
    let result = request(
        "POST",
        &format!("repos/{repository}/git/refs"),
        Some(&payload),
    )?;
    if result["ref"] != "refs/heads/release"
        || result["object"]["type"] != "commit"
        || result["object"]["sha"] != commit
    {
        return Err(PublicationError::new("release_creation_unconfirmed").into());
    }
    Ok(())
}

fn checked_repository<E: From<PublicationError>>(
    repository: &str,
    request: &mut impl FnMut(&str, &str, Option<&Value>) -> Result<Value, E>,
) -> Result<String, E> {
    let metadata = request("GET", &format!("repos/{repository}"), None)?;
    if metadata["full_name"].as_str() != Some(repository) {
        return Err(PublicationError::new("merge_repository_identity_changed").into());
    }
    metadata["node_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| PublicationError::new("merge_repository_identity_changed").into())
}

fn advance_existing<E: From<PublicationError>>(
    repository: &str,
    reference: &str,
    expected: &str,
    commit: &str,
    mut request: impl FnMut(&str, &str, Option<&Value>) -> Result<Value, E>,
) -> Result<(), E> {
    let id = checked_repository(repository, &mut request)?;
    let input = json!({"query":UPDATE,"variables":{"input":{
        "clientMutationId":commit,"repositoryId":id,"refUpdates":[{
            "name":reference,"beforeOid":expected,"afterOid":commit,"force":false
        }]
    }}});
    let result = request("POST", "graphql", Some(&input))?;
    if !result["errors"].is_null()
        || result["data"]["updateRefs"]["clientMutationId"].as_str() != Some(commit)
    {
        return Err(PublicationError::new("merge_reference_unconfirmed").into());
    }
    Ok(())
}

/// Only an explicit null object from the identified repository proves absence.
/// An unavailable comparison, omitted field or partial GraphQL response is ambiguous.
pub(crate) fn object_exists(
    repository: &str,
    oid: &str,
    request: impl FnOnce(&Value) -> Result<Value, PublicationError>,
) -> Result<bool, PublicationError> {
    let (owner, repo) = repository
        .split_once('/')
        .ok_or_else(|| PublicationError::new("invalid_merge_project"))?;
    let result =
        request(&json!({"query":OBJECT,"variables":{"owner":owner,"repo":repo,"oid":oid}}))?;
    let remote = &result["data"]["repository"];
    if result["errors"].is_null() && remote["nameWithOwner"].as_str() == Some(repository) {
        match remote.get("object") {
            Some(Value::Null) => return Ok(false),
            Some(object)
                if object["__typename"] == "Commit" && object["oid"].as_str() == Some(oid) =>
            {
                return Ok(true)
            }
            _ => {}
        }
    }
    Err(PublicationError::new(
        "merge_object_observation_unconfirmed",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_or_mismatched_repository_evidence_cannot_authorize_an_update_or_prove_absence() {
        let metadata = json!({"full_name":"fixture/repo","node_id":"node"});
        for (first, second, expected_calls) in [
            (
                json!({"full_name":"other/repo","node_id":"node"}),
                Value::Null,
                1,
            ),
            (json!({"full_name":"fixture/repo"}), Value::Null, 1),
            (
                metadata.clone(),
                json!({"data":{"updateRefs":{"clientMutationId":"different"}}}),
                2,
            ),
            (
                metadata,
                json!({"data":{"updateRefs":{"clientMutationId":"after"}},"errors":[{}]}),
                2,
            ),
        ] {
            let mut calls = 0;
            let result = update(
                "fixture/repo",
                "before",
                "after",
                |method, path, input| -> Result<Value, PublicationError> {
                    calls += 1;
                    if method == "GET" {
                        assert_eq!(path, "repos/fixture/repo");
                        assert!(input.is_none());
                        return Ok(first.clone());
                    }
                    assert_eq!((method, path), ("POST", "graphql"));
                    let refs = &input.unwrap()["variables"]["input"]["refUpdates"];
                    assert_eq!(
                        refs,
                        &json!([{"name":"refs/heads/main","beforeOid":"before","afterOid":"after","force":false}])
                    );
                    Ok(second.clone())
                },
            );
            assert!(result.is_err());
            assert_eq!(calls, expected_calls);
        }
        for result in [
            json!({"data":{"repository":{"nameWithOwner":"fixture/repo"}}}),
            json!({"data":{"repository":{"nameWithOwner":"wrong/repo","object":null}}}),
            json!({"data":{"repository":{"nameWithOwner":"fixture/repo","object":null}},"errors":[{}]}),
            json!({"data":{"repository":{"nameWithOwner":"fixture/repo","object":{"__typename":"Tree","oid":"planned"}}}}),
        ] {
            assert!(object_exists("fixture/repo", "planned", |_| Ok(result)).is_err());
        }
    }
}
